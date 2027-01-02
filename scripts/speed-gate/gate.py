#!/usr/bin/env python3
"""The speed gate: the real app of two builds, reference and candidate, measured in turns within one run (macOS).

    scripts/speed-gate.sh [--candidate REF] [--reference REF] [--full]

  --candidate REF   commit to judge (default HEAD, clean tree)
  --reference REF   commit to compare with (default v0.1.0-beta.4; another one never counts as a pass)
  --full            the release matrix; default is the short one for merges (docs/DEVELOPMENT.md "Speed gate")
  --exports-only    only headless exports, diagnostic, never a recorded pass
  --cells A,B       only cells whose name contains A or B, and --blocks N: looks while working, never a pass
  --build REF       only build and keep the app of REF
  --needed          exit 0 when the branch (against origin/main) needs the gate, 3 when not
  --passed REF      exit 0 when REF has a recorded pass against the current reference; prints what is recorded
  --can-run         exit 0 when this host can run the gate, else say why not

Over a limit only with Niels' yes, value by value: scripts/speed-gate/accepted.tsv.
An approved slider value does not stop further blocks for undecided cells. An unclear export cell gets up to
three more series of three alternating pairs, pooling all timed launches.

What is recorded for a commit is its newest run with a result. A run slower than a limit, short or --full, also one
narrowed by --cells or --blocks, replaces an earlier pass of either matrix; a new pass is needed then. A run without
a result (exit 2: stopped because someone used the Mac, failed, too noisy) says nothing about the commit and leaves
what is recorded, a pass or a failure, as it is.

Exit: 0 pass (or only approved values over a limit), 1 slower than a limit, 2 no valid measurement. Machine settings (environment or
~/.config/rawtonic/speed-gate.env): RAWTONIC_SPEED_DIR (work folder, default ~/rawtonic-speed-gate),
RAWTONIC_SPEED_RUNS (logs, scratch sessions and reports, default runs/ in it), RAWTONIC_BUILD_LOCK (command prefix that holds the host's locks; taken for
each build, slider block and export series, free in between),
RAWTONIC_SPEED_EXPORT (folder of checksummed export inputs), RAWTONIC_SPEED_SIGN (codesign identity of the QA apps), RAWTONIC_SPEED_ASK (command that must succeed before the
app takes the focus), RAWTONIC_SPEED_PORT (default 7987), RAWTONIC_MIN_FREE_GB (default 15: with less free on the
disk of the home, work or runs folder the gate stops before the next build or block, without a result)."""
import argparse
import contextlib
import hashlib
import json
import os
import platform
import re
import shlex
import shutil
import subprocess
import sys
import tempfile
import time
import urllib.parse
import urllib.request
from pathlib import Path

HERE = Path(__file__).resolve().parent
ROOT = HERE.parent.parent
sys.path[:0] = [str(HERE), str(HERE.parent)]
import changed_scope  # noqa: E402
import exports  # noqa: E402
import logic  # noqa: E402
import probe  # noqa: E402

ENV_FILE = Path(os.environ.get("RAWTONIC_SPEED_ENV", Path.home() / ".config/rawtonic/speed-gate.env"))
BUNDLE_ID, PRODUCT = "cc.rawtonic.qa.speed", "Rawtonic QA speed"
# reference, candidate, candidate, reference: drift within a block hits both sides alike.
BLOCK = ("reference", "candidate", "candidate", "reference")
RETRIES = 2
# Its own exit code: an error of --needed must never read as "not needed".
NOT_NEEDED = 3

TONE = ["Exposure", "Highlights", "Shadows", "Whites", "Clarity"]
NOISE = ["Sharpening", "Luminance NR", "Colour NR"]
SHAPE = ["Rotation", "Vertical", "Offset X", "Lens vignetting"]
# (window, zoom, photo, sliders, next-slider pairs: right after the release and/or while its thumbnail is saved, the
# other photo of the switch). Left out because their waits scatter by more than the limit from launch to launch, so
# that twelve launches would not decide them: Shadows and Rotation at 61 MP, Offset X/Y and Profile vignetting in the
# large window (measured 2026-12-22); the small window has all of them at 24 MP.
NEXT, LATE = "next", "late"
MERGE = [("small", "fit", "z6.nef", ["Exposure", "Shadows", "Sharpening", "Rotation"], (NEXT,), "d7200.nef")]
FULL = [
    ("small", "fit", "z6.nef", TONE + NOISE + SHAPE, (NEXT, LATE), "d7200.nef"),
    ("large", "fit", "z6.nef", ["Exposure", "Clarity", "Luminance NR", "Rotation"], (NEXT, LATE), "d7200.nef"),
    ("large", "fit", "a7r4.arw", ["Exposure", "Sharpening"], (LATE,), None),
    ("large", "100", "z6.nef", ["Exposure", "Clarity", "Luminance NR"], (), None),
]
# Fixed, not the last release: small losses must not add up (Niels 2026-12-22). Moving it is his decision.
REFERENCE = "v0.1.0-beta.4"
MATRIX = {"merge": MERGE, "full": FULL}
# Blocks of four launches; cells whose scatter is still too large after the first get more, up to the matrix cap.
BLOCKS = {"merge": (1, 4), "full": (1, 5)}
# Measured drags after one to warm up: there and back in turn, so the slider ends where it began.
REPEATS = 3


def say(text):
    print(f"{time.strftime('%H:%M:%S')} speed-gate: {text}", flush=True)


def git(*args, cwd=ROOT):
    return subprocess.run(["git", *args], cwd=cwd, check=True, capture_output=True, text=True).stdout.strip()


def load_env():
    if not ENV_FILE.is_file():
        return
    out = subprocess.run(["sh", "-c", 'set -a; . "$1"; env -0', "sh", str(ENV_FILE)], capture_output=True, text=True)
    for item in out.stdout.split("\0"):
        key, _, value = item.partition("=")
        if key.startswith("RAWTONIC_"):
            os.environ.setdefault(key, value)


def work():
    return Path(os.environ.get("RAWTONIC_SPEED_DIR") or Path.home() / "rawtonic-speed-gate")


def runs():
    return Path(os.environ.get("RAWTONIC_SPEED_RUNS") or work() / "runs")


def locked(command):
    return shlex.split(os.environ.get("RAWTONIC_BUILD_LOCK", "")) + command


def space_guard():
    """The app, its sessions and the builds write to these folders."""
    return ["sh", str(HERE.parent / "free_space.sh"), os.environ.get("RAWTONIC_MIN_FREE_GB") or "15",
            str(Path.home()), str(work()), str(runs())]


def enough_space():
    """Stops before the disk is full. Ask with the host's locks held: the wait for them can be long."""
    done = subprocess.run(space_guard(), capture_output=True, text=True)
    if done.returncode:
        raise logic.Invalid(done.stderr.strip() or "the free disk space cannot be measured")


@contextlib.contextmanager
def host():
    """Holds the host's locks: a child keeps them until its input closes, so they are free even if the gate dies."""
    with subprocess.Popen(locked(["sh", "-c", "echo held; cat >/dev/null"]), stdin=subprocess.PIPE,
                          stdout=subprocess.PIPE, text=True) as holder:
        try:
            if holder.stdout.readline().strip() != "held":
                raise logic.Invalid("the host's lock command (RAWTONIC_BUILD_LOCK) failed")
            yield
        finally:
            holder.stdin.close()


@contextlib.contextmanager
def measurement_host():
    with host():
        enough_space()
        yield


# --- which commits -----------------------------------------------------------

def approved(reference_sha):
    """{(cell, measure): change in ms} the user approved against this reference."""
    rows = [line.split("\t") for line in (HERE / "accepted.tsv").read_text().splitlines()
            if line and not line.startswith("#")]
    return {(cell, measure): float(change) for tag, cell, measure, change, _ in rows
            if git("rev-parse", f"{tag}^{{commit}}") == reference_sha}


def tools_hash():
    """The gate's own files: a build or a pass made with other measuring points does not count."""
    digest = hashlib.sha256()
    for name in ("probe.py", "logic.py", "session.py", "gate.py", "exports.py", "../changed_scope.py", "photos.tsv"):
        digest.update((HERE / name).read_bytes())
    return digest.hexdigest()[:12]


def build_key():
    return hashlib.sha256(probe.PROBE.encode()).hexdigest()[:8]


def stamp_file(sha):
    common = Path(git("rev-parse", "--path-format=absolute", "--git-common-dir"))
    return common / "rawtonic-speed" / f"{sha}.json"


def needs(candidate):
    """Preview and folder export are independent. Replay a merged commit against its first parent."""
    try:
        base = git("merge-base", "origin/main", candidate)
        if base == candidate:
            base = git("rev-parse", f"{candidate}^1")
        files = git("diff", "--no-renames", "--name-only", "-z", base, candidate).split("\0")
        paths = [p for p in files if p]
        return bool(changed_scope.SPEED_FILES.intersection(paths)), bool(
            changed_scope.export_files(paths, (base, candidate)))
    except (OSError, UnicodeError, subprocess.CalledProcessError):
        return True, True


def recorded(ref, full=False):
    """The recorded pass of a commit against the reference, or None and why. A failure is recorded in its place."""
    sha = git("rev-parse", f"{ref}^{{commit}}")
    path = stamp_file(sha)
    if not path.is_file():
        return None, f"no speed gate pass is recorded for {sha[:9]}"
    stamp = json.loads(path.read_text())
    if stamp["reference_sha"] != git("rev-parse", f"{REFERENCE}^{{commit}}"):
        return None, f"the recorded pass compares with {stamp['reference']}, not with {REFERENCE}"
    if stamp["verdict"] == "fail":
        return None, f"the newest speed gate run of {sha[:9]} failed ({stamp['when']}, {stamp['report']})"
    if stamp["tools"] != tools_hash():
        return None, "the recorded pass was made with other gate scripts"
    if any(not logic.covered(r, approved(stamp["reference_sha"])) for r in stamp["over"]):
        return None, "the recorded pass has a value over a limit that accepted.tsv does not approve"
    if full and stamp["matrix"] != "full":
        return None, "the recorded pass is not of the release matrix"
    sliders, export = (True, True) if full else needs(sha)
    if sliders and not stamp.get("sliders"):
        return None, "the pass does not include the sliders"
    if export and not stamp.get("exports"):
        return None, "the pass does not include the folder export"
    return stamp, ""


# --- the host ----------------------------------------------------------------

def cannot_run():
    if platform.system() != "Darwin" or platform.machine() != "arm64":
        return "the speed gate needs a Mac with Apple Silicon"
    if not ENV_FILE.is_file() and not os.environ.get("RAWTONIC_SPEED_DIR"):
        return f"this host is not set up for the speed gate ({ENV_FILE} is missing; docs/DEVELOPMENT.md)"
    return ""


def fetch(url, path, wanted):
    """Downloads into a new file of its own and publishes it only with the right SHA-256, never over an existing one."""
    handle, part = tempfile.mkstemp(prefix=f".{path.name}.", suffix=".part", dir=path.parent)
    try:
        with urllib.request.urlopen(url) as reply, os.fdopen(handle, "wb") as out:
            shutil.copyfileobj(reply, out)
        if hashlib.sha256(Path(part).read_bytes()).hexdigest() != wanted:
            raise logic.Invalid(f"{path.name}: the downloaded file has another SHA-256")
        with contextlib.suppress(FileExistsError):   # one that came meanwhile stays and is checked by the caller
            os.link(part, path)
    finally:
        os.unlink(part)


def photos():
    """The gate's photographs, fetched once and checked by SHA-256 on every run."""
    folder = work() / "photos"
    folder.mkdir(parents=True, exist_ok=True)
    paths = []
    for line in (HERE / "photos.tsv").read_text().splitlines():
        if not line or line.startswith("#"):
            continue
        _, name, wanted, source, _ = line.split("\t")
        path = folder / name
        if not path.is_file():
            say(f"fetching {name} from raw.pixls.us")
            fetch("https://raw.pixls.us/data/" + urllib.parse.quote(source), path, wanted)
        if hashlib.sha256(path.read_bytes()).hexdigest() != wanted:
            raise logic.Invalid(f"{path} is not the expected photograph (SHA-256); remove it to fetch it again")
        paths.append(path)
    return paths


# --- builds ------------------------------------------------------------------

def build(ref):
    """The speed build of a commit: kept by commit, so the reference is built once."""
    sha = git("rev-parse", f"{ref}^{{commit}}")
    out = work() / "builds" / f"{sha}-{build_key()}"
    if (out / "build.json").is_file():
        say(f"build of {ref} ({sha[:9]}): kept from {json.loads((out / 'build.json').read_text())['built']}")
        return out
    enough_space()
    say(f"building {ref} ({sha[:9]}); log {work() / 'logs' / f'build-{sha[:9]}.log'}")
    for folder in ("logs", "builds"):
        (work() / folder).mkdir(parents=True, exist_ok=True)
    with open(work() / "logs" / f"build-{sha[:9]}.log", "w") as log:
        code = subprocess.run(locked([*space_guard(), "--", "bash", str(HERE / "build.sh"), sha, str(work()), str(out),
                                      BUNDLE_ID, PRODUCT]),
                              stdout=log, stderr=subprocess.STDOUT, cwd=ROOT).returncode
    if code:
        enough_space()   # says so when that is why
    if code or not (out / "build.json").is_file():
        raise logic.Invalid(f"the build of {ref} failed (exit {code}): {work() / 'logs' / f'build-{sha[:9]}.log'}")
    prune(keep={out})
    return out


def prune(keep, newest=6):
    """Release builds stay; of the gate's other builds only the newest. Anything else in the folder is not touched."""
    tagged = set(git("tag", "--list", "v*", "--format=%(objectname) %(*objectname)").split())
    others = [p for p in (work() / "builds").iterdir()
              if re.fullmatch(r"[0-9a-f]{40}-[0-9a-f]{8}", p.name) and (p / "build.json").is_file()
              and not p.is_symlink() and p not in keep and p.name.split("-")[0] not in tagged]
    for path in sorted(others, key=lambda p: p.stat().st_mtime, reverse=True)[newest:]:
        if {p.name for p in path.iterdir()} != {"build.json", "rawtonic", f"{PRODUCT}.app"}:
            say(f"not removed, holds other files than a build: {path}")
            continue
        shutil.rmtree(path / f"{PRODUCT}.app")
        for name in ("rawtonic", "build.json"):
            (path / name).unlink()
        path.rmdir()


# --- the run -----------------------------------------------------------------

def cell_plan(matrix, only=None, text=""):
    """The matrix as steps: (window, zoom, photo, [(kind, cell, args)]). `only`: cells still to be measured."""
    from session import LATE_PAIRS, PAIRS
    steps, texts = [], [t.strip() for t in text.split(",")]
    for window, zoom, photo, sliders, pairs, other in matrix:
        view = f"{window} {'Fit' if zoom == 'fit' else '100 %'} {photo.split('.')[0]}"
        todo = [("drag", f"{view} {s}", (view, s)) for s in sliders]
        if NEXT in pairs:
            todo += [(NEXT, f"{view} {a} > {b}", (view, a, b)) for a, b in PAIRS]
        if LATE in pairs:
            todo += [(LATE, f"{view} {a} > {b} (saving)", (view, a, b)) for a, b in LATE_PAIRS]
        if other:
            a, b = photo.split(".")[0], other.split(".")[0]
            cells = f"{view} {a} > {b}", f"{view} {b} > {a}"
            if (only is None or set(cells) & only) and any(t in c for c in cells for t in texts):
                todo.append(("switch", None, (cells, photo, other)))
        todo = [t for t in todo if t[1] is None
                or ((only is None or t[1] in only) and any(part in t[1] for part in texts))]
        if todo:
            steps.append((window, zoom, photo, todo))
    return steps


def prepare_window(matrix):
    """The window the session folders are made in: the large one only if the matrix measures in it, so that the short
    run needs no larger display than its own window."""
    return "large" if any(step[0] == "large" for step in matrix) else "small"


def expected(steps):
    """Every (cell, measure) the steps must deliver."""
    out = []
    for _, _, _, todo in steps:
        for kind, cell, args in todo:
            if kind == "drag":
                out += [(cell, m) for m in ("gpu", "pace", "first", "release")]
            elif kind in (NEXT, LATE):
                out.append((cell, "next"))
            else:
                out += [(cell, "switch") for cell in args[0]]
    return out


class Run:
    def __init__(self, args, builds, folder):
        self.args, self.builds, self.folder = args, builds, folder
        self.templates, self.turns = {}, []
        self.port = int(os.environ.get("RAWTONIC_SPEED_PORT", "7987"))

    def session(self, side, library):
        from session import Session
        return Session(self.builds[side], self.folder / side / "home", library, self.port,
                       os.environ.get("RAWTONIC_SPEED_ASK", ""))

    def prepare(self, side, steps):
        """The session folder of a side: photographs taken in by its own CLI, edited in its own app, every view
        dragged once so that both builds measure with a warm shader cache."""
        home, template = self.folder / side / "home", self.folder / side / "template"
        home.mkdir(parents=True)
        cli = str(self.builds[side] / "rawtonic")
        for command in ([cli, "create", str(template), "--name", "Speed gate"],
                        [cli, "ingest", str(template), *map(str, photos())]):
            done = subprocess.run(command, capture_output=True, text=True, env={**os.environ, "HOME": str(home)})
            if done.returncode:
                raise logic.Invalid(f"{side}: {command[1]} failed: {done.stderr.strip()[-300:]}")
        used = sorted({s[2] for s in steps} | {t[2][2] for s in steps for t in s[3] if t[0] == "switch"})
        run = self.session(side, template)
        try:
            run.start(prepare_window(MATRIX[self.args.matrix]))
            for photo in used:
                run.open(photo)
                run.edit()
            time.sleep(3)
        finally:
            run.stop()
        self.templates[side] = template
        self.turn(side, steps, "warm-up", warm=True)

    def turn(self, side, steps, label, warm=False):
        """One launch per window size; returns the samples."""
        samples = []
        library = self.folder / side / "library"
        shutil.rmtree(library, ignore_errors=True)
        subprocess.run(["cp", "-cR", str(self.templates[side]), str(library)], check=True)
        repeats, before = (0, 1) if warm else (REPEATS, 1)
        for window in dict.fromkeys(s[0] for s in steps):
            run = self.session(side, library)
            try:
                run.start(window)
                for _, zoom, photo, todo in (s for s in steps if s[0] == window):
                    run.open(photo)
                    run.zoom("fit" if zoom == "fit" else "1")
                    run.check_edit()
                    for kind, _, args in todo:
                        if kind == "drag":
                            run.drag(*args, repeats, before)
                        elif kind in (NEXT, LATE):
                            run.pair(*args, repeats, before, late=kind == LATE)
                        else:
                            run.switch(*args, repeats, before)
                    run.zoom("fit")
                samples += run.finish()
            finally:
                run.stop()
                if run.log.is_file():
                    shutil.copy(run.log, self.folder / f"{label}-{side}-{window}.log")
        return samples

    def block(self, number, steps):
        for slot, side in enumerate(BLOCK):
            label = f"{number}{'abcd'[slot]}"
            for attempt in range(RETRIES + 1):
                try:
                    samples = self.turn(side, steps, label)
                    break
                except (logic.Invalid, OSError, RuntimeError) as error:
                    say(f"turn {label} ({side}) not valid: {error}")
                    if attempt == RETRIES:
                        raise logic.Invalid(f"turn {label} ({side}) failed {RETRIES + 1} times: {error}") from None
            self.turns.append({"block": number, "side": side, "samples": samples})
            (self.folder / "turns.json").write_text(json.dumps(self.turns))
            say(f"turn {label} ({side}): {len(samples)} values")

    def measure(self, accepted):
        steps = cell_plan(MATRIX[self.args.matrix], text=self.args.cells)
        if not steps:
            raise logic.Invalid(f"no cell contains {self.args.cells!r}")
        for side in ("reference", "candidate"):
            say(f"preparing {side}")
            with measurement_host():
                self.prepare(side, steps)
        least, most = (self.args.blocks,) * 2 if self.args.blocks else BLOCKS[self.args.matrix]
        want, now = expected(steps), steps
        for number in range(1, most + 1):
            with measurement_host():
                self.block(number, now)
            if number < least:
                continue
            rows = logic.compare(self.turns)
            open_cells = logic.undecided(rows)
            if not open_cells or number == most:
                break
            if self.args.matrix == "merge" and any(r["state"] == "over" and not logic.covered(r, accepted) for r in rows):
                break   # it fails already; the release run measures on, for the whole list
            now = cell_plan(MATRIX[self.args.matrix], open_cells, self.args.cells)
            say(f"{len(open_cells)} cells not decided yet, block {number + 1}: {', '.join(sorted(open_cells))}")
        return rows, want


def judge(args):
    if (why := cannot_run()):
        raise logic.Invalid(why)
    candidate = git("rev-parse", f"{args.candidate}^{{commit}}")
    if args.candidate == "HEAD" and git("status", "--porcelain"):
        raise logic.Invalid("uncommitted changes: the gate judges a commit")
    reference = args.reference or REFERENCE
    shas = {"reference": git("rev-parse", f"{reference}^{{commit}}"), "candidate": candidate}
    say(f"candidate {candidate[:9]} against {reference} ({shas['reference'][:9]}), {args.matrix} matrix")
    enough_space()
    only = args.exports_only
    sliders, include = (True, True) if args.matrix == "full" else needs(candidate)
    if only:
        sliders, include = False, True
    elif args.cells or args.blocks:
        sliders = True
    if not (sliders or include):
        raise logic.Invalid("no speed measurements needed for this change")
    say(f"sliders={sliders}, export={include}")
    if include and not os.environ.get("RAWTONIC_BUILD_LOCK"):
        raise logic.Invalid("folder export requires RAWTONIC_BUILD_LOCK")
    if sliders:
        photos()
    builds = {side: build(sha) for side, sha in shas.items()}
    folder = runs() / f"{time.strftime('%Y%m%d-%H%M%S')}-{candidate[:9]}"
    folder.mkdir(parents=True)
    began, accepted = time.time(), approved(shas["reference"])
    try:
        rows, want = [], []
        if include:
            binaries = {k: v / f"{PRODUCT}.app/Contents/MacOS/rawtonic-app" for k, v in builds.items()}
            fixtures = {k: json.loads(git("show", f"{v}:{exports.FIXTURE}")) for k, v in shas.items()}
            for cell in exports.SETS:
                rows.append(exports.measure(cell, binaries, fixtures, folder, say, measurement_host))
                want.append((cell, "export"))
            say(f"folder exports: {time.time() - began:.1f} s including lock waits")
        if sliders:
            preview, required = Run(args, builds, folder).measure(accepted)
            rows.extend(preview)
            want.extend(required)
    finally:
        for side in shas:   # scratch copies made above; logs and values stay
            shutil.rmtree(folder / side, ignore_errors=True)
    outcome, reasons = logic.verdict(rows, want, accepted)
    text = logic.table(rows)
    minutes = (time.time() - began) / 60
    head = (f"# Speed gate: {candidate[:9]} against {reference}\n\n{args.matrix} matrix, {minutes:.0f} min, "
            f"{platform.platform()}\n\n")
    (folder / "report.md").write_text(head + text + "\n")
    (folder / "rows.json").write_text(json.dumps(rows, indent=1))
    print(text, flush=True)
    say(f"{minutes:.0f} min, waits for the locks included; report {folder / 'report.md'}")
    fixed = shas["reference"] == git("rev-parse", f"{REFERENCE}^{{commit}}")
    partial = only or bool(args.cells or args.blocks) or not fixed
    for reason in reasons:
        say(reason)
    if (outcome in ("pass", "accepted") and not partial) or (outcome == "fail" and fixed):
        path = stamp_file(candidate)
        path.parent.mkdir(exist_ok=True)
        path.write_text(json.dumps({
            "candidate": candidate, "reference": reference, "reference_sha": shas["reference"], "verdict": outcome,
            "over": [r for r in rows if r["state"] == "over"],
            "matrix": args.matrix, "sliders": sliders, "exports": include, "tools": tools_hash(), "report": str(folder / "report.md"),
            "when": time.strftime("%Y-%m-%d %H:%M")}, indent=1))
    if partial:
        say(f"PARTIAL ({outcome}): a look, never a recorded pass")
        return 2 if outcome != "fail" else 1
    say({"pass": "PASS", "accepted": "ACCEPTED: over a limit only where Niels approved the value", "fail": f"FAIL: slower than {reference}",
         "invalid": "NO RESULT: not everything was measured clearly"}[outcome])
    return {"pass": 0, "accepted": 0, "fail": 1, "invalid": 2}[outcome]


def main():
    parser = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    parser.add_argument("--candidate", default="HEAD")
    parser.add_argument("--reference")
    parser.add_argument("--full", dest="matrix", action="store_const", const="full", default="merge")
    parser.add_argument("--exports-only", action="store_true")
    parser.add_argument("--cells", default="")
    parser.add_argument("--blocks", type=int)
    parser.add_argument("--build", metavar="REF")
    parser.add_argument("--needed", action="store_true")
    parser.add_argument("--passed", metavar="REF")
    parser.add_argument("--can-run", action="store_true")
    args = parser.parse_args()
    if args.exports_only and (args.matrix == "full" or args.cells or args.blocks):
        parser.error("--exports-only cannot be combined with --full, --cells or --blocks")
    if args.needed:
        sliders, export = needs(git("rev-parse", "HEAD"))
        if git("status", "--porcelain"):
            files = changed_scope.changed_files()
            sliders |= files is None or bool(changed_scope.SPEED_FILES.intersection(files))
            export |= bool(changed_scope.export_files(files))
        print(f"speed gate: sliders={sliders}, export={export}")
        return 0 if sliders or export else NOT_NEEDED
    load_env()
    if args.can_run:
        why = cannot_run()
        print(why or "this host can run the speed gate")
        return 1 if why else 0
    if args.passed:
        stamp, why = recorded(args.passed, args.matrix == "full")
        print(why if stamp is None else "\n".join(
            [f"{stamp['verdict']} against {stamp['reference']} on {stamp['when']} ({stamp['matrix']} matrix, sliders={stamp['sliders']}, export={stamp['exports']})"
             + (", over the limit with Niels' yes:" if stamp["over"] else "")] + [logic.describe(r) for r in stamp["over"]]))
        return 0 if stamp else 1
    try:
        if args.build:
            print(build(args.build))
            return 0
        return judge(args)
    except logic.Invalid as error:
        say(f"NO RESULT: {error}")
    except Exception as error:
        if type(error).__name__ != "UserActive":
            raise
        say(f"NO RESULT: stopped, {error}")
    return 2


if __name__ == "__main__":
    sys.exit(main())
