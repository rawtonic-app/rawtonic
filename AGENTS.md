# AGENTS.md

Guidance for coding agents (Claude Code, OpenAI Codex and others) working in this repository. It is the single instruction file: `CLAUDE.md` only imports it, so edit this file, never a copy.

## Rules

- **One tool per job.** For every tool and system, take the *better* approach of the leading professional RAW editors — decided by measurement and use — not everything from all of them. Never per-editor modes or "editor A / editor B" switches. Importers may translate another editor's settings into that one tool. The goal is the best RAW development tool, not a clone.
- **The goal (user decision 2026-12-22).** Three workflows must be equal to or better than the better of the leading professional RAW editors, shown by measurement or a documented side-by-side use test: cull 1000 photos, develop a series smoothly, export reliably. Everything else, extreme slider values included, must be clean and without picture errors; where it is behind those editors, the gap is recorded with its evidence, and a tool with an open gap is never called finished. Where the leading editors disagree and measurement cannot say which is better, Camera Raw's behaviour is the reference; where we beat Camera Raw on its weak points (halos, clipping, fine dark detail), the better result wins (user decision 2026-12-11).
- Rust 2024 (toolchain pinned to 1.98.1 in `rust-toolchain.toml`), Node 24+. AGPL-3.0-or-later for original additions; the editor derives from RapidRAW (commit `a82251f`), so preserve upstream copyright/license notices on inherited code.
- Never alter originals implicitly. The user's RAW files must never be deleted or modified; QA uses separate working copies. Every file write must use the atomic/no-clobber helpers (`rawtonic-metadata`, `rawtonic-ingest`, catalog). Unsupported destructive operations must fail clearly rather than fall back to deletion or overwrite. Tethering frees a photo from a camera's USB transfer queue (not a card file) only after its verified commit to the library (on unless the user turns it off, ADR 0012); test tools follow the same rule and never delete downloaded shots.
- No false completion claims or fake benchmark results. A budget is only green with measured evidence; label what a measurement does and does not cover (e.g. IPC round trip ≠ pointer-to-photon).
- `APP_FIXTURES` / `RAWTONIC_RAW_FIXTURES` point to private RAW fixtures — never commit photographs, private paths, manifests, raw app logs, credentials or keys. Keep `refs/` gitignored. Commits use a noreply address; the pre-push hook `scripts/git-hooks/pre-push` refuses other addresses and gitleaks findings.
- Conventional commits at green milestones, without `Co-Authored-By` trailers (user decision 2026-10-20); run `scripts/check.sh` before merging into main. Do not publish or tag a production release while parity or benchmark gates are open. A beta is not a production release: it may ship with open parity gaps named as known gaps in its notes, while 1.0 needs every gate closed (user decision 2026-12-06).
- Maintainers may keep extra, private instructions in `CLAUDE.local.md` (gitignored). Every agent reads it at the start of a session when present and follows it (Claude Code loads it automatically; other agents open it themselves).

## Working with several agents

Several agents may work on this repository, one after another or in parallel. Shared state lives in git, never only in one agent's private memory or chat:

- **Start of a session:** `git fetch`, `git status -sb`, `git worktree list`; read the private handoff notes named in `CLAUDE.local.md` when present. Do not touch a worktree or branch with uncommitted changes you did not make — another agent may be working there.
- **One agent per worktree.** Each piece of work gets its own branch and worktree (e.g. `../rawtonic-wt/<name>`); agents meet through commits and merges, not half-finished files.
- **Before stopping or handing over:** commit (a `wip:` commit is fine on a branch) and push the branch, and write down state, next step and open problems where `CLAUDE.local.md` says, so the next agent can continue without this chat.
- **Knowledge:** lessons, pitfalls, measurement methods and user decisions go into the shared notes named in `CLAUDE.local.md` (or this file, if they are public and general), not into an agent-specific memory.
- **Second-model review.** A different model reviews every change before it is merged: `scripts/ship.sh` runs `scripts/review.sh` (Codex, read-only) and merges only on `approve` for that exact HEAD; the verdict goes into the PR. Fix blocking findings and ship again; `--no-review REASON` only when the reviewer is unavailable or the change is docs-only, with the reason in the PR. Workers review the committed change before handing it over. Review only at that point and after fixes to blockers, up to two rounds. No plan reviews by default and no extra intermediate review rounds — they use up the reviewer's usage limit; `scripts/review.sh --plan FILE` exists for when the user asks for a plan review. Simple, well-bounded jobs (small fixes, dead code, duplication, nits from the review tables; no measurement or parity work, no decisions with quality trade-offs) may be written by Codex (user decision 2026-10-20): `scripts/review.sh` detects the author from the agent that runs it (`CODEX_THREAD_ID` / `CLAUDECODE`; agents ship their own branches, `--author` overrides) and has Claude review Codex's changes (`claude -p`, read-only) instead of Codex; it refuses Codex reviewing Codex and Claude reviewing Claude. When Codex's usage limit runs short, `scripts/review.sh --default claude` switches every worktree of the clone to Claude reviews (for Claude's own changes a same-model review, marked in the PR); `--default codex` switches back. The review checks above all: special cases for one camera, file or test image instead of general solutions; parameters fitted to the evaluation set; changes spread over unrelated files or crates; version keys or compatibility layers that guard nothing; claims without measurements (criteria: `scripts/review/prompt.md`).
- **Enforcement** belongs in git hooks and `scripts/check.sh`, which every agent runs; agent-specific hooks or settings are only conveniences.

## Tests and merging (user decision 2026-12-22)

- **Every change:** the affected tests and those of dependent packages, a regression test for every bug fixed (or the PR says why there is none), the second-model review. Whenever file operations or what they depend on are touched, all safety tests run (`fs`, `fileops`, `ingest`, `catalog`, `metadata`, `tether`). An unknown dependency means the full run. The merge gate is the full `scripts/check.sh`; a change that cannot reach a rendered picture (`changed_scope.py`: `PIXELS=0`) may ship with `--selected` (`docs/DEVELOPMENT.md` "Selected checks").
- **Preview, GPU or slider code, in addition:** the GPU tests of the touched module, a render under the compile limit (`RAWTONIC_GPU_COMPILE_CONCURRENCY=1`), a byte comparison of exports and a short speed test in the app.
- **Intended pixel change:** the full photo gate before the merge, after the review and the speed test, so that a problem shows before the long run.
- **Night:** `nightly.yml` runs everything on main, and a maintainer's Mac runs the workspace tests on macOS (`scripts/macos_ci.sh`, posts the commit status `rawtonic/macos-ci`). A red night is repaired first the next day.
- **Red main:** nothing is merged or released while the newest finished CI run on main or the newest finished night is not green (cancelled is not green), or the newest macOS status is missing, failed or older than three days; `scripts/ship.sh` and `scripts/release.sh` refuse. Repairing main comes first; only the repair ships, with `--main-red REASON`.
- **Before a release:** the complete check of the final commit, always.
- **Little at once:** at most two tasks, at most one of them in the image pipeline. A task without a result after half a day gets a decision: finish, park or cut.

## Token budget (user decision 2026-10-28)

Spend tokens on the work, not on rediscovering or redoing it; none of these rules lowers the goal.

- **Decide before building.** A task that holds a product or design choice (data ownership, recipe or file semantics, scope cuts, which editor's behaviour wins) starts with a short decision note to the user — options, recommendation, evidence — and code only after the answer. This is not a plan review by the second model.
- **At most two review rounds (user rule 2026-12-04).** If a blocker remains after the second round, push the branch, record the open findings and the needed decision in the gap file, and escalate. Escalate a design question as soon as it surfaces.
- **Review rounds.** Severity follows what a professional meets in normal work (`scripts/review/prompt.md`): only data loss, altered originals, wrong exports, unintended or unstated pixel changes, crashes, security/licence/privacy problems, false claims about any of these or a defect reachable with ordinary use at normal speed block. Changelog and doc wording otherwise never blocks; overstated numbers are `should_fix`. Reviews never widen a PR (user rule 2026-12-05): only blockers (wrong behaviour, data loss, crash, broken test, security and the classes above) are fixed in the same PR; `should_fix` findings and nits become one follow-up line in the gap file, with no own worker unless the dispatch order ranks them high; a proposed redesign, refactor or new feature becomes a note, not a change. Round 2 reviews the diff and commits since the previous reviewed HEAD and checks the open blockers. Only blockers count in round 2, and new findings in unchanged code do not block. The coordinator can ship after round 2 with `scripts/ship.sh --no-review "coordinator override after round 2: REASON"` if no blocker remains under this rule. List open findings in the PR and gap file.
- **Self-contained task specs.** A task handed to another agent names the evidence files, the exact defect or goal, the checks and what counts as done, so the agent does not search for what the notes already say.
- **Model to the job.** Mechanical work (merges from main, nits, dead code, renames) goes to a cheaper model or lower effort, or to Codex under the rule above; measurement, colour, GPU and design work keep the strongest model.
- **Big output stays out of context.** `scripts/check.sh --brief` (and `--changed` while working), logs and benchmark output to files, read back only the summary or the failing part.
- **Clean up at the merge.** Remove the worktree and scratch data after shipping and drop finished items from the handoff notes, so the next agent does not read them.

## Legal guardrails (check before implementing, so work is not redone)

- **No other products' content.** Never copy, convert or fit to other editors' or camera makers' profiles, DCP/ICC files, look tables, LUTs, presets, styles or curves (Adobe, Capture One, Fujifilm, …). Observing another program's *output* on our own test files to understand its behaviour is fine; the result must be our own implementation and our own numbers. Plain numerical camera facts (colour matrices, white levels, baseline exposure) are fine with their source stated in `THIRD_PARTY_NOTICES.md`. One exception (user decision 2026-12-12): a plain 3x3 colour matrix per camera model may be fitted to our own Camera Raw renders of openly licensed or our own test files; never their profile tables (HueSatMap, LookTable), tone curves or looks, and never their DCP files as input. The same holds for published film and paper datasheet measurements (spectral sensitivity, characteristic curves, dye densities) as input to our own film model: source only in `THIRD_PARTY_NOTICES.md`, never ship the datasheets or redrawn graphs, never the product's name in the UI, docs or release texts.
- **No third-party names for our features.** Tools, looks, presets and profiles get descriptive names, never another company's product or trademark (no film-simulation, film-stock or editor-look names). Naming another product is fine only to say what we import from or work with (`TRADEMARKS.md`).
- **Licenses.** Code only under AGPL-3.0-compatible licenses (no GPL-2.0-only, no proprietary or decompiled code), with notices kept. New third-party code, data or assets go into `THIRD_PARTY_NOTICES.md` (and its copy in `src-tauri/resources/licenses/`, checked by `scripts/check.sh`) and the About page credits (`src/components/panel/AboutSettings.tsx`). Keep the DNG notice ("This product includes DNG technology under license by Adobe.") in About, NOTICE and README. AGPL means no Mac App Store distribution.
- **AI models.** Only weights with an explicit license from the rights holder that is compatible with AGPL-3.0-or-later, i.e. adds no restriction beyond it (user decision 2026-11-15; e.g. MIT, Apache-2.0, BSD, CC0, CC BY 4.0, CC BY-SA 4.0, MPL-2.0, LGPL, GPL-3.0, AGPL-3.0; credit author, source and license in About, `THIRD_PARTY_NOTICES.md` and `docs/MODELS.md`, mark conversions such as ONNX/Core ML exports as changes, and publish converted share-alike weights under the same license) — no non-commercial (NC), no-derivatives (ND), research-only, use-restricted (RAIL/OpenRAIL, community licenses with field-of-use or user limits) or unlicensed weights. Host them in the model pack (`scripts/models/build_model_pack.py`, pinned SHA-256) and record them in `docs/MODELS.md` with license texts in `licenses/models/`.
- **Generated content.** Anything a generative model adds to a photo must be an AI patch (`aiPatches`) so exports carry the IPTC Digital Source Type marking (EU AI Act Art. 50; `has_generated_areas`, `export_metadata_with`). A new generative feature must keep that marking working.
- **Privacy (user decision 2026-10-24).** The startup update check is the one automatic network access: on by default, optional, at most once per 24 hours, documented in `PRIVACY.md`. No telemetry or background uploads. Other network access needs a user action and an entry in `PRIVACY.md`. Contribution channels (user decision 2026-10-24, ADR 0017): problem reports (with an optional screenshot and photo file), crash reports and camera-test results go only through the relay (`services/relay/`; RAW sample donations go to raw.pixls.us, which the app only opens in the browser), only on the user's click after the "Review what will be sent" dialog shows the exact, scrubbed body; beside it every report dialog offers "Copy report" and "Open on GitHub" (user decision 2026-10-24, so reports work without the relay): the app sends nothing itself — it copies the scrubbed text, or, after showing the exact title and text, opens GitHub's prefilled public issue form in the user's browser (the browser sends that text to GitHub on loading the form; nothing is filed until the user submits it there); anonymous usage statistics only after opt-in in Preferences (default off), as coarse weekly counters without any id. No third-party SDKs, trackers or CAPTCHAs.

## Commands

```sh
npm ci
npm start                       # = tauri dev; full app. `npm run dev` serves UI only and cannot decode/render photos
npm run typecheck
npm run lint
npm test                        # vitest (jsdom), src/**/*.test.{ts,tsx}
npx vitest run src/hooks/useThumbnails.test.ts   # single frontend test file (-t "name" to filter)
npm run build
npm run i18n:check
scripts/check.sh --brief       # every gate before a merge into main; CI repeats them on Linux after the merge (not shellcheck; cargo test instead of nextest). --brief: one line per step, failures show their last 40 lines
scripts/ship.sh [--title T] [--body-file F] [--no-merge] [--keep-worktree] [--dry-run] [--no-review REASON] [--main-red REASON] [--selected]   # from a clean branch worktree: full check (skipped if it passed on this HEAD) → second-model review (scripts/review.sh; skipped if it approved this HEAD) → push → PR → merge --no-ff into main → delete remote branch; removes worktree + local branch only when called from outside it (never from inside it or an Orca worktree — agents: send your final report, then run the removal command from the last line). Last line: `ship: merged PR #N as <sha>; …` / `ship: FAILED …`
scripts/review.sh [--base REF] | --plan FILE   # second-model review (Codex, read-only) of REF..HEAD or of a plan; exit 0 = approve; verdict stored per HEAD for ship.sh
scripts/speed-gate.sh [--full] [--candidate REF]   # the real app against beta.4 (drag, release, next slider, photo switch); ship.sh requires the short run for shader.wgsl, gpu_processing.rs and editor_preview.rs, release.sh --full (user decision 2026-12-22; measuring Mac only) — docs/DEVELOPMENT.md "Speed gate"
scripts/release.sh [--dry-run] [--no-bump] [--no-draft] [--from STAGE | --only STAGE] VERSION   # a release up to a DRAFT prerelease (bump PR, DMGs, AppImage, Windows, smokes incl. scripted GUI smoke, notes, sums); resumable; never publishes — docs/RELEASING.md
scripts/check.sh --brief --changed   # while working: only the gates/Rust packages (and dependents) the change touches; never a substitute for the full run. --quick skips Rust tests
scripts/check.sh --brief --selected   # merge gate for changes that cannot reach a picture: what the change needs, GPU tests and export comparison included (docs/DEVELOPMENT.md "Selected checks")

cargo fmt --all --check
cargo clippy --workspace --all-targets --locked -- -D warnings
cargo test --workspace --locked
cargo test -p rawtonic-app <name>                     # single native/adapter test
cargo test -p rawtonic-engine <name>                  # develop model, masks, looks (also -p rawtonic-rawdecode / rawtonic-gpu)
cargo test -p rawtonic-gpu -- --ignored gpu_processing::preview_tests   # GPU equivalence tests (needs a GPU)
scripts/check_layering.sh       # engine/core crates must not reach Tauri
```

Gotchas: plain `cargo test`/`cargo build` skip `src-tauri` and several crates (`default-members`), so use `--workspace` or `-p rawtonic-app`; always build with `--workspace`. `fixture_render` prints SKIP without `APP_FIXTURES`; that is not a pass. Never silence a security advisory with an ignore entry. More: `docs/AGENT_NOTES.md`.

## Architecture

Two halves, mid-migration (ADR 0001). **Before changing a crate, read its part of the crate map in `docs/ARCHITECTURE.md`** (what each crate holds, app glue modules, test hooks); CLI details: `docs/DEVELOPMENT.md`.

- **Core and engine crates (`crates/`)**, desktop-independent with real tests: `catalog` (SQLite, authoritative for managed assets), `fileops` (journaled undo/redo rename/move/trash, verified moves to other volumes; `purge` is the only deletion of user files), `fs` (file-safety kernel: atomic write, no-clobber publish, temporary and staging files), `metadata` (XMP sidecars), `naming`, `ingest` (verified no-clobber copy), `denoise`, `faces`, `segment` (Sky and Subject networks), `superres` (Super Resolution at export), `onnx` (every ONNX model loads through it), `merge`, `interop`, `tether` (camera tethering helper process, ADR 0012), `contribute` (scrubbing and the relay client of the contribution channels, ADR 0017), `cli`; engine layers lowest first `runtime` → `rawdecode` → `engine` → `gpu` → `export` (ADR 0009). `scripts/check_layering.sh` fails if any reaches Tauri.
- **Where to edit:** develop logic → the crate; a Tauri command or `AppState` access → the same-named thin module in `src-tauri/src` (e.g. `camera_profile.rs` = `pub use rawtonic_engine::camera_profile::*` + commands). Engine/GPU functions take data, never `AppState`. Test-only helpers for another crate go behind a `test-support` feature. Don't add empty crates pretending a separation exists.
- **Desktop adapter (`src-tauri/`, crate `rawtonic-app`, lib `rapidraw_lib`):** Tauri commands, `AppState`, caches, inherited Tauri-bound modules (file_management, ai_*, inpainting, tagging); `camera_tethering` is the glue to the `tether` crate's helper process (ADR 0012). `lib.rs` is wiring only; no crate-root re-exports — import from the owning module. `session_bridge.rs` bridges `.rrdata` sidecars and the SQLite session.

**Rendering:** native wgpu presents *under a transparent webview*. Develop pixels never cross IPC — only renderer commands and small thumbnails do. Do not replace rendering with CSS/canvas filters or fabricated previews. Exports must stay deterministic (the same build renders the same recipe byte-identically). Until 1.0, saved edits are not kept pixel-compatible (user decision 2026-12-11): an intended pixel change passes the photo gate and is blessed there, and it replaces the old behaviour instead of adding a version key that keeps the old path; the release notes of the next beta say in one sentence that older edits may look slightly different. From 1.0 on, pixel changes to saved edits need a process version. Before merging any change that can alter rendered pixels, run the real-photo gate `scripts/photo-gate.sh` (needs `RAWTONIC_PHOTO_GATE_REFS`, SKIP is not a pass; docs/DEVELOPMENT.md "Photo gate") and bless an intended change with `--bless`. Pipeline changes are also validated with the GPU equivalence tests and full-res export comparisons against the previous commit: byte-identical unless the change is meant to alter pixels. Shader variants and tolerances: `docs/AGENT_NOTES.md`.

**Frontend (`src/`)** — React 19 + zustand stores (`src/store/`) + Tailwind 4, i18next. `src/components/studio/` is the original Rawtonic Library/Develop workspace; `components/panel`, `modals` etc. are inherited RapidRAW UI (the Develop canvas `panel/Editor.tsx`, Preferences, the context-menu dialogs); the studio's tools dialog now holds only Export. Tauri command names are collected in the `Invokes` enum in `src/components/ui/AppProperties.tsx` (including session and library commands); most backend interaction lives in `src/hooks/` (`useImageLoader`, `useImageProcessing`, `useThumbnails`, `useTauriListeners`, …).

**Session layout on disk:** `session.json`, `session.sqlite` (WAL), `Capture/`, `Selects/`, `Output/`, `Trash/`, `masks/`, `.cache/` (rebuildable: `previews/`, grid tiles in `thumbnails/`). Asset paths are relative so closed sessions can be moved. Catalog SQLite connections are never shared across threads; catalog work runs in blocking workers for IPC.

## Before you touch …

Read only the part you need; these notes hold pitfalls the code does not show.

| Area | Read first |
|---|---|
| A crate | its part of the crate map in `docs/ARCHITECTURE.md` |
| Shaders, GPU tests, GPU timing, scopes | `docs/AGENT_NOTES.md` "GPU" |
| Fit/100 % preview, zoom, pan | `docs/AGENT_NOTES.md` "Preview" |
| Tone sliders, Highlights, Dehaze, Clarity, Glow | `docs/AGENT_NOTES.md` "Tone and wide blurs" |
| Export or display render path | `docs/AGENT_NOTES.md` "Rendering" |
| Session browsing, Output folder, EXIF labels | `docs/AGENT_NOTES.md` "Library and metadata" |
| Builds, test selection, fixtures, models, advisories | `docs/AGENT_NOTES.md` "Builds and tests" |

**Keep this file short:** every session of every agent loads it. Only rules that apply to nearly every task belong here; pitfalls of one area go into `docs/AGENT_NOTES.md`, replacing what they correct.

## Key docs

`docs/ARCHITECTURE.md`, `docs/DEVELOPMENT.md`, `docs/RECIPE_SCHEMA.md`, `docs/MODELS.md` (AI models, origins and licenses), `docs/RELEASING.md` (scripts/release.sh), `docs/testing/README.md` (fixture manifest format), `docs/decisions/` (ADRs), `CONTRIBUTING.md`, `PRIVACY.md`, `TRADEMARKS.md`, `THIRD_PARTY_NOTICES.md`.
