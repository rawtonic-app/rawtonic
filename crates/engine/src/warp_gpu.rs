// SPDX-License-Identifier: AGPL-3.0-or-later
//! The geometry warp of `renderVersion` 7 (`GeometryParams::gpu_warp`) on
//! the GPU (shaders/warp.wgsl): the f32 arithmetic of `renderVersion` 6
//! per output pixel. It is the one warp of such recipes: the display's
//! preview bases, full-resolution frame, regions and mask sources and the
//! exports all warp here, so they compute the same warped pixels (notes:
//! parity-gaps/G43, task GW). Metal compiles with fast math, so the result
//! differs from the CPU's f32 warp within float rounding; it does not
//! depend on how the output is cut into dispatches.
//!
//! Without a registered device, or for a frame larger than the GPU's
//! storage buffers, the warp runs on the CPU (`f32_warp`) for every use
//! alike ([`runs_for`]).

use std::sync::{Arc, Mutex, PoisonError};
use std::time::{Duration, Instant};

use rawtonic_rawdecode::gpu_util::create_buffer_init;

use crate::image_processing::{SourceRows, WarpUniforms};

/// Uniforms of shaders/warp.wgsl (`Params`).
#[repr(C)]
#[derive(Clone, Copy, Default, bytemuck::Pod, bytemuck::Zeroable)]
struct Params {
    origin: [f32; 4],
    step_x: [f32; 4],
    step_y: [f32; 4],
    width: u32,
    height: u32,
    flags: u32,
    table_len: u32,
    src_col0: u32,
    src_row0: u32,
    src_cols: u32,
    src_rows: u32,
    out_x0: u32,
    out_y0: u32,
    out_width: u32,
    out_step: u32,
    band_row0: u32,
    band_rows: u32,
    dst_row0: u32,
    _pad0: u32,
    cx: f32,
    cy: f32,
    hd: f32,
    max_radius_sq_inv: f32,
    auto_crop_scale: f32,
    k1: f32,
    k2: f32,
    k3: f32,
    lens_dist_amt: f32,
    k_distortion_c: f32,
    vr: f32,
    vb: f32,
    vr2: f32,
    vb2: f32,
    inv_hd2: f32,
    vk1: f32,
    vk2: f32,
    vk3: f32,
    lens_vig_amt: f32,
    table_step: f32,
    table_end_slope: f32,
    /// Manual lens vignetting (`WarpUniforms::manual_vignetting`).
    mv_ev: f32,
    mv_power: f32,
    mv_per_hd: f32,
    /// The centre the framing zoom and the lens distortion run about
    /// (`WarpUniforms::lcx`, `lcy`).
    lcx: f32,
    lcy: f32,
    /// Growth of the red and blue scales with the relative radius itself
    /// (`WarpUniforms::tca_linear`; TCA_LINEAR).
    vr1: f32,
    vb1: f32,
}

const LENS: u32 = 1;
const PTLENS: u32 = 2;
const TABLE: u32 = 4;
const KNOTS: u32 = 8;
const MANUAL: u32 = 16;
const TCA: u32 = 32;
const VIGNETTING: u32 = 64;
const KEEP_NEGATIVE: u32 = 128;
#[cfg(any(test, feature = "test-support"))]
const POSITIONS: u32 = 256;
const SRGB_BASE: u32 = 512;
const MANUAL_VIGNETTING: u32 = 1024;
/// The lens runs about (`lcx`, `lcy`), not the frame centre
/// (shaders/warp.wgsl `source_point_off_centre`).
const LENS_CENTRE: u32 = 2048;
/// A lensfun profile under its own conventions (lens model 4 or 0, a
/// framing zoom also below 1): shaders/warp.wgsl `source_point_lensfun`.
const LENSFUN: u32 = 4096;
/// The lateral CA grows with the radius itself too (`vr1`, `vb1`).
const TCA_LINEAR: u32 = 8192;

/// Output pixels per submission: display frames queued meanwhile wait for
/// one band, not the whole frame, and a band's buffers stay small.
const BAND_PIXELS: u32 = 4 << 20;

/// Which output pixels a warp computes: row `r` < `rows`, pixel `i` <
/// `width` is frame pixel (`x0 + i`, `y0 + r × step`).
#[derive(Clone, Copy, Debug)]
pub(crate) struct OutputRows {
    pub x0: u32,
    pub y0: u32,
    pub width: u32,
    pub rows: u32,
    pub step: u32,
}

impl OutputRows {
    /// The whole `width × height` frame.
    pub fn whole(width: u32, height: u32) -> Self {
        Self {
            x0: 0,
            y0: 0,
            width,
            rows: height,
            step: 1,
        }
    }
}

struct Pipeline {
    device: Arc<wgpu::Device>,
    layout: wgpu::BindGroupLayout,
    warp: wgpu::ComputePipeline,
}

static PIPELINE: Mutex<Option<Arc<Pipeline>>> = Mutex::new(None);

fn pipeline_for(device: &Arc<wgpu::Device>) -> Arc<Pipeline> {
    let mut slot = PIPELINE.lock().unwrap_or_else(PoisonError::into_inner);
    if let Some(p) = slot.as_ref().filter(|p| Arc::ptr_eq(&p.device, device)) {
        return p.clone();
    }
    let module = device.create_shader_module(wgpu::ShaderModuleDescriptor {
        label: Some("Geometry warp"),
        source: wgpu::ShaderSource::Wgsl(include_str!("shaders/warp.wgsl").into()),
    });
    let entry = |binding, ty| wgpu::BindGroupLayoutEntry {
        binding,
        visibility: wgpu::ShaderStages::COMPUTE,
        ty,
        count: None,
    };
    let storage = |read_only| wgpu::BindingType::Buffer {
        ty: wgpu::BufferBindingType::Storage { read_only },
        has_dynamic_offset: false,
        min_binding_size: None,
    };
    let layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
        label: Some("Geometry warp"),
        entries: &[
            entry(
                0,
                wgpu::BindingType::Buffer {
                    ty: wgpu::BufferBindingType::Uniform,
                    has_dynamic_offset: false,
                    min_binding_size: None,
                },
            ),
            entry(1, storage(true)),
            entry(2, storage(false)),
            entry(3, storage(true)),
            entry(4, storage(false)),
        ],
    });
    let pipeline_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
        label: Some("Geometry warp"),
        bind_group_layouts: &[Some(&layout)],
        immediate_size: 0,
    });
    let warp = {
        let _compile = rawtonic_runtime::driver_compile::running();
        device.create_compute_pipeline(&wgpu::ComputePipelineDescriptor {
            label: Some("warp"),
            layout: Some(&pipeline_layout),
            module: &module,
            entry_point: Some("warp"),
            compilation_options: Default::default(),
            cache: None,
        })
    };
    let p = Arc::new(Pipeline {
        device: device.clone(),
        layout,
        warp,
    });
    *slot = Some(p.clone());
    p
}

/// The largest storage buffer the warp binds on `device`.
fn max_binding(device: &wgpu::Device) -> u64 {
    let limits = device.limits();
    limits
        .max_storage_buffer_binding_size
        .min(limits.max_buffer_size)
}

/// Pixels per workgroup along each side (shaders/warp.wgsl).
const WORKGROUP: u32 = 16;

/// Whether the warp of a `width × height` frame runs on the GPU: a device
/// is registered, the whole frame fits one storage buffer and a row fits
/// one dispatch. Every warp of the frame (whole, regions, rows) asks this,
/// so they all run on the same processor.
pub fn runs_for(width: u32, height: u32) -> bool {
    let bytes = u64::from(width) * u64::from(height) * 12;
    width > 0
        && height > 0
        && crate::edge_fringe::gpu::device().is_some_and(|(device, _)| {
            bytes <= max_binding(&device)
                && width.div_ceil(WORKGROUP) <= device.limits().max_compute_workgroups_per_dimension
        })
}

/// Output rows per band of `out` ([`BAND_PIXELS`], at most one dispatch of
/// `max_workgroups` along a side).
fn band_rows(out: OutputRows, max_workgroups: u32) -> u32 {
    (BAND_PIXELS / out.width.max(1))
        .min(max_workgroups.saturating_mul(WORKGROUP))
        .clamp(1, out.rows.max(1))
}

/// The system memory the buffers of [`warp`] of a whole `width × height`
/// frame (`OutputRows::whole`, as `image_processing::warp_image_geometry`
/// does) take on the registered device at their peak, live beside its
/// output on the host ([`system_bytes`]): `None` where it does not run on
/// the GPU ([`runs_for`]).
pub fn whole_frame_system_bytes(width: u32, height: u32) -> Option<u64> {
    if !runs_for(width, height) {
        return None;
    }
    let (device, _) = crate::edge_fringe::gpu::device()?;
    Some(system_bytes(
        OutputRows::whole(width, height),
        device.limits().max_compute_workgroups_per_dimension,
        shares_system_memory(device.adapter_info().device_type),
    ))
}

/// Whether a GPU of `device_type` keeps its buffers in the system's memory:
/// all but a discrete GPU, whose own memory holds the buffers the CPU does
/// not map (an unknown kind counts as sharing it).
fn shares_system_memory(device_type: wgpu::DeviceType) -> bool {
    device_type != wgpu::DeviceType::DiscreteGpu
}

/// The system memory the buffers [`warp`] of the whole frame `out` creates
/// take at once, by their sizes, in its two phases: while the source
/// uploads (`upload_source`) the source buffer (as large as the frame) and
/// the staged copies of its upload bands (`queue.write_buffer`, one band in
/// flight while the next is written); once the last band is written, while
/// it warps (`Prepared::read_back`), the source and two slots of a band's
/// output and read-back copy each. With a GPU that does not `share` the
/// system's memory only the staged and read-back copies, which the CPU
/// maps, are in it. The lens table, the uniforms and the four-byte checks
/// are left out (a few kilobytes).
fn system_bytes(out: OutputRows, max_workgroups: u32, share: bool) -> u64 {
    let row_bytes = u64::from(out.width) * 12;
    let source = (u64::from(out.rows) * row_bytes).max(wgpu::COPY_BUFFER_ALIGNMENT);
    let staged = 2 * source.min(SOURCE_UPLOAD_BAND_BYTES as u64);
    let band = u64::from(band_rows(out, max_workgroups)) * row_bytes;
    let on_gpu = |bytes: u64| if share { bytes } else { 0 };
    let upload = on_gpu(source) + staged;
    let warp = on_gpu(source + 2 * band) + 2 * band;
    upload.max(warp)
}

/// Polls the device until `done` receives, sleeping between polls: a
/// blocking poll holds wgpu's fence lock and stalls other threads'
/// submissions (display frames, other export workers) meanwhile.
fn wait_for<T>(device: &wgpu::Device, done: &std::sync::mpsc::Receiver<T>) -> Result<T, String> {
    let deadline = Instant::now() + Duration::from_secs(60);
    loop {
        device
            .poll(wgpu::PollType::Poll)
            .map_err(|e| format!("Failed while polling the GPU: {e}"))?;
        match done.try_recv() {
            Ok(value) => return Ok(value),
            Err(std::sync::mpsc::TryRecvError::Empty) if Instant::now() < deadline => {
                std::thread::sleep(Duration::from_micros(200));
            }
            Err(error) => return Err(format!("The GPU warp did not finish: {error}")),
        }
    }
}

/// The base uniforms of `u` warping `source` into `out`.
fn params(u: &WarpUniforms, source: &SourceRows, out: OutputRows) -> (Params, Vec<f32>) {
    let mut flags = 0;
    let mut table_data = vec![0.0f32];
    let (mut table_step, mut table_end_slope, mut table_len) = (0.0, 0.0, 0);
    if u.lens {
        flags |= LENS;
        if let Some(table) = &u.table {
            flags |= TABLE;
            table_len = table.values.len() as u32;
            table_step = table.step;
            table_end_slope = table.end_slope;
            table_data = table.values.clone();
            if table.radii.is_empty() {
                table_data.extend(&table.tangents);
            } else {
                flags |= KNOTS;
                table_data.extend(std::iter::repeat_n(0.0, table.values.len()));
                table_data.extend(&table.radii);
            }
        } else if u.ptlens {
            flags |= PTLENS;
        }
        if u.lensfun {
            flags |= LENSFUN;
        }
    }
    // Only an off-centre lens takes the shader's other path: warps about the
    // frame centre keep the function they had before cameraGeometryVersion 8,
    // since fast math would change their bits otherwise.
    if (u.lcx != u.cx || u.lcy != u.cy) && !u.lensfun {
        flags |= LENS_CENTRE;
    }
    let manual = u.manual_c.inspect(|_| flags |= MANUAL).unwrap_or(0.0);
    let [vr, vb, vr2, vb2, inv_hd2] = u.tca.inspect(|_| flags |= TCA).unwrap_or_default();
    let [vr1, vb1] = u.tca_linear;
    if u.tca.is_some() && (vr1 != 0.0 || vb1 != 0.0) {
        flags |= TCA_LINEAR;
    }
    let [vk1, vk2, vk3, lens_vig_amt] = u
        .vignetting
        .inspect(|_| flags |= VIGNETTING)
        .unwrap_or_default();
    let [mv_ev, mv_power, mv_per_hd] = u
        .manual_vignetting
        .inspect(|_| flags |= MANUAL_VIGNETTING)
        .unwrap_or_default();
    if u.keep_negative {
        flags |= KEEP_NEGATIVE;
    }
    if u.srgb_base {
        flags |= SRGB_BASE;
    }
    let four = |v: [f32; 3]| [v[0], v[1], v[2], 0.0];
    let params = Params {
        origin: four(u.origin),
        step_x: four(u.step_x),
        step_y: four(u.step_y),
        width: source.width,
        height: source.height,
        flags,
        table_len,
        src_col0: source.col0,
        src_row0: source.row0,
        src_cols: source.cols,
        src_rows: source.rows(),
        out_x0: out.x0,
        out_y0: out.y0,
        out_width: out.width,
        out_step: out.step.max(1),
        cx: u.cx,
        cy: u.cy,
        hd: u.hd,
        max_radius_sq_inv: u.max_radius_sq_inv,
        auto_crop_scale: u.auto_crop_scale,
        k1: u.k[0],
        k2: u.k[1],
        k3: u.k[2],
        lens_dist_amt: u.lens_dist_amt,
        k_distortion_c: manual,
        vr,
        vb,
        vr2,
        vb2,
        inv_hd2,
        vk1,
        vk2,
        vk3,
        lens_vig_amt,
        table_step,
        table_end_slope,
        mv_ev,
        mv_power,
        mv_per_hd,
        lcx: u.lcx,
        lcy: u.lcy,
        vr1,
        vb1,
        ..Default::default()
    };
    (params, table_data)
}

/// Output pixels `out` of the warp `u` of the frame `source` holds rows
/// and columns of, RGB rows of `out.width` pixels, on the registered
/// device. Fails when the GPU fails, or when a sample needs a pixel
/// `source` does not hold (a region planned too tight).
pub(crate) fn warp(
    u: &WarpUniforms,
    source: &SourceRows,
    out: OutputRows,
) -> Result<Vec<f32>, String> {
    warp_with(u, source, out, 0, None)
}

/// The source position (x, y, and z < 0 where the pixel is left black) of
/// output pixels `out` of the warp `u` of a `width × height` frame, as the
/// GPU computes them for [`warp`] (precision tests).
#[cfg(any(test, feature = "test-support"))]
pub(crate) fn positions(
    u: &WarpUniforms,
    (width, height): (u32, u32),
    out: OutputRows,
) -> Result<Vec<f32>, String> {
    let none = [0.0f32; 3];
    let source = SourceRows {
        pixels: &none,
        width,
        height,
        row0: 0,
        col0: 0,
        cols: 1,
    };
    warp_with(u, &source, out, POSITIONS, None)
}

#[cfg(any(test, feature = "test-support"))]
thread_local! {
    static FAILING: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

/// Makes this thread's GPU warps fail as a failing GPU would (`true`), or
/// run again (tests of the failure paths).
#[cfg(any(test, feature = "test-support"))]
pub fn fail_on_this_thread(failing: bool) {
    FAILING.with(|f| f.set(failing));
}

/// The full-resolution input across a perspective drag. The caller matches
/// the decode and retouch recipe before reusing this upload.
pub struct DragSource {
    device: Arc<wgpu::Device>,
    input: wgpu::Buffer,
    estimate: Option<crate::image_processing::MeasuredCa>,
}

impl DragSource {
    pub fn upload(image: &image::Rgb32FImage, recipe: &serde_json::Value) -> Result<Self, String> {
        let (device, queue) = crate::edge_fringe::gpu::device()
            .ok_or_else(|| "No graphics device is registered for the warp.".to_string())?;
        let estimate = crate::image_processing::MeasuredCa::of(image, recipe);
        let input = scoped(&device, || upload_source(&device, &queue, image.as_raw()))?;
        Ok(Self {
            device,
            input,
            estimate,
        })
    }

    pub fn bytes(&self) -> u64 {
        self.input.size()
    }

    /// Only the dimensions come from the decode. All samples and the
    /// automatic lateral CA come from the retouched image.
    pub fn warp(
        &self,
        decode: &image::Rgb32FImage,
        params: &crate::image_processing::GeometryParams,
    ) -> Result<image::DynamicImage, String> {
        let (w, h) = decode.dimensions();
        let u = crate::image_processing::whole_warp_uniforms(params, w, h, self.estimate);
        let source = SourceRows::whole(decode.as_raw(), w, h);
        let pixels = warp_with(&u, &source, OutputRows::whole(w, h), 0, Some(self))?;
        Ok(image::DynamicImage::ImageRgb32F(
            image::Rgb32FImage::from_vec(w, h, pixels).unwrap(),
        ))
    }
}

fn warp_with(
    u: &WarpUniforms,
    source: &SourceRows,
    out: OutputRows,
    flags: u32,
    kept: Option<&DragSource>,
) -> Result<Vec<f32>, String> {
    #[cfg(any(test, feature = "test-support"))]
    if FAILING.with(|f| f.get()) {
        return Err("The warp failed on the GPU: failure injected by a test.".to_string());
    }
    let (device, queue) = crate::edge_fringe::gpu::device()
        .ok_or_else(|| "No graphics device is registered for the warp.".to_string())?;
    if kept.is_some_and(|k| {
        !Arc::ptr_eq(&k.device, &device) || k.bytes() != std::mem::size_of_val(source.pixels) as u64
    }) {
        return Err("The warp source changed during the drag.".into());
    }
    let mut result = vec![0.0f32; out.width as usize * out.rows as usize * 3];
    if result.is_empty() {
        return Ok(result);
    }
    scoped(&device, || {
        let warp = Prepared::new(&device, &queue, u, source, out, flags, kept)?;
        warp.read_back(&queue, &mut result)?;
        warp.check(&queue)
    })?;
    Ok(result)
}

/// The whole decode `image` on `device` for the warp of `adjustments`
/// ([`UploadedFrame::warp_into_buffer`]). `None` where this warp does not
/// run on the GPU (a recipe before `renderVersion` 7 or without a warp, a
/// frame the GPU cannot hold: [`runs_for`]). Nothing reads `image` after
/// this returns, so a caller holding the only copy can free it before the
/// warped frame is allocated. `is_raw` as
/// `image_processing::apply_geometry_warp`.
pub fn upload_frame<'a>(
    device: &'a Arc<wgpu::Device>,
    queue: &wgpu::Queue,
    image: &image::DynamicImage,
    adjustments: &serde_json::Value,
    is_raw: bool,
) -> Result<Option<UploadedFrame<'a>>, String> {
    let Some(source) = image.as_rgb32f() else {
        return Ok(None);
    };
    let (width, height) = source.dimensions();
    let Some(u) = crate::image_processing::gpu_warp_uniforms(source, adjustments, is_raw) else {
        return Ok(None);
    };
    #[cfg(any(test, feature = "test-support"))]
    if FAILING.with(|f| f.get()) {
        return Err("The warp failed on the GPU: failure injected by a test.".to_string());
    }
    let source = SourceRows::whole(source.as_raw(), width, height);
    let out = OutputRows::whole(width, height);
    let warp = scoped(device, || {
        Prepared::new(device, queue, &u, &source, out, 0, None)
    })?;
    Ok(Some(UploadedFrame {
        warp,
        width,
        height,
    }))
}

/// A decoded frame on the GPU with its warp's table and uniforms
/// ([`upload_frame`]).
pub struct UploadedFrame<'a> {
    warp: Prepared<'a>,
    width: u32,
    height: u32,
}

impl UploadedFrame<'_> {
    /// The warp into a new buffer of the warped frame (RGB f32 rows of the
    /// same size, `STORAGE | COPY_SRC`): the pixels [`warp`] gives for the
    /// whole frame, left on the GPU. Returns once the warp is done; the
    /// uploaded frame is freed before it returns.
    pub fn warp_into_buffer(self, queue: &wgpu::Queue) -> Result<wgpu::Buffer, String> {
        let Self {
            warp,
            width,
            height,
        } = self;
        let device = warp.device;
        let frame = scoped(device, || {
            let frame = device.create_buffer(&wgpu::BufferDescriptor {
                label: Some("Warped frame"),
                size: u64::from(width) * u64::from(height) * 12,
                usage: wgpu::BufferUsages::STORAGE | wgpu::BufferUsages::COPY_SRC,
                mapped_at_creation: false,
            });
            // A band before: done before the next is submitted, so two bands
            // at most wait in the queue ahead of a display frame.
            let mut in_flight: Option<std::sync::mpsc::Receiver<()>> = None;
            for (row0, rows) in warp.bands() {
                let mut encoder = device.create_command_encoder(&Default::default());
                warp.encode(&mut encoder, row0, rows, &frame, row0);
                rawtonic_rawdecode::gpu_submit::submit(
                    device,
                    queue,
                    "warp band",
                    0,
                    Some(encoder.finish()),
                );
                let (sender, done) = std::sync::mpsc::channel();
                queue.on_submitted_work_done(move || {
                    let _ = sender.send(());
                });
                if let Some(previous) = in_flight.replace(done) {
                    wait_for(device, &previous)?;
                }
            }
            if let Some(last) = in_flight {
                wait_for(device, &last)?;
            }
            warp.check(queue)?;
            Ok(frame)
        })?;
        // The source frame is idle: freed now, before the caller's next
        // full-size allocation.
        drop(warp);
        let _ = device.poll(wgpu::PollType::Poll);
        Ok(frame)
    }
}

/// Every fourth row (0, 4, 8, …) of a warped frame in `buffer` (RGB f32,
/// `width × height`, [`warp_into_buffer`]), read back.
pub fn read_every_fourth_row(
    device: &wgpu::Device,
    queue: &wgpu::Queue,
    buffer: &wgpu::Buffer,
    (width, height): (u32, u32),
) -> Result<Vec<f32>, String> {
    let row_bytes = u64::from(width) * 12;
    let rows = height.div_ceil(4);
    let readback = device.create_buffer(&wgpu::BufferDescriptor {
        label: Some("Warp noise rows"),
        size: u64::from(rows) * row_bytes,
        usage: wgpu::BufferUsages::MAP_READ | wgpu::BufferUsages::COPY_DST,
        mapped_at_creation: false,
    });
    let mut encoder = device.create_command_encoder(&Default::default());
    for k in 0..rows {
        encoder.copy_buffer_to_buffer(
            buffer,
            u64::from(4 * k) * row_bytes,
            &readback,
            u64::from(k) * row_bytes,
            row_bytes,
        );
    }
    rawtonic_rawdecode::gpu_submit::submit(device, queue, "warp rows", 0, Some(encoder.finish()));
    map(device, &readback, |bytes| {
        bytemuck::cast_slice(bytes).to_vec()
    })
}

/// `run` with the device's out-of-memory, validation and internal errors
/// (a failed submission among them) caught.
fn scoped<T>(device: &wgpu::Device, run: impl FnOnce() -> Result<T, String>) -> Result<T, String> {
    let memory = device.push_error_scope(wgpu::ErrorFilter::OutOfMemory);
    let validation = device.push_error_scope(wgpu::ErrorFilter::Validation);
    let internal = device.push_error_scope(wgpu::ErrorFilter::Internal);
    let result = run();
    let internal = pollster::block_on(internal.pop());
    let validation = pollster::block_on(validation.pop());
    let memory = pollster::block_on(memory.pop());
    if memory.is_some() {
        return Err(rawtonic_runtime::gpu_memory::gpu_out_of_memory("warp"));
    }
    if let Some(error) = validation.or(internal) {
        return Err(format!("The warp failed on the GPU: {error}"));
    }
    result
}

/// Maps `buffer` (`MAP_READ`, its copies submitted) and reads it with
/// `read`.
fn map<T>(
    device: &wgpu::Device,
    buffer: &wgpu::Buffer,
    read: impl FnOnce(&[u8]) -> T,
) -> Result<T, String> {
    let (sender, mapped) = std::sync::mpsc::channel();
    buffer
        .slice(..)
        .map_async(wgpu::MapMode::Read, move |result| {
            let _ = sender.send(result);
        });
    wait_for(device, &mapped)?.map_err(|e| format!("Warp readback failed: {e}"))?;
    let value = read(
        &buffer
            .slice(..)
            .get_mapped_range()
            .map_err(|e| format!("Warp readback failed: {e}"))?,
    );
    buffer.unmap();
    Ok(value)
}

/// Bytes of the warp's source written per submission.
const SOURCE_UPLOAD_BAND_BYTES: usize = 32 << 20;

/// `pixels` in a new storage buffer, written in bands of
/// [`SOURCE_UPLOAD_BAND_BYTES`] with one band in flight. A buffer mapped at
/// creation without `MAP_WRITE` is filled through a staging copy of its
/// whole size (12 bytes a pixel more while the source uploads: 0.7 GB at
/// 60 MP; notes: benchmark-results/mem11-2026-11-17).
fn upload_source(
    device: &wgpu::Device,
    queue: &wgpu::Queue,
    pixels: &[f32],
) -> Result<wgpu::Buffer, String> {
    let bytes: &[u8] = bytemuck::cast_slice(pixels);
    // As `create_buffer_init`: a buffer's size is a multiple of
    // COPY_BUFFER_ALIGNMENT and not zero (f32 data is always aligned).
    let size = (bytes.len() as wgpu::BufferAddress).max(wgpu::COPY_BUFFER_ALIGNMENT);
    let buffer = device.create_buffer(&wgpu::BufferDescriptor {
        label: Some("Warp source"),
        size,
        usage: wgpu::BufferUsages::STORAGE | wgpu::BufferUsages::COPY_DST,
        mapped_at_creation: false,
    });
    let mut in_flight: Option<std::sync::mpsc::Receiver<()>> = None;
    for (index, band) in bytes.chunks(SOURCE_UPLOAD_BAND_BYTES).enumerate() {
        queue.write_buffer(
            &buffer,
            (index * SOURCE_UPLOAD_BAND_BYTES) as wgpu::BufferAddress,
            band,
        );
        // A write stays staged until a submission executes it.
        queue.submit(std::iter::empty());
        let (sender, done) = std::sync::mpsc::channel();
        queue.on_submitted_work_done(move || {
            let _ = sender.send(());
        });
        if let Some(previous) = in_flight.replace(done) {
            wait_for(device, &previous)?;
        }
    }
    if let Some(last) = in_flight {
        wait_for(device, &last)?;
    }
    Ok(buffer)
}

/// A warp with its source, table and uniforms on the GPU, dispatched in
/// bands of output rows.
struct Prepared<'a> {
    device: &'a wgpu::Device,
    pipeline: Arc<Pipeline>,
    base: Params,
    out: OutputRows,
    input: wgpu::Buffer,
    table: wgpu::Buffer,
    missed: wgpu::Buffer,
}

impl<'a> Prepared<'a> {
    fn new(
        device: &'a Arc<wgpu::Device>,
        queue: &wgpu::Queue,
        u: &WarpUniforms,
        source: &SourceRows,
        out: OutputRows,
        flags: u32,
        kept: Option<&DragSource>,
    ) -> Result<Self, String> {
        if std::mem::size_of_val(source.pixels) as u64 > max_binding(device) {
            return Err("The warp's source exceeds the GPU's storage buffers.".to_string());
        }
        let (mut base, table_data) = params(u, source, out);
        base.flags |= flags;
        let init = |label, contents: &[u8], usage| {
            create_buffer_init(
                device,
                &wgpu::util::BufferInitDescriptor {
                    label: Some(label),
                    contents,
                    usage,
                },
            )
        };
        Ok(Self {
            device,
            pipeline: pipeline_for(device),
            base,
            out,
            input: match kept {
                Some(k) => k.input.clone(),
                None => upload_source(device, queue, source.pixels)?,
            },
            table: init(
                "Warp lens table",
                bytemuck::cast_slice(&table_data),
                wgpu::BufferUsages::STORAGE,
            ),
            missed: init(
                "Warp missed",
                bytemuck::bytes_of(&0u32),
                wgpu::BufferUsages::STORAGE | wgpu::BufferUsages::COPY_SRC,
            ),
        })
    }

    /// Output rows per band.
    fn band_rows(&self) -> u32 {
        band_rows(
            self.out,
            self.device.limits().max_compute_workgroups_per_dimension,
        )
    }

    /// The bands: first output row and rows.
    fn bands(&self) -> impl Iterator<Item = (u32, u32)> + use<'_> {
        let (band, rows) = (self.band_rows(), self.out.rows);
        (0..rows)
            .step_by(band as usize)
            .map(move |row0| (row0, band.min(rows - row0)))
    }

    /// Encodes output rows `row0..row0 + rows` into `dst` from its row
    /// `dst_row0`.
    fn encode(
        &self,
        encoder: &mut wgpu::CommandEncoder,
        row0: u32,
        rows: u32,
        dst: &wgpu::Buffer,
        dst_row0: u32,
    ) {
        let device = self.device;
        let uniform = create_buffer_init(
            device,
            &wgpu::util::BufferInitDescriptor {
                label: Some("Warp params"),
                contents: bytemuck::bytes_of(&Params {
                    band_row0: row0,
                    band_rows: rows,
                    dst_row0,
                    ..self.base
                }),
                usage: wgpu::BufferUsages::UNIFORM,
            },
        );
        fn entry(binding: u32, buffer: &wgpu::Buffer) -> wgpu::BindGroupEntry<'_> {
            wgpu::BindGroupEntry {
                binding,
                resource: buffer.as_entire_binding(),
            }
        }
        let bind_group = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("Geometry warp"),
            layout: &self.pipeline.layout,
            entries: &[
                entry(0, &uniform),
                entry(1, &self.input),
                entry(2, dst),
                entry(3, &self.table),
                entry(4, &self.missed),
            ],
        });
        let mut pass = encoder.begin_compute_pass(&Default::default());
        pass.set_pipeline(&self.pipeline.warp);
        pass.set_bind_group(0, &bind_group, &[]);
        pass.dispatch_workgroups(
            self.out.width.div_ceil(WORKGROUP),
            rows.div_ceil(WORKGROUP),
            1,
        );
    }

    /// Warps band by band into `result` (RGB rows of `out.width`), two
    /// bands in flight: one computes while the other is copied out.
    fn read_back(&self, queue: &wgpu::Queue, result: &mut [f32]) -> Result<(), String> {
        let device = self.device;
        let row_bytes = u64::from(self.out.width) * 12;
        let band_bytes = u64::from(self.band_rows()) * row_bytes;
        let buffer = |label, usage| {
            device.create_buffer(&wgpu::BufferDescriptor {
                label: Some(label),
                size: band_bytes,
                usage,
                mapped_at_creation: false,
            })
        };
        let mut slots: Vec<Slot> = (0..2)
            .map(|_| Slot {
                output: buffer(
                    "Warped rows",
                    wgpu::BufferUsages::STORAGE | wgpu::BufferUsages::COPY_SRC,
                ),
                readback: buffer(
                    "Warped rows read back",
                    wgpu::BufferUsages::MAP_READ | wgpu::BufferUsages::COPY_DST,
                ),
                pending: None,
            })
            .collect();
        let row_floats = self.out.width as usize * 3;
        let mut collect = |slot: &mut Slot| -> Result<(), String> {
            let Some((row0, rows, mapped)) = slot.pending.take() else {
                return Ok(());
            };
            wait_for(device, &mapped)?.map_err(|e| format!("Warp readback failed: {e}"))?;
            let bytes = u64::from(rows) * row_bytes;
            {
                let view = slot
                    .readback
                    .slice(..bytes)
                    .get_mapped_range()
                    .map_err(|e| format!("Warp readback failed: {e}"))?;
                let start = row0 as usize * row_floats;
                result[start..start + rows as usize * row_floats]
                    .copy_from_slice(bytemuck::cast_slice(&view));
            }
            slot.readback.unmap();
            Ok(())
        };
        for (band, (row0, rows)) in self.bands().enumerate() {
            let slot = &mut slots[band % 2];
            collect(slot)?;
            let bytes = u64::from(rows) * row_bytes;
            let mut encoder = device.create_command_encoder(&Default::default());
            self.encode(&mut encoder, row0, rows, &slot.output, 0);
            encoder.copy_buffer_to_buffer(&slot.output, 0, &slot.readback, 0, bytes);
            rawtonic_rawdecode::gpu_submit::submit(
                device,
                queue,
                "warp read back",
                0,
                Some(encoder.finish()),
            );
            let (sender, mapped) = std::sync::mpsc::channel();
            slot.readback
                .slice(..bytes)
                .map_async(wgpu::MapMode::Read, move |result| {
                    let _ = sender.send(result);
                });
            slot.pending = Some((row0, rows, mapped));
        }
        for slot in &mut slots {
            collect(slot)?;
        }
        Ok(())
    }

    /// Fails when a sample needed a pixel the source does not hold.
    fn check(&self, queue: &wgpu::Queue) -> Result<(), String> {
        let device = self.device;
        let readback = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("Warp missed read back"),
            size: 4,
            usage: wgpu::BufferUsages::MAP_READ | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        let mut encoder = device.create_command_encoder(&Default::default());
        encoder.copy_buffer_to_buffer(&self.missed, 0, &readback, 0, 4);
        rawtonic_rawdecode::gpu_submit::submit(
            device,
            queue,
            "warp check",
            0,
            Some(encoder.finish()),
        );
        let missed: u32 = map(device, &readback, |bytes| {
            bytemuck::pod_read_unaligned(&bytes[..4])
        })?;
        if missed != 0 {
            return Err("The warp's source rows miss pixels its samples need.".to_string());
        }
        Ok(())
    }
}

/// A band's mapping in flight: its first row, rows, and the mapping's
/// result.
type Pending = (
    u32,
    u32,
    std::sync::mpsc::Receiver<Result<(), wgpu::BufferAsyncError>>,
);

/// One band's buffers: the warped rows and the copy read back.
struct Slot {
    output: wgpu::Buffer,
    readback: wgpu::Buffer,
    pending: Option<Pending>,
}

#[cfg(test)]
mod tests {
    use super::*;

    /// `source_point` as it was before camera geometry version 8 (main
    /// 1be216b9). Metal compiles the shader with fast math, so any edit of
    /// this function changes the bits of saved recipes' exports by up to a
    /// code (#528 did, for every camera with lens data); a new behaviour goes
    /// into a function of its own behind a flag, as LENS_CENTRE does.
    const CENTRED_SOURCE_POINT: &str = r#"fn source_point(p: vec3<f32>) -> vec3<f32> {
    if abs(p.z) <= 1e-6 {
        return vec3<f32>(0.0, 0.0, -1.0);
    }
    let cx = P.cx;
    let cy = P.cy;
    let inv_z = 1.0 / p.z;
    var sx = p.x * inv_z;
    var sy = p.y * inv_z;
    if P.auto_crop_scale > 1.0 {
        sx = cx + (sx - cx) / P.auto_crop_scale;
        sy = cy + (sy - cy) / P.auto_crop_scale;
    }
    if (P.flags & LENS) != 0u {
        let dx = sx - cx;
        let dy = sy - cy;
        let ru = sqrt(dx * dx + dy * dy);
        if ru > 1e-6 {
            let ru_norm = ru / P.hd;
            let ru_norm2 = ru_norm * ru_norm;
            var rd_norm: f32;
            if (P.flags & TABLE) != 0u {
                rd_norm = ru_norm * table_at(ru_norm);
            } else if (P.flags & PTLENS) != 0u {
                let d = 1.0 - P.k1 - P.k2 - P.k3;
                rd_norm = ru_norm * (P.k1 * ru_norm2 * ru_norm + P.k2 * ru_norm2 + P.k3 * ru_norm + d);
            } else {
                rd_norm = ru_norm * (1.0 + P.k1 * ru_norm2 + P.k2 * (ru_norm2 * ru_norm2)
                    + P.k3 * (ru_norm2 * ru_norm2 * ru_norm2));
            }
            let effective = ru_norm + (rd_norm - ru_norm) * P.lens_dist_amt;
            let scale = effective / ru_norm;
            sx = cx + dx * scale;
            sy = cy + dy * scale;
        }
    }
    if (P.flags & MANUAL) != 0u {
        let dx = sx - cx;
        let dy = sy - cy;
        let r2_norm = (dx * dx + dy * dy) * P.max_radius_sq_inv;
        let f = 1.0 + P.k_distortion_c * (1.0 - r2_norm);
        sx = cx + dx * f;
        sy = cy + dy * f;
    }
    return vec3<f32>(sx, sy, 1.0);
}
"#;

    #[test]
    fn warps_about_the_frame_centre_keep_their_shader_function() {
        let shader = include_str!("shaders/warp.wgsl");
        assert!(
            shader.contains(CENTRED_SOURCE_POINT),
            "shaders/warp.wgsl `source_point` changed: saved recipes would export differently"
        );
        assert!(shader.contains(
            "    if (P.flags & LENS_CENTRE) != 0u {\n        s = source_point_off_centre(p);\n    } else {\n        s = source_point(p);\n    }\n"
        ));
        assert!(shader.contains(&format!("const LENS_CENTRE: u32 = {LENS_CENTRE}u;")));
        assert!(shader.contains(&format!("const LENSFUN: u32 = {LENSFUN}u;")));
        assert!(shader.contains(&format!("const TCA_LINEAR: u32 = {TCA_LINEAR}u;")));
    }

    /// G74 OBJW3: the system memory of a whole frame's warp is its buffers'
    /// sizes in the larger of its two phases: the source (12 bytes a pixel)
    /// with two staged upload bands, then the source with two slots of a
    /// band's output and read-back copy. On a discrete GPU only the staged
    /// and read-back copies are in it (review r1).
    #[test]
    fn a_whole_frame_warp_counts_its_buffers_in_system_memory() {
        let whole = |w, h| OutputRows::whole(w, h);
        // 24 MP: 699 rows a band (4 Mpx), bands of 50.3 MB.
        let row = 6000 * 12;
        let (source, staged, band) = (4000 * row, 2 * (32 << 20), 699 * row);
        assert_eq!(band_rows(whole(6000, 4000), 65_535), 699);
        assert!(source + 4 * band > source + staged);
        assert_eq!(
            system_bytes(whole(6000, 4000), 65_535, true),
            source + 4 * band
        );
        assert!(2 * band > staged);
        assert_eq!(system_bytes(whole(6000, 4000), 65_535, false), 2 * band);
        // A small frame: one band of the whole frame, staged whole.
        let frame = 100 * 10 * 12;
        assert_eq!(system_bytes(whole(100, 10), 65_535, true), 5 * frame);
        assert_eq!(system_bytes(whole(100, 10), 65_535, false), 2 * frame);
        // Bands no taller than one dispatch: the upload is the peak.
        assert_eq!(band_rows(whole(1, 1000), 2), 2 * WORKGROUP);
        assert_eq!(system_bytes(whole(1, 1000), 2, true), 3 * 1000 * 12);
        assert_eq!(system_bytes(whole(1, 1000), 2, false), 2 * 1000 * 12);
    }

    /// Only a discrete GPU keeps buffers out of the system's memory.
    #[test]
    fn only_discrete_gpus_have_memory_of_their_own() {
        assert!(!shares_system_memory(wgpu::DeviceType::DiscreteGpu));
        for shared in [
            wgpu::DeviceType::IntegratedGpu,
            wgpu::DeviceType::VirtualGpu,
            wgpu::DeviceType::Cpu,
            wgpu::DeviceType::Other,
        ] {
            assert!(shares_system_memory(shared));
        }
    }
}
