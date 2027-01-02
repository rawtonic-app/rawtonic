//! Display analytics. Keep a GPU snapshot for later pixel probes, pinning and
//! masked recounts. The normal worker maps only counters, never the snapshot.
use super::*;
use crate::scopes::{HistogramCounts, ScopeCounts, ScopeSpace};
use std::sync::OnceLock;

#[derive(Clone, Copy)]
pub(super) enum Mode {
    Histogram,
    Luma,
    Parade,
    Rgb,
    Vector,
    All,
}

impl Mode {
    pub(super) fn of(config: &AnalyticsConfig) -> Option<Self> {
        if !matches!(config.sender, AnalyticsSink::Scopes(_)) {
            return None;
        }
        if !config.compute_waveform {
            return Some(Self::Histogram);
        }
        match config.active_waveform_channel.as_deref() {
            Some("rgb") => Some(Self::Rgb),
            Some("luma") => Some(Self::Luma),
            Some("parade") => Some(Self::Parade),
            Some("vectorscope") => Some(Self::Vector),
            None => Some(Self::All),
            _ => None,
        }
    }

    fn bytes(self) -> u64 {
        let planes = match self {
            Self::Histogram => 0,
            Self::Rgb => 3,
            Self::All => 6,
            _ => 1,
        };
        let rim = if matches!(self, Self::Vector | Self::All) {
            crate::scopes::RIM_BINS as u64
        } else {
            0
        };
        4 * (1025 + planes * 65536 + rim)
    }
}

pub struct AnalyticsImage {
    pixels: OnceLock<Result<Arc<DynamicImage>, String>>,
    snapshot: Option<Snapshot>,
    pub counts: Option<(HistogramCounts, ScopeCounts)>,
}

impl From<Arc<DynamicImage>> for AnalyticsImage {
    fn from(image: Arc<DynamicImage>) -> Self {
        Self {
            pixels: OnceLock::from(Ok(image)),
            snapshot: None,
            counts: None,
        }
    }
}

impl AnalyticsImage {
    pub fn pixel_count(&self) -> f64 {
        if let Some(snapshot) = &self.snapshot {
            let size = snapshot.texture.size();
            return f64::from(size.width) * f64::from(size.height);
        }
        self.pixels()
            .map_or(0.0, |img| f64::from(img.width()) * f64::from(img.height()))
    }

    pub fn pixels(&self) -> Result<&Arc<DynamicImage>, String> {
        self.pixels
            .get_or_init(|| {
                let s = self.snapshot.as_ref().ok_or("Missing scope frame")?;
                let size = s.texture.size();
                let pixels = read_texture_data_roi(
                    &s.device,
                    &s.queue,
                    &s.texture,
                    wgpu::Origin3d::ZERO,
                    size,
                    4,
                )?;
                let rgba = ImageBuffer::from_raw(size.width, size.height, pixels)
                    .ok_or("Incomplete scope frame")?;
                Ok(Arc::new(DynamicImage::ImageRgba8(rgba)))
            })
            .as_ref()
            .map_err(Clone::clone)
    }
}

type Textures = Arc<Mutex<Vec<wgpu::Texture>>>;
struct Snapshot {
    texture: wgpu::Texture,
    device: Arc<wgpu::Device>,
    queue: Arc<wgpu::Queue>,
    pool: Textures,
}

impl Drop for Snapshot {
    fn drop(&mut self) {
        let mut pool = self.pool.lock().unwrap_or_else(|e| e.into_inner());
        if pool.len() >= 2 {
            pool.remove(0);
        }
        pool.push(self.texture.clone());
    }
}

pub(super) struct Pending {
    snapshot: Option<Snapshot>,
    mode: Mode,
    pool: Arc<ReadbackPool>,
}

impl Pending {
    pub(super) fn finish(
        self,
        buffer: wgpu::Buffer,
        bytes: &[u8],
    ) -> (AnalyticsImage, ClippedSides) {
        let bins: &[u32] = bytemuck::cast_slice(bytes);
        let histogram = HistogramCounts {
            red: bins[..256].try_into().unwrap(),
            green: bins[256..512].try_into().unwrap(),
            blue: bins[512..768].try_into().unwrap(),
            luma: bins[768..1024].try_into().unwrap(),
        };
        let mut scopes = ScopeCounts::default();
        let mut planes = bins[1025..]
            .as_chunks::<65536>()
            .0
            .iter()
            .map(|plane| plane.to_vec());
        match self.mode {
            Mode::Histogram | Mode::Vector => (),
            Mode::Luma => scopes.luma = planes.next().unwrap(),
            Mode::Parade => scopes.parade = planes.next().unwrap(),
            Mode::Rgb | Mode::All => {
                scopes.red = planes.next().unwrap();
                scopes.green = planes.next().unwrap();
                scopes.blue = planes.next().unwrap();
            }
        }
        if matches!(self.mode, Mode::All) {
            scopes.luma = planes.next().unwrap();
            scopes.parade = planes.next().unwrap();
        }
        if matches!(self.mode, Mode::All | Mode::Vector) {
            scopes.vectorscope = planes.next().unwrap();
            scopes.rim = bins[bins.len() - crate::scopes::RIM_BINS..].to_vec();
        }
        self.pool.keep(buffer);
        (
            AnalyticsImage {
                pixels: OnceLock::new(),
                snapshot: self.snapshot,
                counts: Some((histogram, scopes)),
            },
            ClippedSides::from_marks(bins[1024] as u8),
        )
    }
}

pub(super) struct Reducer {
    pipeline: wgpu::ComputePipeline,
    tables: Mutex<Option<(OutputColorSpace, wgpu::Buffer)>>,
    bins: wgpu::Buffer,
    textures: Textures,
    pool: Arc<ReadbackPool>,
}

impl Reducer {
    pub(super) fn new(device: &wgpu::Device) -> Self {
        let module = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("Scope reduction"),
            source: wgpu::ShaderSource::Wgsl(include_str!("shaders/scope_reduce.wgsl").into()),
        });
        let pipeline = device.create_compute_pipeline(&wgpu::ComputePipelineDescriptor {
            label: Some("Scope reduction"),
            layout: None,
            module: &module,
            entry_point: Some("reduce"),
            compilation_options: Default::default(),
            cache: None,
        });
        let bins = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("Scope counts"),
            size: Mode::All.bytes(),
            usage: wgpu::BufferUsages::STORAGE
                | wgpu::BufferUsages::COPY_SRC
                | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        Self {
            pipeline,
            bins,
            tables: Default::default(),
            textures: Default::default(),
            pool: Default::default(),
        }
    }

    fn terms(&self, device: &wgpu::Device, space: OutputColorSpace) -> wgpu::Buffer {
        let mut cache = self.tables.lock().unwrap_or_else(|e| e.into_inner());
        if let Some((key, buffer)) = &*cache
            && *key == space
        {
            return buffer.clone();
        }
        let terms = crate::scopes::reduction_tables(ScopeSpace::of(space));
        let buffer = create_buffer_init(
            device,
            &wgpu::util::BufferInitDescriptor {
                label: Some("Scope terms"),
                contents: bytemuck::cast_slice(&terms),
                usage: wgpu::BufferUsages::STORAGE,
            },
        );
        *cache = Some((space, buffer.clone()));
        buffer
    }

    pub(super) fn encode(
        &self,
        context: &GpuContext,
        encoder: &mut wgpu::CommandEncoder,
        frame: &wgpu::Texture,
        space: OutputColorSpace,
        mode: Mode,
        interactive: bool,
    ) -> (wgpu::Buffer, Pending) {
        let device = &context.device;
        let size = frame.size();
        let texture = {
            let mut pool = self.textures.lock().unwrap_or_else(|e| e.into_inner());
            pool.iter()
                .position(|t| t.size() == size)
                .map(|i| pool.swap_remove(i))
        }
        .unwrap_or_else(|| {
            device.create_texture(&wgpu::TextureDescriptor {
                label: Some("Retained scope frame"),
                size,
                mip_level_count: 1,
                sample_count: 1,
                dimension: wgpu::TextureDimension::D2,
                format: frame.format(),
                usage: wgpu::TextureUsages::COPY_SRC | wgpu::TextureUsages::COPY_DST,
                view_formats: &[],
            })
        });
        encoder.copy_texture_to_texture(frame.as_image_copy(), texture.as_image_copy(), size);
        let (buffer, mut pending) =
            self.encode_counts(context, encoder, frame, space, mode, interactive);
        pending.snapshot = Some(Snapshot {
            texture,
            device: device.clone(),
            queue: context.queue.clone(),
            pool: self.textures.clone(),
        });
        (buffer, pending)
    }

    /// A native region needs only counters for recovery. Do not retain
    /// a second copy of its texture or replace the whole-photo scopes.
    pub(super) fn encode_counts(
        &self,
        context: &GpuContext,
        encoder: &mut wgpu::CommandEncoder,
        frame: &wgpu::Texture,
        space: OutputColorSpace,
        mode: Mode,
        interactive: bool,
    ) -> (wgpu::Buffer, Pending) {
        let device = &context.device;
        let size = frame.size();
        let terms = self.terms(device, space);
        let step = if interactive { 2.min(size.height) } else { 1 };
        let options = create_buffer_init(
            device,
            &wgpu::util::BufferInitDescriptor {
                label: Some("Scope options"),
                contents: bytemuck::cast_slice(&[mode as u32, step]),
                usage: wgpu::BufferUsages::UNIFORM,
            },
        );
        let view = frame.create_view(&Default::default());
        let group = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("Scope reduction"),
            layout: &self.pipeline.get_bind_group_layout(0),
            entries: &[
                wgpu::BindGroupEntry {
                    binding: 0,
                    resource: wgpu::BindingResource::TextureView(&view),
                },
                wgpu::BindGroupEntry {
                    binding: 1,
                    resource: terms.as_entire_binding(),
                },
                wgpu::BindGroupEntry {
                    binding: 2,
                    resource: self.bins.as_entire_binding(),
                },
                wgpu::BindGroupEntry {
                    binding: 3,
                    resource: options.as_entire_binding(),
                },
            ],
        });
        let bytes = mode.bytes();
        encoder.clear_buffer(&self.bins, 0, Some(bytes));
        {
            let mut pass = encoder.begin_compute_pass(&Default::default());
            pass.set_pipeline(&self.pipeline);
            pass.set_bind_group(0, &group, &[]);
            pass.dispatch_workgroups(size.width.div_ceil(256), size.height.div_ceil(16), 1);
        }
        let buffer = self.pool.take(bytes).unwrap_or_else(|| {
            device.create_buffer(&wgpu::BufferDescriptor {
                label: Some("Reduced scope readback"),
                size: bytes,
                usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
                mapped_at_creation: false,
            })
        });
        encoder.copy_buffer_to_buffer(&self.bins, 0, &buffer, 0, bytes);
        (
            buffer,
            Pending {
                snapshot: None,
                mode,
                pool: self.pool.clone(),
            },
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::scopes::{histogram_counts, scope_counts_of_rows};

    #[test]
    #[ignore = "needs a native GPU"]
    fn scope_reduction_matches_cpu() {
        let ctx = GpuContext::headless().unwrap();
        let reducer = Reducer::new(&ctx.device);
        let bench = std::env::var_os("RAWTONIC_SCOPE_BENCH").is_some();
        let (width, height) = if bench { (2588, 1725) } else { (517, 259) };
        let size = wgpu::Extent3d {
            width,
            height,
            depth_or_array_layers: 1,
        };
        let mut seed = 1u32;
        let mut pixels = vec![0u8; (width * height * 4) as usize];
        for p in pixels.as_chunks_mut::<4>().0 {
            seed = seed.wrapping_mul(1664525).wrapping_add(1013904223);
            p.copy_from_slice(&seed.to_le_bytes());
            p[3] &= 0x49;
        }
        *pixels.last_mut().unwrap() = 0x92;
        let frame = ctx.device.create_texture_with_data(
            &ctx.queue,
            &wgpu::TextureDescriptor {
                label: Some("Test scope input"),
                size,
                mip_level_count: 1,
                sample_count: 1,
                dimension: wgpu::TextureDimension::D2,
                format: wgpu::TextureFormat::Rgba8Unorm,
                usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_SRC,
                view_formats: &[],
            },
            TextureDataOrder::MipMajor,
            &pixels,
        );
        if bench {
            let completions = FrameCompletions::default();
            let submit = || {
                let mut encoder = ctx.device.create_command_encoder(&Default::default());
                let pending = reducer.encode(
                    &ctx,
                    &mut encoder,
                    &frame,
                    OutputColorSpace::ALL[0],
                    Mode::Histogram,
                    true,
                );
                ctx.queue.submit([encoder.finish()]);
                pending
            };
            for pair in 0..16 {
                let previous = submit();
                let start = Instant::now();
                ctx.device
                    .poll(wgpu::PollType::wait_indefinitely())
                    .unwrap();
                let a = start.elapsed();
                drop(previous);
                let _current = submit();
                let (tx, rx) = std::sync::mpsc::channel();
                let start = Instant::now();
                completions.after_submission(&ctx, move || tx.send(()).unwrap());
                let b = start.elapsed();
                rx.recv_timeout(std::time::Duration::from_secs(2)).unwrap();
                eprintln!("PAIR handoff {pair} {} {}", a.as_micros(), b.as_micros());
                eprintln!(
                    "PAIR ready {pair} {} {}",
                    a.as_micros(),
                    start.elapsed().as_micros()
                );
                std::thread::sleep(std::time::Duration::from_millis(50));
            }
        }
        for space in OutputColorSpace::ALL {
            for (channel, mode) in [
                (None, Mode::Histogram),
                (Some("luma"), Mode::Luma),
                (Some("parade"), Mode::Parade),
                (Some("rgb"), Mode::Rgb),
                (Some("vectorscope"), Mode::Vector),
                (Some("all"), Mode::All),
            ] {
                for interactive in [true, false] {
                    for pair in 0..if bench { 16 } else { 1 } {
                        let start = Instant::now();
                        let data = read_texture_data_roi(
                            &ctx.device,
                            &ctx.queue,
                            &frame,
                            wgpu::Origin3d::ZERO,
                            size,
                            4,
                        )
                        .unwrap();
                        let clip = clipped_sides(&data);
                        let image = DynamicImage::ImageRgba8(
                            ImageBuffer::from_raw(width, height, data).unwrap(),
                        );
                        let s = ScopeSpace::of(space);
                        let hist = histogram_counts(&image, s);
                        let scopes = channel
                            .map(|c| {
                                scope_counts_of_rows(
                                    &image,
                                    s,
                                    (c != "all").then_some(c),
                                    if interactive { 2 } else { 1 },
                                )
                                .unwrap()
                            })
                            .unwrap_or_default();
                        let a = start.elapsed();
                        let start = Instant::now();
                        let mut encoder = ctx.device.create_command_encoder(&Default::default());
                        let (buffer, pending) =
                            reducer.encode(&ctx, &mut encoder, &frame, space, mode, interactive);
                        ctx.queue.submit([encoder.finish()]);
                        let (tx, rx) = std::sync::mpsc::channel();
                        buffer
                            .slice(..)
                            .map_async(wgpu::MapMode::Read, move |r| tx.send(r).unwrap());
                        wait_without_blocking(&ctx.device, &ctx.queue, &rx)
                            .unwrap()
                            .unwrap();
                        let bytes = buffer.slice(..).get_mapped_range().unwrap().to_vec();
                        buffer.unmap();
                        let (result, marks) = pending.finish(buffer, &bytes);
                        let b = start.elapsed();
                        assert_eq!(clip, marks);
                        let (h, w) = result.counts.as_ref().unwrap();
                        assert_eq!(h, &hist);
                        assert!(
                            w == &scopes,
                            "{channel:?} {space:?} interactive={interactive}"
                        );
                        if !bench {
                            assert_eq!(result.pixels().unwrap().as_bytes(), pixels);
                        }
                        if bench {
                            std::thread::sleep(std::time::Duration::from_millis(50));
                            eprintln!(
                                "PAIR {} {} {} {}",
                                channel.unwrap_or("hist"),
                                pair,
                                a.as_micros(),
                                b.as_micros()
                            );
                        }
                    }
                    if bench {
                        break;
                    }
                }
            }
            if bench {
                break;
            }
        }
    }
}
