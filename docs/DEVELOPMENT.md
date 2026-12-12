# Development guide

For the photography workflow and feature overview, start with the [README](../README.md).

## Run the desktop app

Prerequisites: Node.js 24+, Rust 1.98.1 (`rustup` honors `rust-toolchain.toml`), Python 3 for license generation, and the native Tauri SDK. macOS needs Xcode command-line tools and CMake (libjpeg-turbo is built from source; `brew install cmake`, optionally `nasm`).

Windows source builds need the MSVC Rust toolchain, Visual Studio 2022 Build Tools with the C++ desktop workload and Windows SDK, CMake, and WebView2. Make Python 3 available through `py -3` or `python`; `npm run licenses` finds it without relying on the Microsoft Store's `python3` alias. The directory-symlink tests require Windows Developer Mode or an elevated test shell; the app itself does not require elevation.

On Ubuntu 24.04:

```sh
sudo apt-get install build-essential pkg-config libwebkit2gtk-4.1-dev libgtk-3-dev libssl-dev librsvg2-dev patchelf libxdo-dev cmake nasm
```

On Arch Linux / CachyOS (`xdotool` provides libxdo):

```sh
sudo pacman -S --needed base-devel pkgconf webkit2gtk-4.1 gtk3 openssl librsvg xdotool cmake nasm patchelf
```

Linux x86_64 builds require NASM for libjpeg-turbo's SIMD code. If dependencies were built before installing NASM, run `cargo clean -p turbojpeg-sys` once before rebuilding; installing NASM alone does not invalidate the cached CMake build.

```sh
source "$HOME/.cargo/env"  # if cargo is not already on PATH
npm ci
npm start
```

`npm run dev` alone serves the UI; it cannot decode or render photographs without the Tauri process. The first native build downloads dependencies and takes several minutes. Core editing needs no account, cloud service or AI runtime. Coding-agent tools that create worktrees copy the gitignored folders listed in `.worktreeinclude` (`node_modules`, `target`) into each new worktree, so its first build starts warm.

## Command line

The standalone CLI can manage sessions and export photographs without opening the desktop app:

```sh
cargo build -p rawtonic-cli
./target/debug/rawtonic create /path/Job --name Job
./target/debug/rawtonic ingest /path/Job /card/DSC0001.ARW --template '{job}_{seq:4}.{ext|lower}' --backup /backup/Job
./target/debug/rawtonic name /card/DCIM/100CANON/*.CR3 --template '{yyyy}{mm}{dd}_{camera}_{orig_num}.{ext}'
./target/debug/rawtonic list /path/Job
./target/debug/rawtonic inspect /path/Job
./target/debug/rawtonic rate /path/Job ASSET_UUID 5
./target/debug/rawtonic flag /path/Job ASSET_UUID 1
./target/debug/rawtonic sync /path/Job
./target/debug/rawtonic bench --iterations 1000
```

Ingest names each copy from the source's own metadata, read from its header only (no decode; plain reads, never a memory map of a card). Tokens (`rawtonic_naming::TOKENS`; older templates keep working, tokens are only added):

- Capture date and time: `{yyyy}` `{yy}` `{mm}` (month) `{month}` `{mon}` `{dd}` `{doy}` `{weekday}` `{hh}` `{MM}` (minute) `{ss}` `{subsec}` `{tz}` `{date}` (`2026-10-01`) `{time}` (`14-37-08`). The date comes, best first, from EXIF DateTimeOriginal (with SubSecTimeOriginal/OffsetTimeOriginal; for maker formats as the RAW decoder reads their embedded EXIF, and a CRW's CIFF time stamp), DateTimeDigitized, the EXIF file date (IFD0 DateTime), the file's modification time, and only without any of these the import time. The import dialog's example shows which one was used.
- Original file: `{orig}` `{orig_base}` `{orig_num}` (the digits the name ends with) `{folder}` (the card folder) `{ext}`; counter `{seq}` / `{seq:N}` `{seq_start}`; `{job}` / `{session}`.
- Camera and exposure: `{camera}` (make and model, the make not repeated) `{make}` `{model}` `{serial}` `{lens}` `{iso}` `{focal}` `{aperture}` `{shutter}` (`1-250`, `0.3s`, `2s`).
- Metadata: `{rating}` `{color}` `{title}` from an XMP sidecar on the card, `{creator}` `{copyright}` from it or else EXIF Artist/Copyright.

A token without a value renders empty; unknown tokens and transforms fail. A name that does not end in the source's extension (any case) gets it appended, so `{date}_{orig_base}` still makes `2026-10-01_DSC0042.ARW`. Transforms: `|upper`, `|lower`, `|pad:N`, `|stars` (a number as that many ★, at most five, none for 0: `{rating|stars}`). A source's XMP sidecar (`NAME.EXT.xmp`, else `NAME.xmp`; for a JPEG, HEIF or other developed image only when no other file shares its name, as in a RAW+JPEG pair the sidecar is the RAW's) is copied, verified and never replacing a file, beside the copy as `<new name>.xmp` (and beside the backup), and the library adopts its rating, label, keywords and IPTC fields when it registers the photograph. `rawtonic name SOURCES --template T` shows the names an ingest would give, read-only.

### Full-resolution export

```sh
./target/debug/rawtonic export /path/Job/Capture/photo.ARW --output /path/Job/Output/photo.jpg --quality 100 --lensfun-db /path/to/lensfun_db
./target/debug/rawtonic export /path/Job/Capture --output /path/Job/Output --format tiff --tiff-bit-depth 16 --lensfun-db /path/to/lensfun_db
```

The CLI needs the app's `lensfun_db` folder: pass `--lensfun-db`, set `RAWTONIC_LENSFUN_DB`, or place it beside the binary. It reads saved library edits or `.rrdata` sidecars. For catalog photographs added with Add Folder, it searches the app’s recent libraries in `cc.rawtonic.editor/settings.json` under the platform’s app-data folder (macOS: `~/Library/Application Support`; Linux: `$XDG_DATA_HOME` or `~/.local/share`; Windows: `%APPDATA%`). `--catalog /path/to/library` selects a library explicitly and bypasses that registry. The selected library supplies saved edits, metadata, corrected capture times, and the sticky generated-content marking (even if an external editor stripped the file’s XMP), including photos outside its folder. If several known libraries manage a file, export stops and asks for `--catalog` rather than choosing different edits silently; offline recent libraries are skipped, and unreadable present libraries fail clearly. A session containing the photo is also checked. Loose photos still use their sidecars. `--keep-metadata` retains all metadata. Without it, creator, copyright and usage terms remain; creator contacts (including postal address) are omitted unless `--keep-creator-contact` is explicitly given (also supported by the desktop headless exporter, ADR 0018); `--color-space srgb|display-p3|adobe-rgb|prophoto` picks the output colour space; `--adjustments` accepts renderer JSON. Existing output files are kept: a folder export numbers its new files (`_1`), a single output file is refused, and failures return a nonzero exit status. `--on-conflict skip` leaves out photos whose file exists (decided before anything is decoded; no GPU is opened when all are skipped); `--on-conflict replace-if-changed --export-records FILE` replaces only the photo's own previous export recorded in FILE (an SQLite file, created when missing; every written file is recorded there when it is given) and only when its inputs (recipe, metadata, corrected capture time, source file fingerprint, LUT file, settings, format, app version from `src-tauri/Cargo.toml`); the source must still match its planned fingerprint when the replacement renders changed, otherwise it skips; any other file is kept as keep-both does. `--on-conflict ask` is refused: only the desktop Export form asks. The JSON summary lists `written`, `skipped` (with the reason), `replaced`, `keptBoth` and `failed`. Use `rawtonic export --help` for all options.

Summary of the CLI surface (moved from AGENTS.md): `cargo build -p rawtonic-cli` then `./target/debug/rawtonic {create,ingest,name,add,list,search,facts,inspect,rate,flag,sync,sync-folder,checksums,adopt-xmp,bench,search-bench,decode,export,fingerprint}`. `rawtonic search LIB '{"field":"iso","op":"ge","value":3200}'` prints the paths a library search rule matches (the rule JSON smart albums store, ADR 0014); `rawtonic facts LIB` reads the capture facts of photographs not read yet; `rawtonic search-bench --photos 50000` times the search, value lists and smart album counts on a synthetic library in a temporary folder (catalog only, no IPC or rendering). `rawtonic fingerprint DIR --out baseline.json` / `--check baseline.json` records decode facts per RAW (keyed by content hash) and diffs them after decoder changes (docs/testing/README.md). `rawtonic export SRC --output OUT.tif [--adjustments recipe.json] [--keep-metadata] [--color-space display-p3|adobe-rgb|prophoto] [--models DIR] [--face-retouch '{"blemishes":60,"evenSkin":50}'] [--super-resolution] [--negative color|bw]` (or a folder: `rawtonic export DIR --output OUTDIR --format tiff`) renders without Tauri, byte-identical to the app's export (a folder's photos up to four at once, in the app's export workers, `rawtonic_export::workers`): it reads each photo's recipe (session database, else `.rrdata`) and exports virtual copies, like the app's headless export (`rawtonic-app export <src> --output <dst> --format jpeg|tiff ...`, see README). Sky and Subject selections a never-opened photo holds without their bitmap (a Lightroom or Capture One import, pasted settings) are computed with the Sky and Subject models in `--models`, on the backend the app uses there (the Core ML program the app assembled on macOS, else the ONNX model), as the app's export does; without them that photo fails. `--super-resolution` enlarges each photo 2× with the Super Resolution model in `--models` (the Core ML program the app assembled on macOS, else the ONNX model) before any resize and output sharpening, as the app's export option; `--super-resolution-quality fast` runs its Fast quality (one pass per tile instead of the four-rotation average; needs the Fast files the app installed), `full` (the default) the average. `--face-retouch` finds the faces with the face models in `--models` (ONNX Runtime from `ORT_DYLIB_PATH`) and renders that retouch, as the Retouch tab would. `--negative color|bw` converts every photo from a film negative in sensor-linear camera-RGB transmission as the Negative tool's Auto does (film base beside the recipe's crop, the crop as the frame; prints what it found on stderr). `--provenance-identity DIR [--provenance-author]` signs a provenance manifest (C2PA) into each JPEG, PNG, TIFF, WebP, AVIF or JPEG XL with the signing identity in DIR (`signing-identity.json`; the app keeps its own in its data folder's `provenance/`), as the Export panel's Provenance option; other formats fail. It needs the app's `lensfun_db` folder: beside the binary, `$RAWTONIC_LENSFUN_DB` or `--lensfun-db`.

#### Windows QA build

A portable `qa-control` build for driving Rawtonic on Windows through the loopback QA channel (`docs/testing/qa-control.md`) comes from CI, not from a local build: the workflow `Windows QA build` (`.github/workflows/windows-qa.yml`, `workflow_dispatch` only; it is separate from the release workflow and a tag push never starts it).

```sh
gh workflow run windows-qa.yml --ref <branch>
gh workflow run windows-qa.yml --ref <branch> -f profiling=true   # + performance-profiling: timing records for drag measurements
gh run list --workflow windows-qa.yml --limit 1          # run id
gh run download <run-id> -n windows-qa-portable -D qa-win
```

The artifact `windows-qa-portable` (kept 3 days, private) holds `RawtonicQA-portable.zip`: `rawtonic-app.exe` built with `--features qa-control` and `VITE_RAWTONIC_QA=1`, identifier `cc.rawtonic.qa` (productName `Rawtonic QA`, so settings and logs sit in their own folders, never the user's), `resources\`, `lensfun_db\` and two PowerShell helpers: `qa_control.ps1` (the QA client, no Python needed; `Wait-QaState` for waits over 30 s) and `qa_click.ps1` (real mouse clicks, UI Automation) and `objclick.ps1` (an Object click or box beside an eight-photo export through `ai.object_click`, with markers, the app log's memory lines, a memory CSV and the JPEG hashes; its header says what state it expects). Start it with `$env:RAWTONIC_QA_PORT=7991; Start-Process .\rawtonic-app.exe 'C:\path\photo.srw'` and talk to it from the same machine (the channel listens on 127.0.0.1 only). Native input and window capture exist only on macOS; on Windows use `ui.click`/`ui.type`/`ui.key` and the helpers. The build is unsigned and unscanned and never a release download.

`RAWTONIC_WINDOW_TRACE=1` (Windows, any build) writes the main window's size and state messages to `app.log` as lines starting `window trace:` — the limits answered for `WM_GETMINMAXINFO`, position and size changes, the maximize button's area, presses and toggles, the `WM_GETTITLEBARINFOEX` answer, minimum-size changes — for finding out on someone's machine why the window does not maximize or lands off the screen (G76/WUX11).

#### Render-input snapshots (QA)

`rawtonic export PHOTO --output OUT.tif --adjustments recipe.json --render-inputs inputs.json` also writes, on the export's own code path and without changing it, every input the export's GPU render consumes: the decode options and SHA-256 of the decoded and retouched source pixels, the geometry (warp parameters, crop window, which path ran the transform, the CPU-transformed pixels where they exist), each mask bitmap, the uniform blocks (`AllAdjustments`, each mask's), the render flags and the `Arc` resources (point-curve table, Relight surface and patterns, LUT), the output size, precision and colour space. Plain JSON with sorted keys and no paths, refused for folders and existing files (`crates/export/src/render_inputs.rs`). Refactors compare snapshots as an early warning below the byte-identical export comparison, never instead of it. `crates/export/tests/render_inputs_coverage.rs` changes every value of the editor's new-edit recipe (`crates/engine/tests/fixtures/new-edit-recipe.raw.json`, kept equal to `initialAdjustmentsFor(true)` by `src/contracts/rustContract.test.ts`) and checks the snapshot sees it, or that a list in the test says why not.

The desktop binary also supports headless export with its packaged resources:

```sh
npm run tauri -- build --debug --bundles app
'./target/debug/bundle/macos/Rawtonic.app/Contents/MacOS/rawtonic-app' export /path/Job/Capture/photo.ARW --output /path/Job/Output/photo.jpg --format jpeg --quality 100
```

Both binaries accept `--super-resolution-quality full|fast` to turn on 2× Super Resolution for an export. `--super-resolution` selects Full when no quality is given.

```sh
rawtonic-app export photo.png --output enlarged.png --format png --super-resolution-quality fast
rawtonic export photo.png --output enlarged.png --format png --super-resolution-quality fast --models /path/to/models --lensfun-db /path/to/lensfun_db
```

The desktop binary fetches any missing Super Resolution model files through the same model pack as the Export dialog. The standalone `rawtonic` uses the installed app's model folder by default, or `--models DIR` / `RAWTONIC_MODELS`. If a required model is missing, it exits with status 1. To install the models, tick **Super Resolution** in the Export dialog and wait for the download, or run `scripts/models/install_models.sh` from the checkout and use the resulting models folder.

`--recipes recipes.json` exports with several recipes at once, as ticked recipes in the export dialog (each photo is developed once for all of them): a JSON array of `{"format": "jpg", "settings": {…}}`, `settings` in the shape of a queued export's settings (`jpegQuality`, `resize`, `tiffBitDepth`, `colorSpace`, `keepMetadata`, `stripGps`, `filenameTemplate`, `subfolder`, …); `--output` is then the folder the recipes' subfolders go into. Built with `--features performance-profiling`, the run logs `[PERF_STAGE]` records with their thread and end time for batch-export profiles (notes: parity-gaps/G43).

With `rawtonic-app export --recipes`, each recipe supplies its own export settings, including `"superResolution": true` and `"superResolutionQuality": "fast"`. The quality defaults to Full if omitted. Keep these fields in the export recipe's `settings` object.

The desktop binary's `--on-conflict keep-both|skip|replace-if-changed` sets the conflict policy for a headless export, including a single explicit output file. The default is `keep-both`. `ask` and unknown policies are rejected. With `--recipes`, each recipe's `settings.existingFiles` supplies its policy (`keepBoth`, `skip` or `replaceIfChanged`), even if `--on-conflict` also appears on the command line. A recipe that omits `existingFiles` uses Keep both.

`rawtonic-app --warm-gpu-cache` compiles the pipelines a start compiles ahead (the RAW default display variant 17, the variants after it, the general pipelines, the detail pass) into the app's pipeline cache file and exits, without a window: the device starts as the app's (Preferences backend, fallback, same cache folder), it stops after 120 s at the latest, logs to `gpu-warmup.log` beside `app.log` and exits 0 when the file is filled or the backend keeps no pipeline cache (Metal, DX12, GL: it only creates the device), else 1. It leaves out what the start guard leaves out and never writes the guard's flag or state (nor does a headless export). No installer runs it (G76); the first start with a window compiles the same pipelines and shows "Preparing graphics for this computer" in the activity centre while the first one compiles. `RAWTONIC_GPU_COMPILE_CONCURRENCY=N` caps how many shader compiles run at once (0: no cap; default: one on AMD's Windows Vulkan driver, `device_start::compile_limit`, none elsewhere). QA hooks for the backend fallback: `RAWTONIC_GPU_FAIL_BACKENDS=vulkan` (a comma list as `WGPU_BACKEND`) makes device creation fail on those backends; the log then names each failure and the backend that started (`GPU started on dx12 after: …`), and when none starts the window shows the reason.

Relative paths refer to the folder the command was run in: for the AppImage the folder it was started from (the AppImage runtime's `$OWD`, or `$PWD` with `--appimage-extract-and-run`; its AppRun changes into the read-only mount), for the plain binary and the binary inside the macOS bundle the working directory. `open -a Rawtonic --args …` starts in `/`, so pass absolute paths there. For plain exports on Unix (without `--recipes`), an output-folder permissions/read-only-filesystem check fails before rendering if the folder is not writable.

## Project and catalog files, transfer and recovery

A project contains `session.json`, `session.sqlite`, `Capture/`, `Selects/`, `Output/`, `Trash/`, `masks/` and `.cache/`. A new catalog uses `catalog.json`, `catalog.sqlite` and `Photos/`. Existing manifests keep their capture-folder name. SQLite is authoritative for metadata, primary edit history and registered virtual-copy states; sidecars remain an editor compatibility layer.

Catalog ingest defaults to verified copies under `Photos/YYYY/YYYY-MM-DD/`, using EXIF capture date (then digitized/image date, then file modification time). An explicitly selected folder keeps its exact destination. **Add where they are** is optional for disk sources and keeps external references. Albums are virtual collections and do not move files.

The library menu offers **Create portable copy**, **Create full backup** and **Restore backup**. Copy/backup flushes pending editor saves and takes a consistent SQLite snapshot including committed WAL edits. It gathers all registered originals, sidecars, albums, metadata, full primary history, virtual copies, embedded masks, and file dependencies named by `lutPath`, `cameraProfile` or `raster_path`. External originals are collected under `Photos/Imported/<asset-id>/`; dependencies are stored in `resources/<SHA-256>/` and recipe paths are made relative. This works for both projects and catalogs. Generated previews/caches are omitted and rebuilt. Machine-specific queued tasks and filesystem undo operations are not replayed in the copy.

Each copy is created in a temporary sibling folder, checked for database integrity and verified with SHA-256, then published without overwriting an existing destination. Missing/changed originals, unsupported symlinks, failures and cancellation abort publication. An edit resource that is already missing (a LUT deleted after an old undo step, a preset or even the current recipe used it) cannot be copied and does not abort: its reference is kept unchanged, and `rawtonic-copy.json` counts such files (`missing_resources`, `missing_current_resources` for those current edits use), which the dialog reports. A resource that is there but cannot be read still aborts. `rawtonic-copy.json` records hashes. Full backups get timestamped folder names; they are independent full snapshots, not incremental backups. Restore verifies the snapshot before opening any database and writes a new working folder; the backup is not migrated or modified. Keep backup folders unchanged and use Restore to work from them.

Managed original paths and collected resources resolve relative to the current library folder. Close Rawtonic before manually moving a working library; move the entire folder, including SQLite WAL files if present, sidecars and support folders. A library with external originals/resources needs **Create portable copy** to gather those dependencies. Independently edited copies do not synchronize. Use a compatible Rawtonic version; cross-platform rendering parity and every inherited mask format are not yet certified.

Derived `filename.ext.rrdata` files bridge the inherited editor. Standard metadata and the Rawtonic recipe are also written to `filename.xmp`. Preserve both until the engine migration is complete.

Ingest copies through temporary files, verifies source and destination with SHA-256, and publishes without overwriting. An optional second destination receives a verified backup. Cancellation removes unfinished temporary copies; completed copies remain. If registration or the primary copy fails after a backup succeeds, the result retains the successful paths. Card files are never removed.

Rename, move and trash operations now use an undo journal. In a session, deleted photographs go to its `Trash/` folder; Library Undo restores supported operations when the original location is still available.

An **XMP pending** count means library edits are saved but sidecar synchronization needs attention. External changes are not silently replaced. With the editor closed, explicitly adopt external metadata while retaining the Rawtonic develop recipe, then synchronize:

```sh
./target/debug/rawtonic adopt-xmp /path/Job ASSET_UUID
./target/debug/rawtonic sync /path/Job
```

RAW/JPEG files sharing a sidecar stem require pair-ownership resolution and are refused. The conflict-resolution UI and full interoperability certification remain open. Session/catalog conversion is not implemented. Catalogs already support external originals, adding or copying photographs, albums, metadata, edits, volume tracking and relinking missing files. Offline RAW editing uses previously generated Standard or 1:1 preview proxies; without a cached proxy the original must be available. This is implemented in `preview_proxy.rs` and `image_loader.rs`, rather than through the catalog's reserved `smart-previews/` directory. Full verified transfer/backup/restore is implemented and tested with moved mixed libraries, edit history, virtual copies and resources. Catalog mode is functional, not feature-complete; automatic/incremental backups and project/catalog conversion remain open.

## Build and verify

The Quality gates workflow runs `windows-app` on pushes to main and on pull requests into main that change a Cargo manifest, `Cargo.lock`, `src-tauri/`, the workflow itself or the Rust toolchain pin. It runs `cargo check -p rawtonic-app --locked --all-targets` on Windows Server 2025. Selecting the desktop crate directly checks the features it gets in its own build, since other workspace members can enable extra features. The job compiles the app and its test targets without running tests or creating a bundle. The separate `windows-core` job runs core and engine tests on main and on demand.

When a changed `Cargo.lock` package depends on `windows` before or after the change, `scripts/check.sh` prints a warning pointing to `windows-app`. To run just that job on a pushed branch, use `gh workflow run ci.yml --ref <branch> -f windows_app_only=true`.

```sh
cargo fmt --all --check
cargo clippy --workspace --all-targets --locked -- -D warnings
cargo test --workspace --locked
cargo deny check licenses bans sources
cargo deny check advisories
cargo shear                     # unused dependencies (cargo install --locked cargo-shear); an unused dependency that must stay goes into [package.metadata.cargo-shear] ignored, with the reason
npm run typecheck
npm test
npm run build
npm run tauri -- build
```

Accessibility: `src/a11y/*.a11y.test.tsx` (part of `npm test`) render Library, the Develop workspace and each Develop tool tab, Import, Export and every Preferences category in jsdom and run axe-core (MPL-2.0, dev dependency only, not shipped; listed in the THIRD_PARTY_NOTICES inventory) over them (`src/utils/axeAudit.testSupport.ts`). A test fails on any violation not on that view's allow-list; each allow-list entry names its reason. Colour contrast is not checked there (jsdom has no layout and the tests load no stylesheet). `A11Y_REPORT=<new dir> npx vitest run src/a11y` writes every violation, allowed or not, as JSON per view and does not fail on them; it refuses to replace a report an earlier run left in that directory.

The advisory check passes without waivers (2026-11-17); a few unmaintained transitive crates are replaced through patched copies in `vendor/` (`[patch.crates-io]` in the workspace Cargo.toml: `vendor/paste` → pastey; `vendor/glib-macros`, `vendor/gtk3-macros` without proc-macro-error; `vendor/tauri-plugin-single-instance` on zbus 6 without zvariant/zbus_names; ADR 0005). Dates use jiff, never chrono (unmaintained, RUSTSEC-2026-0543): chrono stays in `Cargo.lock` only as an optional dependency of `serde_with` that no build enables (`cargo tree --workspace --all-features --target all -i chrono` prints nothing); the behaviour chrono had (strftime spellings, local time at daylight-saving changes) is pinned by tests named in ADR 0005. Remove each patch when its upstream releases the fix; new advisories need the same treatment, not an ignore entry. Gates: merges fail on vulnerabilities and unsound crates (`cargo deny check -W unmaintained advisories` in `scripts/check.sh` and CI), unmaintained crates only warn there; `.github/workflows/advisories.yml` runs the full check after each merge and weekly, and releases need it green (`npm run package:mac` and the AppImage workflow run it). See [ADR 0005](decisions/0005-dependency-remediation.md) for the policy and remediation history. Rust tests run with cargo-nextest when it is installed, else with `cargo test`; the step line names the runner (`rust: tests (nextest 0.9.104)`). Build hosts (Mac mini, Linux PC; the Lenovo runs no cargo) install the version CI pins (`.github/workflows/ci.yml`, compatible with the pinned toolchain 1.98.1): `cargo install --locked cargo-nextest --version 0.9.104`. Before a merge, `scripts/check.sh` runs every gate locally; CI (`.github/workflows/ci.yml`) repeats them on Linux after each merge into main, except shellcheck, and with nextest on the Windows core job and `cargo test` elsewhere. A user-facing change (`src/`, `src-tauri/src/`, `crates/*/src/`, `src-tauri/resources/` without the licence copies, `src-tauri/tauri.conf.json`) must add or update `changelog.d/<ticket>.md` on the branch, or a commit message must have the line `Changelog: none` (`scripts/changelog_gate.py`, which compares `$(git merge-base origin/main HEAD)..HEAD` and passes on main).

Write the fragment with a `### Highlights`, `### Fixes`, `### Changes to existing edits` or `### Known gaps` heading followed by Markdown bullets. Indent continuation lines. Use a unique ticket name to avoid conflicts with other branches. Existing entries under `## Unreleased` stay in place until the release bump collects them together with the fragments.

With `--brief`, frontend checks (including UI shots), Rust checks and script/relay checks run in parallel. Cargo commands run in one group and inherit `CARGO_BUILD_JOBS` and the caller's host build lock.

The UI shots step (about 10 minutes) runs only when the change against the merge base of origin/main (never `$CHECK_BASE`, working tree included) touches the interface: `src/`, `public/`, `index.html`, `ui-shots.html`, CSS, Vite/Tailwind/tsconfig files, `package.json`, `package-lock.json`, `scripts/ui-shots/` (`scripts/ui_scope.py`, tested by `scripts/tests/test_ui_scope.py`). Otherwise `check.sh` prints `SKIP frontend: UI shots — no UI files changed vs origin/main`; the pass stamp `ship.sh` reads is still written, because the skip rule only fires when no UI file differs from main. `RAWTONIC_UI_SHOTS=1 scripts/check.sh` forces the run; CI (`CI` set) and an unknown base always run it.

The weekly dependency report is the second job of the same workflow (`report`): Mondays 05:17 UTC and on demand (Actions → Dependency advisories → Run workflow), never after a merge. It writes one Markdown report into the single open issue titled "Weekly dependency report" (label `dependencies`, updated in place; earlier runs fold into details sections) and the run summary. `scripts/dependency_report.mjs` runs exactly four checks and prints only what they answer: `npm audit --omit=dev` (a finding in shipped code fails the run), `npm audit` (dev-tree findings are listed only), `npm outdated` (current/wanted/latest, majors marked; a non-zero exit with no output, or an `{"error": …}` answer, is "could not check", never "nothing behind"), a plain `cargo update --dry-run` (each crate "update possible" or "available, held back", with cargo's own reason when it gives one, e.g. `requires Rust …`; the dry run gives no other reason, so the report infers none), and `rust-toolchain.toml` against the latest stable. A check that could not run (an audit or outdated answer that is no answer, a cargo dry run that failed, no Rust stable release read) is listed under "Could not check" and fails the run. Nothing updates itself: no PR, no push, no lockfile change — every item becomes a task whose change goes through `scripts/ship.sh` with its review. Run it locally with `node scripts/dependency_report.mjs --out report.md` (`--issue-body previous.md` builds the issue body; the tests are `node --test scripts/dependency_report.test.mjs`, part of `scripts/check.sh`).

`scripts/ship.sh` ships a branch from its clean worktree in one step: the full check (skipped when `check.sh --brief` already passed on that HEAD with a clean tree), the second-model review (`scripts/review.sh`: Codex reviews `origin/main..HEAD` read-only against `scripts/review/prompt.md` and must approve that exact HEAD; the verdict and findings go into the pull request; `--no-review REASON` skips it with the reason in the PR; needs `codex` installed and logged in on the machine; model `gpt-6.2-sol` at reasoning effort `high` on every host, overridable with `RAWTONIC_REVIEW_MODEL` / `RAWTONIC_REVIEW_EFFORT`; a change shipped by Codex (detected from `CODEX_THREAD_ID`, Claude Code from `CLAUDECODE`; `--author codex|claude|human` overrides) is reviewed by Claude instead — `claude -p` with only Read/Grep/Glob, no settings or MCP servers, model `claude-opus-5-5`, `RAWTONIC_CLAUDE_REVIEW_MODEL` — and the PR names reviewer and author; `scripts/review.sh --default claude|codex` switches the reviewer for the whole clone when Codex's limit runs short, marking Claude's reviews of Claude's changes as same-model), push, pull request, local `merge --no-ff` into the main checkout, push of main, deletion of the remote branch. The worktree and its local branch are removed only when ship.sh is called from outside that worktree. When the caller's working directory is inside it, the caller runs in an agent worktree (`ORCA_WORKTREE_ID`, set by Orca; workers of Grandcentral run in `<parent of repo>/.gc-worktrees/<id>` on branch `gc/<id>` and are covered by the working-directory rule) or `--keep-worktree` is given, both stay: an agent running there would otherwise lose its working directory before it can send its final report, and a checked-out branch cannot be deleted. The last output line names the outcome and, for a kept worktree, the command that removes it and the branch later:

```text
ship: merged PR #95 as 1a2b3c4 (https://github.com/…/pull/95); merge attempts: 1; worktree kept at /path/wt (running in an agent worktree); remove it later with: git -C '/path/main' worktree remove '/path/wt' && git -C '/path/main' branch -d 'feature'
```

Other outcomes: `ship: opened PR #N (…); not merged (--no-merge)`, `ship: dry run OK; …` (`--dry-run` checks the preconditions and prints the plan without pushing, opening, merging or deleting anything) and `ship: FAILED during <step> (exit N); merge attempts: N` with a non-zero exit code. When `origin/main` moves before the push (rejected as "fetch first" or "non-fast-forward"), the merge and its check are retried under the merge lock, up to three attempts; after the third the run fails with "origin/main kept moving; gave up after 3 merge attempts" before the FAILED line. Only an open pull request of the branch is reused (a merged one of the same branch name gets a new pull request). The merge holds a lock in the clone (`rawtonic-ship.lock` in the common git directory), so ships from its worktrees take turns on the shared main checkout; it stops when that checkout has commits that are not on `origin/main`, and undoes its local merge when the push of main is refused. Once main is pushed, a failed clean-up step only warns. `scripts/ship_test.sh` (part of `check.sh`) tests these paths against a throwaway repository with a local bare origin and a stubbed `gh`; `check.sh` also runs `shellcheck` on the scripts when it is installed.

### Compiler cache (build hosts with many worktrees)

A host that builds many fresh worktrees can opt in to [sccache](https://github.com/mozilla/sccache): install the pinned version (`RAWTONIC_SCCACHE_VERSION` in `scripts/sccache_env.sh`, now 0.20.1; on macOS `brew install sccache && brew pin sccache`) and set `RAWTONIC_SCCACHE=1` in the environment every build shell gets. `scripts/check.sh` then sources `scripts/sccache_env.sh`, which sets `RUSTC_WRAPPER=sccache`, `CARGO_INCREMENTAL=0`, `SCCACHE_BASEDIRS` to every worktree of the clone (so workspace crates hit across worktrees with different paths), `SCCACHE_CACHE_SIZE=15G` and `SCCACHE_IDLE_TIMEOUT=120` unless set. A local sccache cache supports only one server, and its basedirs are fixed when it starts, so all checkouts share the one server; a worktree created after it started misses on its own workspace crates (dependencies still hit) until the server has been idle for two minutes and the next build restarts it. The helper never stops a server, since another build may be using it. For plain cargo commands run `. scripts/sccache_env.sh` first. Without the opt-in, with another sccache version, another `RUSTC_WRAPPER` or no reachable server, it prints a note, undoes what an earlier sourcing in the same shell set, and the build stays plain cargo. The target dir is not shared: parallel builds would lock each other. Turning the wrapper on or off keeps a target dir valid; switching `CARGO_INCREMENTAL` rebuilds the workspace crates.

Measured on the Mac mini (M4 Pro, 6 jobs, fresh worktree of b233c5d57 without a copied target, 2026-12-04): `cargo build --workspace` 244 s plain, 208 s with an empty cache, **123 s** with a warm cache from another worktree path (98 % hits; 158 s and 73 % Rust hits without `SCCACHE_BASEDIRS`); `check.sh --brief` after it 500 s plain, **385 s** warm. The cache held 1.4 GB after both; the target dir stays 15–16 GB. Not cached: linked crates (bins, tests, proc-macros, build scripts, the app's cdylib) and the link steps. Tests that read `env!("CARGO_MANIFEST_DIR")` are linked binaries, so cached rlibs never carry another checkout's path into a test; debug info of a cached crate names the checkout that built it first.

### UI shots

The dialog and panel states listed in `src/uiShots/states.ts` are rendered to a PNG and checked by machine before a merge (task UISH1: clipped texts, a toolbar wrapping, half-English messages had reached main and were found only by testers). The real React app runs in headless Chromium (Playwright) on the Vite dev server with a mocked Tauri backend (`src/uiShots/`): `mockIpc.ts` answers every command from a table (a command without an answer returns `null` and is listed in `window.__uiShots.unmocked`), `defaultHandlers.ts` and `mockData.ts` give an open 48-photo session or catalog, `states.ts` lists the states and how a person reaches each one (a click, an app command of the menu bar, else the store the control sets). The native display under the Develop canvas is not part of a shot; WebKit (macOS, Linux) and WebView2 (Windows) differ from Chromium in text metrics and form controls, so a shot shows layout, not pixel-exact typography.

```sh
npm run ui:shots -- [--out DIR] [--only ID,GROUP] [--lang en,de] [--size 1440x900,1013x607] [--jobs N|auto]
npm run ui:shots -- --selftest          # a page with one defect of each kind: the checks must find all
npm run ui:shots -- --update-baseline   # record the open findings (see below)
npx playwright-core install chromium-headless-shell   # once, when no Chromium is installed
```

Output (default a new `$TMPDIR/rawtonic-ui-shots-<time>`; `--out` must name a folder that does not exist or is empty): `<state>.<lang>.<W>x<H>.png`, `index.html` (a gallery with each shot's findings: open it and look at every picture), `result.json`. Default sizes are 1440×900 and the narrowest supported window, 1013×607 CSS px; languages en and de. A full run (about 75 states × 4) takes 9–10 minutes; `check.sh` runs the self-test and the narrow size in both languages and needs the browser (a missing one fails the step). CI (Linux) runs the self-test and every state in English with `--no-gate`: a state that crashes or cannot be reached fails there, the layout findings are gated by `check.sh` only (the baseline is made on macOS, whose fonts differ).

`--jobs auto` (default) runs as many pages at once as there are free cores (cores minus the one-minute load, 1–4). `--jobs auto` is a heuristic. A state is waited for by progress, not by a fixed time (the state's own set-up waits in `src/uiShots/ctx.ts` too, 4 s without progress, 60 s at most): it fails after 20 s without a sign of life of the page (finished request, mocked backend call, DOM growth) or at once when an error boundary shows; a state that only timed out gets one more try alone. `--throttle N` slows the page's CPU N times (for testing the waiting logic).

Not covered: dialogs that start from a native file or folder picker (Open, Import from Lightroom, Synchronize Folder), the Develop canvas and its overlays (native display), tool popovers and menus other than the session menu and the photo context menu, Tether with a camera, and the states of long-running jobs (export, import, preview build).

Checks per shot (`src/uiShots/checks.ts`; elements behind a modal, menu or other layer are left out):
- `viewport-overflow`: a control or text outside the window that no scrolling container explains, or the page scrolling sideways;
- `container-overflow`: text or a control sticking out of its parent; `text-clipped`: text cut off by `overflow: hidden` without an ellipsis (or ellipsized without a `title` to read the rest);
- `overlap`: two controls of one layer that cover each other; `tiny-target`: a control under 24 × 24 px (WCAG 2.2 AA 2.5.8; a checkbox counts with its label; a link inside a sentence is exempt) whose 24 px circle, centred on it, meets another control of its layer or the 24 px circle of another small one (WCAG's spacing exception: a compact control with room around it passes; a popover or toast is not crowded by what lies under it);
- `focus-ring`: Tab through the first six controls of the state: each must show an outline or ring (or sit in a field whose `:focus-within` outline shows it);
- `untranslated` (German): a visible text equal to the English text of a string the German file translates, or English words with no key (loan words the German file spells alike are known).

A failure is a finding that is not in `scripts/ui-shots/baseline.json`, or a state that could not be reached. The baseline holds the findings that were open when the gate was added (`note: "open"`; one entry per `check|element`, whatever the state, size and language): a fixed defect is deleted from it, a new one is fixed or, with the reason in the `note`, recorded. A state that needs a new mock answer shows up as UNREACHABLE; add the answer in `defaultHandlers.ts` rather than skipping the state. A new dialog or panel gets its state in `states.ts` in the same change; text a state injects itself (not interface text) goes into the state's `fixtures` so the translation check skips it.

### Moves between drives (manual on macOS)

The copy-move tests of `rawtonic-fileops` (ADR 0016) run on two file systems where the machine has a second one at `/dev/shm` (Linux, CI). On macOS, attach disk images (no root needed) and name a folder on one:

```sh
hdiutil create -size 512m -fs "MS-DOS FAT32" -volname FAT -layout GPTSPUD fat.dmg   # also -fs APFS, -fs ExFAT
hdiutil attach -nobrowse -mountpoint /path/mnt/fat fat.dmg
RAWTONIC_TEST_OTHER_VOLUME=/path/mnt/fat cargo test -p rawtonic-fileops --locked --lib copy_move -- --test-threads=1   # serially on FAT/exFAT images
RAWTONIC_TEST_EXFAT_DIR=/path/mnt/exfat cargo test -p rawtonic-fileops --locked --lib exfat
RAWTONIC_TEST_TRASH_DIR=/path/mnt/fat cargo test -p rawtonic-app --locked --lib platform_trash_round_trip -- --ignored
hdiutil detach /path/mnt/fat
```

On Linux the system Trash (trash 5.4.0, patched in `vendor/trash` to move only by rename, never copy + delete) is tested on real second file systems by `scripts/test-linux-trash-drives.sh [--btrfs DIR]`: it mounts tmpfs drives in a private user and mount namespace (no root; needs util-linux `unshare --map-auto` and an `/etc/subuid` range) — one whose top folder the user cannot write, so it has no own Trash, one whose own Trash works, and the home Trash — and runs the ignored `file_operations::tests::foreign_drive` tests as an ordinary user there; `--btrfs DIR` adds a btrfs subvolume below a scratch folder on btrfs (a second file system on the home Trash's mount). It prints SKIP (exit 2, not a pass) where namespaces are not available.

### GPU tests (manual)

The renderer's GPU tests need a GPU adapter, so they are `#[ignore]`d: CI always runs the artefact gate with software Vulkan. Of the ignored tests, `scripts/check.sh` runs only that gate (on macOS, or where `RAWTONIC_GPU_TESTS=1`). Run them by hand on a machine with a GPU before merging any change to the shaders (`crates/gpu/src/shaders/`), the GPU pipeline or the tone, colour and look code they render:

```sh
cargo test -p rawtonic-gpu --locked -- --ignored gpu_processing::preview_tests
```

They check that the display shader variants, the fallback variant and the CPU-readback export path give the same pixels, and properties of the renderer such as tone order (`camera_raw_shadow_gains_stay_smooth_down_to_black`). A run takes a few minutes; `post_idle_partial_frame_probe` alone runs for over a minute.

Many layers: `many_layer_frame_probe` times one preview job stage by stage as the editor runs it (IPC JSON parse, reading the layers, mask cache, adjustments, GPU frame) for a slider move on the first and the last layer and a live brush stroke on the top layer, on a real RAW at a 2304 px preview. `RAWTONIC_M6_RAW` names the RAW, `RAWTONIC_M6_RECIPES` comma-separated layer recipes (`{"masks": [...]}`), `RAWTONIC_M6_REFS=1` sends brush strokes by reference as the editor does for slider moves, `RAWTONIC_M6_EXPORT_MASKS=1` times each layer's full-resolution mask instead:

```sh
RAWTONIC_M6_RAW=/path/photo.NEF RAWTONIC_M6_RECIPES=/path/32-layers.json RAWTONIC_M6_REFS=1 \
  cargo test -p rawtonic-gpu --release --lib --locked many_layer_frame_probe -- --ignored --nocapture
```

#### Artefact gate

`artefact_gate` (`crates/gpu/src/artefact_gate_tests.rs`, task ARTG1) renders generated charts through the export path with a new RAW edit's recipe and each local operator at strong but ordinary settings (every Basic and Presence slider at ±50 and ±100, Exposure ±2, Sharpening and noise reduction raised, Defringe on generated fringes, the common combinations, two mask layers, and each part of the defaults alone), and fails on visible local artefacts a whole-frame ΔE misses: halos, rims and inner outlines at edges (in focus, soft and defocused), coloured outlines, blotches and mottle in noisy areas, texture lost to noise reduction, banding and turn-overs in smooth gradients, hue shifts of flat saturated patches and of warm light on its way to white, and single-pixel speckle in near-clipped raw flats. Four charts are Bayer DNGs (`rawdecode::fingerprint::synthetic::mosaic_dng`, white-level clipping and as-shot white balance) developed by the CLI's own decode (`BaseImageOptions::default().for_recipe`, `load_base_image_measured`), so demosaicing and highlight reconstruction are covered there; a `raw decode` row measures such a decode against its scene. The thresholds are provisional regression limits from just-noticeable-difference and quantization estimates (no viewing test yet; the ARTG1 report gives the basis). Known failures are a ratchet per measured place (`crates/gpu/tests/data/artefact_gate_known.tsv`: task or finding that fixes it, row, chart, metric, place, recorded value): such a place may not get worse (slack: 5 % plus a tenth of the metric's limit, for other GPUs; one host repeats bit for bit), every other place keeps the normal limit, and the test asks you to drop a line once it passes — a fix updates the file in the same change. `scripts/check.sh` runs it after the Rust tests on hosts with a native GPU (2–4 min on an M5 Pro; skipped locally if the diff against `origin/main` changes no engine, decode, GPU, shader or rendering dependency inputs). `custom_white_balance_is_smooth_at_low_kelvin` (same file, no GPU, runs with the normal tests and on CI) checks a custom white balance of 2000–3000 K × Tint −60…+60 on four cameras' calibrations, with its own ratchet (`crates/gpu/tests/data/artefact_gate_wb_known.tsv`; `WB_GRID_PRINT=1` prints the current failures as its lines):

```sh
cargo test -p rawtonic-gpu --locked --lib -- --ignored artefact_gate
ARTEFACT_GATE_OUT=gate.json ARTEFACT_GATE_ROWS="highlights -100" ARTEFACT_GATE_DUMP=profiles/ \
  cargo test -p rawtonic-gpu --locked --lib -- --ignored artefact_gate::artefact_gate --nocapture
```

`ARTEFACT_GATE_OUT` writes every cell (row, chart, metric, value, limit, where) as JSON, `ARTEFACT_GATE_ROWS` limits the run to rows whose names contain one of the comma-separated words, and `ARTEFACT_GATE_DUMP` writes the step charts' column profiles (CIELAB, edit and reference) as CSV for looking at a cell. The pipeline has no CPU reference, so there is no CPU subset; the metrics themselves are tested without a GPU (`rim_metric_is_zero_for_clean_steps_and_finds_rims` and its neighbours run with the normal tests). Demosaicing and highlight reconstruction are covered only on the two Bayer (RGGB) DNG charts with one made-up camera; lateral CA, X-Trans and other sensor layouts are not covered.

Compare full-resolution exports of the changed build against the previous commit as well (`rawtonic export` on copies of public sample RAWs, byte for byte): edits the change should not touch must stay identical.

#### Photo gate (real photos, before merging any image change)

`scripts/photo-gate.sh` (task PGATE1) renders a frozen set of real photographs with the checkout's release CLI and compares each with frozen Camera Raw 18.7 renders of the same file at the same slider values, window by window, against the blessed baseline. It catches what synthetic charts miss: a change that moves skin, foliage or a sunset sky away from the reference in one corner of one photo. **Run it before merging any change that can alter rendered pixels** (engine, decode, GPU, colour, recipe versions); CI cannot run it (no references, no GPU).

- **Set** (`scripts/photo-gate/set.tsv`, `edits.tsv`): 90 validation photos, one per camera model (raw.pixls.us, CC0, fetched by SHA-256 into the reference folder on first use), stratified by Camera Raw's L* p90 (low/mid/high key) and scene tags (light, saturated, backlit, sunset, bright, foliage, detail, dark, high ISO, phone, X-Trans), and the photos where visual audits found defects; 8 edits each (7 for c140, whose Exposure +2 / Highlights −100 Camera Raw reference is broken and was dropped, PGATE2) (default; Exposure +2 with Highlights −100; Shadows +100 with Blacks +30; Clarity +50 with Dehaze +50; Texture +50 with Sharpening 80; custom white balance at Camera Raw's As Shot ±2000 K; Vibrance +60), plus seven single sliders (below). Every render starts from the editor's new-edit recipe without a lens mode, as the app saves a never-edited photo, so it gets the lens correction a never-edited RAW's export, import and thumbnails get: the camera's own lens data, else a Lensfun profile only for a Canon EOS R CR3/DNG whose EXIF lens name matches one Lensfun lens exactly or for the fixed lens of a compact Camera Raw corrects by default (Nikon COOLPIX NEF/NRW unless Auto distortion control was Off, PowerShot CR2s from lens-data layout 3 on) by its camera mount (`embedded_lens::lensfun_default`, `logic.gate_recipe`; Camera Raw's references are lens-corrected too, GATELENS1). Develop starts a never-edited photo on the same default (DEVLENS1). Holdout batches (`hold1`…) of photos never used for tuning or audits are scored **once**, at a release (`--holdout --release vX.Y.Z`, logged in `holdout-log.tsv`), then retired; the holdout verdict covers the default renders (median dE00 and parity share against the validation baseline), its edits are reported without a budget.
- **References** live outside git: `RAWTONIC_PHOTO_GATE_REFS` names a folder with `refs/<id>/<edit>.png` (16-bit sRGB, checked against `edits.tsv`'s SHA-256), `raws/`, the render cache `renders/<CLI hash>/`, `baselines/` and `runs/`. Without it the script prints SKIP (exit 2), which is not a pass. The first run makes a Python venv (3.11–3.13, numpy, OpenCV) in the folder.
- **Measures** per photo × edit (CIEDE2000): median, mean dE00 of every window of 1/16 of the long edge (overlapping by half), and of Camera Raw's highlights (L* ≥ 90) and shadows (L* ≤ 10) alone; clipping disagreement; the edit's effect along Camera Raw's own change from its default (1 = as strong). Ours is registered to Camera Raw once per baseline (affine, cubic and a smooth residual field; geometry only), so a change is measured on the same pixels as its baseline. Whether a change moved geometry (our two renders of the photo, residual field of 48 px tiles; more than 0.5 px = register again) is judged on structured pixels only (gradient of luminance blurred 1.5 px ≥ 0.01, grown by 2 px) and over tiles that hold structure; a frame with structure in less than 2 % of its tiles is not judged (warning, the baseline's registration is kept) — noise on black read a moon on black as a 0.59 px shift. A moved render is registered again from the baseline's registration composed with the geometry between our two renders (GATEREG1: a similarity from SIFT matches with RANSAC, then the smooth residual field), so an intended framing or distortion change lands on the same Camera Raw pixels as its baseline; a fresh registration to Camera Raw fits the border differently and read LENSK1F's reframing as 12 edge spots. The composition is used only when the similarity moves a frame corner by at least 1 px (measured, not a bound: renders of the same geometry with a strong tone change fitted at most 0.25 px from identity on the val photos' Exposure +2, where the cutoff was chosen, and 0.12 px on the held-out chk photos' Exposure +2 and custom white balances), leaves at most 0.5 px between the two renders afterwards and still matches Camera Raw's structure as well as the gate requires of any registration; otherwise the render is registered to Camera Raw on its own, and the warning names which way it went. After a move both renders are measured on the reference pixels both cover, so a tighter crop does not make border windows look worse. Windows where Camera Raw's colour sits on the sRGB boundary are marked *reference clipped*. Edits are also measured on the **change measure** (GATED1): dE00 between Lab(our edit) − Lab(our default) + Lab(Camera Raw's default) and Lab(Camera Raw's edit), i.e. our slider's change against Camera Raw's, so a per-camera error of our neutral render does not turn a right edit red; where either edit render touches the sRGB boundary the absolute distance is kept (clipped white carries no default offset).
- **Fails** (exit 1) when any window gets more than 2 dE00 further from Camera Raw than in the baseline (reference-clipped windows only warn), a connected area of 100 reference pixels or more moves at least 5 dE00 further from Camera Raw (on dE00 maps smoothed by 1.5 px, so a small local artefact a window mean hides still fails; 25–99 px warn), the extra clipping of a photo × edit (pixels ours clips and Camera Raw's does not; shadows and highlights) grows by more than 0.5 percentage points (clipping less than Camera Raw is only a note: a change that brings an out-of-gamut colour back inside sRGB is not a regression), an edit's median effect falls below 0.8 (an edit already below may lose at most 0.05), a render fails, or a stratum has fewer than 3 scored photos. The default render is judged on its absolute distance; for an edit a window, spot or photo median counts as worse only by the smaller of its move on the change measure and on the absolute measure (worse in both: the slider's effect and the photo moved away from Camera Raw), and an edit also fails when its photo median gets more than 1 dE00 worse on both. Either measure alone misleads: the absolute one charges the edit for the base image (C162D), the change one charges an unchanged edit for a changed default where the edit compresses tones or colours (SONYWB1's c203, SHC2's h2_office208). The price: an edit that gets too strong or too weak in a way that happens to cancel the neutral render's error (photo closer to Camera Raw, effect further) passes; the base error itself stays visible on `def`, and the effect ratio still guards an edit's overall strength. Calibration on past render sets (accepted blesses green, TONEC1 v29 and SHC1's unbounded form red): notes `benchmark-results/gated1-2026-12-11`. The report keeps the old absolute numbers of edits in a section of their own (information, not judged). The report (`runs/<time>-val-<commit>/report.md`) ranks the worst windows and spots (worse and better) with crops (this change | baseline | Camera Raw), per-edit medians, signed L* errors per 10-L* band and Camera Raw parity counts (median ≤ 2, every window ≤ 5, clipping ≤ 0.5 %).
- **Tone and local tools** (MESS1, 2026-12-11; numbers in the maintainer notes `benchmark-results/mess1-2026-12-11`). *Single sliders:* beside the 8 combined edits every validation photo has Exposure +2, Highlights −100, Shadows +100, Blacks +30, Clarity +50, Dehaze +50 and Texture +50 alone, so a tone change is judged on the slider it touches. Their Camera Raw references come from later batches (Camera Raw 19.0, SHRR's 18.7 for Shadows); each edit names in `edits.tsv` (`cr_base`) the default render of its own batch (`bases.tsv`, `refs/<id>/<name>.png`), and its change and effect are measured from that default, never from another version's. *Clipping by kind:* highlight clipping is split per pixel into neutral (all three channels at white) and partial (one or two: a colour cast); a photo × edit fails when either kind where Camera Raw has not that kind grows by more than 0.5 percentage points (the total rule above stays; a shift from white to a colour cast keeps the total). *Halo90:* at the strongest 5 % edges of Camera Raw's default render, the 90th percentile of |change 4–8 px beside the edge − change 16–24 px| on both flat sides, for our edit's change and for Camera Raw's; a photo × edit fails when ours grows by more than 0.5 L\* and ends more than 0.25 L\* above Camera Raw's, an edit when its median excess over Camera Raw grows by more than 0.15 L\*. *Portrait family:* a private high-ISO portrait (dark sweater before a bright room, SHC1; RAW, Camera Raw renders and their manifest `refs/portrait/portrait.tsv` only in the reference folder, never in git) is rendered at Shadows 0/+50/+100 and Exposure +2 / Shadows +100 and fails when the dark band beside the sleeve grows by more than 0.3 L\*, the hair's or head's coarse contrast drops by more than 0.2, or the sleeve's or face's L\* moves 2 L\* further from Camera Raw's (`portrait.py`).
- **Check split `chk`** (fit guard, MESS1): 36 photos of camera models in no other split, from VAUD2's visual audit (Camera Raw 19.0, never used for a fit), 12 per key band, with the 8 combined edits and the 7 single sliders. Studies fit and choose on `val` only and never read `chk` numbers while choosing; a final candidate (any change with fitted constants) runs `scripts/photo-gate.sh --split chk` once before merging, with the same budgets against `baseline-chk.json`; every scored run is appended to `check-log.tsv` (commit it). A gain on `val` that `chk` does not show is overfitting. Bless both splits for an intended change (`--bless`, then `--split chk --bless`). Renders of the same CLI are hard-linked between render sets instead of rendered again.
- **Bless** a change that is meant to alter renders (`--bless` on the clean branch; commit `scripts/photo-gate/baseline.json` with it and say in the PR what moved). If the report shows changes your branch did not make, an image change reached main after the last bless: compare your branch `--against` a checkout of its fork point to see your own share, and bless on the rebased branch. Another host first renders the baseline commit once (`--rebuild-baseline`). `--photos a,b` and `--against DIR` (another checkout, e.g. a branch's fork point) are comparisons, never a pass.

```sh
export RAWTONIC_PHOTO_GATE_REFS=/path/to/photo-gate-refs
scripts/photo-gate.sh                       # validation set: 20–40 min on an M4 Pro (720 renders; a re-run of the same build only measures)
scripts/photo-gate.sh --photos c017,c026    # quick look while working (PARTIAL)
scripts/photo-gate.sh --bless               # make this clean checkout the baseline
scripts/photo-gate.sh --check-set           # set integrity only (also in check.sh)
```

### Benchmarks (hot CPU paths)

Criterion benchmarks guard the CPU paths whose speed users feel; run them A/B against the base before shipping a change that could make any of them slower:

| Bench target | Package | Groups |
|---|---|---|
| `decode` | `rawtonic-rawdecode` | `raw_decode/{bayer,xtrans}/…` (file bytes in memory → oriented linear RGB, CPU demosaic), `demosaic/{bayer,xtrans}/…` (demosaic alone, X-Trans with its fine-grain smoothing) |
| `develop` | `rawtonic-engine` | `color_nr_v6/…`, `color_nr_v7/{pyramid,cpu_filter_6mp}` (the chroma pyramid every development builds; the whole CPU filter on a 6 MP centre), `lens/{edge_fringe_v2,edge_fringe_v3,edge_fringe_v4,lateral_ca_estimate_v2,lateral_ca_estimate_v3_versus}`, `mask/{brush_stroke_preview,auto_mask_v2_stroke_preview,refine_edge_10_preview,refine_edge_40_full}` (one whole stroke on a 1536 px preview with the brush cache emptied; Refine edge on a radial layer) |
| `encode` | `rawtonic-export` | `export_encode/{jpeg_q90,jpeg_q100,tiff_16bit}` (full-resolution sRGB encode with ICC profile), `output_sharpening_v1/{tiff16_full_r1.72,jpeg8_2048_r0.8}` (the UT print and web recipes' output sharpening) |

Inputs: public RAW files from raw.pixls.us (CC0: Nikon D7200 NEF, Canon EOS R10 CR3, Fujifilm X-T3 RAF), fetched outside the repository and checked by SHA-256 — never commit them. Without them every benchmark runs on a synthetic 6000 × 4000 stand-in (an uncompressed DNG, or the scene it is made from), and its id says `synthetic_…`, so results on fixtures and on stand-ins never mix. The develop and encode groups work on the developed NEF.

```sh
scripts/bench/fetch_fixtures.sh ~/bench-fixtures      # ~117 MB; prints the export line
export RAWTONIC_BENCH_FIXTURES=~/bench-fixtures
cargo bench -p rawtonic-engine --features test-support --bench develop -- color_nr   # one target, filtered
scripts/bench/ab.sh                                   # working tree vs origin/main, all targets
scripts/bench/ab.sh --base HEAD~1 --bench develop --filter mask --rounds 3
```

`scripts/bench/ab.sh` builds the bench targets of the base commit (in a temporary worktree) and of the working tree into the same target directory (path crates do not clobber each other; only the changed crates are rebuilt), then runs them alternately (base, head, head, base, … with `--rounds N` runs per side, default 2) and prints a table: median of each side (median of its runs' medians), change, noise band and verdict. The band is the larger of the spread between one side's runs and criterion's 95 % confidence interval of a run's median, at least 3 % (`--min-band`; an A/A run of the same binaries differed by up to 1.6 %); a change inside it says `noise`, outside it `faster` or `SLOWER`. `--fail-on-slower` exits 3 on any `SLOWER` row, and when no benchmark was measured on both sides (a filter that matches nothing); `scripts/check.sh --bench` runs exactly that against `origin/main` (or `$CHECK_BASE`) after the other gates. It is opt-in because a full A/B takes about 20 minutes on a 6-core Ryzen 5 3600X (one pass of all targets ~300 s), plus two release builds of about 2 minutes each. The table is kept in `target/bench-ab/ab.md` (and as JSON in `ab.json`), also after `check.sh --brief --bench`, which shows no output of a passing step.

How to read it: measure on an idle machine (the script prints the load average) and compare only runs from the same machine; a `SLOWER` row needs the cause found or the cost accepted and recorded, never a re-run until it passes. A benchmark added after the base shows as `only head`. Benchmark ids carry their input and version (`color_nr_v6`, `edge_fringe_v2`), so a new filter version gets its own entry beside the old one rather than replacing it. The benchmarks never register a GPU, so X-Trans decode and demosaic time the CPU path (the app demosaics X-Trans on the GPU when it has one). They are type-checked by `clippy --all-targets` in every check run; the `test-support` features they need (the synthetic DNG writer, emptying the brush cache) are not enabled in the app.

**Tethering** (ADR 0012): the app starts the helper `rawtonic-tether` from its own folder (`target/debug/` in development; `RAWTONIC_TETHER_HELPER` overrides the path). `cargo build --workspace` builds it without camera support; for a real camera build it with `cargo build -p rawtonic-tether --features gphoto2` (Homebrew's or the system's libgphoto2 through pkg-config, or `GPHOTO2_LIB_DIR`/`GPHOTO2_INCLUDE_DIR` for `target/gphoto2` from `scripts/tether/build_libgphoto2.sh`). Without a camera, `RAWTONIC_TETHER_MOCK='{}' npm start` starts the scripted mock camera (`crates/tether/src/mock.rs`: numbering restarts, body shots, late or lost files, busy, unplug, read-only settings). `rawtonic-tether probe --out DIR [--shots N] [--body-seconds S]` asks a real body what it does through the same helper process (settings, set ISO and back, app shots with their timings, AF, live view) and prints one JSON report; `rawtonic-tether version` checks that libgphoto2 finds its camera drivers.

[Fixture instructions](testing/README.md) describe `APP_FIXTURES`, GPU gating and golden comparisons. [Packaging](../packaging/README.md) records signing, Linux and tethering blockers. AI is optional; missing ONNX runtime produces an error, with an opt-in build path documented there.

### Import scan and tile measurements

Build the release tests with `cargo test -p rawtonic-app --release --lib --no-run`.
Run the ignored `times_import_scan` test with `INGEST_MEASURE=scan` and
`INGEST_PREVIEW_DIR` set to a folder of scratch copies under `DCIM`.
`times_import_grid` uses the same folder for tiles. `hashes_import_tiles`
compares the final JPEGs across builds, including fallbacks.

IMPD8 compared `dff2ddf35` and `527467fc8` on a Mac mini with a USB APFS
drive. Each of five runs per build started with zero resident file pages
after eviction. The median scan of 54 mixed RAWs went from 34.9 to 24.8 ms.
For 400 files it went from 225.9 to 141.5 ms. The two DNGs whose small TIFF
thumbnails moved to the range reader went from 10.39 and 16.97 MB of
resident file data to 0.26 MB each. The mean over all six DNGs went from
10.74 to 6.27 MB, including one that still needed the RAW fallback. All 54
final tile JPEGs matched by SHA-256. The timings cover Rust scan and tile
generation on this USB setup. The detailed test report is in the
maintainer notes at `docs/benchmark-results/impd8-2026-12-08/REPORT.md`.

### Releases

`scripts/release.sh VERSION` makes a release up to a draft prerelease: bump PR, signed macOS DMGs, Linux AppImage, Windows installer, every smoke, notes and checksums. Steps, configuration and the scripted GUI smoke: [RELEASING.md](RELEASING.md).

### Symbolizing a Windows crash report

A Windows release carries no symbols, so a crash report's backtrace names each frame by module and offset (`12: rawtonic-app.exe+0x1a2b3c`; frames whose function the build cannot name are never given a guessed export name). The Windows workflow builds with line tables into `rawtonic_app.pdb` (`CARGO_PROFILE_RELEASE_STRIP=none`, `CARGO_PROFILE_RELEASE_DEBUG=line-tables-only`; the code is the same), keeps the executable and the PDB as the `windows-symbols` artifact (not part of any download) and `scripts/release.sh` keeps a release's copy in the private repository `RAWTONIC_SYMBOLS_REPO` as release `symbols-vVERSION` ([RELEASING.md](RELEASING.md)). Symbols are no secret (the source is public, the paths are the runner's), they are only kept out of the downloads.

To resolve the frames of a report from version VERSION, take that release's symbols (the artifact of an unreleased build's run works the same) and pass the `rawtonic-app.exe` offsets, relative to the image base, to `llvm-symbolizer` (checked with LLVM 23 on macOS; it reads the PDB beside the executable and lists inlined frames):

```sh
gh release download symbols-vVERSION -R "$RAWTONIC_SYMBOLS_REPO" -D sym && (cd sym && unzip -o *-windows-symbols.zip)
llvm-symbolizer --obj=sym/rawtonic-app.exe --relative-address 0x1a2b3c 0x2b3c4d
```

`SYMBOLS.txt` names the version, commit and the executable's SHA-256, which must match the `rawtonic-app.exe` of the reporter's download. Frames in other modules (`amdvlk64.dll+0x…`, `nvoglv64.dll+0x…`) belong to the graphics driver: report them with the driver version the report names.

### macOS release signing (opt-in)

`RAWTONIC_BUNDLE_ONNX=1 npm run package:mac` still makes the existing ad-hoc app and DMG when no Apple credentials are set; Developer ID signing is **off by default** and only runs with the credentials below. There is no install script. Releases from 0.1.0-alpha.7 on are signed and notarized with the maintainer's credentials (Apple Silicon and the experimental Intel build: notarization accepted, `scripts/verify_macos_release.sh` and a quarantine check passed on the release DMGs); builds without credentials stay ad hoc and need the quarantine flag cleared.

To sign your own builds, enroll in the Apple Developer Program and create a **Developer ID Application** certificate (outside-the-App-Store distribution), using a CSR from Keychain Access. Install the certificate and its private key in the login keychain; `security find-identity -v -p codesigning` must show a valid identity. Set `APPLE_SIGNING_IDENTITY` to its complete `Developer ID Application: … (TEAMID)` name or its 40-hex SHA-1 hash, then use the same packaging command. If certificates share a name, use the hash shown by that command: ambiguous names fail before building. A hash must match exactly one valid Developer ID Application identity; the packager passes it unchanged to Tauri/codesign for local-keychain signing. The login keychain must be unlocked and codesign must have access to its private key. For CI instead, export that identity **with its private key** as a password-protected `.p12`, set `APPLE_CERTIFICATE` to its single-line base64 encoding and `APPLE_CERTIFICATE_PASSWORD` to its export password. The identity is inferred from the certificate; if also set, `APPLE_SIGNING_IDENTITY` must match its name or hash in the temporary keychain. For this certificate-import path, the packager resolves the hash to the full name required by Tauri, whose isolated keychain holds that one identity. The packager and Tauri use temporary keychains and clean them up; no identity is installed permanently.

For notarization, create an **App Store Connect team API key** with Developer access in Users and Access → Integrations. Record the issuer UUID (`APPLE_API_ISSUER`), key ID (`APPLE_API_KEY`), and download the private `.p8` key once; point `APPLE_API_KEY_PATH` to it outside the repository. Alternatively set all three of `APPLE_ID`, `APPLE_PASSWORD` (an **app-specific password**, never the account password), and `APPLE_TEAM_ID`. Choose one complete credential set; partial credentials fail before building. Keep certificates, passwords, `.p12`/`.p8` files and base64 values in a secret manager or CI secret store, never in the repository, shell history, PRs or build logs. Unset Apple variables for ad-hoc builds. See the [Tauri 2 signing instructions](https://v2.tauri.app/distribute/sign/macos/) for certificate and key creation.

The signed path builds first, then signs staged copies of native resources (ONNX Runtime under `Contents/Resources/resources/` and the libgphoto2 camera/port drivers). Tauri signs the helper (`rawtonic-tether`), app executable, libraries in `Contents/Frameworks`, app bundle and DMG with that same Developer ID, enabling the hardened runtime for executables. Source libraries remain unchanged so the ONNX download hash check continues to work. `DeveloperID.entitlements.plist` is intentionally empty: bundled code has our team signature, WebKit runs JavaScript in its own process, and the app needs no JIT, unsigned-memory, library-validation or sandbox exceptions. The ad-hoc build keeps its existing `Entitlements.plist` library-validation exception for the separately signed runtime. Adding native code must keep it covered by staging/framework/sidecar signing.

With notarization credentials, Tauri submits and staples the app, then the packager submits the signed DMG, waits for **Accepted**, and staples the DMG. A failure stops packaging; signing alone is not a distributable release. The final verification runs automatically after notarization and can be repeated explicitly:

```sh
scripts/verify_macos_release.sh \
  target/release/bundle/macos/Rawtonic.app \
  target/release/bundle/dmg/Rawtonic_<version>_aarch64.dmg
```

It checks strict deep app signatures, the DMG signature, Gatekeeper acceptance, and stapled tickets on both artifacts. Run it on the actual release artifacts without removing quarantine; also mount the DMG and smoke-test a copied app on a clean Mac (QA identifier/config for GUI tests). An ad-hoc result is expected to fail Gatekeeper and stapling. Never bypass those failures for a signed release. Signing control-flow tests run in `scripts/check.sh`; they do not prove Apple acceptance, Intel compatibility, camera access or AI operation under the signed runtime.

### Intel Macs (experimental)

`RAWTONIC_BUNDLE_ONNX=1 npm run package:mac:intel` builds a separate x86_64 app and `target/x86_64-apple-darwin/release/bundle/dmg/Rawtonic_<version>_x86_64.dmg`; on Apple Silicon it cross-compiles. It needs the Rust target for both toolchains the build uses: `rustup target add x86_64-apple-darwin` in the repository and `rustup +1.98 target add x86_64-apple-darwin` (`src-tauri/rust-toolchain.toml`). It is not a universal app: `npm run package:mac` still builds only the Apple Silicon app, unchanged. The Intel bundle holds the same parts, all x86_64: app, tether helper with libgphoto2/libltdl and the ImageCaptureCore port driver (cross-built by `RAWTONIC_TARGET=x86_64-apple-darwin scripts/tether/bundle_helper.sh`), and ONNX Runtime 1.23.2 (x86_64, pinned SHA-256 in `src-tauri/build.rs`). Both commands fail if any native file in the bundle is not of the requested architecture alone. The Developer ID path is the same with `--arch x86_64` (`python3 scripts/package_macos.py --arch x86_64`).

Checked on 2026-10-26 on Apple Silicon under Rosetta 2 (M5 Pro, macOS 27.0.1, Metal), with QA identifiers and scratch data only:

- The DMG with a quarantine flag mounts and verifies, and the copied app inherits the flag. Gatekeeper rejects it, as it rejects every ad-hoc build, and a quarantined copy stays blocked at launch. After `xattr -cr` it runs, `codesign --verify --deep --strict` passes, and its headless export is byte-identical to the build tree's. `rawtonic-tether version` reports libgphoto2 2.5.34 with 2467 camera models.
- A QA-identifier build installed from its quarantined DMG starts, shows the library and renders a RAW in Develop. It ran a Subject mask (Core ML), a depth-range mask and an object mask (both through the bundled x86_64 ONNX Runtime, CPU) and exported JPEG and 16-bit TIFF from the export dialog. Originals were unchanged.
- Headless exports of seven public CC0 RAWs (Canon, Fujifilm X-Trans, Nikon, Olympus, Panasonic, Pentax, Sony) × three recipes × JPEG q100 + 16-bit TIFF, x86_64 against arm64 on the same GPU: 36 of 42 files byte-identical. The six Fujifilm X-Trans files differ: TIFF in 0.04 % of pixels (max 323/65535, p99 of the differing pixels ≈ 20), JPEG in 0.004 % (max 6/255). All Bayer files are identical. Cause not investigated; X-Trans takes its own demosaic path.
- The same GUI edit (exposure plus three AI masks) made in each architecture's QA app: the masks are not bit-identical (Core ML subject max 5/255 in 0.13 % of pixels, IoU 0.99995; ONNX depth and object max 1/255), and the exports differ accordingly (16-bit TIFF max 1/65535 in 0.03 % of pixels, JPEG max 7/255 in 0.13 %). Exporting one saved edit with both builds gives identical JPEGs and 16-bit TIFFs that differ in one pixel by 1/65535.
- Developer ID (2026-10-26, 0.1.0-alpha.7): the Intel app and DMG are signed and notarized like the Apple Silicon ones (notarization accepted, tickets stapled, `scripts/verify_macos_release.sh` passes). With a browser-style quarantine flag on the DMG and on the copied app, Gatekeeper accepts both as notarized Developer ID software, and the quarantined app's headless exports under Rosetta match the Apple Silicon build's (Bayer RAWs byte-identical, the Fujifilm X-Trans file differs as above).

**Not qualified:** real Intel Macs: their CPUs, Intel/AMD GPUs and their Metal drivers (everything above ran on Apple's GPU through Rosetta); performance on Intel hardware (Rosetta timings say nothing about it); macOS 13–14 on Intel; tethering with a real camera on the Intel build. Treat the Intel DMG as experimental until it has run on Intel hardware.

## Architecture and implementation

[Architecture](ARCHITECTURE.md) · [Recipe schema](RECIPE_SCHEMA.md) · [AI models](MODELS.md) · [Contributing](../CONTRIBUTING.md)

To skip the one-time frontend formatting commit in blame, run
`git config blame.ignoreRevsFile .git-blame-ignore-revs`.
