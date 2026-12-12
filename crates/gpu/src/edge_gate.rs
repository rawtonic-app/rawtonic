//! The gate of tone version 25's side level (`shaders/edge_gate.wgsl`).
//!
//! Raised Blacks and lowered Whites of version 25 read a side level from
//! sixteen input samples on two rings around each pixel (shader.wgsl
//! `edge_v25_side`), which comes in only where the pixel or a sample lies
//! within 1.5 EV of the sensor's clip (`EDGE_V25_CLIP`). The samples cost
//! the main pass about 1.2 ms per 2560 x 1707 drag frame (M5 Pro; notes:
//! benchmark-results/v25p1-2026-11-30), even where that gate stays shut.
//! This field tells the main pass beforehand, per block of `BLOCK` x `BLOCK`
//! input pixels, that no pixel within reach of the block's outer rings is
//! brighter than `THRESHOLD`, 0.1 EV below where the side level starts
//! (so a rounding difference between this pass and the main pass's log
//! cannot shut a gate the main pass would open); there it skips the
//! samples. Every pixel whose gate is open computes what it did before, so
//! renders keep their pixels. Made once for an input and kept with the
//! blurs (`BlurCache`), as Clarity's block field.

use super::{CompileWeight, create_compute_pipeline, create_shader};
use rawtonic_rawdecode::{gpu_submit, gpu_util};
use std::sync::Arc;

/// Block side (pixels).
pub(super) const BLOCK: u32 = 8;

#[cfg(test)]
thread_local! {
    /// Tests: renders on this thread make no gate, so every pixel's side
    /// level stays open (the placeholder's zeros).
    pub(super) static OFF: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
    /// Tests: gates made on this thread.
    pub(super) static MADE: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
    /// Tests: the passes compiled on this thread fail.
    pub(super) static FAIL: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

/// Whether renders make the gate: always, but for tests that compare.
pub(super) fn wanted() -> bool {
    #[cfg(test)]
    if OFF.with(std::cell::Cell::get) {
        return false;
    }
    true
}

/// The linear luminance (input space, 1 = the clip) at or below which a
/// pixel cannot open the side level: 2^−1.6, 0.1 EV below `EDGE_V25_CLIP`'s
/// start (2^−1.5).
pub(super) const THRESHOLD: f32 = 0.329_877;

/// Blocks either side that a pixel's outer ring reaches in a `width` x
/// `height` photo: the ring's radius (`EDGE_V25_RING` 11 px × short side /
/// 1080, at most 60 px, rounded in the shader), rounded up here and one
/// pixel more.
pub(super) fn reach_blocks(width: u32, height: u32) -> u32 {
    let scale = (width.min(height) as f32 / 1080.0).max(0.1);
    let radius = (11.0 * scale).clamp(1.0, 60.0).ceil() as u32 + 1;
    radius.div_ceil(BLOCK)
}

#[repr(C)]
#[derive(Debug, Copy, Clone, Default, PartialEq, bytemuck::Pod, bytemuck::Zeroable)]
struct Params {
    block: u32,
    reach: u32,
    blocks_x: u32,
    blocks_y: u32,
    threshold: f32,
    _pad: [u32; 3],
}

/// One input's gate, the parameters it was made with and the GPU bytes its
/// texture holds.
#[derive(Clone)]
pub(super) struct Field {
    view: wgpu::TextureView,
    params: Params,
    bytes: usize,
}

impl Field {
    /// The gate texture: 1 where the side level stays shut, else 0.
    pub(super) fn view(&self) -> &wgpu::TextureView {
        &self.view
    }

    /// The GPU bytes of the gate texture (R32Float). The blur cache counts
    /// them against its budget (`BlurCache::field_bytes`).
    pub(super) fn bytes(&self) -> usize {
        self.bytes
    }

    /// Whether it was made for an input of `size` and this reach.
    pub(super) fn matches(&self, size: (u32, u32), reach: u32) -> bool {
        self.params == params(size, reach)
    }
}

fn params(size: (u32, u32), reach: u32) -> Params {
    Params {
        block: BLOCK,
        reach,
        blocks_x: size.0.div_ceil(BLOCK),
        blocks_y: size.1.div_ceil(BLOCK),
        threshold: THRESHOLD,
        _pad: [0; 3],
    }
}

pub(super) struct EdgeGatePasses {
    bgl: wgpu::BindGroupLayout,
    reduce: wgpu::ComputePipeline,
    dilate_h: wgpu::ComputePipeline,
    dilate_v: wgpu::ComputePipeline,
}

impl EdgeGatePasses {
    pub(super) fn new(device: &wgpu::Device) -> Result<Self, String> {
        #[cfg(test)]
        if FAIL.with(std::cell::Cell::get) {
            return Err("edge gate compile failure (test)".to_string());
        }
        let module = create_shader(
            device,
            "Edge Gate Shader",
            include_str!("shaders/edge_gate.wgsl"),
        )?;
        let bgl = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("Edge Gate BGL"),
            entries: &[
                wgpu::BindGroupLayoutEntry {
                    binding: 0,
                    visibility: wgpu::ShaderStages::COMPUTE,
                    ty: wgpu::BindingType::Texture {
                        sample_type: wgpu::TextureSampleType::Float { filterable: false },
                        view_dimension: wgpu::TextureViewDimension::D2,
                        multisampled: false,
                    },
                    count: None,
                },
                wgpu::BindGroupLayoutEntry {
                    binding: 1,
                    visibility: wgpu::ShaderStages::COMPUTE,
                    ty: wgpu::BindingType::StorageTexture {
                        access: wgpu::StorageTextureAccess::WriteOnly,
                        format: wgpu::TextureFormat::R32Float,
                        view_dimension: wgpu::TextureViewDimension::D2,
                    },
                    count: None,
                },
                wgpu::BindGroupLayoutEntry {
                    binding: 2,
                    visibility: wgpu::ShaderStages::COMPUTE,
                    ty: wgpu::BindingType::Buffer {
                        ty: wgpu::BufferBindingType::Uniform,
                        has_dynamic_offset: false,
                        min_binding_size: None,
                    },
                    count: None,
                },
            ],
        });
        let layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("Edge Gate Layout"),
            bind_group_layouts: &[Some(&bgl)],
            immediate_size: 0,
        });
        let pipeline = |label: &str, entry: &str| {
            create_compute_pipeline(
                device,
                &wgpu::ComputePipelineDescriptor {
                    label: Some(label),
                    layout: Some(&layout),
                    module: &module,
                    entry_point: Some(entry),
                    compilation_options: Default::default(),
                    cache: None,
                },
                CompileWeight::Tiny,
            )
        };
        Ok(Self {
            reduce: pipeline("Edge Gate Reduce", "reduce_blocks")?,
            dilate_h: pipeline("Edge Gate Dilate H", "dilate_horizontal")?,
            dilate_v: pipeline("Edge Gate Dilate V", "dilate_vertical")?,
            bgl,
        })
    }

    /// The gate of `input` (`size` texels) for a pixel's outer ring
    /// reaching `reach` blocks ([`reach_blocks`]).
    pub(super) fn field(
        &self,
        device: &Arc<wgpu::Device>,
        queue: &wgpu::Queue,
        input: &wgpu::TextureView,
        size: (u32, u32),
        reach: u32,
    ) -> Field {
        let params = params(size, reach);
        let (bx, by) = (params.blocks_x, params.blocks_y);
        let texture = |label| {
            device
                .create_texture(&wgpu::TextureDescriptor {
                    label: Some(label),
                    size: wgpu::Extent3d {
                        width: bx,
                        height: by,
                        depth_or_array_layers: 1,
                    },
                    mip_level_count: 1,
                    sample_count: 1,
                    dimension: wgpu::TextureDimension::D2,
                    format: wgpu::TextureFormat::R32Float,
                    usage: wgpu::TextureUsages::TEXTURE_BINDING
                        | wgpu::TextureUsages::STORAGE_BINDING,
                    view_formats: &[],
                })
                .create_view(&Default::default())
        };
        // The blocks' brightest luminance, that along the rows within
        // reach, the gate.
        let blocks = texture("Edge Gate Blocks");
        let across = texture("Edge Gate Across");
        let gate = texture("Edge Gate");
        let buffer = gpu_util::create_buffer_init(
            device,
            &wgpu::util::BufferInitDescriptor {
                label: Some("Edge Gate Params"),
                contents: bytemuck::bytes_of(&params),
                usage: wgpu::BufferUsages::UNIFORM,
            },
        );
        let mut encoder = device.create_command_encoder(&Default::default());
        for (pipeline, source, target) in [
            (&self.reduce, input, &blocks),
            (&self.dilate_h, &blocks, &across),
            (&self.dilate_v, &across, &gate),
        ] {
            let bind_group = device.create_bind_group(&wgpu::BindGroupDescriptor {
                label: Some("Edge Gate BG"),
                layout: &self.bgl,
                entries: &[
                    wgpu::BindGroupEntry {
                        binding: 0,
                        resource: wgpu::BindingResource::TextureView(source),
                    },
                    wgpu::BindGroupEntry {
                        binding: 1,
                        resource: wgpu::BindingResource::TextureView(target),
                    },
                    wgpu::BindGroupEntry {
                        binding: 2,
                        resource: buffer.as_entire_binding(),
                    },
                ],
            });
            let mut pass = encoder.begin_compute_pass(&Default::default());
            pass.set_pipeline(pipeline);
            pass.set_bind_group(0, &bind_group, &[]);
            pass.dispatch_workgroups(bx.div_ceil(8), by.div_ceil(8), 1);
        }
        // The reduction reads every input pixel once, the dilations
        // 2 × reach + 1 blocks per block.
        gpu_submit::submit(
            device,
            queue,
            "edge gate",
            u64::from(size.0) * u64::from(size.1),
            Some(encoder.finish()),
        );
        #[cfg(test)]
        MADE.with(|made| made.set(made.get() + 1));
        Field {
            view: gate,
            params,
            bytes: bx as usize * by as usize * 4,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The reach covers the shader's outer ring (`edge_v25_side`: offsets
    /// up to round(clamp(11 × scale, 1, 60)) px per axis) for every block
    /// position of a pixel.
    #[test]
    fn the_reach_covers_the_outer_ring() {
        for (width, height) in [
            (64, 48),
            (1024, 1080),
            (2560, 1707),
            (6000, 4000),
            (8256, 5504),
            (11_648, 8736),
            (20_000, 16_000),
        ] {
            let scale = (width.min(height) as f32 / 1080.0).max(0.1);
            let ring = (11.0 * scale).clamp(1.0, 60.0).round() as u32;
            let reach = reach_blocks(width, height);
            for offset in 0..BLOCK {
                // How many blocks away a sample `ring` px either side of a
                // pixel at `offset` in its block lands (the pixel's block
                // placed far enough from 0 that nothing is negative).
                let home = 2 * ring;
                let below = home - (BLOCK * home + offset - ring) / BLOCK;
                let above = (offset + ring) / BLOCK;
                assert!(
                    below <= reach && above <= reach,
                    "{width} x {height}: ring {ring} px, reach {reach} blocks"
                );
            }
        }
        // Not more than one block beyond it.
        assert_eq!(reach_blocks(2560, 1707), 3);
        assert_eq!(reach_blocks(6000, 4000), 6);
        assert_eq!(reach_blocks(11_648, 8736), 8);
    }

    #[test]
    fn the_threshold_lies_a_tenth_of_a_stop_below_the_clip_gate() {
        assert!((THRESHOLD.log2() - -1.6).abs() < 1e-6);
    }
}
