# OpenGL runs Rawtonic's processing pipeline; Metal logs aborted GPU work and keeps NaN defined

Origin: wgpu-hal 30.0.1 from crates.io (archive SHA-256
b6b7fb58561a792bc237628ba0792e332de418fefe145f13b5ed8201e6d52f58), part of
wgpu 30. Original MIT and Apache-2.0 license texts remain. Rawtonic's change
is AGPL-3.0-or-later (`LICENSE_RAWTONIC_AGPL-3.0`). `Cargo.lock` of the
published crate is removed, and git keeps `src/vulkan/descriptor.rs` with LF
line ends (the repository's `.gitattributes`; published with CRLF); nothing
else changes outside the patch.

Only the OpenGL backend (`src/gles/`) changes, in three places:

1. `mod.rs`: `MAX_TEXTURE_SLOTS` is 32 instead of 16. It sizes the texture
   slots a command buffer tracks (`command.rs`) and a program's sampler map
   (`device.rs`); their dirty masks are `u32`, so 32 is the most they hold.
2. `adapter.rs`: `max_sampled_textures_per_shader_stage` is the smallest of
   the driver's texture units for fragment, vertex and (where compute shaders
   exist) compute shaders (`GL_MAX_TEXTURE_IMAGE_UNITS`,
   `GL_MAX_VERTEX_TEXTURE_IMAGE_UNITS`, `GL_MAX_COMPUTE_TEXTURE_IMAGE_UNITS`),
   at most `MAX_TEXTURE_SLOTS` and never below the 16 offered before.
3. `egl.rs`: a thread waits up to 600 s instead of 6 s for the EGL context
   (`CONTEXT_LOCK_TIMEOUT_SECS`) before it panics with "Could not lock
   adapter context". One context serves every thread, and a pipeline
   creation holds it while the driver compiles and links the program.

Why: wgpu-hal reported 16 sampled textures whatever the driver had.
The main layouts of Rawtonic's processing pipeline bind 21 to one compute
stage, for Develop and for exports alike (every processor carries the effect
and tone passes' bindings; above 16 since V25P1, 2026-11-30), so on OpenGL,
Linux's only fallback when a Vulkan driver crashes (INTEL2, issue #1403), no
processing pipeline could be created and no photo developed or exported. A
driver with fewer than 21 texture units per stage still can do neither.
Mesa's OpenGL drivers (llvmpipe, iris, radeonsi, …) have 32 texture units per
stage, NVIDIA's too. With that fixed, the first export on
Mesa's software renderer (llvmpipe) panicked: one compile of the processing
shader held the context longer than 6 s while an export thread waited to
create a texture, and compiles queued on other threads add up.

Vulkan, Metal and DX12 do not use this code; their output does not change.
Windows never starts on OpenGL (`rawtonic_gpu::device_start`), so `wgl.rs`
keeps its timeout.

Measured (GL16, 2026-12-06, Linux PC, Mesa 26.3.1 llvmpipe): notes
`benchmark-results/gl16-2026-12-06/REPORT.md`. Test:
`gpu_processing::preview_tests::open_gl_develops_like_the_native_backend`
(`rawtonic-gpu`, ignored; needs a GPU and an OpenGL driver; fails with the
unpatched crate).

Upstream: wgpu-hal 31.0.1 (2026-12) still has the fixed 16 and the 6 s
timeout. Remove this copy and its `[patch.crates-io]` entry when a released
wgpu-hal reports the driver's texture units and waits longer for the
context.

## Part 2: Metal logs command buffers that end with an error (BUG46)

Only the Metal backend (`src/metal/`) changes, in a file of its own,
`rawtonic_diagnostics.rs`, and three calls to it:

1. `mod.rs`: every command buffer the backend commits (`Queue::submit`'s
   own, wait and signal buffers, `Queue::present`, `wait_for_idle`) gets a
   completed handler (`watch`) just before `commit`. A buffer whose status is
   `MTLCommandBufferStatus::Error` is counted, and the first 20 (then every
   100th) are logged at error level with the buffer's label and the
   `NSError` code and description. `metal::command_buffer_errors()` returns
   the count (Rawtonic's `rawtonic_rawdecode::gpu_submit` names the
   submission that was queued when it rose).
2. `adapter.rs` `Adapter::open`: the device's name and highest GPU families
   (`apple7 mac2 metal3` on an M1) are logged once per process.

Why: wgpu-hal treats a command buffer that ended with an error like one that
completed (`Fence::get_latest`) and reports it nowhere. When the driver
aborts GPU work (out of memory, a page fault, work that took the GPU too
long), the textures it was writing stay half written without any trace in
the log. Three problem reports from an 8 GB M1 (BUG46) showed Develop
frames and thumbnails black with 8 x 4 blocks of the photograph after an
Exposure change, which an M5 Pro and an M4 Pro did not reproduce, also with
the memory of an 8 GB Mac held (notes `docs/QUEUE.md`, BUG46). With this
part a report's log shows whether Metal ended any command buffer with an
error around a broken frame. An error line there points at aborted work; no
error line makes an abort less likely but does not prove a shader fault:
the log shows only what Metal reports as a command buffer error.

Nothing is rendered differently: the handler only reads the buffer's status.
No unit test here: the workspace cannot test this crate (it is not a member
and has dev-dependencies), and a driver abort cannot be forced. Rawtonic's
side, which submission is named and how often, is tested in
`rawtonic_rawdecode::gpu_submit::tests`.

Upstream: wgpu-hal 31.0.1 still ignores the error status. Remove this part
when wgpu reports command buffer errors (for example as a device error).

## Part 3: Metal compiles shaders in relaxed math mode (BUG46E)

Only the Metal backend (`src/metal/`) changes, in a file of its own,
`rawtonic_math.rs`, and one call to it in `device.rs`
(`Device::load_shader`): the `MTLCompileOptions` of every shader naga
translates get `mathMode = MTLMathModeRelaxed` on macOS 15 and later (iOS
18). Before macOS 15 `mathMode` does not exist and the shaders keep Metal's
default fast math. MSL passed through unchanged (`ShaderInput::Msl`) is not
touched.

Why: under fast math the compiler may assume that no value is NaN or
infinite. Measured on an M4 Pro (notes
`benchmark-results/bug46e-2026-12-18`), it folded `x / x` to 1 and `x - x`
to 0 for a run-time 0 and infinity, and `max`, `min` and `clamp` with a NaN
operand have no defined result. Whether a 0 / 0 reaches a pixel as NaN
(black in an 8-bit frame) or as a harmless number therefore depended on how
the compiler arranged the code, which can differ between GPU families: the
black blocks of BUG46 came only from an 8 GB M1 and never showed on an M4 or
M5. Relaxed keeps fast math's other freedoms (reassociation, fast math
functions) but, as Apple documents it, preserves NaN and infinity; on the
M4 Pro `0 / 0` then stayed NaN and `clamp(0 / 0, 0, 1)` was 0. Whether this
removes BUG46 is not verified on an M1.

Cost on the M4 Pro: preview frames about 1.5 % slower (median over 24
recipe × size × content cases, at most 6.5 %), full-size exports unchanged
(ratio 0.998 over 144 pairs), cold shader compiles within the run-to-run
spread. Safe math (no fast-math freedom, `fastMathEnabled = NO`) cost 63 %
(22 to 115 %) per preview frame and is not used. Pixels change by a few
16-bit codes on average; exports stay deterministic. There is no version
key for the old fast-math output: until 1.0 saved edits are not kept
pixel-compatible, an intended pixel change passes the photo gate and is
blessed there (AGENTS.md, "Rendering"); all four gate splits passed with
every per-edit median unchanged at two decimals.

Test: `gpu_processing::preview_tests::metal_shaders_compute_nan_and_infinity_as_ieee`
(`rawtonic-gpu`, ignored; needs a Metal GPU; fails under fast math).

Upstream: wgpu-hal 31.0.1 leaves the math mode at Metal's default. Remove
this part when wgpu lets an application choose it.
