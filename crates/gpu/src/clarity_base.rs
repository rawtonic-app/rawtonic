//! Clarity version 4's large-scale base on a reduced grid
//! (`shaders/clarity_base.wgsl`). Version 3 reads the mean log luminance of
//! the large blur (index 3), computed at full resolution for every tile:
//! 26 % of a 24 MP export's GPU time (notes: benchmark-results/
//! exp2-2026-11-26). Version 4 computes that field once per input on
//! blocks of F × F pixels and interpolates it into each tile's large blur,
//! where the main shader reads it unchanged (37-ARW batch: −37 % JPEG,
//! −21 % TIFF export wall time, notes: benchmark-results/clr4-2026-11-27).
//! Dehaze and Glow read the large blur's colour, expanded from an
//! 8-pixel grid for wide radii (blur.wgsl).
//!
//! Version 5 makes level fields from the same blocks (`level_field`,
//! `shaders/clarity_levels.wgsl`): for reference levels every `LEVEL_STEP`
//! EV, the blurred mean of each pixel's offset from the level, softly
//! clipped and fading out across strong steps (ψ, `LevelShape`); a pixel
//! reads the field at its own level, so its base is its level plus its
//! surroundings' clipped offsets from it. The fields take ψ's shape and
//! the blur's radius as parameters, so other local operators can use them.

use super::{CompileWeight, Roi, create_compute_pipeline, create_shader, frame_supersession};
use rawtonic_rawdecode::{gpu_submit, gpu_util};
use std::sync::Arc;

/// Block side for the large blur's radius (pixels): the largest power of
/// two that keeps at least 32 blocks of radius, at most 8 (4 on 24–60 MP
/// photos, 1 on small previews). Larger blocks cost no less time on the 37
/// test photos but doubled the largest pixel differences from version 3
/// (CLR4 report).
pub(super) fn block_step(radius: u32) -> u32 {
    match radius / 32 {
        0 | 1 => 1,
        2 | 3 => 2,
        4..=7 => 4,
        _ => 8,
    }
}

/// Block side of the level fields: the largest power of two up to the
/// blur's radius / 8, at most 16 (16 on 24–60 MP photos, 4–8 on previews).
/// The blur's sigma (radius / 2) stays at least four blocks; the per-pixel
/// clip comes before the block mean, so larger blocks only widen the kernel
/// slightly (emulated: rims and halos within 0.1 L* of 1-pixel blocks;
/// notes: benchmark-results/clrim1-2026-11-29).
pub(super) fn level_block_step(radius: u32) -> u32 {
    match radius / 8 {
        0 | 1 => 1,
        2 | 3 => 2,
        4..=7 => 4,
        8..=15 => 8,
        _ => 16,
    }
}

/// ψ, the clipped offset each pixel adds to a level field:
/// `clip · tanh(x / clip) · exp(−x² / (2 · edge²))` (EV). With `histogram`
/// a pixel adds `exp(−x² / (2 · edge²))` instead (`clip` is not used): the
/// fields then hold the surroundings' histogram over the reference levels,
/// and the reader applies a ψ of its own.
#[derive(Debug, Copy, Clone, PartialEq)]
pub(super) struct LevelShape {
    pub histogram: bool,
    pub clip: f32,
    pub edge: f32,
    /// Added to the linear luminance before its log: levels darker than
    /// this count less (0: plain log2 luminance).
    pub floor: f32,
    /// The blur's radius over the large blur's.
    pub reach: u32,
    /// Factor on `radius` when picking `level_block_step` (1: sigma >= 4
    /// blocks; 2: sigma >= 2 blocks, 4x less memory for smooth fields).
    pub block_scale: u32,
    /// The reference levels: the first (EV), the distance between them and
    /// their number.
    pub level_lo: f32,
    pub level_step: f32,
    pub levels: u32,
}

/// Clarity version 5's ψ and reach: offsets beyond ±0.5 EV count as 0.5,
/// steps of more than about 2 EV hardly at all; levels in log2(Y + 0.004),
/// so differences in deep shadows (mostly noise) count less; blurred over
/// three times the large blur's radius (σ 60 × short side / 1080 px), the
/// medium-to-coarse scale Camera Raw's Clarity acts at (CLP1: σ 3.5–7 % of
/// the long edge). Chosen on CORP1 val against Camera Raw among 9 shapes
/// and scales, all within the rim and halo limits (notes:
/// benchmark-results/clrim1-2026-11-29).
pub(super) const CLARITY_LEVEL_SHAPE: LevelShape = LevelShape {
    histogram: false,
    clip: 0.5,
    edge: 1.2,
    floor: 0.004,
    reach: 3,
    block_scale: 1,
    level_lo: LEVEL_LO,
    level_step: LEVEL_STEP,
    levels: LEVELS,
};

/// Raised Shadows' level fields of tone version 27 (`shaders/
/// shadows_level.wgsl`): the histogram of each pixel's surroundings over
/// levels a quarter EV apart, each pixel a Gaussian of sigma a quarter EV
/// (their sum over the levels is constant to 1e-8, so the histogram has no
/// ripple between levels), blurred with `shadows_level_radius` (σ 30 ×
/// short side / 1080 px; `reach` is not used). The reader takes from it both
/// the surroundings' offsets from a level and the share of them darker than
/// a level, which fields of one fixed ψ cannot give: a ψ narrow enough to
/// stop at a 3 EV step counts too few of a dark area's pixels to tell its
/// border from thin dark detail (notes: benchmark-results/shc1-2026-12-10).
/// Levels in log2(Y + 2^−11), from −11 to +4 EV: with Clarity's floor
/// (2^−8) the deep shadows of a photo raised by a few EV of Exposure would
/// lie below the floor, where a strong edge counts as none.
pub(super) const SHADOWS_LEVEL_SHAPE: LevelShape = LevelShape {
    histogram: true,
    clip: 0.0,
    edge: 0.25,
    floor: 0.000_488_281_25,
    reach: 1,
    block_scale: 1,
    level_lo: -11.0,
    level_step: 0.25,
    levels: 61,
};

/// Structure version 4's medium-scale level fields (fixed σ = 17 px in
/// source pixels, radius 34): offsets softly clipped at 1.5 EV and fading
/// over 1.2 EV steps so 2 EV and stronger edges stay within the rim budget
/// while real-photo texture up to ~1 EV keeps full contrast. Levels in
/// log2(Y + 2^−11), −11 to +4 EV every 0.5 EV (31 layers). `block_scale: 2`
/// picks 8 × 8 blocks at full resolution (σ = 2.125 blocks, ~46 MB at 24 MP).
pub(super) const TEXTURE_LEVEL_SHAPE: LevelShape = LevelShape {
    histogram: false,
    clip: 1.5,
    edge: 1.2,
    floor: 0.000_488_281_25,
    reach: 1,
    block_scale: 2,
    level_lo: -11.0,
    level_step: 0.5,
    levels: 31,
};

/// Radius of Structure version 4's medium-scale level fields (render pixels;
/// σ = radius / 2 = 17 px at full resolution, scaled by `detail_scale` on
/// reduced previews so Texture stays fixed in source photo pixels).
pub(super) fn texture_level_radius(detail_scale: f32) -> u32 {
    (34.0 * detail_scale + 0.5).floor().max(1.0) as u32
}

/// Block side of Structure version 4's level fields at `radius`.
pub(super) fn texture_block_step(radius: u32) -> u32 {
    level_block_step(radius * TEXTURE_LEVEL_SHAPE.block_scale)
}

/// The radius of the blur of raised Shadows' level fields (pixels; its sigma
/// is half of it) at `scale` (short side / 1080).
pub(super) fn shadows_level_radius(scale: f32) -> u32 {
    (60.0 * scale).ceil().max(1.0) as u32
}

/// Reference levels (log2(Y + floor) of the input, EV): from `LEVEL_LO`
/// every `LEVEL_STEP` (`LEVELS` of them, up to +4 EV); pixels outside take
/// the nearest. With Clarity's floor (0.004 ≈ 2^−8) no level lies below
/// −8 EV. A pixel reads the two levels around its own, so ψ's curvature
/// between them swings the band of a smooth gradient with the level:
/// ±0.1 EV with 1 or 0.5 EV between levels (0.3–0.4 L* on a noiseless log
/// ramp at +100, review r1), ±0.01 EV with a quarter.
const LEVEL_LO: f32 = -8.0;
const LEVEL_STEP: f32 = 0.25;
const LEVELS: u32 = 49;
// clarity_levels.wgsl accumulates the levels in a private array of
// MAX_LEVELS (64).
const _: () = assert!(LEVELS >= 2 && LEVELS <= 64);
const _: () = assert!(SHADOWS_LEVEL_SHAPE.levels >= 2 && SHADOWS_LEVEL_SHAPE.levels <= 64);
const _: () = assert!(TEXTURE_LEVEL_SHAPE.levels >= 2 && TEXTURE_LEVEL_SHAPE.levels <= 64);

#[repr(C)]
#[derive(Debug, Copy, Clone, Default, PartialEq, bytemuck::Pod, bytemuck::Zeroable)]
struct Params {
    step: u32,
    window_x: u32,
    window_y: u32,
    window_width: u32,
    window_height: u32,
    origin_x: u32,
    origin_y: u32,
    blocks_x: u32,
    blocks_y: u32,
    radius: u32,
    flags: u32,
    tile_x: u32,
    tile_y: u32,
    tile_flags: u32,
    /// 1 when the block texture holds the edge columns and rows (blocks
    /// larger than a pixel), else 0 (`block_texture_size`).
    pad: u32,
    _pad: u32,
    /// Level fields only (`levels` > 0): ψ's shape and the reference levels.
    clip: f32,
    edge: f32,
    level_lo: f32,
    level_step: f32,
    levels: u32,
    floor: f32,
    /// 1: the fields hold a histogram (`LevelShape::histogram`): they are
    /// reduced by the histogram form's pipeline (`histogram_levels_source`;
    /// clarity_levels.wgsl itself does not read this word).
    histogram: u32,
    _pad2: u32,
}

impl Params {
    /// The block texture's size: the field and, with `pad`, an edge column
    /// and row on each side. One-pixel blocks need none (the edge block is
    /// the edge pixel), so no texture is larger than the input, which may
    /// already be at the GPU's limit (a 16 384-pixel panorama).
    fn block_texture_size(&self) -> (u32, u32) {
        (self.blocks_x + 2 * self.pad, self.blocks_y + 2 * self.pad)
    }
}

/// One input's block field, the parameters it was made with, the large
/// blur's radius in pixels and the GPU bytes its texture holds.
#[derive(Clone)]
pub(super) struct Field {
    view: wgpu::TextureView,
    params: Params,
    pixel_radius: u32,
    bytes: usize,
}

impl Field {
    pub(super) fn view(&self) -> &wgpu::TextureView {
        &self.view
    }

    /// The GPU bytes of the field's texture: one R32Float texel per block and
    /// level. The blur cache counts them against its budget
    /// (`gpu_processing::BlurCache::field_bytes`), so the fields kept with
    /// the blurs are not memory the budget never sees (TEXMEM1: a level field
    /// of the app's largest preview reached 471 MiB, more than the whole
    /// budget, where the base field of one block per pixel is 4 bytes of it).
    pub(super) fn bytes(&self) -> usize {
        self.bytes
    }
}

/// The GPU bytes of a field texture of `blocks` × `layers` R32Float texels
/// (the frame's field at the block step 1 is `window` × `levels` texels, one
/// layer per reference level).
pub(super) fn field_texture_bytes(blocks: (u32, u32), levels: u32) -> usize {
    blocks.0 as usize * blocks.1 as usize * levels as usize * 4
}

/// The weight of the block `i` blocks from a block's centre (`i` = 0 up to
/// the radius in blocks): the large blur's taps (blur.wgsl: offsets up to
/// `radius`, sigma `radius` / 2) that fall in it, summed. The field at block
/// centres is then that blur's wherever the luminance is even within a
/// block, and the blur's edge at its radius stays where it is (a Gaussian
/// on the blocks doubled the mean difference from version 3).
fn block_weights(radius: u32, step: u32, blocks: u32) -> Vec<f32> {
    let sigma = f64::from(radius) / 2.0;
    let half = f64::from(step - 1) / 2.0;
    (0..=blocks)
        .map(|offset| {
            (0..step)
                .map(|i| f64::from(offset * step + i) - half)
                .filter(|d| d.abs() <= f64::from(radius))
                .map(|d| (-(d * d) / (2.0 * sigma * sigma)).exp())
                .sum::<f64>() as f32
        })
        .collect()
}

pub(super) struct ClarityBasePasses {
    field_bgl: wgpu::BindGroupLayout,
    upsample_bgl: wgpu::BindGroupLayout,
    reduce: wgpu::ComputePipeline,
    blur_h: wgpu::ComputePipeline,
    blur_v: wgpu::ComputePipeline,
    upsample: wgpu::ComputePipeline,
    upsample_params: wgpu::Buffer,
    /// Compiled at the first version 5 render, so version 4 never needs
    /// them (review r1).
    /// A frame may give way while they compile (`LazyPass`, G24/EDA4).
    levels: Arc<frame_supersession::LazyPass<Result<LevelPasses, String>>>,
    /// Compiled at the first render of raised Shadows of tone version 27.
    shadows: Arc<frame_supersession::LazyPass<Result<ShadowsPass, String>>>,
}

/// Raised Shadows' level of tone version 27 (`shaders/shadows_level.wgsl`)
/// and version 28 (`shadows_level_v28_source`, without version 27's step
/// and near-clip bounds).
pub(super) struct ShadowsPass {
    bgl: wgpu::BindGroupLayout,
    pipeline: wgpu::ComputePipeline,
    pipeline_v28: wgpu::ComputePipeline,
    params: wgpu::Buffer,
    /// The level fields' reduction in its histogram form
    /// (`histogram_levels_source`), on `LevelPasses::reduce_bgl`.
    reduce: wgpu::ComputePipeline,
}

/// `shaders/shadows_level.wgsl` for tone version 28:
/// - drops version 27's `STEP_FROM..STEP_TO` and `LIGHT_FROM..LIGHT_TO`
///   bounds on the dark-area level so dark areas lift cleanly up to their
///   edge even beside light near the clip;
/// - reads `majority` at the denoised own level `from_own` instead of noisy
///   `own_level` (so high-ISO noise does not drop `majority` beside bright
///   edges) and lowers `MAJORITY_FROM..MAJORITY_TO` to `0.21..0.35` so
///   dark areas (`>= 24 px` wide) lift cleanly up to their edges while thin
///   dark detail (`<= 12 px`, twigs/text) keeps `from_fine`.
///
/// Replaced in the text rather than switched by a uniform so version 27
/// compiles `shadows_level.wgsl` unchanged and stays byte for byte
/// (notes: G02, benchmark-results/shc2-2026-12-10).
fn shadows_level_v28_source() -> Result<String, String> {
    const CHANGES: [(&str, &str); 2] = [
        (
            "const MAJORITY_FROM: f32 = 0.3;\nconst MAJORITY_TO: f32 = 0.5;\n",
            "const MAJORITY_FROM: f32 = 0.21;\nconst MAJORITY_TO: f32 = 0.35;\n",
        ),
        (
            concat!(
                "    let majority = smoothstep(MAJORITY_FROM, MAJORITY_TO, share_below(own_level + MARGIN));\n",
                "    // The fine level moves up freely and down (a larger lift) only where a\n",
                "    // good share of the surroundings is as dark as it: inside thin dark\n",
                "    // detail on a light ground the fine level lies above the detail's own\n",
                "    // pixels, which are then the only surroundings near it, and following\n",
                "    // them would lift the detail's middle more than its border (review r1:\n",
                "    // the rim inside a 12 px bar 1.07 → 1.16 L*). The share is taken at the\n",
                "    // fine level, not the pixel's own: at the own level it follows the\n",
                "    // pixel's noise (a 1.6 L* turn in a dark ground at ISO 6400).\n",
                "    let moved = offsets(fine_level);\n",
                "    let lowering = smoothstep(MAJORITY_FROM, MAJORITY_TO, share_below(fine_level + MARGIN));\n",
                "    let from_fine = fine_level + max(moved, 0.0) + lowering * min(moved, 0.0);\n",
                "    // The pixel's own level is read twice: the first reading is nearer the\n",
                "    // mean level of the pixel's side, so the second follows the pixel's\n",
                "    // noise less.\n",
                "    let first = own_level + offsets(own_level);\n",
                "    let from_own = first + offsets(first);\n",
                "    let step = light_step(own_level);\n",
                "    let strong = smoothstep(STEP_FROM, STEP_TO, step)\n",
                "        * (1.0 - smoothstep(LIGHT_FROM, LIGHT_TO, own_level + step));\n",
                "    let level = from_fine - majority * strong * max(from_fine - from_own, 0.0);\n",
            ),
            concat!(
                "    let moved = offsets(fine_level);\n",
                "    // Each share only where it changes the level; the sums stay written as\n",
                "    // they were, or Vulkan rounds them differently (EXPTONE1).\n",
                "    var lowering = 0.0;\n",
                "    if (moved < 0.0) {\n",
                "        lowering = smoothstep(0.3, 0.5, share_below(fine_level + MARGIN));\n",
                "    }\n",
                "    let from_fine = fine_level + max(moved, 0.0) + lowering * min(moved, 0.0);\n",
                "    let first = own_level + offsets(own_level);\n",
                "    let from_own = first + offsets(first);\n",
                "    var majority = 0.0;\n",
                "    if (from_own < from_fine) {\n",
                "        majority = smoothstep(MAJORITY_FROM, MAJORITY_TO, share_below(from_own + MARGIN));\n",
                "    }\n",
                "    let level = from_fine - majority * max(from_fine - from_own, 0.0);\n",
            ),
        ),
    ];
    let mut source = include_str!("shaders/shadows_level.wgsl").to_owned();
    for (from, to) in CHANGES {
        if source.matches(from).count() != 1 {
            return Err(format!(
                "shadows_level.wgsl: expected tone version 27 text once: {from}"
            ));
        }
        source = source.replacen(from, to, 1);
    }
    Ok(source)
}

/// `shaders/clarity_levels.wgsl` in its histogram form (`LevelShape::
/// histogram`): each pixel adds its Gaussian to the levels without ψ's clip,
/// and a pixel beyond the levels counts at the nearest. The two lines are
/// replaced in the text rather than switched by a uniform: Clarity's and
/// Dehaze's fields compile the file as it is, so their renders stay byte for
/// byte (with a branch on a uniform in `level_offset` 89 of the photo gate's
/// 90 Clarity and Dehaze renders moved by a code).
fn histogram_levels_source() -> Result<String, String> {
    const CHANGES: [(&str, &str); 2] = [
        (
            "    return params.clip * tanh(clamp(x / params.clip, -9.0, 9.0)) * exp(-0.5 * t * t);\n",
            "    return exp(-0.5 * t * t);\n",
        ),
        (
            "            let l = log_luma(sample_range(textureLoad(source, p - lo, 0).rgb));\n",
            "            let own = log_luma(sample_range(textureLoad(source, p - lo, 0).rgb));\n            \
             let l = clamp(own, params.level_lo, params.level_lo + f32(last) * params.level_step);\n",
        ),
    ];
    let mut source = include_str!("shaders/clarity_levels.wgsl").to_owned();
    for (from, to) in CHANGES {
        if source.matches(from).count() != 1 {
            return Err(format!(
                "clarity_levels.wgsl: the line of the histogram form is not there once: {from}"
            ));
        }
        source = source.replacen(from, to, 1);
    }
    Ok(source)
}

#[cfg(test)]
thread_local! {
    /// Tests: how many level fields renders on this thread made.
    pub(super) static LEVEL_FIELDS_MADE: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
    /// Tests: the tile overlap the raised Shadows' level skips in processors
    /// whose passes are made on this thread (0: it is computed everywhere).
    pub(super) static FORCED_SKIPPED_OVERLAP: std::cell::Cell<Option<i32>> =
        const { std::cell::Cell::new(None) };
}

impl ShadowsPass {
    fn new(device: &wgpu::Device, reduce_bgl: &wgpu::BindGroupLayout) -> Result<Self, String> {
        let module = create_shader(
            device,
            "Shadows Level Shader",
            include_str!("shaders/shadows_level.wgsl"),
        )?;
        let v28_source = shadows_level_v28_source()?;
        #[cfg(test)]
        let v28_source = match FORCED_SKIPPED_OVERLAP.with(std::cell::Cell::get) {
            Some(overlap) => {
                let line = "const TILE_OVERLAP: i32 = 128;";
                assert_eq!(v28_source.matches(line).count(), 1);
                v28_source.replacen(line, &format!("const TILE_OVERLAP: i32 = {overlap};"), 1)
            }
            None => v28_source,
        };
        let module_v28 = create_shader(device, "Shadows Level V28 Shader", &v28_source)?;
        let reduce_module = create_shader(
            device,
            "Shadows Levels Histogram Shader",
            &histogram_levels_source()?,
        )?;
        let reduce_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("Shadows Levels Reduce"),
            bind_group_layouts: &[Some(reduce_bgl)],
            immediate_size: 0,
        });
        let reduce = create_compute_pipeline(
            device,
            &wgpu::ComputePipelineDescriptor {
                label: Some("Shadows Levels Reduce"),
                layout: Some(&reduce_layout),
                module: &reduce_module,
                entry_point: Some("reduce_levels"),
                compilation_options: Default::default(),
                cache: None,
            },
            CompileWeight::Tiny,
        )?;
        let bgl = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("Shadows Level BGL"),
            entries: &[
                texture_entry(0),
                UNIFORM_ENTRY,
                texture_entry(3),
                storage_entry(4, wgpu::TextureFormat::Rgba16Float),
                array_texture_entry(6),
                texture_entry(7),
            ],
        });
        let layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("Shadows Level"),
            bind_group_layouts: &[Some(&bgl)],
            immediate_size: 0,
        });
        let pipeline = create_compute_pipeline(
            device,
            &wgpu::ComputePipelineDescriptor {
                label: Some("Shadows Level"),
                layout: Some(&layout),
                module: &module,
                entry_point: Some("shadows_level"),
                compilation_options: Default::default(),
                cache: None,
            },
            CompileWeight::Tiny,
        )?;
        let pipeline_v28 = create_compute_pipeline(
            device,
            &wgpu::ComputePipelineDescriptor {
                label: Some("Shadows Level V28"),
                layout: Some(&layout),
                module: &module_v28,
                entry_point: Some("shadows_level"),
                compilation_options: Default::default(),
                cache: None,
            },
            CompileWeight::Tiny,
        )?;
        Ok(Self {
            bgl,
            pipeline,
            pipeline_v28,
            reduce,
            params: device.create_buffer(&wgpu::BufferDescriptor {
                label: Some("Shadows Level Params"),
                size: std::mem::size_of::<Params>() as u64,
                usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
                mapped_at_creation: false,
            }),
        })
    }

    /// Fills `output` (a tile's tonal blur, `size` texels from photo pixel
    /// `tile`) with `tonal`'s colour and, in alpha, raised Shadows' level of
    /// tone version 27 (`shaders/shadows_level.wgsl`): read from `field`
    /// (level fields of `SHADOWS_LEVEL_SHAPE` over `input`, the field's
    /// window) at the level `tonal` and `small` (the tile's tonal and small
    /// blurs with their mean log luminance) give, and at the pixel's own.
    #[allow(clippy::too_many_arguments)]
    pub(super) fn level(
        &self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        field: &Field,
        input: &wgpu::TextureView,
        tile: (u32, u32),
        size: (u32, u32),
        tonal: &wgpu::TextureView,
        small: &wgpu::TextureView,
        output: &wgpu::TextureView,
        unbounded: bool,
    ) {
        let params = Params {
            tile_x: tile.0,
            tile_y: tile.1,
            ..field.params
        };
        queue.write_buffer(&self.params, 0, bytemuck::bytes_of(&params));
        let view = |binding, view| wgpu::BindGroupEntry {
            binding,
            resource: wgpu::BindingResource::TextureView(view),
        };
        let bind_group = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("Shadows Level BG"),
            layout: &self.bgl,
            entries: &[
                view(0, input),
                wgpu::BindGroupEntry {
                    binding: 2,
                    resource: self.params.as_entire_binding(),
                },
                view(3, tonal),
                view(4, output),
                view(6, &field.view),
                view(7, small),
            ],
        });
        let mut encoder = device.create_command_encoder(&Default::default());
        {
            let mut pass = encoder.begin_compute_pass(&Default::default());
            pass.set_pipeline(if unbounded {
                &self.pipeline_v28
            } else {
                &self.pipeline
            });
            pass.set_bind_group(0, &bind_group, &[]);
            pass.dispatch_workgroups(size.0.div_ceil(16), size.1.div_ceil(16), 1);
        }
        gpu_submit::submit(
            device,
            queue,
            "shadows level tile",
            u64::from(size.0) * u64::from(size.1),
            Some(encoder.finish()),
        );
    }
}

/// The level fields' pipelines (`shaders/clarity_levels.wgsl`).
struct LevelPasses {
    reduce_bgl: wgpu::BindGroupLayout,
    blur_bgl: wgpu::BindGroupLayout,
    upsample_bgl: wgpu::BindGroupLayout,
    reduce: wgpu::ComputePipeline,
    blur_h: wgpu::ComputePipeline,
    blur_v: wgpu::ComputePipeline,
    upsample: wgpu::ComputePipeline,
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

fn storage_entry(binding: u32, format: wgpu::TextureFormat) -> wgpu::BindGroupLayoutEntry {
    wgpu::BindGroupLayoutEntry {
        binding,
        visibility: wgpu::ShaderStages::COMPUTE,
        ty: wgpu::BindingType::StorageTexture {
            access: wgpu::StorageTextureAccess::WriteOnly,
            format,
            view_dimension: wgpu::TextureViewDimension::D2,
        },
        count: None,
    }
}

fn array_texture_entry(binding: u32) -> wgpu::BindGroupLayoutEntry {
    wgpu::BindGroupLayoutEntry {
        binding,
        visibility: wgpu::ShaderStages::COMPUTE,
        ty: wgpu::BindingType::Texture {
            sample_type: wgpu::TextureSampleType::Float { filterable: false },
            view_dimension: wgpu::TextureViewDimension::D2Array,
            multisampled: false,
        },
        count: None,
    }
}

fn array_storage_entry(binding: u32) -> wgpu::BindGroupLayoutEntry {
    wgpu::BindGroupLayoutEntry {
        binding,
        visibility: wgpu::ShaderStages::COMPUTE,
        ty: wgpu::BindingType::StorageTexture {
            access: wgpu::StorageTextureAccess::WriteOnly,
            format: wgpu::TextureFormat::R32Float,
            view_dimension: wgpu::TextureViewDimension::D2Array,
        },
        count: None,
    }
}

const WEIGHTS_ENTRY: wgpu::BindGroupLayoutEntry = wgpu::BindGroupLayoutEntry {
    binding: 5,
    visibility: wgpu::ShaderStages::COMPUTE,
    ty: wgpu::BindingType::Buffer {
        ty: wgpu::BufferBindingType::Storage { read_only: true },
        has_dynamic_offset: false,
        min_binding_size: None,
    },
    count: None,
};

const UNIFORM_ENTRY: wgpu::BindGroupLayoutEntry = wgpu::BindGroupLayoutEntry {
    binding: 2,
    visibility: wgpu::ShaderStages::COMPUTE,
    ty: wgpu::BindingType::Buffer {
        ty: wgpu::BufferBindingType::Uniform,
        has_dynamic_offset: false,
        min_binding_size: None,
    },
    count: None,
};

impl LevelPasses {
    fn new(device: &wgpu::Device) -> Result<Self, String> {
        let level_module = create_shader(
            device,
            "Clarity Levels Shader",
            include_str!("shaders/clarity_levels.wgsl"),
        )?;
        let bgl = |label: &str, entries: &[wgpu::BindGroupLayoutEntry]| {
            device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
                label: Some(label),
                entries,
            })
        };
        let reduce_bgl = bgl(
            "Clarity Levels Reduce BGL",
            &[texture_entry(0), array_storage_entry(1), UNIFORM_ENTRY],
        );
        let blur_bgl = bgl(
            "Clarity Levels Blur BGL",
            &[
                array_storage_entry(1),
                UNIFORM_ENTRY,
                WEIGHTS_ENTRY,
                array_texture_entry(6),
            ],
        );
        let level_upsample_bgl = bgl(
            "Clarity Levels Upsample BGL",
            &[
                texture_entry(0),
                UNIFORM_ENTRY,
                texture_entry(3),
                storage_entry(4, wgpu::TextureFormat::Rgba16Float),
                array_texture_entry(6),
            ],
        );
        let level_pipeline = |label: &str, layout: &wgpu::BindGroupLayout, entry: &str| {
            let layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
                label: Some(label),
                bind_group_layouts: &[Some(layout)],
                immediate_size: 0,
            });
            create_compute_pipeline(
                device,
                &wgpu::ComputePipelineDescriptor {
                    label: Some(label),
                    layout: Some(&layout),
                    module: &level_module,
                    entry_point: Some(entry),
                    compilation_options: Default::default(),
                    cache: None,
                },
                CompileWeight::Tiny,
            )
        };
        Ok(LevelPasses {
            reduce: level_pipeline("Clarity Levels Reduce", &reduce_bgl, "reduce_levels")?,
            blur_h: level_pipeline("Clarity Levels Blur H", &blur_bgl, "blur_levels_horizontal")?,
            blur_v: level_pipeline("Clarity Levels Blur V", &blur_bgl, "blur_levels_vertical")?,
            upsample: level_pipeline(
                "Clarity Levels Upsample",
                &level_upsample_bgl,
                "upsample_levels",
            )?,
            reduce_bgl,
            blur_bgl,
            upsample_bgl: level_upsample_bgl,
        })
    }
}

impl ClarityBasePasses {
    pub(super) fn new(device: &wgpu::Device) -> Result<Self, String> {
        let module = create_shader(
            device,
            "Clarity Base Shader",
            include_str!("shaders/clarity_base.wgsl"),
        )?;
        let field_bgl = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("Clarity Base Field BGL"),
            entries: &[
                texture_entry(0),
                storage_entry(1, wgpu::TextureFormat::R32Float),
                UNIFORM_ENTRY,
                wgpu::BindGroupLayoutEntry {
                    binding: 5,
                    visibility: wgpu::ShaderStages::COMPUTE,
                    ty: wgpu::BindingType::Buffer {
                        ty: wgpu::BufferBindingType::Storage { read_only: true },
                        has_dynamic_offset: false,
                        min_binding_size: None,
                    },
                    count: None,
                },
            ],
        });
        let upsample_bgl = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("Clarity Base Upsample BGL"),
            entries: &[
                texture_entry(0),
                UNIFORM_ENTRY,
                texture_entry(3),
                storage_entry(4, wgpu::TextureFormat::Rgba16Float),
            ],
        });
        let pipeline = |label: &str, layout: &wgpu::BindGroupLayout, entry: &str| {
            let layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
                label: Some(label),
                bind_group_layouts: &[Some(layout)],
                immediate_size: 0,
            });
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
            levels: Arc::default(),
            shadows: Arc::default(),
            reduce: pipeline("Clarity Base Reduce", &field_bgl, "reduce_log")?,
            blur_h: pipeline("Clarity Base Blur H", &field_bgl, "blur_horizontal")?,
            blur_v: pipeline("Clarity Base Blur V", &field_bgl, "blur_vertical")?,
            upsample: pipeline("Clarity Base Upsample", &upsample_bgl, "upsample")?,
            upsample_params: device.create_buffer(&wgpu::BufferDescriptor {
                label: Some("Clarity Base Upsample Params"),
                size: std::mem::size_of::<Params>() as u64,
                usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
                mapped_at_creation: false,
            }),
            field_bgl,
            upsample_bgl,
        })
    }

    fn level_passes(&self, device: &Arc<wgpu::Device>) -> Result<&LevelPasses, String> {
        let device = Arc::clone(device);
        // In its own error scopes: on a compile thread the render's do not
        // reach it (`gpu_scoped`).
        self.levels
            .get_or_make(move || {
                super::gpu_scoped(&device, || LevelPasses::new(&device)).and_then(|passes| passes)
            })?
            .as_ref()
            .map_err(Clone::clone)
    }

    /// The parameters of the field for the input `window` of the photo
    /// (photo pixels) and the large blur's `radius`: version 4's mean log
    /// luminance, or with `levels` the level fields of that ψ.
    fn field_params(window: Roi, radius: u32, srgb: bool, levels: Option<LevelShape>) -> Params {
        let step = if let Some(l) = levels {
            level_block_step(radius * l.block_scale)
        } else {
            block_step(radius)
        };
        let origin_x = window.x / step;
        let origin_y = window.y / step;
        let blocks_x = (window.x + window.width).div_ceil(step) - origin_x;
        let blocks_y = (window.y + window.height).div_ceil(step) - origin_y;
        // The blocks either side that hold a tap: offsets up to the radius
        // from the block centre.
        let blocks = (2 * radius + step - 1) / (2 * step);
        Params {
            step,
            window_x: window.x,
            window_y: window.y,
            window_width: window.width,
            window_height: window.height,
            origin_x,
            origin_y,
            blocks_x,
            blocks_y,
            radius: blocks,
            flags: u32::from(srgb) << 1,
            pad: u32::from(step > 1),
            clip: levels.map_or(0.0, |l| l.clip),
            edge: levels.map_or(0.0, |l| l.edge),
            level_lo: levels.map_or(0.0, |l| l.level_lo),
            level_step: levels.map_or(0.0, |l| l.level_step),
            levels: levels.map_or(0, |l| l.levels),
            floor: levels.map_or(0.0, |l| l.floor),
            histogram: levels.map_or(0, |l| u32::from(l.histogram)),
            ..Default::default()
        }
    }

    /// Whether `field` was made for these inputs.
    pub(super) fn matches(
        field: &Field,
        window: Roi,
        radius: u32,
        srgb: bool,
        levels: Option<LevelShape>,
    ) -> bool {
        field.pixel_radius == radius
            && field.params == Self::field_params(window, radius, srgb, levels)
    }

    /// The block field of `input` (the photo `window`): version 4's mean
    /// log luminance, or with `levels` the level fields of that ψ.
    #[allow(clippy::too_many_arguments)]
    pub(super) fn field(
        &self,
        device: &Arc<wgpu::Device>,
        queue: &wgpu::Queue,
        input: &wgpu::TextureView,
        window: Roi,
        radius: u32,
        srgb: bool,
        levels: Option<LevelShape>,
    ) -> Result<Field, String> {
        let params = Self::field_params(window, radius, srgb, levels);
        if levels.is_some() {
            #[cfg(test)]
            LEVEL_FIELDS_MADE.set(LEVEL_FIELDS_MADE.get() + 1);
            return self.level_field(device, queue, input, params, radius);
        }
        let texture = |label, width, height| {
            device
                .create_texture(&wgpu::TextureDescriptor {
                    label: Some(label),
                    size: wgpu::Extent3d {
                        width,
                        height,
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
        let (bx, by) = (params.blocks_x, params.blocks_y);
        let (px, py) = params.block_texture_size();
        // The blocks (with the edge columns and rows), the blocks' columns
        // blurred along the rows (edge rows included), the field.
        let blocks = texture("Clarity Base Blocks", px, py);
        let across = texture("Clarity Base Across", bx, py);
        let field = texture("Clarity Base Field", bx, by);
        let buffer = gpu_util::create_buffer_init(
            device,
            &wgpu::util::BufferInitDescriptor {
                label: Some("Clarity Base Field Params"),
                contents: bytemuck::bytes_of(&params),
                usage: wgpu::BufferUsages::UNIFORM,
            },
        );
        let weights = gpu_util::create_buffer_init(
            device,
            &wgpu::util::BufferInitDescriptor {
                label: Some("Clarity Base Weights"),
                contents: bytemuck::cast_slice(&block_weights(radius, params.step, params.radius)),
                usage: wgpu::BufferUsages::STORAGE,
            },
        );
        // One submission a pass: the reduction reads every input pixel once,
        // each blur pass 2 × radius + 1 blocks per block.
        let passes = [
            (
                &self.reduce,
                input,
                &blocks,
                (px, py),
                "clarity base blocks",
            ),
            (
                &self.blur_h,
                &blocks,
                &across,
                (bx, py),
                "clarity base blur",
            ),
            (&self.blur_v, &across, &field, (bx, by), "clarity base blur"),
        ];
        for (pipeline, source, target, size, label) in passes {
            let bind_group = device.create_bind_group(&wgpu::BindGroupDescriptor {
                label: Some("Clarity Base Field BG"),
                layout: &self.field_bgl,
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
                    wgpu::BindGroupEntry {
                        binding: 5,
                        resource: weights.as_entire_binding(),
                    },
                ],
            });
            let mut encoder = device.create_command_encoder(&Default::default());
            {
                let mut pass = encoder.begin_compute_pass(&Default::default());
                pass.set_pipeline(pipeline);
                pass.set_bind_group(0, &bind_group, &[]);
                pass.dispatch_workgroups(size.0.div_ceil(8), size.1.div_ceil(8), 1);
            }
            gpu_submit::submit(
                device,
                queue,
                label,
                u64::from(size.0) * u64::from(size.1),
                Some(encoder.finish()),
            );
        }
        Ok(Field {
            view: field,
            params,
            pixel_radius: radius,
            bytes: field_texture_bytes((bx, by), 1),
        })
    }

    /// Fills `output` (a tile's large blur, `size` texels from photo pixel
    /// `tile`) with the field in alpha (level fields: read at each pixel's
    /// level in `input`, the field's window) and `colour`'s colour, if given.
    #[allow(clippy::too_many_arguments)]
    pub(super) fn upsample(
        &self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        field: &Field,
        input: &wgpu::TextureView,
        tile: (u32, u32),
        size: (u32, u32),
        colour: Option<&wgpu::TextureView>,
        dummy: &wgpu::TextureView,
        output: &wgpu::TextureView,
    ) {
        let params = Params {
            tile_x: tile.0,
            tile_y: tile.1,
            tile_flags: u32::from(colour.is_some()),
            ..field.params
        };
        queue.write_buffer(&self.upsample_params, 0, bytemuck::bytes_of(&params));
        let colour_view = colour.unwrap_or(dummy);
        let level_passes = self.levels.get().and_then(|passes| passes.as_ref().ok());
        let (layout, pipeline) = if let (true, Some(lp)) = (field.params.levels > 0, level_passes) {
            (&lp.upsample_bgl, &lp.upsample)
        } else {
            (&self.upsample_bgl, &self.upsample)
        };
        let mut entries = vec![
            wgpu::BindGroupEntry {
                binding: 2,
                resource: self.upsample_params.as_entire_binding(),
            },
            wgpu::BindGroupEntry {
                binding: 3,
                resource: wgpu::BindingResource::TextureView(colour_view),
            },
            wgpu::BindGroupEntry {
                binding: 4,
                resource: wgpu::BindingResource::TextureView(output),
            },
        ];
        if field.params.levels > 0 {
            entries.push(wgpu::BindGroupEntry {
                binding: 0,
                resource: wgpu::BindingResource::TextureView(input),
            });
            entries.push(wgpu::BindGroupEntry {
                binding: 6,
                resource: wgpu::BindingResource::TextureView(&field.view),
            });
        } else {
            entries.push(wgpu::BindGroupEntry {
                binding: 0,
                resource: wgpu::BindingResource::TextureView(&field.view),
            });
        }
        let bind_group = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("Clarity Base Upsample BG"),
            layout,
            entries: &entries,
        });
        let mut encoder = device.create_command_encoder(&Default::default());
        {
            let mut pass = encoder.begin_compute_pass(&Default::default());
            pass.set_pipeline(pipeline);
            pass.set_bind_group(0, &bind_group, &[]);
            pass.dispatch_workgroups(size.0.div_ceil(16), size.1.div_ceil(16), 1);
        }
        gpu_submit::submit(
            device,
            queue,
            "clarity base tile",
            u64::from(size.0) * u64::from(size.1),
            Some(encoder.finish()),
        );
    }

    /// Raised Shadows' level pass of tone version 27, compiled at its first
    /// use.
    pub(super) fn shadows_pass(&self, device: &Arc<wgpu::Device>) -> Result<&ShadowsPass, String> {
        let reduce_bgl = self.level_passes(device)?.reduce_bgl.clone();
        let device = Arc::clone(device);
        self.shadows
            .get_or_make(move || {
                super::gpu_scoped(&device, || ShadowsPass::new(&device, &reduce_bgl))
                    .and_then(|pass| pass)
            })?
            .as_ref()
            .map_err(Clone::clone)
    }

    /// The level fields of `input` (`shaders/clarity_levels.wgsl`): one
    /// R32Float layer per reference level, each the blurred block means of
    /// ψ(L − level).
    fn level_field(
        &self,
        device: &Arc<wgpu::Device>,
        queue: &wgpu::Queue,
        input: &wgpu::TextureView,
        params: Params,
        radius: u32,
    ) -> Result<Field, String> {
        let lp = self.level_passes(device)?;
        // The histogram form has its own reduction; the blurs are shared.
        let reduce_pipeline = if params.histogram != 0 {
            &self.shadows_pass(device)?.reduce
        } else {
            &lp.reduce
        };
        let layers = params.levels;
        let texture = |label, width: u32, height: u32| {
            device
                .create_texture(&wgpu::TextureDescriptor {
                    label: Some(label),
                    size: wgpu::Extent3d {
                        width,
                        height,
                        depth_or_array_layers: layers,
                    },
                    mip_level_count: 1,
                    sample_count: 1,
                    dimension: wgpu::TextureDimension::D2,
                    format: wgpu::TextureFormat::R32Float,
                    usage: wgpu::TextureUsages::TEXTURE_BINDING
                        | wgpu::TextureUsages::STORAGE_BINDING,
                    view_formats: &[],
                })
                .create_view(&wgpu::TextureViewDescriptor {
                    dimension: Some(wgpu::TextureViewDimension::D2Array),
                    ..Default::default()
                })
        };
        let (bx, by) = (params.blocks_x, params.blocks_y);
        let (px, py) = params.block_texture_size();
        // Blocks, rows and field are three textures: a pass reads one and
        // writes another, as everywhere else in the renderer. Writing the
        // vertical pass' field into the blocks texture it read first is not a
        // way to hold one less of them: it moved an export by up to 3253 of
        // 65535 codes on 0.24 % of its pixels, twice the same SHA (TEXMEM1).
        // At the one-pixel block step each of the three is as large as the
        // frame (471 MiB on the app's largest preview of a 100 MP photo).
        let blocks = texture("Clarity Levels Blocks", px, py);
        let buffer = gpu_util::create_buffer_init(
            device,
            &wgpu::util::BufferInitDescriptor {
                label: Some("Clarity Levels Params"),
                contents: bytemuck::bytes_of(&params),
                usage: wgpu::BufferUsages::UNIFORM,
            },
        );
        let weights = gpu_util::create_buffer_init(
            device,
            &wgpu::util::BufferInitDescriptor {
                label: Some("Clarity Levels Weights"),
                contents: bytemuck::cast_slice(&block_weights(radius, params.step, params.radius)),
                usage: wgpu::BufferUsages::STORAGE,
            },
        );
        let run = |pipeline: &wgpu::ComputePipeline,
                   bind_group: wgpu::BindGroup,
                   size: (u32, u32, u32),
                   label: &'static str| {
            let mut encoder = device.create_command_encoder(&Default::default());
            {
                let mut pass = encoder.begin_compute_pass(&Default::default());
                pass.set_pipeline(pipeline);
                pass.set_bind_group(0, &bind_group, &[]);
                pass.dispatch_workgroups(size.0.div_ceil(8), size.1.div_ceil(8), size.2);
            }
            gpu_submit::submit(
                device,
                queue,
                label,
                u64::from(size.0) * u64::from(size.1) * u64::from(size.2),
                Some(encoder.finish()),
            );
        };
        let reduce = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("Clarity Levels Reduce BG"),
            layout: &lp.reduce_bgl,
            entries: &[
                wgpu::BindGroupEntry {
                    binding: 0,
                    resource: wgpu::BindingResource::TextureView(input),
                },
                wgpu::BindGroupEntry {
                    binding: 1,
                    resource: wgpu::BindingResource::TextureView(&blocks),
                },
                wgpu::BindGroupEntry {
                    binding: 2,
                    resource: buffer.as_entire_binding(),
                },
            ],
        });
        // The reduction reads every input pixel once (each thread a block,
        // all levels); each blur pass 2 × radius + 1 blocks per block and
        // level.
        run(
            reduce_pipeline,
            reduce,
            (px, py, 1),
            "clarity levels blocks",
        );
        let across = texture("Clarity Levels Across", bx, py);
        let field = texture("Clarity Levels Field", bx, by);
        let blur = |source: &wgpu::TextureView, target: &wgpu::TextureView| {
            device.create_bind_group(&wgpu::BindGroupDescriptor {
                label: Some("Clarity Levels Blur BG"),
                layout: &lp.blur_bgl,
                entries: &[
                    wgpu::BindGroupEntry {
                        binding: 1,
                        resource: wgpu::BindingResource::TextureView(target),
                    },
                    wgpu::BindGroupEntry {
                        binding: 2,
                        resource: buffer.as_entire_binding(),
                    },
                    wgpu::BindGroupEntry {
                        binding: 5,
                        resource: weights.as_entire_binding(),
                    },
                    wgpu::BindGroupEntry {
                        binding: 6,
                        resource: wgpu::BindingResource::TextureView(source),
                    },
                ],
            })
        };
        run(
            &lp.blur_h,
            blur(&blocks, &across),
            (bx, py, layers),
            "clarity levels blur",
        );
        run(
            &lp.blur_v,
            blur(&across, &field),
            (bx, by, layers),
            "clarity levels blur",
        );
        Ok(Field {
            view: field,
            params,
            pixel_radius: radius,
            bytes: field_texture_bytes((bx, by), layers),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The histogram form finds both of its lines in clarity_levels.wgsl
    /// (an edit of that file must not drop it silently) and leaves the rest
    /// of the text as it is.
    #[test]
    fn histogram_form_replaces_its_two_lines() {
        let base = include_str!("shaders/clarity_levels.wgsl");
        let form = histogram_levels_source().unwrap();
        assert!(form.contains("    return exp(-0.5 * t * t);\n"));
        assert!(form.contains("let l = clamp(own, params.level_lo,"));
        let differing = base.lines().filter(|line| !form.contains(line)).count();
        assert_eq!(differing, 2);
        assert_eq!(form.lines().count(), base.lines().count() + 1);
    }

    #[test]
    fn shadows_level_v28_drops_bounds() {
        let form = shadows_level_v28_source().unwrap();
        assert!(form.contains("const MAJORITY_FROM: f32 = 0.21;"));
        assert!(form.contains("const MAJORITY_TO: f32 = 0.35;"));
        assert!(form.contains("share_below(from_own + MARGIN)"));
        assert!(form.contains("level = from_fine - majority * max(from_fine - from_own, 0.0);"));
        assert!(!form.contains("let strong ="));
    }

    /// The blur cache's budget counts the fields by these bytes (TEXMEM1): a
    /// level field of the app's largest preview of a 100 MP photo, made on
    /// one-pixel blocks, is larger than the whole default budget (`BLUR_CACHE_BYTES`,
    /// 256 MiB), which is what the field of PR #1503 was not accounted for.
    #[test]
    fn field_bytes_are_the_texture_size() {
        // The app's largest preview: 31 levels of one R32Float texel per
        // pixel at the block step 1 = 470.8 MiB, more than the blur cache's
        // whole default budget (256 MiB, `gpu_processing::BLUR_CACHE_BYTES`).
        assert_eq!(TEXTURE_LEVEL_SHAPE.levels, 31);
        let frame = field_texture_bytes((2304, 1728), 31);
        assert_eq!(frame, 493_682_688);
        // `gpu_processing::BLUR_CACHE_BYTES`.
        let budget = 256 * 1024 * 1024;
        assert!(frame > budget, "{frame} is not above {budget}");
        // A block step twice as coarse holds a quarter of it (1, 2, 4, 8 at
        // the radii the whole-frame fields of the app's previews are made at).
        assert_eq!(field_texture_bytes((1152, 864), 31), 123_420_672);
        assert_eq!(field_texture_bytes((576, 432), 31), 30_855_168);
        assert_eq!(field_texture_bytes((288, 216), 31), 7_713_792);
        // Version 4's base field: one texel per block, one layer (15.2 MiB
        // where the level field of the same frame is 470.8 MiB).
        assert_eq!(field_texture_bytes((2304, 1728), 1), 15_925_248);
    }

    /// No texture of the field (version 4's or the level fields) is larger
    /// than the input window it is made from (which fits the GPU), panoramas
    /// at the texture limit included; blocks larger than a pixel carry the
    /// edge columns and rows.
    #[test]
    fn field_textures_never_exceed_the_input() {
        for (width, height) in [
            (16_384, 1_500),
            (1_500, 16_384),
            (16_384, 16_384),
            (6_000, 4_000),
            (2_000, 1_000),
            (3, 2),
            (1, 1),
        ] {
            for (x, y) in [(0, 0), (1_001, 777)] {
                let window = Roi {
                    x,
                    y,
                    width,
                    height,
                };
                let radius = (40.0f32 * width.min(height) as f32 / 1080.0)
                    .ceil()
                    .max(1.0) as u32;
                for levels in [None, Some(CLARITY_LEVEL_SHAPE), Some(TEXTURE_LEVEL_SHAPE)] {
                    let r = if levels == Some(TEXTURE_LEVEL_SHAPE) {
                        texture_level_radius(1.0)
                    } else {
                        radius
                    };
                    let params = ClarityBasePasses::field_params(window, r, false, levels);
                    let (px, py) = params.block_texture_size();
                    assert!(
                        px <= width.max(3) && py <= height.max(3),
                        "{width} x {height} at {x}, {y}: {px} x {py} (step {})",
                        params.step
                    );
                    assert_eq!(params.pad, u32::from(params.step > 1));
                    assert_eq!(params.levels, levels.map_or(0, |l| l.levels));
                }
            }
        }
    }
}
