# Releasing

A release is one command, a read of its summary, and a second command on the user's word:

```sh
scripts/release.sh --dry-run 0.1.0-alpha.12   # the plan: stages and commands, no side effects
scripts/release.sh 0.1.0-alpha.12             # bump PR → builds → smokes → notes → website branch → DRAFT prerelease
scripts/release.sh --publish 0.1.0-alpha.12   # only on the user's word: publish, website merged and deployed, verified
```

The release run never publishes a release, pushes a tag or deploys the website: it stops at a draft prerelease (`gh release create --draft --prerelease`) and a website branch. Read the summary table, the generated notes and the website branch, edit the draft on GitHub where needed; `--publish` follows only on the user's word. Do not publish while parity or benchmark gates are open (AGENTS.md).

## Preview after each merge

The **Release preview** workflow writes a read-only summary on each push to main. It groups committed `changelog.d` fragments as the version bump will, includes Unreleased text and keeps any bumped section visible until publication. Check the listed English and German pages as changes land. The report uses the release check's tool groups, paths and terms, comparing the public website's main and open `docs-*` branches with the last published release. A pending page is a prompt to review the wording. Only the release's `docs` stage checks the actual release branch and enforces coverage. Invalid fragments and unavailable comparisons fail the preview job.

To reproduce with an up-to-date website clone and the latest published tag, run

```sh
python3 scripts/release/preview.py --prev-tag v0.1.0-beta.2 --website "$RAWTONIC_WEBSITE_DIR"
```

The local command reads HEAD and also considers local website `docs-*` branches. It does not consume fragments or change either checkout.

## One PR for the introduction and version bump

Prepare the introduction as UTF-8 Markdown prose without headings outside the worktree. After preparing the website as described below, run these steps with the intended publication date and version.

```sh
scripts/release.sh --only preflight 0.1.0-beta.3
scripts/release.sh --only bump --intro /path/to/intro.md --date 2026-12-20 0.1.0-beta.3
# Copy the full merge SHA from the resume command in the summary.
scripts/release.sh --no-bump --sha MERGE_SHA 0.1.0-beta.3
```

The bump prepends the introduction to any existing Unreleased text. Before calling `ship.sh`, it reconstructs the exact CHANGELOG from the PR base, the introduction and each original fragment. The deleted files must match the consumed fragments exactly. Only those paths get individual `--allow-revert` entries. Keep the same intro and date for retries. The joint PR goes through one full check and independent review. Keep main stable during the release merge. Each invocation reports preparation through `source` and the main run from `prev` separately in wall seconds. Time manual writing separately.

The bump turns that text into `## VERSION — DATE`, adds the `changelog.d/<ticket>.md` fragments to their matching subsections in ticket filename order, and removes the consumed fragments in the same commit. The combined section is bundled into the app (What's new). Use both sources when drafting the release introduction and website summary. Use the publish day as the date (`--date`). In the same task write the website's What's new: in the website clone (`RAWTONIC_WEBSITE_DIR`), on a branch `release-VERSION` from its `origin/main`, `release.json` `whatsNew` = `{"version": VERSION, "en": {…}, "de": {…}}`, each language with a one-line `summary`, three `items` (`title`, `text`, plain text) and a `note` (how to update; what changes for existing edits), from the CHANGELOG section; German as on the rest of the site (du, the app's German labels). Bring the docs pages of the tools the release changes up to date in the same task, en and de, on a website branch `docs-*` (or on `release-VERSION`): the `docs` stage refuses the run otherwise. Also read every sentence on the site that names the previous release: `node scripts/build.mjs --strict` refuses an older version outside an element marked `data-history` (website README, Release). Commit on that branch (push it if the release runs on another machine) and switch the clone back to `main` (`git switch main`): the `site` stage checks the branch out in its own worktree, which Git refuses while the clone has it. `preflight` refuses a run, before the builds, while the branch is missing, checked out elsewhere, or without this version's `whatsNew`; the `site` stage only adds the facts and checks.

## macOS check of the release commit

The stage `bump` (also with `--no-bump`) pushes the release commit to the branch `release-check/VERSION` and starts the complete run there. As soon as it printed `started nightly.yml on release-check/VERSION`, run on a Mac (with `RAWTONIC_BUILD_LOCK` set when it is the one that builds the release):

```sh
scripts/macos_ci.sh MERGE_SHA                 # a commit on main
scripts/macos_ci.sh --release-check VERSION   # a hotfix commit that is not on main
```

If a complete run of the commit existed before, `bump` starts none and pushes no branch: push it yourself first, `git push origin SHA:refs/heads/release-check/VERSION`.

`draft` waits for its success on exactly this commit; a hotfix commit's status never counts for main. Before the release also start GitHub's own macOS run, `gh workflow run macos.yml --ref main`: it is informational and its result does not block.

## What it does

| Stage | What | Where |
|---|---|---|
| `preflight` | tools, `gh` login, green CI on main (`scripts/main_ci.py`; the last push, the last night and the last macOS check; asked again before `draft` and `publish`, no option around it), credentials file, photographs, recipes, the website branch `release-VERSION` (exists, not checked out elsewhere, `whatsNew` of VERSION), Linux host, disk; finds the previous release | this Mac |
| `bump` | worktree on `release-VERSION` from `origin/main`: version in `package.json`, `package-lock.json` (top entries), `src-tauri/Cargo.toml`, `src-tauri/tauri.conf.json`, `Cargo.lock`, both `THIRD_PARTY_NOTICES.md` rows; CHANGELOG section and consumed fragments; `scripts/ship.sh` (check, second-model review, merge) | this Mac |
| `docs` | the user docs follow the app (user decision 2026-11-26; `scripts/release/docs_check.py`): lists every tool the release changes since the previous tag — a changed, added or removed line inside its `<ToolGroup>` block in `src/components/studio/` (the group's `key`, else its title in camelCase), a changed file matching its `paths` or a bullet of the release's CHANGELOG section naming one of its `terms` (both in `scripts/release/docs_map.json`) — and for each one whether its page on rawtonic.cc/docs (front matter `tool`; a page for `group.control` covers the group) differs in English and in German from the page the website shipped with the previous release (its `Merge release-PREV:` commit; an edit that was reverted does not count), on what this release ships: the website branch `release-VERSION`, the docs branches it carries and `origin/main`. Fails while a changed tool's page is not updated, unless `--docs-reviewed "why the page still holds"` (the reason stays in the log); tools without a page are listed only. The docs branches it carries: every local or `origin` `docs-*` branch of the website not yet in its `origin/main`, each at the newer of its local and origin commit (diverged ones fail) — `--docs-branch B` (repeatable) or `RAWTONIC_DOCS_BRANCHES` choose instead, `none` for none; their names and checked commits go to `WORK/state/docs-branches` for `site` | this Mac |
| `source` | detached worktrees of the merged commit for the release build and the QA build, `npm ci` | this Mac |
| `prev` | the previous release's DMGs, AppImage and LGPL tarballs from GitHub; its apps copied out of the read-only mounted DMGs | this Mac |
| `mac-arm64`, `mac-x86_64` | signed and notarized DMGs (`npm run package:mac` / `package:mac:intel` with the credentials sourced in a subshell), one after the other in one worktree (they cannot share it at once; one cargo build per host); the same notarized `Rawtonic.app` as in-app update package `Rawtonic_VERSION_ARCH.app.tar.gz` | this Mac |
| `dmg-arm64`, `dmg-x86_64` | browser quarantine flag on a copy of the DMG; Gatekeeper (`spctl`) and stapler on DMG and copied app ("Notarized Developer ID"), deep strict codesign, architecture, relay address, version; headless JPEG exports of the photographs (HOME in scratch) byte-compared with the previous release's app (Intel also against Apple Silicon, informational: X-Trans differs slightly) | this Mac |
| `ident` | saved-recipe identity: each photograph × each recipe as 16-bit TIFF from the previous and the new Apple Silicon app; a difference is re-run with fresh HOMEs before it counts | this Mac |
| `qa-app` | a `qa-control` build of the same commit with a QA identifier (never `cc.rawtonic.editor`), own worktree and `CARGO_TARGET_DIR`, plus the `rawtonic` CLI | this Mac |
| `gui` | `scripts/release/gui_smoke.py`, below | this Mac |
| `docs-shots` | the screenshots of the user docs, made by this release's QA app (`scripts/docs-shots/`, below): the website's screenshot places (`{{shot "id" …}}` in `pages/` of `origin/main` and the docs branches `docs` chose), each shot of `scripts/docs-shots/shots.json` in an English and a German interface on a fresh profile with a clone of the private demo library; PNGs to `WORK/docs-shots/png/shot-ID.png` and `shot-ID-de.png` for `site`. A failed shot and a place without a shot are listed, never fail the stage; it fails only when the app cannot be run or no shot at all is made (e.g. no Retina display), and `site` then keeps the website's screenshots. Without `RAWTONIC_DOCS_DEMO`, or with `--no-docs-shots`, it passes as skipped | this Mac (takes the screen's focus for a few minutes) |
| `relay` | an optimized build of `rawtonic-contribute` sends one report to the build's relay and deletes it | this Mac, network |
| `speed` | `scripts/speed-gate.sh --full` ([DEVELOPMENT.md](DEVELOPMENT.md), "Speed gate"): the app of this commit against v0.1.0-beta.4, in turns; after the export checks, alone on this Mac. Slower than a limit or not clearly measured fails; over a limit only the values the user approved one by one (`scripts/speed-gate/accepted.tsv`). | this Mac |
| `linux`, `linux-smoke` | `git archive` of the commit to the Linux host, `packaging/linux/build-appimage.sh` under the host's build lock; relay address, update information, host exports (`xvfb-run`) byte-compared with the previous AppImage, exports in fresh Ubuntu 22.04/24.04, Debian 12 and Fedora 42 containers (`scripts/release/linux.sh`) | Linux host over SSH |
| `windows` | pushes `release-build/VERSION` at the commit (the workflow takes branches, not SHAs), `gh workflow run windows-installer.yml`, waits, requires a green run whose log shows the WARP refusal (or an export) and `uninstaller exit 0`, downloads and checks the installer, relay address in the unpacked `rawtonic-app.exe` (7z on the Linux host), keeps the executable's symbols privately (`RAWTONIC_SYMBOLS_REPO`); deletes the branch | GitHub runner |
| `updater` | the in-app update: both `.app.tar.gz` unpacked and checked (deep strict codesign, stapler, Gatekeeper "Notarized Developer ID", version); the two `.app.tar.gz`, the AppImage and the Windows per-user setup signed with the updater key (`tauri signer sign --app-version VERSION`, key and password sourced in a subshell); `latest.json` written (`scripts/release/updater_manifest.py make`: version, a note with the release URL, date, per package key `darwin-aarch64-app`, `darwin-x86_64-app`, `linux-x86_64-appimage`, `windows-x86_64-nsis` the URL among this release's files and the signature) and verified with the public key the release commit's `tauri.conf.json` carries | this Mac |
| `creds` | every signing credential value (Apple credentials, the updater key's password and the key itself; not the identity hash, which codesign prints and is public) counted in all logs, the apps, the notes and `latest.json`: must be 0; `gitleaks dir` on the logs | this Mac |
| `sums` | LGPL source tarballs (from the previous release, else the pinned URL) checked against the pins in `scripts/tether/build_libgphoto2.sh`; `SHA256SUMS.txt` | this Mac |
| `notes` | `scripts/release/notes.py`: intro, Highlights, Fixes, Changes to existing edits and Known gaps from the CHANGELOG section; warning, Install, camera-library sources and Feedback from the previous release's notes with the version swapped; the SHA-256 list | this Mac |
| `site` | the website's release facts on its branch `release-VERSION` (a worktree `WORK/website` of `RAWTONIC_WEBSITE_DIR`; the local branch, else `origin/release-VERSION`, else a new one from `origin/main`); the docs check again on the branches `docs` chose (to choose again: `--only docs`; a branch that moved since is checked anew, a withdrawn one fails), then a `--no-ff` merge of each checked docs commit (a conflict fails: resolve it on the docs branch, then `--from site`, with the same `--docs-reviewed` if the first run had one) and the docs check once more on the merged branch (what ships); `scripts/release/website.py write` sets `release.json`'s version, date and `dateText` (from the CHANGELOG heading), tag, the four downloads (`mac` arm64 DMG, `macIntel`, `linux` AppImage, `windows` MSI) and `otherAssets` (every other file of `SHA256SUMS.txt`, and that file) with size (MiB, rounded half-up) and SHA-256 from `SHA256SUMS.txt`; fails unless `whatsNew` is this version's (en and de); the screenshots of `docs-shots`, when it made any, through the website's `scripts/images.sh` into `site/assets/` and committed (`docs: screenshots of VERSION`); `node scripts/build.mjs --strict` with `RAWTONIC_CHANGELOG` = the release's CHANGELOG (the tag does not exist yet) must pass; commits `release: VERSION` on the branch. Never pushes or deploys | this Mac |
| `draft` | `gh release create vVERSION --draft --prerelease --target SHA` with every asset (DMGs, `.app.tar.gz`, AppImage + `.zsync`, Windows installers + `SHA256SUMS-windows.txt`, `latest.json`, LGPL tarballs, `SHA256SUMS.txt`); only when every other stage passed, the ignored GPU tests pass on this Mac (`scripts/gpu_tests.sh --all` in the release worktree) and the complete CI run (`nightly.yml`) of exactly this commit, started by `bump`, is green and `scripts/macos_ci.sh SHA` posted a success for it (it waits up to three hours for both); then every URL in `latest.json` must name one of the draft's assets | GitHub |

After `prev`, three chains run in parallel: the Mac chain (Apple Silicon build → its smoke and the identity check beside the Intel build → Intel smoke → QA build → GUI smoke → docs screenshots → relay → speed gate), the Linux chain, and the Windows workflow; `updater`, `creds`, `sums`, `notes`, `site` and `draft` follow. Each stage logs to `WORK/logs/STAGE.log` (mode 600) and leaves `WORK/state/STAGE.ok`; the run ends with a table of every stage, its result, time and log.

## Publishing

`scripts/release.sh --publish VERSION` (only on the user's word) runs three stages in the same work folder, resumable like the others (`--from`, `--only` with `--publish`):

| Stage | What |
|---|---|
| `publish` | the draft must target the built commit, a tag `vVERSION` already on origin must name that commit, and the release's files must be exactly the tested ones (names, and GitHub's SHA-256 digest of each against `SHA256SUMS.txt`: a file replaced on GitHub during review stops the publish); `gh api -X PATCH …/releases/ID -f tag_name=vVERSION -f target_commitish=SHA -F draft=false -F prerelease=true` publishes it and GitHub creates the tag at that commit; then the release is no draft and the tag on origin is the commit. An already published release is only checked |
| `site-deploy` | in `WORK/website`: unless `release-VERSION` is already in the website's `origin/main`, a `--no-ff` merge into it (`Merge release-VERSION: VERSION`), `node scripts/build.mjs --strict` (release history now from the tag), `git push origin HEAD:main`; then the website's `scripts/deploy.sh` (its tests, the strict build, `wrangler deploy`, 200 check) |
| `site-verify` | `https://rawtonic.cc/` and `/de/` fetched with a cache-busting query (retried for 5 minutes) must link the four downloads of VERSION, say `Rawtonic VERSION` and carry the What's new heading `New in alpha.N.` / `Neu in alpha.N.` (`website.py verify-page`); the release's `latest.json` must download and name VERSION; the four downloads must answer; then the website worktree and its merged branch are removed |

Announcements stay by hand.

## Verified candidate on the signing Mac

After the joint PR, use its full merge SHA and the intended version. The first command replaces the immediate draft step above. Run it early with the usual release inputs, including the documentation demo. Repeat any comparison or documentation options on both runs.

```sh
scripts/release.sh --no-bump --sha MERGE_SHA --no-draft 0.1.0-beta.3
# Review the local results, notes and website branch. Leave the work folder intact.
scripts/release.sh --no-bump --sha MERGE_SHA 0.1.0-beta.3
```

The first run builds, signs and notarizes as usual, runs the full comparisons and smokes (including `ident`, `linux-smoke`, GUI and `docs-shots`), prepares the website locally and scans credentials after generating notes. It records no `draft.ok`. Keep the private `WORK/state/candidate.json` and the trusted checksum beside the version directory (`WORK.candidate.sha256`) on this Mac. These protect against changed or missing files under WORK. They assume the local account, scripts and checksum are trusted. Never attach them to a release.

On resume, the Mac needs the same inputs, GitHub access, the website clone and the Linux host. It verifies the selected previous release, tool versions, scripts, worktrees, Windows run, stage results and logs, test inputs and the complete asset directory against the record and SHA256SUMS. A matching run scans credentials again and creates only the draft. Review and edit the draft text on GitHub before publishing. Publication still requires the user's word and a separate `--publish`.

Changed inputs rerun their checks and dependent steps. For example, a changed recipe reruns identity and the credential scan, and new website docs rerun docs, screenshots, the website build and the scan. A refresh stops for review, so repeat the second command for the draft. Changed build inputs (including SHA, previous release, tools or scripts), incomplete prebuilds and altered evidence stop reuse. Investigate and rebuild with a fresh `RAWTONIC_RELEASE_WORK` parent. Free the website release branch first if the old worktree still holds it. Keep the prebuild and release-day timings separate. No speedup is assumed.

## Reruns

A full run takes about an hour, most of it the Windows runner: start it where it survives a closed terminal (`tmux`, `nohup … &`). An interrupted run keeps its markers; a step already running on the Linux host finishes there, and the rerun waits for it (build lock, smoke lock); a remembered Windows run is waited for again. Only one run per version at a time (`WORK/run.lock`).

Outside a verified candidate, a rerun with the same version skips every stage that passed. A candidate requires a full pinned run and refuses partial reruns before the draft. `--from STAGE` redoes that stage and all after it, `--only STAGE` runs one stage (its inputs must exist), e.g. `--only gui` after fixing the QA machine. A failed Windows run is not waited for again: the rerun starts a new one.

Other options: `--no-bump` builds `--sha` (default `origin/main`), which must already carry the version and its CHANGELOG section (a hotfix branch, or a rebuild); `--no-draft` stops before `gh release create`; `--prev VERSION` sets the release the identity checks compare with; `--accept-ident-diff` lists identity differences instead of failing — only for an export change the CHANGELOG states; `--docs-reviewed "WHY"` lets `docs` pass with a changed tool's page untouched (after a failed `docs`, run the same command again with it); `--docs-branch B` names the website docs branches to carry.

A work folder belongs to one commit. A change after the bump means rebuilding every asset: move the work folder aside (or set another `RAWTONIC_RELEASE_WORK`) and run again (`--no-bump --sha FIXED` when the version is already merged); the script refuses to mix commits in one folder. Linux host paths may hold only letters, digits and `. _ / -`.

## Configuration

Machine-specific values come from the environment or from `~/.config/rawtonic/release.env` (another file: `RAWTONIC_RELEASE_ENV`), which is sourced by bash and never committed. Keep credentials only in the signing file it points at.

| Variable | Meaning |
|---|---|
| `RAWTONIC_SYMBOLS_REPO` | a **private** GitHub repository (`owner/name`) where the `windows` stage keeps each release's `rawtonic-app.exe` and `rawtonic_app.pdb` as release `symbols-vVERSION` (it refuses a public one); unset: the zip stays only in the work folder (DEVELOPMENT.md, Symbolizing a Windows crash report) |
| `RAWTONIC_SIGNING_ENV` | file exporting `APPLE_SIGNING_IDENTITY`, `APPLE_API_ISSUER`, `APPLE_API_KEY`, `APPLE_API_KEY_PATH` (or the Apple ID trio) and the updater key's `TAURI_SIGNING_PRIVATE_KEY_PATH` and `TAURI_SIGNING_PRIVATE_KEY_PASSWORD` (below); default `~/.config/rawtonic/signing.env` (DEVELOPMENT.md, macOS release signing) |
| `RAWTONIC_RELEASE_WORK` | work folder; each version gets `WORK/VERSION` (worktrees, assets, logs, state); default `~/rawtonic-release-work` |
| `RAWTONIC_BUILD_LOCK` | command prefix for heavy builds on this Mac (a shared build lock), optional |
| `RAWTONIC_MIN_FREE_GB` | free space every stage needs before it starts, on the disk of the home and of the work folder; default 15 (`preflight` asks for 40 GB in the work folder) |
| `RAWTONIC_RELEASE_PHOTOS` | folder of RAW test photographs (copies; only read) |
| `RAWTONIC_RELEASE_PHOTOS_SUMS` | their `shasum -a 256` list, checked before and after; default `PHOTOS/SHA256SUMS` |
| `RAWTONIC_IDENT_RECIPES` | folder of saved recipes (`*.json`, as `export --adjustments` takes them) for the identity check |
| `RAWTONIC_DOCS_DEMO` | the private demo library of the documentation screenshots (`session/`: a Rawtonic session with licence-clean photos and a few edits, ratings, layers; `config/`: files for the fresh profile, e.g. `settings.json` and `presets/presets.json`, e.g. the export recipes). Never committed; the photos' sources and licences are in the website's `CREDITS.md`. Unset: `docs-shots` is skipped |
| `RAWTONIC_DOCS_MODELS` | an installed model folder cloned into the screenshot profile so AI tools need no download; default `~/Library/Application Support/QA_IDENTIFIER/models` (`scripts/models/install_models.sh cc.rawtonic.qa.release`) |
| `RAWTONIC_GUI_RAW` | the RAW the GUI smoke copies into its session; default the first CR3 among the photographs |
| `RAWTONIC_QA_IDENTIFIER`, `RAWTONIC_QA_PORT` | QA app identifier (default `cc.rawtonic.qa.release`) and QA control port (default 7989; check it is free) |
| `RAWTONIC_LINUX_SSH` | the ssh command for the Linux build host, e.g. `ssh -i KEY -o BatchMode=yes user@host` |
| `RAWTONIC_LINUX_DIR` | folder on the host (relative to its home or absolute) for sources and smokes; default `rawtonic-release` |
| `RAWTONIC_LINUX_CACHE`, `RAWTONIC_LINUX_CACHE_SEED` | the cargo/npm cache for `build-appimage.sh`, first copied from the seed (an earlier release's cache) when missing |
| `RAWTONIC_LINUX_LOCK` | the host's build lock file (`flock`), optional |
| `RAWTONIC_LINUX_PHOTOS` | folder of photographs with a `SHA256SUMS` on the host (`packaging/linux/smoke-test.sh`) |
| `RAWTONIC_REPO` | GitHub repository; default `rawtonic-app/rawtonic` |
| `RAWTONIC_DOCS_BRANCHES` | the website docs branches the release carries, space-separated (`none` for none); default every local or `origin` `docs-*` branch not in the website's `origin/main`. `--docs-branch` wins |
| `RAWTONIC_WEBSITE_DIR` | the clone of the website repository (rawtonic-app/website) the `site` stage and `--publish` work in, through a worktree; `preflight` refuses a run without it. `--publish` deploys from it, so `npx wrangler login` must have been done once on this Mac |

The Linux host needs Docker, `flock`, `xvfb-run` and `7z`; this Mac needs Xcode command line tools, Rust with the `x86_64-apple-darwin` target for both toolchains (DEVELOPMENT.md, Intel Macs), Node, `gh` (logged in), optional `gitleaks`.

## The updater key

The in-app update ("Install update" in the update notice) installs only packages signed with Rawtonic's own updater key, an Ed25519 minisign key made with `npx tauri signer generate`. The app carries its public half (`plugins.updater.pubkey` in `src-tauri/tauri.conf.json`, with `requireSignedVersion`: a signature names the version it was made for). The private key lives only on the release Mac, in `~/.config/rawtonic/updater.key` (mode 600; `updater.key.pub` beside it), with its password in the signing file — never in git, never on CI: the Windows and Linux packages are signed here after they are downloaded from their builds. `preflight` refuses a run whose key file is missing, not mode 600, or does not match the public key in the commit being released.

- **Back up** `updater.key` and the signing file together (an encrypted store the maintainer controls). Without them no further in-app update can be signed for the copies already installed.
- **Rotation** (a lost or leaked key): make a new key, put its public half into `tauri.conf.json` and release. Copies that carry the old public key refuse packages signed with the new one, so their users update once by hand (the notice's browser link still works); every copy from that release on trusts the new key. A leaked key also needs an announcement: until users have updated by hand, an attacker who controls their connection to GitHub could offer them a package signed with it.

## Testing the in-app update

`docs/testing/in-app-update.md` describes the end-to-end test with two QA builds and a local feed (`scripts/qa/update_feed.py`), signed with a throwaway QA key; release builds never read that feed.

## The GUI smoke

`scripts/release/gui_smoke.py` drives a QA build through the QA control channel (docs/testing/qa-control.md) instead of a person clicking. It runs as the `gui` stage or alone:

```sh
python3 scripts/release/gui_smoke.py --app "path/Rawtonic QA release.app" --cli target/release/rawtonic \
  --raw photo.CR3 --version 0.1.0-alpha.12 --work /path/to/scratch [--port 7989]
```

In a new folder it makes a fresh profile (HOME) and a session with a copy of the RAW (the CLI's `create` and `ingest`), then: first start on the empty profile and a clean quit; a start as after an update (the profile's `lastRunVersion` set to an older version), where What's new must name the version; the session opens, a double click opens the photo in Develop, and a capture of the window must show a picture in the viewer (not one flat colour); one export into the session's Output folder must be a JPEG; quit through macOS (an Apple Event, as the Dock does) with exit 0, no panic in the app log, the RAW unchanged. The app takes the keyboard focus for about a minute. It refuses the user's identifier `cc.rawtonic.editor`.

## The documentation screenshots

`scripts/docs-shots/capture.py` makes the pictures of the user documentation (rawtonic.cc/docs) from a QA build, so they always show the released interface. It runs as the `docs-shots` stage or alone:

```sh
python3 scripts/docs-shots/capture.py --app "path/Rawtonic QA release.app" --demo "$RAWTONIC_DOCS_DEMO" \
  --out DIR [--only develop-ai-denoise] [--lang en,de] [--models DIR] [--places FILE] [--port 7988]
```

Each run starts the app in a fresh HOME (settings: the interface language, `interfaceShade`, the window size from the shot list) on an APFS clone of the demo session, so neither the demo library, nor the user's profile or photos are touched; it refuses any identifier that is not `cc.rawtonic.qa…`. `scripts/docs-shots/shots.json` holds one entry per screenshot place of the website (its `id`): the photo to open, steps (`tool` opens one Develop tool group alone by its `data-tool-title`; `key`, `click`, `type`, `wait`, `state`, `sleep`; names through the app's i18n keys with `name_key`, so one entry serves both languages), how long to let the frame settle and the crop (the union of elements, padded, in CSS pixels). The capture is the app's own `window.capture` at the display's 2× (a Retina display is required), cropped with ImageMagick, written as `DIR/<lang>/<id>.png`; `DIR/result.json` lists every shot, the failed ones and the website places without an entry. A new `{{shot}}` place on the website needs an entry here (the stage lists it until then). On the website, `{{shot "id" …}}` shows `site/assets/shot-ID.jpg` (German pages `shot-ID-de.jpg` first) once the files exist; the website README describes it.

## After the release

Check `README.md` against the new CHANGELOG section (features, What it does, the keyboard table, limitations, download file names) and fix it in a PR; the summary's last line reminds of it.

## Not covered

- Announcements stay by hand.
- The Linux desktop GUI (KDE focus rules defeat scripted input) and a Windows run on a real GPU: the Windows runner has none, so the notes say the build was smoke-tested without a graphics card.
- Real Intel hardware: the Intel DMG is smoke-tested under Rosetta only.
