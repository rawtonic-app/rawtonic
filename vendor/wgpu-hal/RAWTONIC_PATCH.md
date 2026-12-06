# OpenGL runs Rawtonic's processing pipeline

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
