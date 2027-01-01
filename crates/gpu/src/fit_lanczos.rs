//! Reduce the filtered render input a stripe at a time. Only the reduced
//! pixels cross the GPU boundary. Each source stripe includes the complete
//! vertical kernel of its destination rows.
use super::*;

pub(super) struct Pipelines {
    vertical: wgpu::ComputePipeline,
    horizontal: wgpu::ComputePipeline,
}

impl Pipelines {
    pub(super) fn new(device: &wgpu::Device) -> Result<Self, String> {
        let source = include_str!("shaders/fit_lanczos.wgsl");
        let shader = create_shader(device, "Fit Lanczos", source)?;
        let pipeline = |name| {
            create_compute_pipeline(
                device,
                &wgpu::ComputePipelineDescriptor {
                    label: Some(name),
                    layout: None,
                    module: &shader,
                    entry_point: Some(name),
                    compilation_options: Default::default(),
                    cache: None,
                },
                CompileWeight::Tiny,
            )
        };
        Ok(Self {
            vertical: pipeline("vertical")?,
            horizontal: pipeline("horizontal")?,
        })
    }
}

fn table(device: &wgpu::Device, axis: &[rawtonic_engine::lanczos::Taps]) -> wgpu::Buffer {
    let mut words = vec![0u32; 3 * axis.len()];
    for (i, tap) in axis.iter().enumerate() {
        let offset = words.len() as u32;
        words[i * 3..i * 3 + 3].copy_from_slice(&[
            tap.first as u32,
            offset,
            tap.weights.len() as u32,
        ]);
        words.extend(tap.weights.iter().map(|v| v.to_bits()));
    }
    create_buffer_init(
        device,
        &wgpu::util::BufferInitDescriptor {
            label: Some("Fit Lanczos weights"),
            contents: bytemuck::cast_slice(&words),
            usage: wgpu::BufferUsages::STORAGE,
        },
    )
}

pub(super) fn reduce(
    context: &GpuContext,
    pipelines: &Pipelines,
    source: &wgpu::TextureView,
    [sw, sh]: [u32; 2],
    [w, h]: [u32; 2],
    band_rows: u32,
    mut render: impl FnMut(u32, u32) -> bool,
) -> Result<Option<image::Rgb32FImage>, String> {
    let device = &context.device;
    let vertical = rawtonic_engine::lanczos::taps(sh, h);
    let ys = table(device, &vertical);
    let xs = table(device, &rawtonic_engine::lanczos::taps(sw, w));
    let stripe_height = h.min(128).min(band_rows);
    // Each stripe is written by a compute pass. The horizontal pass reads
    // the two intermediate textures and the CPU reads its result by copy.
    let texture = |label, width, read_usage| {
        device.create_texture(&wgpu::TextureDescriptor {
            label: Some(label),
            size: wgpu::Extent3d {
                width,
                height: stripe_height,
                depth_or_array_layers: 1,
            },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: wgpu::TextureFormat::Rgba32Float,
            usage: wgpu::TextureUsages::STORAGE_BINDING | read_usage,
            view_formats: &[],
        })
    };
    let intermediate = |label| {
        texture(label, sw, wgpu::TextureUsages::TEXTURE_BINDING).create_view(&Default::default())
    };
    let positive = intermediate("Fit positive");
    let negative = intermediate("Fit negative");
    let output = texture("Fit reduced", w, wgpu::TextureUsages::COPY_SRC);
    let view = output.create_view(&Default::default());
    let pool = ReadbackPool::default();
    let mut pixels = Vec::with_capacity(w as usize * h as usize * 3);
    let mut row = 0;
    while row < h {
        let top = vertical[row as usize].first as u32;
        let mut end = row;
        let mut bottom = top;
        while end < h.min(row + stripe_height) {
            let tap = &vertical[end as usize];
            let last = (tap.first + tap.weights.len()) as u32;
            if last - top > band_rows {
                break;
            }
            bottom = last;
            end += 1;
        }
        if end == row {
            return Err("Fit kernel exceeds stripe".into());
        }
        if !render(top, bottom - top) {
            return Ok(None);
        }
        let rows = end - row;
        let params = create_buffer_init(
            device,
            &wgpu::util::BufferInitDescriptor {
                label: Some("Fit stripe"),
                contents: bytemuck::cast_slice(&[top, row, rows, sw]),
                usage: wgpu::BufferUsages::UNIFORM,
            },
        );
        let mut encoder = device.create_command_encoder(&Default::default());
        let mut dispatch = |pipeline: &wgpu::ComputePipeline,
                            width: u32,
                            bindings: &[(u32, wgpu::BindingResource)]| {
            let entries: Vec<_> = bindings
                .iter()
                .map(|(binding, resource)| wgpu::BindGroupEntry {
                    binding: *binding,
                    resource: resource.clone(),
                })
                .collect();
            let group = device.create_bind_group(&wgpu::BindGroupDescriptor {
                label: Some("Fit stripe"),
                layout: &pipeline.get_bind_group_layout(0),
                entries: &entries,
            });
            let mut pass = encoder.begin_compute_pass(&Default::default());
            pass.set_pipeline(pipeline);
            pass.set_bind_group(0, &group, &[]);
            pass.dispatch_workgroups(width.div_ceil(16), rows.div_ceil(8), 1);
        };
        dispatch(
            &pipelines.vertical,
            sw,
            &[
                (0, texture_view(source)),
                (1, ys.as_entire_binding()),
                (2, params.as_entire_binding()),
                (3, texture_view(&positive)),
                (4, texture_view(&negative)),
            ],
        );
        dispatch(
            &pipelines.horizontal,
            w,
            &[
                (1, xs.as_entire_binding()),
                (2, params.as_entire_binding()),
                (5, texture_view(&positive)),
                (6, texture_view(&negative)),
                (7, texture_view(&view)),
            ],
        );
        context.queue.submit(Some(encoder.finish()));
        let pending = begin_texture_readback(
            device,
            &context.queue,
            &output,
            wgpu::Origin3d::ZERO,
            wgpu::Extent3d {
                width: w,
                height: rows,
                depth_or_array_layers: 1,
            },
            16,
            Some(&pool),
        );
        finish_texture_readback_with(
            device,
            &context.queue,
            pending,
            Some(&pool),
            |mapped, padded, used| {
                for line in mapped.chunks_exact(padded) {
                    for pixel in bytemuck::cast_slice::<_, f32>(&line[..used])
                        .as_chunks::<4>()
                        .0
                    {
                        pixels.extend_from_slice(&pixel[..3]);
                    }
                }
            },
        )?;
        row = end;
    }
    Ok(image::Rgb32FImage::from_raw(w, h, pixels))
}
