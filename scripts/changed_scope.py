#!/usr/bin/env python3
"""What a change needs to be tested with.

Used by `check.sh --changed` (while working), `check.sh --selected` (the merge
gate being tried out, docs/DEVELOPMENT.md "Selected checks") and
`.github/workflows/ci.yml` (pushes to main).

Compares the working tree (committed, staged, unstaged and untracked files)
with the merge base of $CHECK_BASE (default origin/main; set it to the parent
branch for stacked work) and prints shell assignments:

  FRONTEND=0|1    frontend gates (typecheck, lint, tests, i18n, build)
  RUST=0|1        Rust gates (fmt, clippy, layering, tests)
  RUST_PKGS=...   the packages whose tests run (space-separated names); empty
                  with RUST=1 means the whole workspace
  DEPS=0|1        cargo deny (manifests, lockfile, deny.toml, vendor/)
  RELAY=0|1       the contribution relay's typecheck and tests (services/relay/)
  PIXELS=0|1      the change can reach a rendered picture, in the app or in an
                  export: renders under the compile limit, byte comparison
                  of exports
  GPU_TESTS=...   names of the ignored GPU tests of the touched modules
  (the artefact gate has its own answer, --artefact-skip-reason)

RUST_PKGS holds each changed package, every package that depends on it, every
package whose sources read a changed file outside their own folder
(`foreign_reads`), and all of SAFETY as soon as one of them, something they
depend on, or a source file that uses them changed.

Files it cannot place select everything, so the scope errs on the safe side.

Other forms:
  --artefact-skip-reason   why the artefact gate is not needed, or nothing
  --ci BASE|full           `name=value` lines for ci.yml's job conditions
  --files F...             judge these paths instead of the change (tests, replay)
  --all-gpu-tests          the names of every selectable ignored GPU test
"""
import functools
import json
import os
import re
import subprocess
import sys
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent

FRONTEND_PREFIXES = ("src/", "public/")
FRONTEND_FILES = {
    "index.html", "ui-shots.html", "package.json", "package-lock.json", "vite.config.mjs",
    "tsconfig.json", "eslint.config.js", "i18next.config.ts", ".prettierrc.json", ".prettierignore",
}
# Rust inputs outside any package: they can change every crate.
RUST_GLOBAL_PREFIXES = ("vendor/", ".cargo/", ".config/")
RUST_GLOBAL_FILES = {"Cargo.toml", "Cargo.lock", "rust-toolchain.toml", "deny.toml", "clippy.toml"}
DEPS_FILES = {"Cargo.toml", "Cargo.lock", "deny.toml"}
# Need no gate beyond the legal and script steps check.sh always runs.
DOC_PREFIXES = ("docs/", "changelog.d/", "licenses/", "third_party/", "packaging/", ".github/")
DOC_FILES = {"LICENSE", "NOTICE", ".gitattributes", ".gitignore", ".git-blame-ignore-revs", ".gitleaks.toml",
             ".worktreeinclude"}
# Scripts that no gate of the application runs; their own tests are among the
# script steps check.sh always runs. The gate's own scripts are not here:
# check.sh, this file and anything unknown under scripts/ select everything.
SCRIPT_PREFIXES = ("scripts/photo-gate/", "scripts/release/", "scripts/review/", "scripts/docs-shots/",
                   "scripts/git-hooks/", "scripts/bench/", "scripts/qa/", "scripts/speed-gate/")
SCRIPT_FILES = {
    "scripts/photo-gate.sh", "scripts/release.sh", "scripts/review.sh", "scripts/ship.sh", "scripts/ship_test.sh",
    "scripts/main_ci.py", "scripts/main_ci_test.py", "scripts/check_ship_reverts.py",
    "scripts/tests/test_ship_reverts.py", "scripts/changelog_gate.py", "scripts/changelog_gate_test.py",
    "scripts/changed_scope_test.py", "scripts/macos_file_types_test.py", "scripts/package_macos.py",
    "scripts/speed-gate.sh",
    "scripts/package_macos_test.py", "scripts/macos_ci.sh", "scripts/macos_ci_test.sh",
}
# CI decides with these which jobs run, so a change to them runs all of them there.
CI_FILES = {".github/workflows/ci.yml", ".github/workflows/nightly.yml", "scripts/changed_scope.py",
            "scripts/main_ci.py", "scripts/artefact_gate.sh"}

# The crates that move, write or delete the user's files.
SAFETY = {"rawtonic-fs", "rawtonic-fileops", "rawtonic-ingest", "rawtonic-catalog", "rawtonic-metadata",
          "rawtonic-tether"}
# The packages of ci.yml's windows-core job.
WINDOWS_CORE = SAFETY | {
    "rawtonic-naming", "rawtonic-contribute", "rawtonic-interop", "rawtonic-merge", "rawtonic-cli",
    "rawtonic-recipe", "rawtonic-runtime", "rawtonic-rawdecode", "rawtonic-engine", "rawtonic-onnx"}

ARTEFACT_PACKAGES = {"rawtonic-engine", "rawtonic-gpu", "rawtonic-rawdecode"}
ARTEFACT_PREFIXES = ("crates/engine/", "crates/gpu/", "crates/rawdecode/")
# The desktop crate is large; its sources that name one of these render.
RENDERS = re.compile(r"\brawtonic_(gpu|engine|export|rawdecode)\b|\bgpu_processing\b")
SHADER_SUFFIXES = {".wgsl", ".glsl", ".hlsl", ".metal", ".vert", ".frag", ".spv"}

# Sources that build the path they read outside their package from pieces, so
# the scan of literals below cannot follow them (a test keeps this complete).
READS_FROM_ROOT = {
    "crates/engine/src/recipe_versions.rs": (
        "crates/recipe/src", "crates/engine/src", "crates/gpu/src", "crates/export/src", "crates/rawdecode/src",
        "src-tauri/src", "src/utils/adjustments.ts",
        "src/utils/adjustments.typecheck.ts"),
    # check.sh runs this example itself for every frontend or Rust change.
    "crates/recipe/examples/ts_type.rs": ("src/generated/recipeKeys.ts",),
}


def git(*args):
    return subprocess.run(["git", *args], cwd=ROOT, check=True, capture_output=True, text=True).stdout


def changed_files(base=None):
    try:
        base = git("merge-base", base or os.environ.get("CHECK_BASE", "origin/main"), "HEAD").strip()
        files = set(git("diff", "--no-renames", "--name-only", "-z", base).split("\0"))
        files.update(git("ls-files", "--others", "--exclude-standard", "-z").split("\0"))
    except subprocess.CalledProcessError:
        return None
    files.discard("")
    return sorted(files)


@functools.cache
def workspace():
    """(folder -> package, package -> packages built on it, package -> packages
    whose tests alone use it)."""
    meta = json.loads(subprocess.run(
        ["cargo", "metadata", "--no-deps", "--format-version", "1", "--locked"],
        cwd=ROOT, check=True, capture_output=True, text=True).stdout)
    dirs, users, test_users = {}, {}, {}
    names = {p["name"] for p in meta["packages"]}
    for p in meta["packages"]:
        rel = Path(p["manifest_path"]).parent.relative_to(ROOT).as_posix()
        dirs[rel] = p["name"]
        for d in p["dependencies"]:
            if d["name"] in names:
                (test_users if d["kind"] == "dev" else users).setdefault(d["name"], set()).add(p["name"])
    return dirs, users, test_users


def owner_dir(path, dirs):
    return max((d for d in dirs if path.startswith(d + "/")), key=len, default=None)


def uses_safety_crates(path):
    """Whether a Rust source works with the crates in SAFETY (a deleted or
    unreadable one counts)."""
    try:
        text = (ROOT / path).read_text(encoding="utf-8")
    except (OSError, UnicodeDecodeError):
        return True
    return any(name.replace("-", "_") in text for name in SAFETY)


def closure(start, edges):
    seen, todo = set(start), list(start)
    while todo:
        for n in edges.get(todo.pop(), ()):
            if n not in seen:
                seen.add(n)
                todo.append(n)
    return seen


LITERAL = re.compile(r"""["'`]/?((?:\./)?(?:\.\./)+[^"'`\n?*{}$]*|\.\.(?:/\.\.)*)(?:\?raw)?["'`]""")
FRONTEND = "frontend"
TEST_SOURCE = re.compile(r"/(tests|benches|examples)/|_tests?\.rs$|/tests\.rs$")


def affected(changed, users, test_users):
    """The changed packages and all whose build or tests use them."""
    built = closure(changed, users)
    return built | {name for used in built for name in test_users.get(used, ())}


@functools.cache
def foreign_reads():
    """[(reader, source file, path, built)]: files or folders outside its own package
    that a source file names by a relative path (include_str!, `?raw` imports,
    fixtures). `reader` is a package name or FRONTEND; `path` is "" when only
    the root or a folder above the package is named (READS_FROM_ROOT then says what is read). `built`:
    the read is not evidently a test's, so what is built on the reader can
    change too."""
    dirs = workspace()[0]
    found = []
    tracked = git("ls-files", "-z", "*.rs", "*.ts", "*.tsx", "*.mjs").split("\0")
    known = set(git("ls-files", "-z").split("\0"))
    folders = {str(p) for f in known for p in Path(f).parents}
    for source in filter(None, tracked):
        base = owner_dir(source, dirs)
        if base is not None:
            reader = dirs[base]
        elif source.startswith("src/"):
            base, reader = "src", FRONTEND
        else:
            continue
        for path in READS_FROM_ROOT.get(source, ()):
            found.append((reader, source, path, False))
        try:
            text = (ROOT / source).read_text(encoding="utf-8")
        except (OSError, UnicodeDecodeError):
            continue
        if ".." not in text:
            continue
        tests_from = 0 if TEST_SOURCE.search(source) else text.find("#[cfg(test)]") % (len(text) + 1)
        for match in LITERAL.finditer(text):
            literal, built = match.group(1), match.start() < tests_from
            for start in {str(Path(source).parent), base}:
                path = os.path.normpath(os.path.join(start, literal))
                if path == "." or (base + "/").startswith(path + "/"):
                    found.append((reader, source, "", built))
                elif not path.startswith("..") and not (path + "/").startswith(base + "/") and (
                        path in known or path in folders):
                    found.append((reader, source, path, built))
    return found


def artefact_needed(files):
    if files is None:
        return True
    for path in files:
        if (path.startswith(ARTEFACT_PREFIXES + RUST_GLOBAL_PREFIXES)
                or path in RUST_GLOBAL_FILES
                or path == "scripts/artefact_gate.sh"
                or "shaders" in Path(path).parts
                or Path(path).suffix.lower() in SHADER_SUFFIXES):
            return True
    # Local dependencies such as rawler and recipe also feed the test. Look up
    # their current dependency graph so a newly added crate is covered too.
    package_paths = [p for p in files if p.startswith(("crates/", "third_party/"))]
    if not package_paths:
        return False
    try:
        dirs, users, test_users = workspace()
    except (OSError, ValueError, subprocess.CalledProcessError):
        return True
    changed = {name for directory, name in dirs.items()
               if any(p.startswith(directory + "/") for p in package_paths)}
    return bool(affected(changed, users, test_users) & ARTEFACT_PACKAGES)


# A merge that touches the main shader, its passes or the preview's jobs needs a short
# run of scripts/speed-gate.sh (speed limits of 2026-12-22).
SPEED_FILES = {
    "crates/gpu/src/shaders/shader.wgsl", "crates/gpu/src/gpu_processing.rs", "src-tauri/src/gpu_processing.rs",
    "src-tauri/src/editor_preview.rs",
}


# LaunchRequest::HeadlessExport bypasses the window, quit handlers, tether and
# preview workers. Keep shared startup, decode settings and photo activity by default.
WINDOW_MODULES = {
    "app_quit", "app_menu", "second_window", "camera_tethering", "camera_preview",
    "editor_preview", "browser_preview_transport", "browser_colour", "proxy_worker",
    "gpu_idle_helper", "snap_layout", "window_menu", "window_state", "window_capture", "window_limits",
    "window_customizer", "zoom_motion", "preview_proxy", "profile_thumbnails",
}
WINDOW_FILES = {"file_management/quick_tiles.rs", "file_management/thumbnails.rs",
                "file_management/tile_tickets.rs", "state/thumbnails.rs"}


def non_export_change(path, revisions):
    """For mixed modules compare both versions. Without the diff, err on the safe side."""
    if not revisions or not path.startswith(("src-tauri/src/", "crates/")) or not path.endswith(".rs"):
        return False
    try:
        before, after = (git("show", f"{rev}:{path}") for rev in revisions)
    except (OSError, UnicodeError, subprocess.CalledProcessError):
        return False

    def relevant(text):
        # Only top-level cfg(test) modules, never test-support or a shared item.
        text = re.sub(r"(?ms)^#\[cfg\(test\)\]\nmod \w+ \{\n.*?^\}\n", "", text)
        if path == "src-tauri/src/photo_activity.rs":
            # The export constructor and the shared begin/drop stay visible.
            text = re.sub(r"(?ms)^    pub\(super\) fn (?:previews|import)\(\) -> Self \{\n.*?^    \}\n", "", text)
        elif path == "src-tauri/src/app_settings.rs":
            text = re.sub(r"(?m)^    #\[serde\(default\)\]\n    pub zoom_\w+: Option<bool>,\n", "", text)
            text = re.sub(r"(?m)^            zoom_\w+: Some\((?:true|false)\),\n", "", text)
        elif path == "src-tauri/src/file_management.rs":
            text = re.sub(r"(?m)^mod (quick_tiles|tile_tickets|thumbnails);$", "", text)
        elif path == "src-tauri/src/lib.rs":
            # Ignore only whole quit handlers, never a changed guard on its own.
            text = re.sub(r"(?m)^            #\[cfg\(windows\)\]\n            app_quit::\w+\(&window\);$", "", text)
            text = re.sub(r"(?m)^            #\[cfg\(.+\)\]\n            if !is_headless \{\n"
                          r"                app_quit::\w+\(\);\n            \}$", "", text)
            text = re.sub(r'(?m)^            #\[cfg\(.+\)\]\n            if !is_headless\n'
                          r'                && let Err\(error\) = app_quit::.+\n            \{\n'
                          r'                log::warn!\(.+\);\n            \}$', "", text)
        elif path in {"src-tauri/src/ai_faces.rs", "src-tauri/src/file_management/edits.rs"}:
            # Editor batch commands and their tiles. Keep shared sidecar/selection helpers.
            text = re.sub(r"(?ms)^pub async fn apply_\w+_to_paths\(.*?^\}\n", "", text)
            if path.endswith("/edits.rs"):
                text = re.sub(r"(?m)^use super::quick_tiles;$", "", text)
                text = re.sub(r"(?ms)^(?:pub(?:\(crate\))? )?(?:async )?fn "
                              r"(?:\w*thumbnail\w*|show_quick_tile|each_in_pool<[^>]+>|save_then_regenerate|recorded_batch\w*|"
                              r"replace_recipes|set_recipe_values)\(.*?^\}\n", "", text)
        return [line for line in text.splitlines() if line.strip() and not line.lstrip().startswith(("//", "#[allow(clippy::"))]

    return relevant(before) == relevant(after)


def export_files(files, revisions=None):
    """Folder export inputs. Missing graph, unreadable changes and unknown paths count."""
    if files is None:
        return ["?"]
    hits = []
    for path in files:
        name = Path(path).name
        if name in {"Cargo.toml", "Cargo.lock", "rust-toolchain.toml", "rust-toolchain"}:
            hits.append(path)
            continue
        if path.startswith(("crates/", "src-tauri/")) and TEST_SOURCE.search(path):
            continue
        if path.startswith("src-tauri/src/"):
            module = path.removeprefix("src-tauri/src/")
            if module.split("/")[0].removesuffix(".rs") in WINDOW_MODULES or module in WINDOW_FILES:
                continue
        if (path.startswith(DOC_PREFIXES + SCRIPT_PREFIXES + ("services/relay/", "src-tauri/resources/licenses/",
                                                             "scripts/tests/", "scripts/ui-shots/"))
                or path in DOC_FILES | SCRIPT_FILES | FRONTEND_FILES | {
                    "scripts/changed_scope.py", "scripts/check.sh", "scripts/check_order_test.py",
                    "scripts/git-hooks_test.sh", "scripts/free_space.sh", "clippy.toml", "deny.toml"}
                or name.startswith(("LICENSE", "NOTICE")) or (path.endswith(".md") and "/" not in path)):
            continue
        if path.startswith(FRONTEND_PREFIXES) and Path(path).suffix not in SHADER_SUFFIXES:
            continue  # rawtonic-app export never loads the webview
        if path.startswith("crates/") and not path.startswith(ARTEFACT_PREFIXES + ("crates/export/",)):
            try:
                dirs, users, _ = workspace()
                owner = owner_dir(path, dirs)
                if owner and not closure({dirs[owner]}, users).intersection({
                        "rawtonic-export", "rawtonic-denoise", "rawtonic-segment", "rawtonic-faces",
                        "rawtonic-catalog", "rawtonic-superres"}):
                    continue
            except (OSError, ValueError, subprocess.CalledProcessError):
                hits.append(path)
                continue
        if not non_export_change(path, revisions):
            hits.append(path)
    return sorted(hits)


def speed_files(files, revisions=None):
    return sorted(set(export_files(files, revisions)) | (SPEED_FILES & set(files or [])))


def renders(path):
    """Whether a source of the desktop crate takes part in rendering (a deleted
    or unreadable one counts)."""
    if not path.startswith("src-tauri/") or not path.endswith(".rs"):
        return False
    try:
        return bool(RENDERS.search((ROOT / path).read_text(encoding="utf-8")))
    except (OSError, UnicodeDecodeError):
        return True


IGNORED = re.compile(r'#\[ignore\s*=\s*"((?:[^"\\]|\\.)*)"\s*\]\s*(?:#\[[^\]]*\]\s*)*(?:async )?fn (\w+)')
# Not part of a selection: tests that measure or print instead of judging, and
# those that need private photos, models, a special build or a sacrificed
# driver. Kept narrow: a regression test left out here is missing silently.
MANUAL_REASON = re.compile(
    r"timing probe|\bmanual timing|paired timings|^tool:|^native GPU probe;|\bneeds .*(RAWTONIC_|RAW files|_RAWS|models)|"
    r"\bset RAWTONIC_|private RAW|portrait RAW|model pack|isolated (cc\.|desktop)|currently fails|may reset|ORT_DYLIB_PATH|"
    r"\bprints (what|whole-render)")
MANUAL_NAME = re.compile(r"(_timing_probe|_render_time|_render_cost|_compile_times|_timings)$")
OWN_LIMIT = "sets the process-wide compile limit"


# Red or unstable on main on Metal when the selection was introduced (2026-12-23), so not a
# finding about a change. No check runs them on a Mac until they are repaired.
# Only shorten this list: a repaired test leaves it, a newly red one is a defect.
KNOWN_RED_ON_METAL = set()


def gpu_tests_of(source):
    try:
        text = (ROOT / source).read_text(encoding="utf-8")
    except OSError:
        return set()
    return {name for reason, name in IGNORED.findall(text)
            if ("GPU" in reason or OWN_LIMIT in reason) and not MANUAL_REASON.search(reason) and not MANUAL_NAME.search(name)}


def gpu_tests(files, pixels):
    """Names of the ignored GPU tests of the touched modules: every one of the
    GPU crate when something the renderer is built from changed, those of the
    crates and the app built on it when a picture can change, else those in the
    changed files themselves."""
    sources = {f for f in files if f.endswith(".rs")}
    own_tests = re.compile(r"crates/gpu/(src/\w+_tests|tests/\w+)\.rs$")
    if pixels and any(not own_tests.match(f) and artefact_needed([f]) for f in files):
        sources.update(git("ls-files", "crates/gpu/src/*.rs", "crates/gpu/tests/*.rs").split())
    if pixels:
        sources.update(f for f in git("ls-files", "crates/*.rs", "src-tauri/*.rs").split()
                       if not f.startswith("crates/gpu/"))
    names = set()
    for source in sources:
        names |= gpu_tests_of(source)
    if sys.platform == "darwin":
        names -= KNOWN_RED_ON_METAL
    # scripts/artefact_gate.sh runs these.
    return names - {"artefact_gate", "lifted_high_iso_blacks_stay_neutral", "band_leakage_stays_within_camera_raw_bounds"}


EVERYTHING = {"frontend": True, "rust": True, "packages": set(), "deps": True, "relay": True, "artefacts": True,
              "pixels": True}


def scope(files):
    """The selection for `files` (None: unknown, so everything). An empty
    `packages` with `rust` means the whole workspace."""
    if files is None:
        return {**EVERYTHING, "gpu_tests": gpu_tests(["Cargo.lock"], True)}
    frontend = rust = deps = relay = everything = rust_all = False
    pkgs, readers = set(), set()
    try:
        dirs, users, test_users = workspace()
        reads = foreign_reads()
    except (OSError, ValueError, subprocess.CalledProcessError):
        return scope(None)
    for f in files:
        for reader, _, path, built in reads:
            if path and (f == path or f.startswith(path + "/")):
                if reader == FRONTEND:
                    frontend = True
                else:
                    rust = True
                    (pkgs if built else readers).add(reader)
        if f.startswith("services/relay/"):
            relay = True
        elif f in FRONTEND_FILES or f.startswith(FRONTEND_PREFIXES):
            frontend = True
        elif f in RUST_GLOBAL_FILES or f.startswith(RUST_GLOBAL_PREFIXES):
            rust = rust_all = True
            deps = deps or f in DEPS_FILES or f.startswith("vendor/")
        elif owner_dir(f, dirs) is not None:
            rust = True
            pkgs.add(dirs[owner_dir(f, dirs)])
            deps = deps or Path(f).name == "Cargo.toml"
        elif f == "scripts/artefact_gate.sh" or f in SCRIPT_FILES or f.startswith(SCRIPT_PREFIXES):
            pass
        elif f.startswith("scripts/ui-shots/") or f in {"scripts/ui_scope.py", "scripts/tests/test_ui_scope.py"}:
            frontend = True
        elif f.startswith(DOC_PREFIXES) or (f.endswith(".md") and "/" not in f) or f in DOC_FILES:
            pass
        else:
            everything = True
    if everything:
        return scope(None)
    built = affected(pkgs, users, test_users)
    if not rust_all:
        needs = {}
        for used, by in users.items():
            for name in by:
                needs.setdefault(name, set()).add(used)
        safety = pkgs & closure(SAFETY, needs) or any(
            f.endswith(".rs") and owner_dir(f, dirs) is not None and uses_safety_crates(f) for f in files)
        pkgs = built | readers | (SAFETY if safety else set())
    artefacts = artefact_needed(files)
    # The CLI also holds commands of crates that no export goes through.
    pixels = artefacts or "rawtonic-export" in built or any(f.startswith("crates/cli/") for f in files)
    pixels = pixels or any(renders(f) for f in files)
    return {"frontend": frontend, "rust": rust, "packages": set() if rust_all else pkgs, "deps": deps,
            "relay": relay, "artefacts": artefacts, "pixels": pixels,
            "gpu_tests": gpu_tests(files, pixels)}


def shell(s):
    yield f"FRONTEND={int(s['frontend'])}"
    yield f"RUST={int(s['rust'])}"
    yield "RUST_PKGS='" + " ".join(sorted(s["packages"])) + "'"
    yield f"DEPS={int(s['deps'])}"
    yield f"RELAY={int(s['relay'])}"
    yield f"PIXELS={int(s['pixels'])}"
    yield "GPU_TESTS='" + " ".join(sorted(s["gpu_tests"])) + "'"


def ci(files, full):
    """ci.yml's job conditions. The gates job always runs."""
    if not full and (files is None or CI_FILES & set(files)):
        full = True
    s = scope(None if full else files)
    whole = s["rust"] and not s["packages"]
    jobs = {
        "lint": s["rust"],
        "frontend": s["frontend"] or s["relay"],
        "test": s["rust"],
        "artefacts": s["artefacts"],
        "windows_core": whole or bool(s["packages"] & WINDOWS_CORE),
        "windows_app": s["rust"],
    }
    for name, wanted in jobs.items():
        yield f"{name}={str(bool(wanted)).lower()}"


def is_ancestor(commit):
    return subprocess.run(["git", "merge-base", "--is-ancestor", commit, "HEAD"], cwd=ROOT,
                          capture_output=True).returncode == 0


def main(args):
    if args == ["--artefact-skip-reason"]:
        if not artefact_needed(changed_files()):
            print("no rendering, shader, or rendering dependency changes against " +
                  os.environ.get("CHECK_BASE", "origin/main"))
    elif args[:1] == ["--ci"] and len(args) == 2:
        base = args[1]
        full = base == "full" or not is_ancestor(base)
        print("\n".join(ci(None if full else changed_files(base), full)))
    elif args == ["--all-gpu-tests"]:
        print("\n".join(sorted(scope(None)["gpu_tests"])))
    elif args[:1] == ["--files"]:
        print("\n".join(shell(scope(args[1:]))))
    elif args:
        sys.exit(f"changed_scope.py: unknown arguments {args}")
    else:
        print("\n".join(shell(scope(changed_files()))))


if __name__ == "__main__":
    main(sys.argv[1:])
