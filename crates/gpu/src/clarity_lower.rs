//! Lowered Clarity's fields (`shaders/clarity_lower.wgsl`, read by
//! shader.wgsl `clarity_lower_gain`).
//!
//! Lowering Clarity flattens the medium scales of each pixel's log
//! luminance against two edge-preserving bases (self-guided filters with box
//! radii 1.2 % and 2.5 % of the long edge, ε 4 EV²) and lets bright areas
//! glow into darker ones as a blur in linear light does (Camera Raw's
//! lowered Clarity spreads light that way). The amounts follow the pixel's
//! display lightness, so deep shadows and near-white areas keep their
//! contrast. Shape and strengths are our own fit on half of the photo
//! gate's val photos against Camera Raw's renders, measured on the other
//! half (notes: benchmark-results/cldz1-2026-12-11, CLM-AT; the build:
//! benchmark-results/cldm1-2026-12-11).
//!
//! The fields are made once per input on blocks (`block_step`) and kept
//! with the blurs (`BlurCache`), as Clarity's level fields are; the main
//! pass reads them bilinearly at each pixel.

use super::{CompileWeight, Roi, create_compute_pipeline, create_shader};
use rawtonic_rawdecode::{gpu_submit, gpu_util};
use std::sync::Arc;

/// Box radius of the finer guided filter (share of the long edge). At 0.8 %
/// the band's edge sat where Halo90 samples (4–24 px beside an edge) and
/// rimmed medium grounds 1.3 times deeper than Camera Raw; 1.2 % spreads the
/// same flattening over more pixels (notes: benchmark-results/
/// cldrim1-2026-12-12, cldfb1-2026-12-12).
pub(super) const RADIUS1: f32 = 0.012;
/// The block grid follows 0.8 % of the long edge (`block_step`), finer than
/// a quarter of `RADIUS1`, so the fields keep the resolution they were
/// fitted with.
const GRID_SPAN: f32 = 0.008;
/// Box radius of the coarser guided filter (share of the long edge).
pub(super) const RADIUS2: f32 = 0.025;
/// Sigma of the glow's Gaussian (share of the long edge).
pub(super) const GLOW_SIGMA: f32 = 0.01;
/// The guided filters' ε (EV²): only steps of about 2 EV and more count as
/// edges.
pub(super) const EPS: f32 = 4.0;

/// `GRID_SPAN` in pixels for a photo whose long edge is `long` pixels
/// (shader.wgsl `clarity_lower_step` computes the same).
fn grid_span_px(long: u32) -> u32 {
    ((GRID_SPAN * long as f32).round() as u32).max(1)
}

/// Block side (pixels): the largest power of two up to a quarter of
/// `GRID_SPAN`, at most 16, so the finer filter's radius spans at least six
/// blocks (shader.wgsl `clarity_lower_step`).
pub(super) fn block_step(long: u32) -> u32 {
    let quarter = (grid_span_px(long) / 4).max(1);
    (1u32 << (31 - quarter.leading_zeros())).min(16)
}

/// Pixels beyond a pixel that its fields read: the coefficients' two box
/// means of the coarser filter, the glow's reach and two blocks of
/// bilinear reading and block averaging (`render_window_margin`).
pub(super) fn reach_px(long: u32) -> u32 {
    let step = block_step(long);
    let boxes = 2 * blocks(RADIUS2 * long as f32, step) * step;
    let glow = glow_reach(GLOW_SIGMA * long as f32 / step as f32) * step;
    boxes.max(glow) + 2 * step
}

fn blocks(px: f32, step: u32) -> u32 {
    ((px / step as f32).round() as u32).max(1)
}

fn glow_reach(sigma_blocks: f32) -> u32 {
    (3.0 * sigma_blocks).ceil().max(1.0) as u32
}

#[repr(C)]
#[derive(Debug, Copy, Clone, Default, PartialEq, bytemuck::Pod, bytemuck::Zeroable)]
struct Params {
    step: u32,
    origin_x: u32,
    origin_y: u32,
    blocks_x: u32,
    blocks_y: u32,
    window_x: u32,
    window_y: u32,
    window_width: u32,
    window_height: u32,
    flags: u32,
    radius1: u32,
    radius2: u32,
    glow_sigma: f32,
    glow_reach: u32,
    eps: f32,
    _pad: u32,
}

fn params(window: Roi, long: u32, srgb: bool) -> Params {
    let step = block_step(long);
    let origin_x = window.x / step;
    let origin_y = window.y / step;
    let sigma = GLOW_SIGMA * long as f32 / step as f32;
    Params {
        step,
        origin_x,
        origin_y,
        blocks_x: (window.x + window.width).div_ceil(step) - origin_x,
        blocks_y: (window.y + window.height).div_ceil(step) - origin_y,
        window_x: window.x,
        window_y: window.y,
        window_width: window.width,
        window_height: window.height,
        flags: u32::from(srgb) << 1,
        radius1: blocks(RADIUS1 * long as f32, step),
        radius2: blocks(RADIUS2 * long as f32, step),
        glow_sigma: sigma,
        glow_reach: glow_reach(sigma),
        eps: EPS,
        _pad: 0,
    }
}

/// One input's fields and the parameters they were made with.
#[derive(Clone)]
pub(super) struct Field {
    view: wgpu::TextureView,
    params: Params,
    bytes: usize,
}

impl Field {
    /// The fields: `blocks_y` rows of the guided filters' coefficients, then
    /// as many of the glow.
    pub(super) fn view(&self) -> &wgpu::TextureView {
        &self.view
    }

    /// The GPU bytes of the fields' texture (Rgba32Float). The blur cache
    /// counts them against its budget (`BlurCache::field_bytes`).
    pub(super) fn bytes(&self) -> usize {
        self.bytes
    }

    /// Whether they were made for this window of a photo with long edge
    /// `long`.
    pub(super) fn matches(&self, window: Roi, long: u32, srgb: bool) -> bool {
        self.params == params(window, long, srgb)
    }
}

pub(super) struct ClarityLowerPasses {
    bgl: wgpu::BindGroupLayout,
    reduce: wgpu::ComputePipeline,
    box_h: wgpu::ComputePipeline,
    box_v: wgpu::ComputePipeline,
    coefficients: wgpu::ComputePipeline,
    glow_h: wgpu::ComputePipeline,
    glow_v: wgpu::ComputePipeline,
}

fn texture_entry(binding: u32) -> wgpu::BindGroupLayoutEntry {
    wgpu::BindGroupLayoutEntry {
        binding,
        visibility: wgpu::ShaderStages::COMPUTE,
        ty: wgpu::BindingType::Texture {
            sample_type: wgpu::TextureSampleType::Float { filterable: false },
            view_dimension: wgpu::TextureViewDimension::D2,
            multisampled: false,
        },
        count: None,
    }
}

fn storage_entry(binding: u32) -> wgpu::BindGroupLayoutEntry {
    wgpu::BindGroupLayoutEntry {
        binding,
        visibility: wgpu::ShaderStages::COMPUTE,
        ty: wgpu::BindingType::StorageTexture {
            access: wgpu::StorageTextureAccess::WriteOnly,
            format: wgpu::TextureFormat::Rgba32Float,
            view_dimension: wgpu::TextureViewDimension::D2,
        },
        count: None,
    }
}

impl ClarityLowerPasses {
    pub(super) fn new(device: &wgpu::Device) -> Result<Self, String> {
        let module = create_shader(
            device,
            "Clarity Lower Shader",
            include_str!("shaders/clarity_lower.wgsl"),
        )?;
        let bgl = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("Clarity Lower BGL"),
            entries: &[
                texture_entry(0),
                storage_entry(1),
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
                storage_entry(3),
                texture_entry(4),
            ],
        });
        let layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("Clarity Lower Layout"),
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
            reduce: pipeline("Clarity Lower Reduce", "reduce_blocks")?,
            box_h: pipeline("Clarity Lower Box H", "box_horizontal")?,
            box_v: pipeline("Clarity Lower Box V", "box_vertical")?,
            coefficients: pipeline("Clarity Lower Coefficients", "coefficients")?,
            glow_h: pipeline("Clarity Lower Glow H", "glow_horizontal")?,
            glow_v: pipeline("Clarity Lower Glow V", "glow_vertical")?,
            bgl,
        })
    }

    /// The fields of `input` (the photo `window`, sRGB-encoded with
    /// `srgb`) for a photo whose long edge is `long` pixels.
    pub(super) fn field(
        &self,
        device: &Arc<wgpu::Device>,
        queue: &wgpu::Queue,
        input: &wgpu::TextureView,
        window: Roi,
        long: u32,
        srgb: bool,
    ) -> Field {
        let params = params(window, long, srgb);
        let (bx, by) = (params.blocks_x, params.blocks_y);
        let texture = |label, height| {
            device
                .create_texture(&wgpu::TextureDescriptor {
                    label: Some(label),
                    size: wgpu::Extent3d {
                        width: bx,
                        height,
                        depth_or_array_layers: 1,
                    },
                    mip_level_count: 1,
                    sample_count: 1,
                    dimension: wgpu::TextureDimension::D2,
                    format: wgpu::TextureFormat::Rgba32Float,
                    usage: wgpu::TextureUsages::TEXTURE_BINDING
                        | wgpu::TextureUsages::STORAGE_BINDING,
                    view_formats: &[],
                })
                .create_view(&Default::default())
        };
        let means = texture("Clarity Lower Means", by);
        let glow = texture("Clarity Lower Glow", by);
        let first = texture("Clarity Lower Scratch A", by);
        let second = texture("Clarity Lower Scratch B", by);
        let fields = texture("Clarity Lower Fields", 2 * by);
        let buffer = gpu_util::create_buffer_init(
            device,
            &wgpu::util::BufferInitDescriptor {
                label: Some("Clarity Lower Params"),
                contents: bytemuck::bytes_of(&params),
                usage: wgpu::BufferUsages::UNIFORM,
            },
        );
        // (pipeline, written, second written (or idle), read): no texture is
        // read and written in one pass.
        let passes = [
            (&self.reduce, &means, &glow, &first),
            (&self.box_h, &first, &second, &means),
            (&self.box_v, &means, &second, &first),
            (&self.coefficients, &first, &second, &means),
            (&self.box_h, &second, &means, &first),
            (&self.box_v, &fields, &means, &second),
            (&self.glow_h, &first, &means, &glow),
            (&self.glow_v, &fields, &means, &first),
        ];
        let mut encoder = device.create_command_encoder(&Default::default());
        for (pipeline, target, other, source) in passes {
            let bind_group = device.create_bind_group(&wgpu::BindGroupDescriptor {
                label: Some("Clarity Lower BG"),
                layout: &self.bgl,
                entries: &[
                    wgpu::BindGroupEntry {
                        binding: 0,
                        resource: wgpu::BindingResource::TextureView(input),
                    },
                    wgpu::BindGroupEntry {
                        binding: 1,
                        resource: wgpu::BindingResource::TextureView(target),
                    },
                    wgpu::BindGroupEntry {
                        binding: 2,
                        resource: buffer.as_entire_binding(),
                    },
                    wgpu::BindGroupEntry {
                        binding: 3,
                        resource: wgpu::BindingResource::TextureView(other),
                    },
                    wgpu::BindGroupEntry {
                        binding: 4,
                        resource: wgpu::BindingResource::TextureView(source),
                    },
                ],
            });
            let mut pass = encoder.begin_compute_pass(&Default::default());
            pass.set_pipeline(pipeline);
            pass.set_bind_group(0, &bind_group, &[]);
            pass.dispatch_workgroups(bx.div_ceil(8), by.div_ceil(8), 1);
        }
        // The reduction reads every input pixel once; the block passes are
        // small beside it.
        gpu_submit::submit(
            device,
            queue,
            "clarity lower fields",
            u64::from(window.width) * u64::from(window.height),
            Some(encoder.finish()),
        );
        Field {
            view: fields,
            params,
            bytes: bx as usize * 2 * by as usize * 16,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn blocks_keep_the_finer_radius_at_six_or_more() {
        for long in [
            64, 500, 1200, 1600, 2560, 6000, 8256, 11_648, 20_000, 40_000,
        ] {
            let step = block_step(long);
            assert!(step.is_power_of_two() && step <= 16, "{long}: {step}");
            let r1 = (RADIUS1 * long as f32).round() as u32;
            if step > 1 && step < 16 {
                assert!(r1 / step >= 6, "{long}: radius {r1} px, step {step}");
                assert!(r1 / step < 14, "{long}: radius {r1} px, step {step}");
            }
        }
        assert_eq!(block_step(1200), 2);
        assert_eq!(block_step(6000), 8);
        assert_eq!(block_step(8256), 16);
    }

    #[test]
    fn the_reach_covers_the_coarser_filter_and_the_glow() {
        for long in [64, 1200, 6000, 11_648] {
            let p = params(
                Roi {
                    x: 0,
                    y: 0,
                    width: long,
                    height: long * 2 / 3,
                },
                long,
                false,
            );
            let reach = reach_px(long);
            assert!(reach >= 2 * p.radius2 * p.step, "{long}");
            assert!(reach >= p.glow_reach * p.step, "{long}");
        }
    }
}
