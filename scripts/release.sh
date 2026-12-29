#!/bin/bash
# shellcheck disable=SC2329  # the stages are called by name (fn_of)
# One release in one command: the version bump PR, then from the merged
# commit the signed and notarized macOS DMGs (Apple Silicon, Intel), the Linux
# AppImage (Linux build host over SSH) and the Windows downloads (GitHub
# workflow) in parallel, every release smoke, the in-app update packages
# signed with Rawtonic's updater key on this Mac and their latest.json, the
# release notes, SHA256SUMS, the website's release facts on a branch of the
# website clone and a DRAFT prerelease. It never publishes a release, pushes a
# tag or deploys the website — only --publish does, on the user's word.
#
#   scripts/release.sh [options] VERSION
#     --dry-run            print the stages and their commands; changes nothing
#     --publish            after the draft, on the user's word: publish it (tag
#                          vVERSION at its commit), merge the website branch into
#                          the website's main, deploy it, verify rawtonic.cc
#     --no-bump            no bump PR: build --sha (default origin/main), which
#                          must already carry VERSION and its CHANGELOG section
#     --sha SHA            the commit to build with --no-bump
#     --no-draft           stop before `gh release create` (notes and sums are
#                          still written). With --no-bump --sha in a full run,
#                          prepare a verified candidate. Omit --no-draft to resume.
#     --prev VERSION       the previous release for the identity checks
#                          (default: the newest release on GitHub before VERSION)
#     --intro FILE         prepared introduction for the bump PR (plain Markdown prose)
#     --date YYYY-MM-DD    the CHANGELOG date (default: today)
#     --from STAGE         redo STAGE and every stage after it
#     --only STAGE         run STAGE alone (its inputs must exist), e.g. gui
#     --accept-ident-diff  an intended export change: identity differences are
#                          listed, not failures (the CHANGELOG must say so)
#     --docs-reviewed WHY  the stage docs passes although a changed tool's docs
#                          page was not updated: WHY the page still holds
#     --docs-branch B      a website docs branch the release carries (repeatable;
#                          default: every local or origin docs-* branch not in
#                          its main;
#                          `none` for none)
#     --no-docs-shots      skip the documentation screenshots (stage docs-shots):
#                          the website keeps the ones it has
#     --list               list the stages
#
# Every stage logs to WORK/logs/STAGE.log and leaves WORK/state/STAGE.ok when it
# passed, so a rerun skips what is done. Machine-specific values (signing
# credentials file, Linux host, photographs) come from the environment or the
# untracked file $RAWTONIC_RELEASE_ENV (default ~/.config/rawtonic/release.env):
# docs/RELEASING.md lists them.
set -uo pipefail

REPO_ROOT=$(cd "$(dirname "$0")/.." && pwd)
SCRIPTS="$REPO_ROOT/scripts/release"

STAGES=(preflight bump docs source prev
  mac-arm64 dmg-arm64 ident mac-x86_64 dmg-x86_64 qa-app gui docs-shots relay speed
  linux linux-smoke
  windows
  updater creds sums notes site)
PREBUILD=("${STAGES[@]}")
STAGES+=(draft)
# --publish: the user's word turns the draft into the release and the website follows.
PUB_STAGES=(publish site-deploy site-verify)

usage() { sed -n '3,/^set -uo/p' "$0" | sed '$d' | sed 's/^# \{0,1\}//'; exit "${1:-2}"; }

DRY=0 BUMP=1 DRAFT=1 PUBLISH=0 SHA_ARG="" PREV="" DATE="" FROM="" ONLY="" ACCEPT_DIFF=0 VERSION=""
INTRO="" DOCS_REVIEWED="" DOCS_BRANCH_ARGS=() DOCS_SHOTS=1
while [ $# -gt 0 ]; do
  case $1 in
    --dry-run) DRY=1; shift ;;
    --no-bump) BUMP=0; shift ;;
    --sha) SHA_ARG=$2; shift 2 ;;
    --no-draft) DRAFT=0; shift ;;
    --publish) PUBLISH=1; shift ;;
    --prev) PREV=${2#v}; shift 2 ;;
    --intro) INTRO=${2:?missing intro file}; shift 2 ;;
    --date) DATE=$2; shift 2 ;;
    --from) FROM=$2; shift 2 ;;
    --only) ONLY=$2; shift 2 ;;
    --accept-ident-diff) ACCEPT_DIFF=1; shift ;;
    --docs-reviewed) DOCS_REVIEWED=$2; [ -n "$2" ] || { echo "release: --docs-reviewed needs the reason" >&2; exit 2; }; shift 2 ;;
    --docs-branch) DOCS_BRANCH_ARGS+=("$2"); shift 2 ;;
    --no-docs-shots) DOCS_SHOTS=0; shift ;;
    --list) printf '%s\n' "${STAGES[@]}" "${PUB_STAGES[@]}"; exit 0 ;;
    -h|--help) usage 0 ;;
    -*) echo "release: unknown option $1" >&2; usage ;;
    *) [ -z "$VERSION" ] || usage; VERSION=${1#v}; shift ;;
  esac
done
[ -n "$VERSION" ] || usage
[[ $VERSION =~ ^[0-9]+\.[0-9]+\.[0-9]+(-[0-9A-Za-z.]+)?$ ]] || { echo "release: $VERSION is not a version" >&2; exit 2; }
[ -n "$SHA_ARG" ] && [ "$BUMP" = 1 ] && { echo "release: --sha needs --no-bump" >&2; exit 2; }
[ "$PUBLISH" = 1 ] && { [ "$BUMP" = 1 ] && [ -z "$SHA_ARG" ] && [ "$DRAFT" = 1 ] || { echo "release: --publish takes no --no-bump, --sha or --no-draft" >&2; exit 2; }; }
if [ -n "$INTRO" ]; then
  [ "$BUMP" = 1 ] && [ "$PUBLISH" = 0 ] || { echo "release: --intro requires a bump PR" >&2; exit 2; }
  [[ $INTRO = /* ]] || INTRO=$PWD/$INTRO
fi
# The stages this run walks: the release up to its draft, or the publish.
RUN_STAGES=("${STAGES[@]}"); [ "$PUBLISH" = 1 ] && RUN_STAGES=("${PUB_STAGES[@]}")
for s in "$FROM" "$ONLY"; do
  [ -z "$s" ] || printf '%s\n' "${RUN_STAGES[@]}" | grep -x -- "$s" >/dev/null \
    || { echo "release: no stage $s$([ "$PUBLISH" = 1 ] && echo ' with --publish' || echo ' (--list; publish stages need --publish)')" >&2; exit 2; }
done
DATE=${DATE:-$(date +%F)}

# --- configuration ----------------------------------------------------------
ENV_FILE=${RAWTONIC_RELEASE_ENV:-$HOME/.config/rawtonic/release.env}
# shellcheck disable=SC1090
[ -f "$ENV_FILE" ] && . "$ENV_FILE"
GH_REPO=${RAWTONIC_REPO:-rawtonic-app/rawtonic}
WORK=${RAWTONIC_RELEASE_WORK:-$HOME/rawtonic-release-work}/$VERSION
SIGNING_ENV=${RAWTONIC_SIGNING_ENV:-$HOME/.config/rawtonic/signing.env}
PHOTOS=${RAWTONIC_RELEASE_PHOTOS:-}
PHOTO_SUMS=${RAWTONIC_RELEASE_PHOTOS_SUMS:-${PHOTOS:+$PHOTOS/SHA256SUMS}}
RECIPES=${RAWTONIC_IDENT_RECIPES:-}
QA_ID=${RAWTONIC_QA_IDENTIFIER-cc.rawtonic.qa.release}
QA_PORT=${RAWTONIC_QA_PORT:-7989}
LINUX_DIR=${RAWTONIC_LINUX_DIR:-rawtonic-release}
LINUX_CACHE=${RAWTONIC_LINUX_CACHE:-$LINUX_DIR/cache}
LINUX_LOCK=${RAWTONIC_LINUX_LOCK:-}
LINUX_PHOTOS=${RAWTONIC_LINUX_PHOTOS:-}
SYMBOLS_REPO=${RAWTONIC_SYMBOLS_REPO:-}
WEBSITE=${RAWTONIC_WEBSITE_DIR:-}
# The website's docs branches the release carries (stage docs; --docs-branch wins).
read -ra DOCS_BRANCHES <<< "${RAWTONIC_DOCS_BRANCHES:-}"
[ ${#DOCS_BRANCH_ARGS[@]} -gt 0 ] && DOCS_BRANCHES=("${DOCS_BRANCH_ARGS[@]}")
DOCS_DESC="every local or origin docs-* not in origin/main"
for v in ${DOCS_BRANCHES[@]+"${DOCS_BRANCHES[@]}"}; do
  [[ $v =~ ^[A-Za-z0-9._/-]+$ ]] && [[ $v != *..* ]] || { echo "release: docs branch '$v' may only hold letters, digits and . _ / -" >&2; exit 2; }
done
[ ${#DOCS_BRANCHES[@]} -gt 0 ] && DOCS_DESC="${DOCS_BRANCHES[*]}"
# The documentation screenshots (stage docs-shots): the private demo library and
# an installed model folder of the QA identifier for the AI tools.
DOCS_DEMO=${RAWTONIC_DOCS_DEMO:-}
DOCS_MODELS=${RAWTONIC_DOCS_MODELS:-$HOME/Library/Application Support/$QA_ID/models}
SITE_URL=https://rawtonic.cc
read -ra SSH <<< "${RAWTONIC_LINUX_SSH:-}"
# Remote paths go into command lines on the host unquoted: allow only plain ones.
for v in "$LINUX_DIR" "$LINUX_CACHE" "$LINUX_LOCK" "$LINUX_PHOTOS" "${RAWTONIC_LINUX_CACHE_SEED:-}"; do
  [[ $v =~ ^[A-Za-z0-9._/-]*$ ]] && [[ $v != *..* ]] || { echo "release: Linux host path '$v' may only hold letters, digits and . _ / - (no spaces, no ..)" >&2; exit 2; }
done
read -ra LOCK <<< "${RAWTONIC_BUILD_LOCK:-}"

STATE=$WORK/state LOGS=$WORK/logs ASSETS=$WORK/assets
WT=$WORK/wt WTQA=$WORK/wtqa PREVD=$WORK/prev
TAG=v$VERSION
BUILD_BRANCH=release-build/$VERSION
CHECK_BRANCH=release-check/$VERSION
WEBWT=$WORK/website WEB_BRANCH=release-$VERSION
RAW_RE='\.(arw|raf|nef|nrw|cr2|cr3|rw2|orf|dng|pef|srw|3fr|iiq|x3f)$'

say() { printf '%s %s\n' "$(date +%H:%M:%S)" "$*"; }
fail() { echo "FAIL: $*"; exit 1; }
need() { local s; for s in "$@"; do [ -f "$STATE/$s.ok" ] || fail "needs stage $s first"; done; }
require_qa_id() {
  [[ $QA_ID =~ ^cc\.rawtonic\.qa(\.[A-Za-z0-9-]+)*$ ]] \
    || fail "RAWTONIC_QA_IDENTIFIER must be a QA identifier (cc.rawtonic.qa or cc.rawtonic.qa.<name>)"
}
sha() { cat "$STATE/sha"; }
# Room on the disks this run writes to; builds need more (stage preflight). Under the lock it is measured again: the wait can be long.
space_guard() { "$REPO_ROOT/scripts/free_space.sh" "${RAWTONIC_MIN_FREE_GB:-15}" "$HOME" "$WORK" "$@"; }
locked() {
  if [ ${#LOCK[@]} -gt 0 ]; then "${LOCK[@]}" "$REPO_ROOT/scripts/free_space.sh" "${RAWTONIC_MIN_FREE_GB:-15}" "$HOME" "$WORK" -- "$@"
  else space_guard -- "$@"; fi
}
# One command line on the Linux host, run by bash whatever its login shell.
remote() {
  [ ${#SSH[@]} -gt 0 ] || fail "RAWTONIC_LINUX_SSH is not set"
  [[ $* != *"'"* ]] || fail "remote command with a quote: $*"
  "${SSH[@]}" -o ServerAliveInterval=30 "bash -c '$*'"
}
remote_step() { "${SSH[@]}" -o ServerAliveInterval=30 bash -s -- "$@" < "$SCRIPTS/linux.sh"; }
PHOTO_LIST=()
photos() { find "$PHOTOS" -maxdepth 1 -type f | grep -iE "$RAW_RE" | sort; }
load_photos() { PHOTO_LIST=(); local f; while IFS= read -r f; do PHOTO_LIST+=("$f"); done < <(photos); }
enough_space() { space_guard 2>&1 || fail "not enough free disk space"; }
originals_unchanged() {
  [ -f "$PHOTO_SUMS" ] || fail "no checksum file $PHOTO_SUMS for the photographs"
  (cd "$PHOTOS" && shasum -a 256 -c --quiet "$PHOTO_SUMS") || fail "a photograph changed"
  echo "photographs unchanged ($PHOTO_SUMS)"
}

# --- dry run ----------------------------------------------------------------
describe() {
  case $1 in
    preflight) echo "check tools (git gh node npm cargo hdiutil spctl xcrun python3), gh auth, green CI on main (scripts/main_ci.py), $SIGNING_ENV (Apple credentials and TAURI_SIGNING_PRIVATE_KEY_PATH/_PASSWORD, key file mode 600), photos, recipes, the website branch $WEB_BRANCH in ${WEBSITE:-\$RAWTONIC_WEBSITE_DIR} (not checked out elsewhere, whatsNew of $VERSION), Linux host (ssh), free disk; find the previous release";;
    bump) if [ "$BUMP" = 0 ]; then echo "skipped (--no-bump): SHA = ${SHA_ARG:-origin/main}; check package.json = $VERSION and '## $VERSION — ' in its CHANGELOG"; else
          echo "git worktree add -b release-$VERSION $WORK/bump origin/main; set $VERSION in package.json, package-lock.json (top entries), src-tauri/Cargo.toml, src-tauri/tauri.conf.json, Cargo.lock (cargo update -p rawtonic-app --offline), both THIRD_PARTY_NOTICES.md rows; ${INTRO:+include prepared intro; }collect and verify changelog.d fragments and turn CHANGELOG '## Unreleased' → '## $VERSION — $DATE'; commit; scripts/ship.sh --title 'chore(release): $VERSION' → merged SHA"; fi;;
    docs) echo "website clone: the docs branches to carry ($DOCS_DESC; local or origin, the newer commit) → $STATE/docs-branches (name, commit); scripts/release/docs_check.py: tools changed v<prev>..SHA (ToolGroup blocks in src/components/studio, docs_map.json paths and CHANGELOG terms) against the docs pages (front matter tool) the website changed since the previous release on $WEB_BRANCH + those branches + origin/main; fails when a changed tool's page (en or de) was not updated${DOCS_REVIEWED:+ — reviewed: $DOCS_REVIEWED}";;
    source) echo "git worktree add --detach $WT SHA; git worktree add --detach $WTQA SHA; npm ci in both";;
    prev) echo "gh release download v<prev> (both DMGs, AppImage, LGPL source tarballs) → $PREVD; mount each DMG read-only, ditto Rawtonic.app out";;
    mac-arm64) echo "(credentials sourced from $SIGNING_ENV in a subshell) ${LOCK[*]} env RAWTONIC_BUNDLE_ONNX=1 npm run package:mac (in $WT) → $ASSETS/Rawtonic_${VERSION}_aarch64.dmg; the notarized Rawtonic.app as update package → $ASSETS/Rawtonic_${VERSION}_aarch64.app.tar.gz";;
    mac-x86_64) echo "(credentials sourced from $SIGNING_ENV in a subshell) ${LOCK[*]} env RAWTONIC_BUNDLE_ONNX=1 npm run package:mac:intel (in $WT) → $ASSETS/Rawtonic_${VERSION}_x86_64.dmg; update package → $ASSETS/Rawtonic_${VERSION}_x86_64.app.tar.gz";;
    dmg-arm64|dmg-x86_64) echo "copy DMG, xattr -w com.apple.quarantine (Safari), spctl -a -t open, stapler validate, hdiutil attach -readonly, ditto app out, spctl -a -t exec (Notarized Developer ID), codesign --verify --deep --strict, lipo, relay string, version; headless JPEG exports of the photos (HOME in scratch) vs the previous release's app";;
    ident) echo "previous vs new arm64 app: each photo × each recipe in ${RECIPES:-RECIPES} → 16-bit TIFF, SHA-256 compared (a difference is re-run with fresh HOMEs)";;
    qa-app) echo "in $WTQA, CARGO_TARGET_DIR=$WORK/qatarget: ${LOCK[*]} scripts/tether/bundle_helper.sh; npx tauri build --features qa-control --bundles app --config <tether conf> --config '{\"identifier\":\"$QA_ID\",…}' (VITE_RAWTONIC_QA=1); cargo build --release -p rawtonic-cli";;
    gui) echo "python3 scripts/release/gui_smoke.py --app <QA app> --cli <rawtonic> --raw <CR3> --port $QA_PORT --version $VERSION --work $WORK/gui (fresh HOME: start, quit; What's new; session; Develop frame; export; quit)";;
    docs-shots) if [ "$DOCS_SHOTS" = 0 ]; then echo "skipped (--no-docs-shots): the website keeps its screenshots"; else
          echo "the website's screenshot places ({{shot \"id\" …}} in pages/ of origin/main and the docs branches) → WORK/docs-shots/places.txt; python3 scripts/docs-shots/capture.py --app <QA app> --demo ${DOCS_DEMO:-\$RAWTONIC_DOCS_DEMO} --models '$DOCS_MODELS' --places … --out $WORK/docs-shots --port $QA_PORT (fresh HOME, a clone of the demo session, en and de interface; each shot of scripts/docs-shots/shots.json at Retina 2x) → WORK/docs-shots/png/shot-ID[-de].png for site; a failed shot or a place without a shot is listed, never fails the stage; no demo library: skipped with a note"; fi;;
    relay) echo "cargo run --release of a scratch crate on $WT/crates/contribute: send one report to the build's relay and delete it";;
    speed) echo "scripts/speed-gate.sh --full --candidate SHA: a speed build of SHA against beta.4's, in turns, once the export checks are done (nothing else runs on this Mac); slower than a limit or not clearly measured fails";;
    linux) echo "git archive SHA | ${SSH[*]:-ssh HOST} tar -x -C $LINUX_DIR/$VERSION/src; ${SSH[*]:-ssh HOST} 'flock ${LINUX_LOCK:-LOCK} chrt --other 0 packaging/linux/build-appimage.sh $LINUX_CACHE' (scripts/release/linux.sh build); copy AppImage + .zsync back";;
    linux-smoke) echo "scripts/release/linux.sh smoke on the host: relay string, zsync info, xvfb-run host exports vs the previous AppImage, ubuntu:22.04 ubuntu:24.04 debian:12 fedora:42 container exports";;
    windows) echo "git push origin SHA:refs/heads/$BUILD_BRANCH; gh workflow run windows-installer.yml --ref $BUILD_BRANCH; wait; gh run download -n windows-installer, windows-defender; sha256 -c; log has '<kind> WARP refused cleanly'/'<kind> uninstaller exit 0' per nsis/msi/portable; Defender verdicts (MSI must be clean); relay string (7z on the Linux host); copy setup.exe, .msi, -portable.zip, SHA256SUMS-windows.txt; gh run download -n windows-symbols → release symbols-$TAG in \$RAWTONIC_SYMBOLS_REPO (private); delete $BUILD_BRANCH";;
    updater) echo "both .app.tar.gz unpacked: codesign --verify --deep --strict, stapler, spctl (Notarized Developer ID), version; (updater key sourced from $SIGNING_ENV in a subshell) npx tauri signer sign --app-version $VERSION each .app.tar.gz, the AppImage and the Windows setup → $WORK/updater/*.sig; scripts/release/updater_manifest.py make → $ASSETS/latest.json (darwin-aarch64-app, darwin-x86_64-app, linux-x86_64-appimage, windows-x86_64-nsis; URLs in https://github.com/$GH_REPO/releases/download/$TAG/); updater_manifest.py verify against the public key in the commit's tauri.conf.json";;
    creds) echo "count every signing credential value (Apple and updater key, except the public identity hash) in $LOGS, the built apps, the notes and latest.json: must be 0; gitleaks dir $LOGS";;
    sums) echo "LGPL tarballs (previous release or pinned URL, SHA-256 against scripts/tether/build_libgphoto2.sh); shasum -a 256 * > $ASSETS/SHA256SUMS.txt";;
    notes) echo "python3 scripts/release/notes.py: CHANGELOG section $VERSION + the previous release's install/feedback text → $WORK/notes.md";;
    site) echo "website clone ${WEBSITE:-\$RAWTONIC_WEBSITE_DIR}: worktree $WEBWT on branch $WEB_BRANCH (the local or origin branch with whatsNew, else from origin/main); the docs check again (a docs branch moved since stage docs is checked anew), then git merge --no-ff of each docs commit of $STATE/docs-branches not in it yet; scripts/release/website.py write: release.json version/date/dateText/tag and every file with size (MiB, half-up) and SHA-256 from $ASSETS/SHA256SUMS.txt; fails unless whatsNew is $VERSION's (en, de); the screenshots of stage docs-shots (if it made any): scripts/images.sh WORK/docs-shots/png, commit 'docs: screenshots of $VERSION'; RAWTONIC_CHANGELOG=$WORK/CHANGELOG.md node scripts/build.mjs --strict; commit 'release: $VERSION' on $WEB_BRANCH (not pushed, never deployed)";;
    draft) if [ "$DRAFT" = 0 ]; then echo "skipped (--no-draft)"; else echo "gh release create $TAG --draft --prerelease --target SHA --title 'Rawtonic $VERSION' --notes-file $WORK/notes.md $ASSETS/* (never published here); every URL in latest.json among the draft's assets (updater_manifest.py verify --names)"; fi;;
    publish) echo "(--publish only) the draft $TAG must target SHA, a tag $TAG on origin (if any) must be SHA, and its files (names, GitHub's sha256 digests) must be the tested ones of $ASSETS/SHA256SUMS.txt; gh api -X PATCH repos/$GH_REPO/releases/ID -f tag_name=$TAG -f target_commitish=SHA -F draft=false -F prerelease=true; then the tag on origin must be SHA and the release no draft";;
    site-deploy) echo "(--publish only) in $WEBWT: git fetch; unless $WEB_BRANCH is in origin/main: detach at origin/main, git merge --no-ff $WEB_BRANCH, node scripts/build.mjs --strict, git push origin HEAD:main; scripts/deploy.sh (tests, build, wrangler deploy)";;
    site-verify) echo "(--publish only) curl $SITE_URL/ and $SITE_URL/de/ with a cache-busting query (retried for 5 min): website.py verify-page (download links of $VERSION, 'New in ${VERSION#*-}.' / 'Neu in …'); latest.json of $TAG downloads and is $VERSION's (website.py verify-manifest); the four downloads answer; remove $WEBWT and the merged $WEB_BRANCH";;
  esac
}

# The website's clone (RAWTONIC_WEBSITE_DIR): the stage site works in a worktree of it.
website_clone() {
  [ -n "$WEBSITE" ] || fail "RAWTONIC_WEBSITE_DIR is not set (the website clone; docs/RELEASING.md)"
  git -C "$WEBSITE" rev-parse --git-dir >/dev/null 2>&1 && [ -f "$WEBSITE/scripts/build.mjs" ] \
    || fail "$WEBSITE is not a clone of the website (no scripts/build.mjs)"
}
# Before an hour of builds: the website branch exists with this release's What's
# new, and is not checked out elsewhere (the stage site needs it in WORK/website).
website_branch_ready() {
  website_clone
  git -C "$WEBSITE" fetch -q origin || fail "fetch the website"
  local where ref
  where=$(git -C "$WEBSITE" worktree list --porcelain | awk -v b="branch refs/heads/$WEB_BRANCH" '/^worktree /{w=substr($0, 10)} $0 == b {print w}')
  [ -z "$where" ] || [ "$where" = "$WEBWT" ] \
    || fail "the website branch $WEB_BRANCH is checked out in $where: switch that checkout to another branch (git -C '$where' switch main) so the stage site can use it"
  if git -C "$WEBSITE" rev-parse -q --verify "refs/heads/$WEB_BRANCH" >/dev/null; then ref=refs/heads/$WEB_BRANCH
  elif git -C "$WEBSITE" rev-parse -q --verify "refs/remotes/origin/$WEB_BRANCH" >/dev/null; then ref=refs/remotes/origin/$WEB_BRANCH
  else fail "no website branch $WEB_BRANCH (local or on origin) with What's new: write it first (docs/RELEASING.md, before running it)"; fi
  git -C "$WEBSITE" show "$ref:release.json" > "$WORK/website-branch.json" || fail "no release.json on $ref"
  python3 "$SCRIPTS/website.py" check-whats-new --version "$VERSION" "$WORK/website-branch.json" || fail "What's new on $ref (see above)"
}

# --- stages -----------------------------------------------------------------
# No release is built, drafted or published while main's CI is not green (a cancelled run
# is not), or while GitHub cannot be asked. There is no option around it: ship
# the repair of main first (scripts/ship.sh --main-red REASON).
require_green_main() {
  local line rc=0
  line=$(python3 "$REPO_ROOT/scripts/main_ci.py") || rc=$?
  case $rc in
    0) echo "$line" ;;
    1) fail "main's CI is not green: $line. Repair main first (scripts/ship.sh --main-red REASON), then release" ;;
    *) fail "$line" ;;
  esac
}
# The complete run (nightly.yml: every job, not the selection a push runs) of
# exactly the release commit. The stage bump starts it, the draft needs it green.
start_complete_run() {  # SHA
  local line rc=0
  line=$(python3 "$REPO_ROOT/scripts/main_ci.py" --complete "$1") || rc=$?
  echo "$line"
  case $rc in 0|2) return ;; 1) ;; *) fail "no complete run started" ;; esac
  git -C "$REPO_ROOT" push -q origin "$1:refs/heads/$CHECK_BRANCH" || fail "push $CHECK_BRANCH"
  gh workflow run nightly.yml -R "$GH_REPO" --ref "$CHECK_BRANCH" || fail "start the complete run"
  echo "started nightly.yml on $CHECK_BRANCH ($1)"
}
# The ignored GPU tests on this Mac's GPU, once per release commit (about 10 min
# beside the build); CI has only software Vulkan, where many of them fail.
require_gpu_tests() {  # SHA
  [ "$(cat "$STATE/gpu-tests" 2>/dev/null)" != "$1" ] || { echo "GPU tests passed on $1"; return; }
  (cd "$WT" && ${LOCK[@]+"${LOCK[@]}"} scripts/gpu_tests.sh --all) || fail "GPU tests of $1 (scripts/gpu_tests.sh --all in $WT)"
  echo "$1" >"$STATE/gpu-tests"
}
require_complete_run() {  # SHA
  local line rc i
  for i in $(seq 180); do
    rc=0; line=$(python3 "$REPO_ROOT/scripts/main_ci.py" --complete "$1") || rc=$?
    [ "$rc" = 2 ] || break
    [ $((i % 10)) != 1 ] || echo "$line"
    sleep 60
  done
  [ "$rc" = 0 ] || fail "$line. The release needs it green: gh workflow run nightly.yml -R $GH_REPO --ref $CHECK_BRANCH, then rerun"
  echo "$line"
  git -C "$REPO_ROOT" push -q origin --delete "$CHECK_BRANCH" 2>/dev/null || true
}
resolve_previous() {
  if [ -z "$PREV" ]; then
    PREV=$(gh release list -R "$GH_REPO" --exclude-drafts --limit 30 --json tagName -q '.[].tagName' \
      | sed 's/^v//' | grep -vxF "$VERSION" | head -1)
  fi
  [ -n "$PREV" ] || fail "no previous release found (--prev)"
}
st_preflight() {
  local t
  for t in git gh node npm cargo python3 shasum hdiutil spctl xcrun codesign lipo ditto; do
    command -v "$t" >/dev/null || fail "$t not found"
  done
  gh auth status >/dev/null 2>&1 || fail "gh is not logged in"
  require_green_main
  [ "$(uname -s)" = Darwin ] || fail "the signed DMGs are built on macOS"
  [ -f "$SIGNING_ENV" ] || fail "no signing credentials file $SIGNING_ENV"
  grep -q APPLE_SIGNING_IDENTITY "$SIGNING_ENV" || fail "$SIGNING_ENV sets no APPLE_SIGNING_IDENTITY"
  local key
  # shellcheck disable=SC1090
  key=$(set -a; . "$SIGNING_ENV"; [ -n "${TAURI_SIGNING_PRIVATE_KEY_PASSWORD:-}" ] && printf '%s' "${TAURI_SIGNING_PRIVATE_KEY_PATH:-}")
  [ -n "$key" ] && [ -f "$key" ] || fail "$SIGNING_ENV sets no updater key (TAURI_SIGNING_PRIVATE_KEY_PATH and _PASSWORD; docs/RELEASING.md)"
  [ "$(stat -f %Lp "$key")" = 600 ] || fail "the updater key $key is not mode 600"
  "$REPO_ROOT/scripts/speed-gate.sh" --can-run || fail "the speed gate cannot run here (stage speed)"
  [ -d "$PHOTOS" ] || fail "RAWTONIC_RELEASE_PHOTOS is not a folder"
  load_photos; [ ${#PHOTO_LIST[@]} -gt 0 ] || fail "no RAW photographs in $PHOTOS"
  echo "photographs: ${#PHOTO_LIST[@]} in $PHOTOS"
  originals_unchanged
  ls "$RECIPES"/*.json >/dev/null 2>&1 || fail "RAWTONIC_IDENT_RECIPES has no *.json recipes"
  require_qa_id
  website_branch_ready
  remote true || fail "the Linux host does not answer over SSH"
  [ -n "$LINUX_PHOTOS" ] || fail "RAWTONIC_LINUX_PHOTOS is not set"
  remote "test -f $LINUX_PHOTOS/SHA256SUMS && command -v docker flock xvfb-run 7z >/dev/null" \
    || fail "the Linux host lacks $LINUX_PHOTOS/SHA256SUMS or docker/flock/xvfb-run/7z"
  local free; free=$(df -g "$(dirname "$WORK")" | awk 'NR==2 {print $4}')
  echo "free disk: ${free} GB"; [ "$free" -ge 40 ] || fail "less than 40 GB free for the builds"
  git -C "$REPO_ROOT" fetch -q origin
  # The app checks updates with the public key it carries: it must be this key's.
  local carried
  carried=$(git -C "$REPO_ROOT" show "${SHA_ARG:-origin/main}:src-tauri/tauri.conf.json" \
    | python3 -c 'import json,sys;print(json.load(sys.stdin)["plugins"]["updater"]["pubkey"])') || fail "no updater public key in tauri.conf.json"
  [ "$carried" = "$(cat "$key.pub" 2>/dev/null)" ] || fail "tauri.conf.json carries another updater public key than $key.pub"
  if [ "$DRAFT" = 1 ] && gh release view "$TAG" -R "$GH_REPO" >/dev/null 2>&1; then fail "a release $TAG exists already (draft or published)"; fi
  resolve_previous
  gh release view "v$PREV" -R "$GH_REPO" >/dev/null || fail "no release v$PREV"
  echo "$PREV" > "$STATE/prev"
  echo "version $VERSION, previous release $PREV, work $WORK"
}

st_bump() {
  if [ "$BUMP" = 0 ]; then
    local s; s=$(git -C "$REPO_ROOT" rev-parse --verify "${SHA_ARG:-origin/main}^{commit}") || fail "no commit ${SHA_ARG:-origin/main}"
    check_release_commit "$s"; keep_sha "$s"; start_complete_run "$s"; echo "building $s without a bump"; return
  fi
  local b=$WORK/bump branch=release-$VERSION
  if [ ! -d "$b" ]; then
    git -C "$REPO_ROOT" worktree add -b "$branch" "$b" origin/main || fail "worktree"
  fi
  cd "$b" || fail "no $b"
  local args=("$VERSION" "$DATE") exceptions=() path
  if [ -n "$INTRO" ]; then args+=(--intro "$INTRO"); fi
  [ -z "$(git status --porcelain)" ] || fail "dirty bump worktree"
  if [ "$(git log -1 --format=%s)" != "chore(release): $VERSION" ]; then
    python3 "$SCRIPTS/bump.py" "${args[@]}" || fail "bump"
    cargo update -p rawtonic-app --offline || fail "Cargo.lock"
    git add -u || fail "git add"
    git commit -q -m "chore(release): $VERSION" -m "Changelog: none" || fail "commit"
  fi
  python3 "$SCRIPTS/bump.py" "${args[@]}" --verify > "$WORK/consumed" || fail "verify release changes"
  while IFS= read -r path; do exceptions+=(--allow-revert "$path"); done < "$WORK/consumed"
  npm ci --no-audit --no-fund >/dev/null || fail "npm ci"
  cat > "$WORK/bump-pr.md" <<EOF
Version $VERSION: version bump and collection of changelog fragments into \`## $VERSION — $DATE\`.

Made by \`scripts/release.sh\`; the release assets are built from the merge commit.
EOF
  scripts/ship.sh --title "chore(release): $VERSION" --body-file "$WORK/bump-pr.md" \
    ${exceptions[@]+"${exceptions[@]}"} | tee "$WORK/ship.out" || fail "ship.sh"
  local merged; merged=$(tail -1 "$WORK/ship.out" | sed -n 's/^ship: merged PR #[0-9]* as \([0-9a-f]*\).*/\1/p')
  [ -n "$merged" ] || fail "ship.sh did not merge (see above)"
  git -C "$REPO_ROOT" fetch -q origin
  merged=$(git -C "$REPO_ROOT" rev-parse "$merged")
  check_release_commit "$merged"; keep_sha "$merged"; start_complete_run "$merged"; echo "merged as $merged"
}
# Every built stage belongs to one commit: a different one needs a new work folder.
keep_sha() {
  if [ -f "$STATE/sha" ] && [ "$(cat "$STATE/sha")" != "$1" ]; then
    fail "this work folder holds builds of $(cat "$STATE/sha"), not $1: move $WORK aside (or set RAWTONIC_RELEASE_WORK) and run again"
  fi
  echo "$1" > "$STATE/sha"
}
check_release_commit() {
  local v
  v=$(git -C "$REPO_ROOT" show "$1:package.json" | python3 -c 'import json,sys;print(json.load(sys.stdin)["version"])')
  [ "$v" = "$VERSION" ] || fail "$1 has version $v, not $VERSION"
  # (grep -q in a pipe would end git early: pipefail would call that a failure)
  grep -q "^## $VERSION — " <<< "$(git -C "$REPO_ROOT" show "$1:CHANGELOG.md")" || fail "$1 has no CHANGELOG section '## $VERSION — '"
}

# The docs branches (name and commit) and the check of them, into STATE/docs-branches.
# Arguments: the branch names (none: discover every unmerged docs-* branch).
docs_gate() {
  local names=() n line refs=()
  for n in "$@"; do names+=(--name "$n"); done
  python3 "$SCRIPTS/docs_check.py" branches --website "$WEBSITE" ${names[@]+"${names[@]}"} > "$STATE/docs-branches.new" \
    || fail "the website's docs branches (above)"
  echo "docs branches carried by the release: $(awk '{printf "%s (%.9s) ", $1, $2}' "$STATE/docs-branches.new")"
  while read -r line; do refs+=(--site-ref "${line#* }"); done < "$STATE/docs-branches.new"
  if git -C "$WEBSITE" rev-parse -q --verify "refs/heads/$WEB_BRANCH" >/dev/null; then refs+=(--site-ref "$WEB_BRANCH")
  else refs+=(--site-ref "origin/$WEB_BRANCH"); fi
  refs+=(--site-ref origin/main)
  docs_check "${refs[@]}"
  mv "$STATE/docs-branches.new" "$STATE/docs-branches"
}
docs_check() {  # --site-ref REF …
  python3 "$SCRIPTS/docs_check.py" --app "$REPO_ROOT" --prev-tag "v$(cat "$STATE/prev")" --head "$(sha)" --version "$VERSION" \
    --website "$WEBSITE" "$@" ${DOCS_REVIEWED:+--reviewed "$DOCS_REVIEWED"} \
    || fail "a changed tool's docs page was not updated (above): update it on a website docs branch, or rerun with --docs-reviewed \"why the page still holds\""
}
# Every release checks whether the docs follow the app (user decision 2026-11-26):
# each tool it changes must have its rawtonic.cc/docs page updated (en and de) on
# what the website ships with it — or --docs-reviewed says why the page still holds.
# The website's finished docs branches (docs-*, local or on origin) go out with the
# release: stage site merges the commits checked here (STATE/docs-branches).
st_docs() {
  need preflight bump
  website_clone
  git -C "$WEBSITE" fetch -q --prune origin || fail "fetch the website"
  docs_gate ${DOCS_BRANCHES[@]+"${DOCS_BRANCHES[@]}"}
}

worktree_at() {  # DIR SHA
  if [ -d "$1" ]; then
    [ "$(git -C "$1" rev-parse HEAD)" = "$2" ] || fail "$1 exists at another commit; remove it or use another work folder"
  else
    git -C "$REPO_ROOT" worktree add --detach "$1" "$2" || fail "worktree $1"
  fi
  (cd "$1" && npm ci --no-audit --no-fund) || fail "npm ci in $1"
}
st_source() { need bump; worktree_at "$WT" "$(sha)"; worktree_at "$WTQA" "$(sha)"; }

st_prev() {
  need preflight
  local p; p=$(cat "$STATE/prev")
  mkdir -p "$PREVD"
  gh release download "v$p" -R "$GH_REPO" -D "$PREVD" --skip-existing \
    -p '*_aarch64.dmg' -p '*_x86_64.dmg' -p '*_amd64.AppImage' -p '*.tar.*' || fail "download v$p"
  local arch dmg mp
  for arch in aarch64 x86_64; do
    dmg=$(ls "$PREVD"/*_"$arch".dmg) || fail "v$p has no $arch DMG"
    rm -rf "${PREVD:?}/$arch"; mkdir -p "$PREVD/$arch"
    mp=$(mktemp -d "$PREVD/mnt.XXXX")
    hdiutil attach -nobrowse -readonly -mountpoint "$mp" "$dmg" >/dev/null || fail "mount $dmg"
    ditto "$mp/Rawtonic.app" "$PREVD/$arch/Rawtonic.app"; hdiutil detach "$mp" >/dev/null; rmdir "$mp"
    echo "v$p $arch: $(defaults read "$PREVD/$arch/Rawtonic.app/Contents/Info.plist" CFBundleShortVersionString)"
  done
  ls -la "$PREVD"
}

mac_build() {  # arm64 | x86_64
  need source
  local arch=$1 script=package:mac dmg=$WT/target/release/bundle/dmg/Rawtonic_${VERSION}_aarch64.dmg name=aarch64
  [ "$arch" = x86_64 ] && script=package:mac:intel dmg=$WT/target/x86_64-apple-darwin/release/bundle/dmg/Rawtonic_${VERSION}_x86_64.dmg name=x86_64
  rm -f "$dmg"
  cd "$WT" || fail "no $WT"
  # The credentials stay in this subshell; the creds stage checks the logs.
  # shellcheck disable=SC1090
  ( set -a; . "$SIGNING_ENV"; set +a; locked env RAWTONIC_BUNDLE_ONNX=1 npm run "$script" ) || fail "$script"
  [ -f "$dmg" ] || fail "no $dmg"
  mkdir -p "$ASSETS"; cp "$dmg" "$ASSETS/"
  # The in-app update package: the same signed, notarized and stapled app
  # (Tauri's updater unpacks Rawtonic.app from it); no AppleDouble files.
  local bundle; bundle=$(dirname "$(dirname "$dmg")")/macos
  [ -d "$bundle/Rawtonic.app" ] || fail "no $bundle/Rawtonic.app"
  COPYFILE_DISABLE=1 tar --no-mac-metadata -czf "$ASSETS/Rawtonic_${VERSION}_$name.app.tar.gz" -C "$bundle" Rawtonic.app || fail "update package"
  ls -la "$ASSETS/$(basename "$dmg")" "$ASSETS/Rawtonic_${VERSION}_$name.app.tar.gz"
}
st_mac_arm64() { mac_build arm64; }
st_mac_x86_64() { mac_build x86_64; }

exports() {  # APP OUTDIR HOME — default JPEG exports of every photo
  local app=$1 out=$2 home=$3 f b s c
  mkdir -p "$out" "$home"; load_photos
  for f in "${PHOTO_LIST[@]}"; do b=$(basename "$f"); s=$(date +%s)
    HOME=$home "$app/Contents/MacOS/rawtonic-app" export "$f" --output "$out/$b.jpg" --format jpeg > "$out/$b.log" 2>&1 < /dev/null; c=$?
    echo "export $b exit $c $(( $(date +%s) - s ))s $(stat -f %z "$out/$b.jpg" 2>/dev/null) $(shasum -a 256 "$out/$b.jpg" 2>/dev/null | cut -c1-16)"
    [ "$c" = 0 ] && [ -s "$out/$b.jpg" ] || echo "EXPORT-FAILED $b"
  done
}
dmg_smoke() {  # aarch64 | x86_64
  local arch=$1 lipo=arm64; [ "$arch" = x86_64 ] && lipo=x86_64
  need "mac-$([ "$arch" = aarch64 ] && echo arm64 || echo x86_64)" prev
  local s=$WORK/smoke-$arch d mp a line bad=0
  rm -rf "${s:?}"; mkdir -p "$s/apps"
  cp "$ASSETS/Rawtonic_${VERSION}_$arch.dmg" "$s/"; d=$s/Rawtonic_${VERSION}_$arch.dmg
  # A browser's quarantine flag: Gatekeeper must accept the notarized DMG and app with it set.
  xattr -w com.apple.quarantine "0083;$(printf %x "$(date +%s)");Safari;$(uuidgen)" "$d"
  line=$(spctl -a -t open --context context:primary-signature -vv "$d" 2>&1 | tr '\n' ' '); echo "spctl dmg: $line"
  [[ $line == *accepted*"source=Notarized Developer ID"* ]] || { echo "BAD dmg not accepted"; bad=1; }
  line=$(xcrun stapler validate "$d" 2>&1 | tail -1); echo "stapler dmg: $line"; [[ $line == *worked* ]] || bad=1
  mp=$(mktemp -d "$s/mnt.XXXX")
  hdiutil attach -nobrowse -readonly -mountpoint "$mp" "$d" >/dev/null || fail "mount"
  ditto "$mp/Rawtonic.app" "$s/apps/Rawtonic.app"; hdiutil detach "$mp" >/dev/null; rmdir "$mp"
  a=$s/apps/Rawtonic.app
  line=$(xattr -p com.apple.quarantine "$a" 2>/dev/null | cut -d';' -f1); echo "app quarantine inherited: $line"; [ -n "$line" ] || bad=1
  line=$(spctl -a -t exec -vv "$a" 2>&1 | tr '\n' ' '); echo "spctl app: $line"
  [[ $line == *accepted*"source=Notarized Developer ID"* ]] || { echo "BAD app not accepted"; bad=1; }
  codesign --verify --deep --strict "$a" && echo "codesign: ok" || bad=1
  line=$(xcrun stapler validate "$a" 2>&1 | tail -1); echo "stapler app: $line"; [[ $line == *worked* ]] || bad=1
  line=$(lipo -archs "$a/Contents/MacOS/rawtonic-app"); echo "arch: $line"; [ "$line" = "$lipo" ] || bad=1
  line=$(grep -c -a relay.rawtonic.cc "$a/Contents/MacOS/rawtonic-app"); echo "relay strings: $line"; [ "$line" -ge 1 ] || bad=1
  line=$(defaults read "$a/Contents/Info.plist" CFBundleShortVersionString); echo "version: $line"; [ "$line" = "$VERSION" ] || bad=1
  exports "$a" "$s/out" "$s/home" | tee "$s/exports.txt"
  exports "$PREVD/$arch/Rawtonic.app" "$s/out-prev" "$s/home-prev" > "$s/exports-prev.txt"
  grep -q EXPORT-FAILED "$s/exports.txt" && bad=1
  compare_dirs "$s/out-prev" "$s/out" "v$(cat "$STATE/prev")" || [ "$ACCEPT_DIFF" = 1 ] || bad=1
  if [ "$arch" = x86_64 ] && [ -d "$WORK/smoke-aarch64/out" ]; then
    echo "Intel vs Apple Silicon (X-Trans may differ slightly; informational):"
    compare_dirs "$WORK/smoke-aarch64/out" "$s/out" "arm64" || true
  fi
  originals_unchanged
  [ "$bad" = 0 ] || fail "dmg smoke $arch"
  echo "dmg smoke $arch: ok"
}
compare_dirs() {  # OLD NEW LABEL
  local f b n=0 same=0
  for f in "$2"/*.jpg; do b=$(basename "$f"); n=$((n + 1))
    if cmp -s "$1/$b" "$f"; then same=$((same + 1)); else echo "  DIFF vs $3: $b"; fi
  done
  echo "  $same/$n exports identical to $3"; [ "$same" = "$n" ]
}
st_dmg_arm64() { dmg_smoke aarch64; }
st_dmg_x86_64() { dmg_smoke x86_64; }

st_ident() {
  need dmg-arm64 prev
  local old=$PREVD/aarch64/Rawtonic.app/Contents/MacOS/rawtonic-app new=$WORK/smoke-aarch64/apps/Rawtonic.app/Contents/MacOS/rawtonic-app
  local i=$WORK/ident f b r k n=0 same=0 diff=0 failed=0 ho hn
  rm -rf "${i:?}"; mkdir -p "$i/out" "$i/home-old" "$i/home-new"
  one() {  # APP HOME PHOTO RECIPE → hash
    HOME=$2 "$1" export "$3" --output "$i/out/x.tif" --format tiff --tiff-bit-depth 16 --adjustments "$4" > "$i/out/x.log" 2>&1 < /dev/null
    shasum -a 256 "$i/out/x.tif" 2>/dev/null | cut -c1-16; rm -f "$i/out/x.tif"
  }
  load_photos
  for f in "${PHOTO_LIST[@]}"; do b=$(basename "$f")
    for r in "$RECIPES"/*.json; do k=$(basename "$r" .json); n=$((n + 1))
      ho=$(one "$old" "$i/home-old" "$f" "$r"); hn=$(one "$new" "$i/home-new" "$f" "$r")
      if [ -n "$ho" ] && [ "$ho" = "$hn" ]; then same=$((same + 1)); continue; fi
      if [ -z "$ho" ] || [ -z "$hn" ]; then failed=$((failed + 1)); echo "FAILED $b $k old=$ho new=$hn"; continue; fi
      # Confirm with fresh homes: a cache left by an earlier export is not the cause.
      rm -rf "$i/h1" "$i/h2"; mkdir -p "$i/h1" "$i/h2"
      ho=$(one "$old" "$i/h1" "$f" "$r"); hn=$(one "$new" "$i/h2" "$f" "$r")
      if [ -z "$ho" ] || [ -z "$hn" ]; then failed=$((failed + 1)); echo "FAILED with fresh homes $b $k old=$ho new=$hn"
      elif [ "$ho" = "$hn" ]; then same=$((same + 1)); echo "same with fresh homes: $b $k"; else diff=$((diff + 1)); echo "DIFF $b $k"; fi
    done
  done
  echo "ident: $n pairs, $same identical, $diff differ, $failed failed (v$(cat "$STATE/prev") vs $VERSION, arm64, 16-bit TIFF)"
  originals_unchanged
  [ "$failed" = 0 ] || fail "exports failed"
  [ "$diff" = 0 ] || [ "$ACCEPT_DIFF" = 1 ] || fail "saved recipes export differently (--accept-ident-diff only for a documented export change)"
}

st_qa_app() {
  require_qa_id
  need source
  cd "$WTQA" || fail "no $WTQA"
  export CARGO_TARGET_DIR=$WORK/qatarget RAWTONIC_BUNDLE_ONNX=1 VITE_RAWTONIC_QA=1
  local conf; conf=$(printf '{"identifier":"%s","productName":"Rawtonic QA release"}' "$QA_ID")
  locked bash -c "scripts/tether/bundle_helper.sh && npx tauri build --features qa-control --bundles app \
    --config '$CARGO_TARGET_DIR/tether-bundle/tauri.tether.conf.json' --config '$conf' && \
    cargo build --release --locked -p rawtonic-cli" || fail "QA build"
  local app="$CARGO_TARGET_DIR/release/bundle/macos/Rawtonic QA release.app"
  [ "$(strings "$app/Contents/MacOS/rawtonic-app" | grep -c 'assets/qaControl')" -gt 0 ] || fail "the QA bundle has no QA bridge (dist/ replaced during the build?)"
  rm -rf "$WORK/gui-app"; mkdir -p "$WORK/gui-app"
  ditto "$app" "$WORK/gui-app/Rawtonic QA release.app"; cp "$CARGO_TARGET_DIR/release/rawtonic" "$WORK/gui-app/"
  echo "QA app: $(defaults read "$WORK/gui-app/Rawtonic QA release.app/Contents/Info.plist" CFBundleIdentifier)"
}
st_gui() {
  need qa-app
  local raw=${RAWTONIC_GUI_RAW:-$(photos | grep -iE '\.cr3$' | head -1)}
  [ -f "$raw" ] || fail "no CR3 for the GUI smoke (RAWTONIC_GUI_RAW)"
  python3 "$SCRIPTS/gui_smoke.py" --app "$WORK/gui-app/Rawtonic QA release.app" --cli "$WORK/gui-app/rawtonic" \
    --raw "$raw" --port "$QA_PORT" --version "$VERSION" --work "$WORK/gui" || fail "GUI smoke"
  originals_unchanged
}

# Drags, releases, next slider and photo switch against beta.4 (user decision
# 2026-12-22).
st_speed() {
  need qa-app
  "$REPO_ROOT/scripts/speed-gate.sh" --full --candidate "$(sha)" \
    || fail "the speed gate did not pass (above); over a limit only on the user's word, value by value: scripts/speed-gate/accepted.tsv"
}

# Documentation screenshots made by this release's QA build (scripts/docs-shots/):
# what the website's docs show is always the released interface. A failed shot or
# a website place without a shot is listed; the stage fails only when the app
# could not be run at all, and then site keeps the website's earlier screenshots.
clear_docs_shots_cache() {
  local library=${HOME:?}/Library
  local cache=$library/Caches/$QA_ID
  if [ -L "$library" ] || [ -L "$library/Caches" ] || [ -L "$cache" ]; then
    echo "FAIL: refusing to clear the Core ML cache through a symlink: $cache"
    return 1
  fi
  echo "clearing the QA Core ML cache: $cache/com.apple.e5rt.e5bundlecache"
  rm -rf "$cache/com.apple.e5rt.e5bundlecache"
}

st_docs_shots() (
  local d=$WORK/docs-shots app="$WORK/gui-app/Rawtonic QA release.app"
  if [ "$DOCS_SHOTS" = 1 ] && [ -n "$DOCS_DEMO" ]; then
    require_qa_id
    trap 'rc=$?; clear_docs_shots_cache || exit 1; exit "$rc"' EXIT
  fi
  # Only this run's pictures: none of an earlier run may pass for a shot that fails now.
  rm -rf "$d/png" "$d/en" "$d/de" "$d/result.json"
  if [ "$DOCS_SHOTS" = 0 ]; then echo "skipped (--no-docs-shots): the website keeps its screenshots"; return; fi
  if [ -z "$DOCS_DEMO" ]; then
    echo "skipped: no demo library (RAWTONIC_DOCS_DEMO; docs/RELEASING.md): the website keeps its screenshots"; return
  fi
  need qa-app docs
  [ "$(defaults read "$app/Contents/Info.plist" CFBundleIdentifier)" = "$QA_ID" ] \
    || fail "the screenshot app's identifier must match $QA_ID (rebuild stage qa-app)"
  website_clone
  mkdir -p "$d"
  # The places every page of what the release ships has: origin/main and the docs branches.
  local refs=(origin/main) b c
  while read -r b c; do [ -z "$c" ] || refs+=("$c"); done < "$STATE/docs-branches"
  git -C "$WEBSITE" grep -h -o -E '\{\{shot "[A-Za-z0-9_-]+"' "${refs[@]}" -- pages \
    | sed -E 's/.*\{\{shot "([^"]+)"/\1/' | sort -u > "$d/places.txt"
  echo "screenshot places on the website: $(tr '\n' ' ' < "$d/places.txt")"
  local models=()
  if [ -d "$DOCS_MODELS" ]; then models=(--models "$DOCS_MODELS"); else echo "no model folder $DOCS_MODELS: the AI tools would download their models (scripts/models/install_models.sh $QA_ID)"; fi
  python3 "$REPO_ROOT/scripts/docs-shots/capture.py" --app "$app" \
    --demo "$DOCS_DEMO" --places "$d/places.txt" --out "$d" --port "$QA_PORT" --version "$VERSION" \
    ${models[@]+"${models[@]}"} || fail "the QA app could not be run for the screenshots (above)"
  # The shots this run made (result.json), under the website's names: shot-ID
  # (English interface) and shot-ID-LANG.
  mkdir -p "$d/png"
  python3 - "$d" <<'PY' || fail "copy the screenshots"
import json, shutil, sys
from pathlib import Path
d = Path(sys.argv[1])
for shot in json.loads((d / "result.json").read_text())["shots"]:
    if shot["ok"]:
        name = f"shot-{shot['id']}" + ("" if shot["lang"] == "en" else f"-{shot['lang']}")
        shutil.copyfile(shot["file"], d / "png" / f"{name}.png")
PY
  echo "docs shots for site: $(find "$d/png" -name '*.png' | wc -l | tr -d ' ') file(s) in $d/png"
)

st_relay() {
  need source
  # The relay's schema (services/relay/src/schema.ts): major.minor, aarch64 | x86_64.
  local d=$WORK/relay-e2e os_ver arch
  os_ver=$(sw_vers -productVersion | cut -d. -f1,2); arch=$(uname -m); [ "$arch" = arm64 ] && arch=aarch64
  mkdir -p "$d/src"
  cat > "$d/Cargo.toml" <<EOF
[package]
name = "relay-e2e"
version = "0.0.0"
edition = "2024"
publish = false

[dependencies]
rawtonic-contribute = { path = "$WT/crates/contribute" }
serde_json = "1"
tokio = { version = "1", features = ["rt", "macros"] }

[workspace]
EOF
  cat > "$d/src/main.rs" <<EOF
// Release smoke: an optimized build of the contribution core sends one report
// to the build's relay and deletes it again by its id.
use rawtonic_contribute::client::{BUILD_RELAY_URL, RelayClient};
use rawtonic_contribute::payload::{Channel, prepare};
use rawtonic_contribute::scrub::Scrubber;

#[tokio::main(flavor = "current_thread")]
async fn main() {
    println!("relay: {BUILD_RELAY_URL:?}");
    let client = RelayClient::from_build("$VERSION").expect("no relay in this build");
    let scrubber = Scrubber::for_this_machine();
    let payload = serde_json::json!({
        "schema": 2,
        "app": {"version": "$VERSION", "os": "macos", "osVersion": "$os_ver", "arch": "$arch"},
        "text": "Release smoke test for $VERSION (sent by the maintainer's release check, deleted right away)"
    });
    let prepared = prepare(Channel::Report, payload, &scrubber).expect("prepare");
    let receipt = client.send(&prepared, &scrubber).await.expect("send");
    println!("sent: id={:?} ref={:?}", receipt.id.is_some(), receipt.reference);
    client.delete(receipt.id.as_deref().expect("id")).await.expect("delete");
    println!("deleted");
}
EOF
  (cd "$d" && CARGO_TARGET_DIR=$WORK/relay-target locked cargo run --release -q) | tee "$d/out.txt" || fail "relay round trip"
  grep -q '^deleted$' "$d/out.txt" || fail "the report was not deleted"
}

linux_d() { echo "$LINUX_DIR/$VERSION"; }
st_linux() {
  need bump
  local d; d=$(linux_d)
  remote "mkdir -p $d" || fail "remote folder"
  git -C "$REPO_ROOT" archive --format=tar "$(sha)" | remote "cat > $d/src.tar" || fail "upload source"
  remote_step unpack "$d" || fail "unpack"
  remote_step build "$d" "$LINUX_CACHE" "${RAWTONIC_LINUX_CACHE_SEED:--}" "${LINUX_LOCK:--}" "$VERSION" || fail "AppImage build"
  mkdir -p "$ASSETS"
  local f
  for f in "Rawtonic_${VERSION}_amd64.AppImage" "Rawtonic_${VERSION}_amd64.AppImage.zsync"; do
    remote "cat $d/out/$f" > "$ASSETS/$f" || fail "copy $f"
  done
  (cd "$ASSETS" && remote "cd $d/out && sha256sum Rawtonic_${VERSION}_amd64.AppImage*" | shasum -a 256 -c) || fail "copied AppImage differs"
}
st_linux_smoke() {
  need linux prev
  local d; d=$(linux_d)
  local p; p=$(ls "$PREVD"/*_amd64.AppImage) || fail "no previous AppImage"
  remote "mkdir -p $d/prev && cat > $d/prev/prev.AppImage && chmod +x $d/prev/prev.AppImage" < "$p" || fail "upload previous AppImage"
  if [ "$CANDIDATE" = 1 ]; then
    local image="Rawtonic_${VERSION}_amd64.AppImage"
    (cd "$ASSETS" && remote "cd $d/out && sha256sum $image" | shasum -a 256 -c) || fail "Linux smoke image differs"
  fi
  remote_step smoke "$d" "$LINUX_PHOTOS" "$VERSION" | tee "$WORK/linux-smoke.txt"
  [ "${PIPESTATUS[0]}" = 0 ] || fail "Linux smoke"
  if grep -q 'DIFF-vs-prev' "$WORK/linux-smoke.txt"; then [ "$ACCEPT_DIFF" = 1 ] || fail "host exports differ from the previous AppImage"; fi
}

st_windows() {
  need bump
  local s; s=$(sha); local w=$WORK/win id="" i
  mkdir -p "$w"
  if [ -f "$STATE/windows-run" ]; then
    id=$(cat "$STATE/windows-run")
    # A remembered run that failed is not waited for again: a rerun starts a new one.
    case $(gh run view "$id" -R "$GH_REPO" --json conclusion -q .conclusion) in
      failure|cancelled|timed_out|startup_failure) echo "run $id failed earlier; starting a new one"; id=""; rm -f "$STATE/windows-run";;
    esac
  fi
  if [ -z "$id" ]; then
    git -C "$REPO_ROOT" push -q origin "$s:refs/heads/$BUILD_BRANCH" || fail "push $BUILD_BRANCH"
    local since; since=$(date -u +%FT%TZ)
    gh workflow run windows-installer.yml -R "$GH_REPO" --ref "$BUILD_BRANCH" || fail "workflow run"
    for i in $(seq 30); do
      id=$(gh run list -R "$GH_REPO" --workflow windows-installer.yml --branch "$BUILD_BRANCH" --event workflow_dispatch \
        --json databaseId,headSha,createdAt -q "[.[] | select(.headSha == \"$s\" and .createdAt >= \"$since\")][0].databaseId")
      [ -n "$id" ] && break; sleep 10
    done
    [ -n "$id" ] || fail "the workflow run did not appear"
    echo "$id" > "$STATE/windows-run"
  fi
  echo "run https://github.com/$GH_REPO/actions/runs/$id"
  local st=""
  for i in $(seq 240); do
    st=$(gh run view "$id" -R "$GH_REPO" --json status,conclusion -q '.status + " " + .conclusion')
    [[ $st == completed* ]] && break; sleep 60
  done
  echo "run $id: $st"
  gh run view "$id" -R "$GH_REPO" --log > "$w/run.log" 2>&1
  [ "$st" = "completed success" ] || fail "the Windows run did not succeed"
  local kind
  for kind in nsis msi portable; do
    grep -q "$kind WARP refused cleanly (exit 1)" "$w/run.log" && echo "$kind export: WARP refused cleanly (exit 1)" \
      || grep -q "$kind export exit 0" "$w/run.log" || fail "the $kind log shows neither the WARP refusal nor an export"
  done
  for kind in nsis msi; do grep -q "$kind uninstaller exit 0" "$w/run.log" || fail "no '$kind uninstaller exit 0'"; done
  rm -rf "$w/artifact" "$w/defender"
  gh run download "$id" -R "$GH_REPO" -n windows-installer -D "$w/artifact" || fail "download"
  gh run download "$id" -R "$GH_REPO" -n windows-defender -D "$w/defender" || fail "download the Defender verdicts"
  (cd "$w/artifact" && shasum -a 256 -c SHA256SUMS-windows.txt) || fail "checksum"
  local exe="Rawtonic_${VERSION}_x64-setup.exe" msi="Rawtonic_${VERSION}_x64.msi" zip="Rawtonic_${VERSION}_x64-portable.zip" f
  for f in "$exe" "$msi" "$zip"; do [ -f "$w/artifact/$f" ] || fail "no $f"; done
  # Evidence from one runner, not proof (windows-installer.yml); the MSI is the
  # website's Windows download, so it must scan clean there.
  cat "$w/defender/defender-verdicts.txt"
  grep -qx "defender: $msi: clean (exit 0)" "$w/defender/defender-verdicts.txt" || fail "Defender did not report $msi clean"
  grep -v ': clean (exit 0)$' "$w/defender/defender-verdicts.txt" | sed 's/^/WARNING: /' || true
  # The relay address in the installed binary (7z unpacks the NSIS installer; on the Linux host).
  local d; d=$(linux_d)
  remote "rm -rf $d/win && mkdir -p $d/win && cat > $d/win/setup.exe && cd $d/win && 7z x -y -ox setup.exe >/dev/null && grep -c -a relay.rawtonic.cc x/rawtonic-app.exe" \
    < "$w/artifact/$exe" > "$w/relay.txt" || fail "relay string check"
  echo "relay strings in rawtonic-app.exe: $(cat "$w/relay.txt")"; [ "$(cat "$w/relay.txt")" -ge 1 ] || fail "no relay address"
  mkdir -p "$ASSETS"; cp "$w/artifact/$exe" "$w/artifact/$msi" "$w/artifact/$zip" "$w/artifact/SHA256SUMS-windows.txt" "$ASSETS/"
  windows_symbols "$id" "$w" "$zip"
  git -C "$REPO_ROOT" push -q origin --delete "$BUILD_BRANCH" && echo "deleted $BUILD_BRANCH" || echo "note: $BUILD_BRANCH not deleted"
}

# The release's rawtonic-app.exe and its PDB (artifact windows-symbols), for
# symbolizing crash reports (docs/DEVELOPMENT.md): checked to be the executable
# the downloads carry, then kept as a release of the private repository
# $RAWTONIC_SYMBOLS_REPO (never a public asset); without it only in WORK.
windows_symbols() {
  local id=$1 w=$2 zip=$3 sum inner
  rm -rf "$w/symbols"
  gh run download "$id" -R "$GH_REPO" -n windows-symbols -D "$w/symbols" || fail "download the symbols"
  [ -f "$w/symbols/rawtonic_app.pdb" ] || fail "no rawtonic_app.pdb in the symbols"
  sum=$(shasum -a 256 "$w/symbols/rawtonic-app.exe" | cut -d' ' -f1)
  inner=$(unzip -p "$w/artifact/$zip" Rawtonic/rawtonic-app.exe | shasum -a 256 | cut -d' ' -f1)
  [ "$sum" = "$inner" ] || fail "the symbols' rawtonic-app.exe is not the one in $zip"
  (cd "$w/symbols" && rm -f "../windows-symbols.zip" && zip -q -9 "../windows-symbols.zip" rawtonic-app.exe rawtonic_app.pdb SYMBOLS.txt) || fail "zip the symbols"
  if [ -z "$SYMBOLS_REPO" ]; then
    echo "WARNING: RAWTONIC_SYMBOLS_REPO not set: the Windows symbols stay only in $w/windows-symbols.zip"
    return 0
  fi
  [ "$(gh repo view "$SYMBOLS_REPO" --json visibility -q .visibility)" = PRIVATE ] || fail "$SYMBOLS_REPO is not private"
  local stag="symbols-$TAG" asset="$w/rawtonic-$VERSION-windows-symbols.zip"
  cp "$w/windows-symbols.zip" "$asset"
  if gh release view "$stag" -R "$SYMBOLS_REPO" >/dev/null 2>&1; then
    gh release upload "$stag" -R "$SYMBOLS_REPO" --clobber "$asset" || fail "upload the symbols"
  else
    gh release create "$stag" -R "$SYMBOLS_REPO" --title "Windows symbols $VERSION" \
      --notes "rawtonic-app.exe and rawtonic_app.pdb of $VERSION (sha256 of the executable $sum)." "$asset" || fail "store the symbols"
  fi
  echo "Windows symbols kept as $SYMBOLS_REPO release $stag"
}

# The in-app update (user decision 2026-11-18): every platform's package is
# signed here with Rawtonic's updater key (never on CI), and latest.json names
# them among this release's files. The app carries the public key
# (tauri.conf.json plugins.updater.pubkey) and installs only what it signed.
st_updater() {
  need mac-arm64 mac-x86_64 linux windows
  local u=$WORK/updater arch a line bad=0 pub base=https://github.com/$GH_REPO/releases/download/$TAG/
  rm -rf "${u:?}"; mkdir -p "$u"
  # The update package must be the notarized app the DMG carries.
  for arch in aarch64 x86_64; do
    mkdir -p "$u/$arch"
    tar -xzf "$ASSETS/Rawtonic_${VERSION}_$arch.app.tar.gz" -C "$u/$arch" || fail "unpack the $arch update package"
    a=$u/$arch/Rawtonic.app
    [ "$(ls "$u/$arch")" = Rawtonic.app ] || { echo "BAD $arch package holds more than Rawtonic.app"; bad=1; }
    codesign --verify --deep --strict "$a" && echo "$arch codesign: ok" || bad=1
    line=$(xcrun stapler validate "$a" 2>&1 | tail -1); echo "$arch stapler: $line"; [[ $line == *worked* ]] || bad=1
    line=$(spctl -a -t exec -vv "$a" 2>&1 | tr '\n' ' '); echo "$arch spctl: $line"
    [[ $line == *accepted*"source=Notarized Developer ID"* ]] || bad=1
    line=$(defaults read "$a/Contents/Info.plist" CFBundleShortVersionString); echo "$arch version: $line"; [ "$line" = "$VERSION" ] || bad=1
    rm -rf "${u:?}/$arch"
  done
  [ "$bad" = 0 ] || fail "macOS update packages"
  local files=("Rawtonic_${VERSION}_aarch64.app.tar.gz" "Rawtonic_${VERSION}_x86_64.app.tar.gz"
    "Rawtonic_${VERSION}_amd64.AppImage" "Rawtonic_${VERSION}_x64-setup.exe") f
  for f in "${files[@]}"; do [ -f "$ASSETS/$f" ] || fail "no $f"; done
  cd "$WT" || fail "no $WT"
  # The key's password stays in this subshell; the creds stage checks the logs.
  # shellcheck disable=SC1090
  ( set -a; . "$SIGNING_ENV"; set +a
    for f in "${files[@]}"; do
      rm -f "$ASSETS/$f.sig"
      npx tauri signer sign --app-version "$VERSION" "$ASSETS/$f" > /dev/null || exit 1
      mv "$ASSETS/$f.sig" "$u/"
    done ) || fail "tauri signer sign"
  python3 "$SCRIPTS/updater_manifest.py" make --version "$VERSION" --base-url "$base" \
    --pub-date "$(date -u +%FT%TZ)" --notes "Rawtonic $VERSION: https://github.com/$GH_REPO/releases/tag/$TAG" \
    --sig-dir "$u" --out "$ASSETS/latest.json" \
    "darwin-aarch64-app=${files[0]}" "darwin-x86_64-app=${files[1]}" \
    "linux-x86_64-appimage=${files[2]}" "windows-x86_64-nsis=${files[3]}" || fail "latest.json"
  pub=$(git -C "$REPO_ROOT" show "$(sha):src-tauri/tauri.conf.json" | python3 -c 'import json,sys;print(json.load(sys.stdin)["plugins"]["updater"]["pubkey"])') \
    || fail "no updater public key in the release commit"
  python3 "$SCRIPTS/updater_manifest.py" verify --manifest "$ASSETS/latest.json" --pubkey "$pub" --version "$VERSION" \
    --base-url "$base" --dir "$ASSETS" --expect darwin-aarch64-app darwin-x86_64-app linux-x86_64-appimage windows-x86_64-nsis \
    || fail "latest.json does not verify with the app's public key"
}

st_creds() {
  # Values only, never printed: every credential except the identity, whose hash is public (codesign output).
  local names name val n total=0 f
  names=$(sed -nE 's/^[[:space:]]*(export[[:space:]]+)?((APPLE|TAURI_SIGNING_PRIVATE_KEY)[A-Z_]*)=.*/\2/p' "$SIGNING_ENV" \
    | grep -vx -e APPLE_SIGNING_IDENTITY -e TAURI_SIGNING_PRIVATE_KEY_PATH)
  [ -n "$names" ] || fail "no credential names found in $SIGNING_ENV"
  for f in "$LOGS"/* "$WORK"/smoke-*/apps/Rawtonic.app/Contents/MacOS/rawtonic-app "$WORK/notes.md" "$ASSETS/latest.json"; do
    [ -f "$f" ] || continue
    n=0
    for name in $names; do
      # shellcheck disable=SC1090
      val=$(set -a; . "$SIGNING_ENV"; printenv "$name")
      # (grep -c exits 1 on no match; set -e would end the stage)
      if [ ${#val} -ge 6 ]; then n=$((n + $(grep -c -a -F -- "$val" "$f" || true))); fi
    done
    # The updater's private key itself (one base64 line in its file).
    # shellcheck disable=SC1090
    val=$(set -a; . "$SIGNING_ENV"; cat "${TAURI_SIGNING_PRIVATE_KEY_PATH:-/dev/null}" 2>/dev/null)
    if [ ${#val} -ge 6 ]; then n=$((n + $(grep -c -a -F -- "$val" "$f" || true))); fi
    [ "$n" = 0 ] || echo "credential values in $(basename "$f"): $n"
    total=$((total + n))
  done
  echo "credential values found: $total (in $LOGS, the apps, the notes)"
  [ "$total" = 0 ] || fail "credentials leaked"
  if command -v gitleaks >/dev/null; then gitleaks dir "$LOGS" --no-banner --redact || fail "gitleaks"; fi
}

st_sums() {
  need dmg-arm64 dmg-x86_64 linux windows updater prev
  local pins; pins=$(git -C "$REPO_ROOT" show "$(sha):scripts/tether/build_libgphoto2.sh")
  local lib url want file
  for lib in LIBUSB LIBTOOL GPHOTO; do
    url=$(sed -n "s/^${lib}_URL=//p" <<< "$pins"); want=$(sed -n "s/^${lib}_SHA=//p" <<< "$pins")
    file=$(basename "$url")
    if [ ! -f "$ASSETS/$file" ]; then
      if [ -f "$PREVD/$file" ]; then cp "$PREVD/$file" "$ASSETS/"; else curl -fsSL -o "$ASSETS/$file" "$url" || fail "download $url"; fi
    fi
    [ "$(shasum -a 256 "$ASSETS/$file" | cut -d' ' -f1)" = "$want" ] || fail "$file does not match its pin"
    echo "LGPL source $file: pin ok"
  done
  (cd "$ASSETS" && rm -f SHA256SUMS.txt && shasum -a 256 -- * > "$WORK/SHA256SUMS.txt" && mv "$WORK/SHA256SUMS.txt" .) || fail "sums"
  cat "$ASSETS/SHA256SUMS.txt"
}

st_notes() {
  need sums
  local p; p=$(cat "$STATE/prev")
  gh release view "v$p" -R "$GH_REPO" --json body -q .body > "$WORK/prev-body.md" || fail "previous notes"
  git -C "$REPO_ROOT" show "$(sha):CHANGELOG.md" > "$WORK/CHANGELOG.md"
  python3 "$SCRIPTS/notes.py" --version "$VERSION" --prev "$p" --changelog "$WORK/CHANGELOG.md" \
    --prev-body "$WORK/prev-body.md" --sums "$ASSETS/SHA256SUMS.txt" > "$WORK/notes.md" || fail "notes"
  grep -n -F -e "$HOME" "$WORK/notes.md" && fail "the notes name a private path"
  [ ${#SSH[@]} -gt 0 ] && grep -n -F -e "${SSH[${#SSH[@]}-1]}" "$WORK/notes.md" && fail "the notes name the Linux host"
  wc -c "$WORK/notes.md"
}

# The website follows the release (user decision 2026-11-19): its release.json
# gets this release's facts on the branch release-VERSION of the website clone,
# where the release's What's new (whatsNew, written with the CHANGELOG section)
# already is; the website's strict build must pass. Published and deployed only
# by --publish.
st_site() {
  need sums notes docs
  website_clone
  git -C "$WEBSITE" fetch -q --prune origin || fail "fetch the website"
  if [ ! -d "$WEBWT" ]; then
    if git -C "$WEBSITE" rev-parse -q --verify "refs/heads/$WEB_BRANCH" >/dev/null; then
      git -C "$WEBSITE" worktree add "$WEBWT" "$WEB_BRANCH" || fail "worktree of $WEB_BRANCH (checked out elsewhere?)"
    elif git -C "$WEBSITE" rev-parse -q --verify "refs/remotes/origin/$WEB_BRANCH" >/dev/null; then
      git -C "$WEBSITE" worktree add -b "$WEB_BRANCH" "$WEBWT" "origin/$WEB_BRANCH" || fail "worktree of origin/$WEB_BRANCH"
    else
      echo "no website branch $WEB_BRANCH yet: starting it from origin/main (whatsNew still has to be written)"
      git -C "$WEBSITE" worktree add -b "$WEB_BRANCH" "$WEBWT" origin/main || fail "worktree"
    fi
  fi
  [ "$(git -C "$WEBWT" branch --show-current)" = "$WEB_BRANCH" ] || fail "$WEBWT is not on $WEB_BRANCH"
  # The docs the release carries: the branches stage docs chose (to choose
  # again: --only docs), at the commits it checked. A branch changed since (a
  # conflict resolved on it) is checked again first.
  local b before chosen=(); before=$(cat "$STATE/docs-branches")
  while read -r b _; do [ -z "$b" ] || chosen+=("$b"); done < "$STATE/docs-branches"
  [ ${#chosen[@]} -gt 0 ] || chosen=(none)
  docs_gate "${chosen[@]}"
  [ "$before" = "$(cat "$STATE/docs-branches")" ] || echo "the docs branches changed since stage docs: checked again (above)"
  local c
  while read -r b c; do
    [ -n "$b" ] || continue
    if git -C "$WEBWT" merge-base --is-ancestor "$c" HEAD; then echo "docs branch $b: already in $WEB_BRANCH"; continue; fi
    git -C "$WEBWT" merge -q --no-ff -m "Merge $b into $WEB_BRANCH: docs for $VERSION" "$c" \
      || { git -C "$WEBWT" merge --abort; fail "merge the docs branch $b into $WEB_BRANCH (resolve on $b, then --from site)"; }
    echo "docs branch $b ($c) merged"
  done < "$STATE/docs-branches"
  # What ships is the merged tree: check it once more (merges can undo each other).
  echo "docs check of the merged website branch:"
  docs_check --site-ref "$(git -C "$WEBWT" rev-parse HEAD)"
  echo "website branch $WEB_BRANCH at $(git -C "$WEBWT" log -1 --format='%h %s')"
  # This release's documentation screenshots (stage docs-shots), if it made any.
  # Nothing but what this stage writes may be uncommitted (a rerun after a failed
  # attempt finds its own release.json and screenshot files, which it writes anew).
  local png=$WORK/docs-shots/png shots=0 status other f n
  [ "$DOCS_SHOTS" = 1 ] && [ -f "$STATE/docs-shots.ok" ] && [ -n "$(find "$png" -name '*.png' 2>/dev/null | head -1)" ] && shots=1
  # The files this run writes: release.json, and the screenshots made from this
  # run's captures (images.sh writes them anew). Anything else uncommitted stops it.
  local mine=(release.json)
  if [ "$shots" = 1 ]; then
    for f in "$png"/*.png; do n=$(basename "$f" .png)
      mine+=("site/assets/$n.jpg" "site/assets/$n-720.avif" "site/assets/$n-1440.avif" "site/assets/$n-720.webp" "site/assets/$n-1440.webp")
    done
  fi
  status=$(git -C "$WEBWT" status --porcelain --untracked-files=all) || fail "git status of $WEBWT"
  other=$(awk '{print $NF}' <<< "$status" | grep -vxF -f <(printf '%s\n' "${mine[@]}") || true)
  [ -z "$other" ] || fail "$WEBWT has changes this stage did not make (commit or remove them): $(echo "$other" | tr '\n' ' ')"
  if [ "$shots" = 1 ]; then
    (cd "$WEBWT" && scripts/images.sh "$png") || fail "scripts/images.sh (ImageMagick 7 and cwebp)"
    # Only the files made from this run's captures.
    local files=("${mine[@]:1}")
    git -C "$WEBWT" add -- "${files[@]}" || fail "git add"
    if git -C "$WEBWT" diff --cached --quiet; then echo "the screenshots are unchanged"
    else git -C "$WEBWT" commit -q -m "docs: screenshots of $VERSION" -- "${files[@]}" || fail "commit"; fi
  else
    echo "no new documentation screenshots (--no-docs-shots, or stage docs-shots skipped or failed): the website keeps its own"
  fi
  python3 "$SCRIPTS/website.py" write --version "$VERSION" --changelog "$WORK/CHANGELOG.md" --assets "$ASSETS" \
    --release-json "$WEBWT/release.json" || fail "the website's release.json (see above)"
  (cd "$WEBWT" && RAWTONIC_CHANGELOG=$WORK/CHANGELOG.md node scripts/build.mjs --strict) \
    || fail "the website's strict build (above: What's new, or a sentence naming an older release — fix it on $WEB_BRANCH)"
  git -C "$WEBWT" add release.json || fail "git add"
  if git -C "$WEBWT" diff --cached --quiet; then echo "release.json already carries these facts"
  else git -C "$WEBWT" commit -q -m "release: $VERSION" -- release.json || fail "commit"; fi
  [ -z "$(git -C "$WEBWT" status --porcelain)" ] || fail "$WEBWT has uncommitted changes: commit them on $WEB_BRANCH"
  echo "website: $WEB_BRANCH at $(git -C "$WEBWT" rev-parse --short HEAD), ahead of origin/main by $(git -C "$WEBWT" rev-list --count origin/main..HEAD) commit(s); --publish merges and deploys it"
}

st_draft() {
  [ "$DRAFT" = 1 ] || fail "draft disabled"
  need sums notes creds site
  local s; for s in dmg-arm64 dmg-x86_64 ident gui relay speed linux-smoke windows updater; do need "$s"; done
  gh release view "$TAG" -R "$GH_REPO" >/dev/null 2>&1 && fail "$TAG exists already"
  require_gpu_tests "$(sha)"
  require_complete_run "$(sha)"
  # After that wait of up to three hours: main can have turned red meanwhile.
  require_green_main
  gh release create "$TAG" -R "$GH_REPO" --draft --prerelease --target "$(sha)" \
    --title "Rawtonic $VERSION" --notes-file "$WORK/notes.md" "$ASSETS"/* || fail "gh release create"
  gh release view "$TAG" -R "$GH_REPO" --json url,isDraft,assets -q '.url, .isDraft, (.assets[] | .name + " " + (.size|tostring))'
  # Every package the manifest names must be a file of this draft.
  gh release view "$TAG" -R "$GH_REPO" --json assets -q '.assets[].name' > "$WORK/draft-assets.txt" || fail "list the draft's assets"
  local pub; pub=$(git -C "$REPO_ROOT" show "$(sha):src-tauri/tauri.conf.json" | python3 -c 'import json,sys;print(json.load(sys.stdin)["plugins"]["updater"]["pubkey"])')
  python3 "$SCRIPTS/updater_manifest.py" verify --manifest "$ASSETS/latest.json" --pubkey "$pub" --version "$VERSION" \
    --base-url "https://github.com/$GH_REPO/releases/download/$TAG/" --dir "$ASSETS" --names "$WORK/draft-assets.txt" \
    || fail "latest.json names a file the draft lacks"
}

# --- publish (--publish, only on the user's word) ---------------------------
# The commit the tag vVERSION names on origin (an annotated tag's peeled ^{}), or
# nothing when there is none; fails when origin cannot be asked (the stages run
# without errexit, so callers must check).
remote_tag_commit() {
  local refs; refs=$(git -C "$REPO_ROOT" ls-remote --tags origin) || return 1
  awk -v t="refs/tags/$TAG" '$2 == t "^{}" {p = $1} $2 == t {c = $1} END {print (p != "" ? p : c)}' <<< "$refs"
}
# The draft becomes the published prerelease; GitHub makes the tag at the
# draft's commit. Resumable: a published release is checked, not changed.
st_publish() {
  need draft site
  local s; s=$(sha)
  local info; info=$(gh release view "$TAG" -R "$GH_REPO" --json databaseId,isDraft,isPrerelease,targetCommitish \
    -q '[.databaseId, .isDraft, .isPrerelease, .targetCommitish] | map(tostring) | join(" ")') || fail "no release $TAG"
  local id draft pre target; read -r id draft pre target <<< "$info"
  echo "release $TAG: id $id, draft $draft, prerelease $pre, target $target"
  # A tag pushed by hand at another commit would become the release's source.
  local tagged; tagged=$(remote_tag_commit) || fail "cannot list the tags on origin"
  [ -z "$tagged" ] || [ "$tagged" = "$s" ] || fail "a tag $TAG exists on origin at $tagged, not at the built commit $s"
  # Only the tested bytes go out: a file replaced on GitHub during review fails here.
  gh api --paginate "repos/$GH_REPO/releases/$id/assets" --jq '.[] | {name, digest}' > "$WORK/publish-assets.jsonl" || fail "list the release's files"
  python3 "$SCRIPTS/website.py" verify-assets --assets "$ASSETS" "$WORK/publish-assets.jsonl" || fail "the release's files are not the tested ones"
  if [ "$draft" = true ]; then
    [ "$target" = "$s" ] || fail "the draft targets $target, not the built commit $s"
    require_green_main
    # Asked again here: a draft made before the speed gate, or by other means, has no pass.
    "$REPO_ROOT/scripts/speed-gate.sh" --full --passed "$s" || fail "no full speed gate pass for $s (scripts/speed-gate.sh --full --candidate $s)"
    gh api -X PATCH "repos/$GH_REPO/releases/$id" -f tag_name="$TAG" -f target_commitish="$s" \
      -F draft=false -F prerelease=true -q '.html_url' || fail "publish"
  fi
  draft=$(gh release view "$TAG" -R "$GH_REPO" --json isDraft -q .isDraft)
  [ "$draft" = false ] || fail "$TAG is still a draft"
  tagged=$(remote_tag_commit) || fail "cannot list the tags on origin"
  [ "$tagged" = "$s" ] || fail "the tag $TAG on origin is ${tagged:-missing}, not $s"
  echo "published $TAG at $s"
}

# The website branch goes into the website's main (--no-ff, its usual flow) and is deployed.
st_site_deploy() {
  need publish
  website_clone
  [ -d "$WEBWT" ] || fail "no website worktree $WEBWT (stage site)"
  cd "$WEBWT" || fail "no $WEBWT"
  [ -z "$(git status --porcelain)" ] || fail "$WEBWT has uncommitted changes"
  git fetch -q origin || fail "fetch the website"
  if git merge-base --is-ancestor "$WEB_BRANCH" origin/main; then
    echo "$WEB_BRANCH is in origin/main already"
    git checkout -q --detach origin/main || fail "checkout"
  else
    git checkout -q --detach origin/main || fail "checkout"
    git merge -q --no-ff -m "Merge $WEB_BRANCH: $VERSION" "$WEB_BRANCH" || { git merge --abort; fail "merge $WEB_BRANCH into the website's main (resolve on $WEB_BRANCH, then --from site-deploy)"; }
    # The tag exists now: the release history comes from GitHub as on every later build.
    node scripts/build.mjs --strict || fail "the website's strict build of the merge"
    git push -q origin HEAD:main || fail "push the website's main"
    echo "website main: $(git log -1 --format='%h %s')"
  fi
  scripts/deploy.sh || fail "scripts/deploy.sh"
}

# What visitors get: both home pages show this version in the download facts and
# What's new, the update manifest downloads, the four downloads answer.
st_site_verify() {
  need site-deploy
  local v=$WORK/site-verify lang url i ok f
  rm -rf "${v:?}"; mkdir -p "$v"
  for lang in en de; do
    url=$SITE_URL/; [ "$lang" = de ] && url=$SITE_URL/de/
    ok=0
    for i in $(seq 10); do
      curl -fsSL -H 'Cache-Control: no-cache' -H 'Pragma: no-cache' "$url?release=$VERSION-$(date +%s)" -o "$v/$lang.html" \
        && python3 "$SCRIPTS/website.py" verify-page --repo "$GH_REPO" --version "$VERSION" --lang "$lang" "$v/$lang.html" && { ok=1; break; }
      echo "try $i: $url does not show $VERSION yet"; sleep 30
    done
    [ "$ok" = 1 ] || fail "$url does not show $VERSION"
  done
  curl -fsSL "https://github.com/$GH_REPO/releases/download/$TAG/latest.json" -o "$v/latest.json" || fail "latest.json does not download"
  python3 "$SCRIPTS/website.py" verify-manifest --version "$VERSION" "$v/latest.json" || fail "latest.json"
  for f in "Rawtonic_${VERSION}_aarch64.dmg" "Rawtonic_${VERSION}_x86_64.dmg" "Rawtonic_${VERSION}_amd64.AppImage" "Rawtonic_${VERSION}_x64.msi"; do
    curl -fsIL -o /dev/null "https://github.com/$GH_REPO/releases/download/$TAG/$f" || fail "$f does not answer"
    echo "download ok: $f"
  done
  git -C "$WEBSITE" worktree remove "$WEBWT" && git -C "$WEBSITE" branch -d "$WEB_BRANCH" \
    && echo "removed $WEBWT and $WEB_BRANCH" || echo "note: $WEBWT or $WEB_BRANCH not removed"
}

# --- runner -----------------------------------------------------------------
fn_of() { echo "st_${1//-/_}"; }
run_stage() {
  local name=$1 t0 rc
  if [ "$name" = draft ] && [ "$DRAFT" = 0 ]; then say "draft: disabled"; return 0; fi
  if [ -f "$STATE/$name.ok" ]; then say "$name: done earlier, skipped"; touch "$STATE/$name.skipped"; return 0; fi
  say "$name: start (log $LOGS/$name.log)"
  t0=$(date +%s)
  ( set -e; enough_space; "$(fn_of "$name")" ) > "$LOGS/$name.log" 2>&1; rc=$?
  local dt=$(( $(date +%s) - t0 ))
  if [ "$rc" = 0 ]; then echo "$dt" > "$STATE/$name.ok"; rm -f "$STATE/$name.fail"; say "$name: ok ($((dt / 60)) min $((dt % 60)) s)"
  else echo "$dt" > "$STATE/$name.fail"; say "$name: FAILED (exit $rc) — tail of $LOGS/$name.log:"; tail -5 "$LOGS/$name.log" | sed 's/^/    /'; fi
  return $rc
}
chain_mac() {
  run_stage mac-arm64 || return 1
  ( run_stage dmg-arm64 && run_stage ident ) & local smokes=$!
  run_stage mac-x86_64 && run_stage dmg-x86_64
  if run_stage qa-app; then run_stage gui; run_stage docs-shots; fi
  run_stage relay
  # Alone on this Mac: the export checks would share the GPU with it.
  wait $smokes
  if [ -f "$STATE/qa-app.ok" ]; then run_stage speed; fi
}
chain_linux() { run_stage linux && run_stage linux-smoke; }
summary() {
  local s r t total=$(( $(date +%s) - START ))
  printf '\n%-12s %-22s %8s  %s\n' STAGE RESULT TIME LOG
  for s in "${RUN_STAGES[@]}"; do
    if [ -f "$STATE/$s.ok" ]; then t=$(cat "$STATE/$s.ok"); r=ok; [ -f "$STATE/$s.skipped" ] && r="ok (earlier run)"
    elif [ -f "$STATE/$s.fail" ]; then t=$(cat "$STATE/$s.fail"); r=FAILED
    else t=""; r="not run"; fi
    printf '%-12s %-22s %8s  %s\n' "$s" "$r" "${t:+$((t / 60))m$(printf %02d $((t % 60)))s}" "$([ -f "$LOGS/$s.log" ] && echo "$LOGS/$s.log")"
  done
  printf '%-12s %-22s %8s\n' total "this run" "$((total / 60))m$(printf %02d $((total % 60)))s"
  if [ "$PUBLISH" = 0 ]; then
    local prep=$total
    if [ -n "$MAIN_START" ]; then prep=$((MAIN_START - START)); fi
    printf 'this run: preparation %ss, main run %ss (wall time, excludes manual editing)\n' "$prep" "$((total - prep))"
    if [ "$ONLY" = bump ] && [ -f "$STATE/bump.ok" ]; then echo "resume: scripts/release.sh --no-bump --sha $(sha) $VERSION"; fi
  fi
  if [ "$PUBLISH" = 1 ]; then
    [ -f "$STATE/site-verify.ok" ] && echo "Published: https://github.com/$GH_REPO/releases/tag/$TAG and $SITE_URL show $VERSION. By hand: announcements; check README.md against the new CHANGELOG section — features, What it does, keyboard table, limitations, download file names."
    return 0
  fi
  [ "$DRAFT" = 1 ] && [ -f "$STATE/draft.ok" ] && echo "Draft: $(gh release view "$TAG" -R "$GH_REPO" --json url -q .url) — review the notes, the assets and the website branch $WEB_BRANCH ($WEBWT); on the user's word: scripts/release.sh --publish $VERSION"
}

# A pinned prebuild never trusts bare stage markers from an earlier run.
CANDIDATE=0
candidate_record() (
  local branches="" linux_inputs
  if [ ${#DOCS_BRANCHES[@]} -gt 0 ]; then branches=${DOCS_BRANCHES[*]}; fi
  linux_inputs=$(remote "set -eo pipefail; docker --version; cd $LINUX_PHOTOS; sha256sum -c SHA256SUMS --quiet; sha256sum -- ./* | sha256sum") \
    || fail "Linux smoke inputs"
  export WORK WEBSITE VERSION SHA_ARG PREV GH_REPO SIGNING_ENV PHOTOS PHOTO_SUMS RECIPES
  export QA_ID QA_PORT ACCEPT_DIFF DOCS_REVIEWED WEB_BRANCH DOCS_DEMO DOCS_MODELS RAWTONIC_GUI_RAW
  DOCS_DESC="$branches" LINUX_INPUTS="$linux_inputs" python3 "$SCRIPTS/candidate.py" "$1" "${PREBUILD[@]}"
)

candidate_begin() {
  [ "$BUMP" = 0 ] && [ -n "$SHA_ARG" ] && [ -z "$ONLY$FROM" ] \
    || fail "candidate requires a full --no-bump --sha run without --only or --from"
  [ "$DOCS_SHOTS" = 1 ] && [ -d "$DOCS_DEMO" ] || fail "candidate requires documentation screenshots and RAWTONIC_DOCS_DEMO"
  [ -n "$LINUX_PHOTOS" ] && [ -d "$RECIPES" ] && [ -d "$PHOTOS" ] || fail "missing candidate test inputs"
  [ -n "$(photos)" ] || fail "empty candidate photos"
  compgen -G "$RECIPES/*.json" >/dev/null || fail "empty candidate recipes"
  originals_unchanged
  SHA_ARG=$(git -C "$REPO_ROOT" rev-parse --verify "$SHA_ARG^{commit}") || fail "invalid candidate commit"
  if [ -f "$STATE/sha" ] && [ "$(sha)" != "$SHA_ARG" ]; then fail "different commit: rebuild in a new work folder"; fi
  check_release_commit "$SHA_ARG"
  resolve_previous
  [ -f "$SIGNING_ENV" ] || fail "candidate requires signing credentials"
  [ -d "$WEBSITE" ] || fail "missing website clone"
  [ ! -e "$STATE/draft.ok" ] || fail "draft already marked complete"
  local plan
  plan=$(candidate_record begin) || fail "candidate verification failed"
  say "candidate: $plan"
  if [ "$plan" = ready ]; then
    MAIN_START=$(date +%s)
    if [ "$DRAFT" = 1 ]; then
      # Scan the final notes and logs again immediately before upload.
      (set -e; st_creds) || fail "credential check"
      run_stage draft || fail "draft"
    fi
    summary
    exit 0
  fi
  case "$plan" in build|"refresh "*) ;; *) fail "invalid prebuild plan" ;; esac
  # A refresh must be reviewed again before the draft.
  DRAFT=0
}

# The whole run is one function, parsed before it starts: editing this file
# during a run cannot change the running one.
main() {
  if [ "$DRY" = 1 ]; then
    local tail_steps="updater → creds → sums → notes → site → draft"
    echo "release $VERSION (dry run: nothing is changed) — work folder $WORK"
    if [ "$BUMP" = 0 ] && [ -n "$SHA_ARG" ] && [ -z "$ONLY$FROM" ]; then
      echo "candidate: verify pinned inputs, stage evidence and packages on resume; --no-draft records a prebuild through site"
      if [ "$DRAFT" = 0 ]; then tail_steps="updater → sums → notes → site → creds → local verification record"; fi
    fi
    if [ "$PUBLISH" = 1 ]; then echo "publish (only on the user's word): ${PUB_STAGES[*]}"
    else echo "parallel after 'prev': [mac-arm64 → (dmg-arm64, ident) · mac-x86_64 → dmg-x86_64 · qa-app → gui → docs-shots · relay → speed] ∥ [linux → linux-smoke] ∥ [windows]; then $tail_steps; publish later with --publish"; fi
    for s in "${RUN_STAGES[@]}"; do printf '\n[%s]\n  %s\n' "$s" "$(describe "$s")"; done
    exit 0
  fi

  mkdir -p "$STATE" "$LOGS"; chmod 700 "$WORK" "$LOGS"; umask 077
  # One run per version at a time: two would share worktrees, assets and the host's folders.
  if ! mkdir "$WORK/run.lock" 2>/dev/null; then
    local holder; holder=$(cat "$WORK/run.lock/pid" 2>/dev/null)
    if [ -n "$holder" ] && kill -0 "$holder" 2>/dev/null; then echo "release: another run (pid $holder) works on $VERSION" >&2; exit 1; fi
    echo "release: taking over the lock of an ended run (pid ${holder:-?})"
  fi
  echo $$ > "$WORK/run.lock/pid"
  trap 'rm -rf "$WORK/run.lock"' EXIT
  rm -f "$STATE"/*.skipped
  START=$(date +%s); MAIN_START=""
  if [ "$PUBLISH" = 0 ] && { [ -e "$STATE/candidate.json" ] || [ -e "$STATE/candidate.pending" ] ||
      [ -e "$WORK.candidate.sha256" ] || [ -e "$STATE/candidate.required" ] ||
      { [ "$BUMP" = 0 ] && [ "$DRAFT" = 0 ] && [ -n "$SHA_ARG" ] && [ -z "$ONLY$FROM" ]; }; }; then
    CANDIDATE=1
    candidate_begin
  fi
  if [ -n "$FROM" ]; then
    drop=0; for s in "${RUN_STAGES[@]}"; do [ "$s" = "$FROM" ] && drop=1; [ "$drop" = 1 ] && rm -f "$STATE/$s.ok" "$STATE/$s.fail"; done
    case $FROM in preflight|bump|windows) rm -f "$STATE/windows-run";; esac
  fi
  [ -f "$STATE/prev" ] && PREV=${PREV:-$(cat "$STATE/prev")}
  # Without a bump the commit is resolved again on every run, --only runs too
  # (keep_sha refuses a changed one; the stages after it keep their markers).
  if [ "$CANDIDATE" = 0 ] && [ "$BUMP" = 0 ] && [ "$PUBLISH" = 0 ] && [ -f "$STATE/preflight.ok" ] && [ "$ONLY" != bump ]; then
    rm -f "$STATE/bump.ok"; run_stage bump || { summary; exit 1; }
  fi
  if [ -n "$ONLY" ]; then
    rm -f "$STATE/$ONLY.ok"; [ "$ONLY" = windows ] && rm -f "$STATE/windows-run"
    case "$ONLY" in preflight|bump|docs|source) ;; *) MAIN_START=$(date +%s) ;; esac
    run_stage "$ONLY"; rc=$?; summary; exit $rc
  fi
  if [ "$PUBLISH" = 1 ]; then
    for s in "${PUB_STAGES[@]}"; do run_stage "$s" || break; done
    summary
    for s in "${PUB_STAGES[@]}"; do [ -f "$STATE/$s.ok" ] || exit 1; done
    exit 0
  fi
  ok=1
  for s in preflight bump docs source; do run_stage "$s" || { ok=0; break; }; done
  MAIN_START=$(date +%s)
  if [ "$ok" = 1 ]; then run_stage prev || ok=0; fi
  if [ "$ok" = 1 ]; then
    chain_mac & m=$!; chain_linux & l=$!; run_stage windows & w=$!
    wait $m; wait $l; wait $w
    run_stage updater
    if [ "$CANDIDATE" = 1 ]; then
      run_stage sums && run_stage notes && run_stage site && run_stage creds
    else
      run_stage creds; run_stage sums && run_stage notes && run_stage site && run_stage draft
    fi
  fi
  summary
  for s in "${PREBUILD[@]}"; do [ -f "$STATE/$s.ok" ] || exit 1; done
  if [ "$CANDIDATE" = 1 ]; then
    candidate_record finish || fail "could not verify prebuild"
    say "candidate verified. Review the notes, then resume with the same arguments without --no-draft."
  elif [ "$DRAFT" = 1 ]; then
    need draft
  fi
}
main; exit $?
