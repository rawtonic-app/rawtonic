# Notes for coding agents

Pitfalls and measurement notes per area, moved verbatim from `AGENTS.md` (2026-12-21) so agents load them only when a task touches the area. The binding rules stay in `AGENTS.md`. Add new notes to the matching part and replace what they correct.

## Builds and tests

More commands:

```sh
cargo test -p rawtonic-gpu --lib -- --ignored exposure_preview_with_reduced_buffer_limits   # Fit exposure vs export on the host GPU
cargo deny check licenses bans sources
npm run tauri -- build          # optimized app → target/release/bundle/
scripts/models/install_models.sh [--runtime] cc.rawtonic.qa   # AI models from the private pack (gh), see docs/MODELS.md
APP_FIXTURES=/path/to/private-fixtures cargo test -p rawtonic-app --test fixture_render --locked
npm run core:test               # core crates only: catalog, naming, ingest, fs, metadata, fileops
cargo test -p rawtonic-catalog --test session <name>   # single core test
```

Gotcha: workspace `default-members` excludes `src-tauri`, `rawtonic-denoise`, `rawtonic-faces`, `rawtonic-segment`, `rawtonic-superres`, `rawtonic-onnx` and `third_party/rawler`, so plain `cargo test`/`cargo build` only cover the other core and engine crates (incl. `rawtonic-gpu`) and the CLI. Use `--workspace` or `-p rawtonic-app` for the desktop crate. Native SDK prerequisites (Xcode CLT / Ubuntu webkit2gtk etc.) are listed in README. The `fixture_render` harness prints SKIP without `APP_FIXTURES`; that is not a pass. `check.sh` runs Rust tests with cargo-nextest when installed (fixture_render excluded in `.config/nextest.toml`, run by cargo test with doc tests); always build with `--workspace`, since `-p` subsets resolve other features and rebuild dependencies. Advisories: merges fail on vulnerabilities/unsound crates, unmaintained ones are kept out by `[patch.crates-io]` copies in `vendor/` (remove each when upstream fixes it; never an ignore entry) — details in `docs/DEVELOPMENT.md` and ADR 0005. CLI (`cargo build -p rawtonic-cli`, `./target/debug/rawtonic …`, export byte-identical to the app): `docs/DEVELOPMENT.md`.

CI (`ci.yml`): a new Linux job belongs in `verify`'s `needs` and its job count. The artefact jobs split the gate by chart (`scripts/artefact_gate.sh I/N`, N = the matrix size); without an argument the script runs everything. Only `test` and `lint` save Rust caches, and only on main (the repository's caches sit near GitHub's 10 GB limit).

## GPU

For GPU submission and tile-size benchmarks, start the device through the app or CLI, or use `GpuContext::headless()`. The preview equivalence tests’ `context()` creates its own device without timestamp queries and bypasses the adapter’s short-submission policy. Their render timings cannot measure the cost of those production settings.

Metal compiles our shaders in relaxed math (macOS 15+, `vendor/wgpu-hal/RAWTONIC_PATCH.md` part 3): Apple documents that it preserves NaN and infinity (reassociation stays allowed); on an M4 Pro `0 / 0` stayed NaN and `clamp`/`max` returned the bound for it, but an `x != x` test can still be removed and `tanh` of a large argument is NaN, so clamp such arguments instead of testing for NaN.

Per-pixel code in `shader.wgsl`: a `var` array indexed in a loop, a constant table passed to a function by value and a `sin`/`cos` series recomputed per call together cost about 6 ms of a 27 ms preview frame on an M4 Pro (SLIDECOST1); index the constant table directly and compute shared terms once. Such a rewrite can change rounding: Metal regroups products and fuses multiply-adds in the old form, so compare full-size 16-bit exports with main, each build with its own tone measures, on Metal and on Vulkan before calling it neutral: SLIDECOST1 was identical on Metal and a few codes of 65,535 apart in under 0.01 % of the values on an RTX 3080.

GPU startup guard updates lock the persistent file beside `gpu-start.json` and atomically replace the JSON. Keep shader waits outside the lock, then compare the saved state under the lock before clearing Vulkan's exclusion.

Under a compile limit (`device_start::compile_limit`: AMD on Windows with Vulkan; `RAWTONIC_GPU_COMPILE_CONCURRENCY=1` forces it) nothing may compile an export variant of its own: pictures, exports and the tone proxy's probes all render with display variants. A new render that stores measures from `main` needs its store in `display_variant_ir::with_probe_output` and a `probe_variant`, otherwise it fails there with `GPU_EXPORT_TOO_COMPLEX` or makes the preview wait for a cold compile (GUARDCAP1, beta.5). Work nobody waits for yet (measures of neighbour photos) first asks `tone_measures_need_no_compile`, and a background measurement waits for its variant without holding the processor (`wait_for_probe_variant`). `probes_need_no_variant_over_the_ceiling` checks the sizes without a GPU; `probe_variant::tone_sliders_render_under_a_compile_limit` renders them.

The preview tests' shared device helpers apply the app's driver-specific shader compile limit. The limit is process-wide, so tests that reset a temporary compile limit must preserve the driver's limit.

For Fit readback validation use `WGPU_VALIDATION=1 cargo test --workspace --locked --test fit_readback -- --ignored`. The integration test builds the GPU library with production texture usages. Unit tests alone can hide missing copy permissions because `float_texture` adds `COPY_SRC` under `cfg(test)`.

Run `cargo test --workspace --locked --lib preview_recovery -- --include-ignored --nocapture` to inject black blocks into the specialised native preview and thumbnail on a GPU. At 100% the drag and settled region use their own counters for recovery while scopes still measure the whole photo. The paired Fit timings end at scope receipt. The native frame can already be visible when its asynchronous counters request a retry. Check the working texture and export bytes separately.

The full ignored GPU suite includes the manual `relight_real_photo_and_timing` probe. Set `RELIGHT_PHOTO` to a test image and `RELIGHT_OUT` to a fresh scratch folder containing its `depth16.png`. The probe writes images there. The exposure test above needs no fixtures. It caps wgpu buffer limits only, so repeat it on the affected GPU to check driver behaviour.

For native preview analytics, run the ignored `scope_reduction_matches_cpu` test separately from `gpu_processing::preview_tests`. It compares GPU counters and the retained pixel snapshot with CPU results in every output space. Set `RAWTONIC_SCOPE_BENCH=1` for paired timings. Worker handoff time and completion latency are separate measurements (docs/benchmark-results/perf3-scopes-2026-12-15/REPORT.md).

## Preview

On a return from a native region to Fit, check for a second `preview_job` with a null sequence after `color_noise_view_build`. This is a background Fit correction. A pan or a zoom from the webview carries a sequence. Compare the first Fit pixels with the settled image before zoom and the last pixels after return. A settled native region builds the Fit view's colour noise input ahead (`want_ahead_of_fit`): expect `color_noise_view_build` while at 100 % and no such second job after the return. A memory release before a shader compile keeps these small inputs and drops only the kept upload.

For 100% preview checks, compare the device-pixel width of the displayed crop with the crop in image pixels before applying preview quality settings. For a native region, `wgpu_preview` reports the whole photo dimensions. Check the actual upload in `gpu_resources` and the output area in `display_region`. Pan beyond the margin and check the new region after `viewSettled`. Join `display_frame_bound` and `display_present` by frame number and verify sharpness on a backing-pixel capture. Presentation logs measure submission to the window server only.

On macOS the native display draws click zooms itself: the webview sends the end placement once with `zoom`, and any later placement stops the motion. Its own frames then only move the overlays. Code that moves the photograph on screen calls `gpu_submit::display_moved()`, so render threads keep their GPU queue short meanwhile. Work submitted while the display is locked uses `gpu_submit::submit_at_once`, never `submit`, which may wait. Judge smoothness by screen recordings or the drawables' presented times: `display_present` logs the hand-over and showed even frames while the screen stood still.

Geometry, lens, crop and retouching controls make a new preview base, on a drag for every frame. A cache of anything measured on the photo must not measure again for each base before the frame shows: the tone proxy (`cached_tone_proxy` in `src-tauri/src/editor_preview.rs`) takes the measures of the base before for the drag. A settled frame of the native display's requested pass (Fit, 100 %) takes them too and has the new base measured in the background. A settled frame without that refresh (Linux, `useWgpuRenderer` off, the region shown first between Fit and 100 %) still measures before it shows. Whose measures may stand in is decided by `ToneProxyPhoto` (path, load, decode, negative), never by the recipe key alone. The first frames after a photo switch take exact measures only: `tone_measures.rs` keeps those of 64 photos (key: file stamp, decoder settings, preparation, pixel sample, recipe state) in memory, writes them beside the previews (`.cache/previews/<name>.tone.json`, valid only for the same app file and GPU, so every build measures anew: count that in when comparing two builds) and measures the filmstrip neighbours ahead (`tone_measures::ask`) with the adjustments of their first frame (`first_frame_tone_source`); what changes that frame's adjustments or base must change both, or the measurement ahead is never found (check `preview_adjustments` in the profiling log after a step). When timing sliders, include one of these controls: the tone sliders keep their base and do not show such a cost.

## Tone and wide blurs

The photo gate exercises the wide colour grid through Dehaze and Clarity with Dehaze. Check Glow separately on full-size images. The grid starts at radius 64 (short side above 1701 px). `wide_colour_grid_matches_export` covers cached preview changes and `clarity_version_4_windows_match_whole_renders` checks windows with unaligned origins.

For lowered Highlights, compare against Highlights 0 at the same Exposure. The shader reads exposed pixels but derives `hl_v3_shift` from the decode before Exposure. The CLI's `--decode-measures` can isolate that difference on fixed pixels. Compare within its preview path and check both clipping kinds and series stability (docs/benchmark-results/hlfix1-2026-12-15/REPORT.md).

The tone sliders place their tables by `camera_raw_black()`, which from tone version 9 follows a quarter of raised Exposure like the base tone's black. Highlights' anchors and Whites use `camera_raw_black_one_to_one()` instead, and so does a pixel's Shadows/Blacks gain while its Shadows is raised (`raised_shadows_black`, set by every tone stage). A change to either black moves every slider that reads it, so run the artefact gate and `tone_sliders_keep_tones_in_order_at_every_step` (tone versions 4 to 7 react first).

## Rendering

**Rendering:** native wgpu presents *under a transparent webview*. Develop pixels never cross IPC — only renderer commands and small thumbnails do. Do not replace rendering with CSS/canvas filters or fabricated previews. The display path uses specialized shader variants (compiled lazily, general shader as fallback); CPU-readback exports of `renderVersion` 5 recipes use the variant specialized for the recipe's features; older recipes use the general shader, or for recipes without sharpening, highlights and noise reduction a specialized export variant (deterministic, but up to one code from the general shader in about 0.001 % of pixels on Metal, measured 2026-10-20; with relaxed math up to 1 code in 8-bit and 2 in 16-bit output in at most 0.1 % of values, BUG46E). Exports must stay deterministic (the same build renders the same recipe byte-identically). Until 1.0, saved edits are not kept pixel-compatible (user decision 2026-12-11): an intended pixel change passes the photo gate and is blessed there, and it replaces the old behaviour instead of adding a version key that keeps the old path; the release notes of the next beta say in one sentence that older edits may look slightly different. From 1.0 on, pixel changes to saved edits need a process version. Several recipes of one photo render with one main pass (`DEFER_OUTPUT`) and a small `encode_deferred` pass per recipe, byte-identical to each recipe's own render on Metal (`one_render_for_several_outputs_matches_their_own_renders`). Before merging any change that can alter rendered pixels, run the real-photo gate `scripts/photo-gate.sh` (frozen Camera Raw references, per-window budgets; needs `RAWTONIC_PHOTO_GATE_REFS`, SKIP is not a pass; docs/DEVELOPMENT.md "Photo gate") and bless an intended change with `--bless`. Changes to the pipeline are validated with the GPU equivalence tests in `crates/gpu/src/gpu_processing_tests.rs` (`cargo test -p rawtonic-gpu -- --ignored gpu_processing::preview_tests`) and full-res export comparisons against the previous commit: byte-identical unless the change is meant to alter pixels, in which case the photo gate measures it.

## Library and metadata

Session root browsing and its folder count share `session_root_exclusion` in `src-tauri/src/file_management/folders.rs`. Resolve the configured and former Output paths once per scan with `Library::output_exclusion`, which shares its matching rule with `Library::in_output_folder`. If the library cannot open, browsing still works and uses the default Output exclusion.

EXIF display values come from `kamadak-exif` as English text; translate only known values in the UI and preserve unknown values. EXIF labels cover named kamadak-exif tags and the additional keys from the RAW metadata fallback. Keep this coverage in every locale when the decoder adds names. Camera compatibility notes live in `tetherCameras.json` and need matching UI translations.
