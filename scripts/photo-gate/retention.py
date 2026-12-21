"""Which cached render sets of the photo gate stay on disk (standard library only, tested by test_retention.py).

Every CLI build renders into its own folder `renders/<16 hex>/` (up to 14 GB). After a passed run or a bless the gate
removes the sets nobody needs any more. A set stays when
- the current run uses it, or any running gate does (a shared lock in `locks/`, held until that process ends),
- a baseline of this checkout points to it (val, chk, fresh, fresh-check; the series and detail suites compare
  numbers in their JSON files and read no render set),
- it was blessed on the same day as the newest of those or later, or is one of the KEEP_BLESSED sets blessed last before them,
- it was used or written within the last KEEP_DAYS.
Everything unclear (symlinks, other names, no about.json, locks that do not work) stays.
"""
import contextlib
import fcntl
import json
import os
import re
import shutil
import stat
import time
from pathlib import Path

KEEP_BLESSED = 2
KEEP_DAYS = 3
DAY = 86400
# A gate version without locks may still be running while its run folder has no report; no run takes this long.
LEGACY_RUN_DAYS = 1
SET_NAME = re.compile(r"[0-9a-f]{16}")
REMOVING = ".removing-"   # a set is renamed to this first, so a half-deleted one is never taken for a render set ...
REMOVING_MARKER = "gate-is-removing-this"   # ... and holds this file until the end: only then may a later run finish it
TEMP_PREFIX = ".rawtonic-tmp-"   # crates/fs/src/temp.rs
RUN_MARKER = "sets.json"   # written into the run folder by gate versions that lock their sets
_held = []   # lock descriptors of this process; the system releases them when it ends, however it ends


def hold(rdir):
    """Mark a render set as used now and keep it locked until this process ends. Call it before looking at the
    folder: it waits while another gate is deleting the set."""
    locks = rdir.parent.parent / "locks"
    locks.mkdir(exist_ok=True)
    fd = os.open(locks / rdir.name, os.O_RDWR | os.O_CREAT, 0o644)
    try:
        fcntl.flock(fd, fcntl.LOCK_SH)
        os.utime(locks / rdir.name)
    except OSError:
        os.close(fd)
        raise
    _held.append(fd)


@contextlib.contextmanager
def _exclusive(root, name, dry_run):
    """Yields when the set was last locked (0 = never), or None while a running gate holds it."""
    path = root / "locks" / name
    created = False
    if dry_run:   # a dry run writes nothing
        try:
            fd = os.open(path, os.O_RDONLY)
        except FileNotFoundError:
            yield 0
            return
    else:
        path.parent.mkdir(exist_ok=True)
        try:
            fd = os.open(path, os.O_RDWR | os.O_CREAT | os.O_EXCL, 0o644)
            created = True
        except FileExistsError:
            fd = os.open(path, os.O_RDWR)
    try:
        try:
            fcntl.flock(fd, fcntl.LOCK_EX | fcntl.LOCK_NB)
        except BlockingIOError:
            yield None
            return
        if created:
            os.utime(path, (0, 0))   # creating the lock file is no use of the set
        yield os.fstat(fd).st_mtime
    finally:
        os.close(fd)


def _real_dir(path):
    return path.is_dir() and not path.is_symlink()


def is_render_set(path):
    """A folder the gate made: 16 hex digits, not a symlink, with the CLI hash in its own about.json."""
    about = path / "about.json"
    if not SET_NAME.fullmatch(path.name) or not _real_dir(path) or about.is_symlink():
        return False
    try:
        return "cli_sha256" in json.loads(about.read_text())
    except (OSError, ValueError, TypeError):
        return False


def _scan(path):
    """(bytes on disk, bytes also hard-linked elsewhere, newest mtime) of a folder, symlinks not followed."""
    size = shared = 0
    newest = path.lstat().st_mtime
    for folder, dirs, files in os.walk(path):
        for name in dirs + files:
            st = os.lstat(os.path.join(folder, name))
            newest = max(newest, st.st_mtime)
            size += st.st_blocks * 512
            if stat.S_ISREG(st.st_mode) and st.st_nlink > 1:
                shared += st.st_blocks * 512
    return size, shared, newest


def _pointers(root):
    """{commit: (set name, time it was blessed)}. An unreadable pointer raises: nothing is deleted."""
    out = {}
    for p in (root / "baselines").glob("*.json"):
        if not p.name.startswith("."):
            out[p.stem] = (json.loads(p.read_text())["renders"], p.stat().st_mtime)
    return out


def _legacy_use(root, pointers, now):
    """Baseline sets used by gate versions without locks: {name: reason}. A report names its baseline; a young
    run folder without a report may belong to a run in progress, which may read any blessed set."""
    out = {}
    runs = root / "runs"
    for run in runs.iterdir() if runs.is_dir() else []:
        if not re.match(r"\d{8}-\d{6}-", run.name) or not _real_dir(run) or (run / RUN_MARKER).exists():
            continue
        age = now - run.stat().st_mtime
        if age > KEEP_DAYS * DAY:
            continue
        try:
            head = (run / "report.md").read_text().split("\n## ", 1)[0]
        except FileNotFoundError:
            if age <= LEGACY_RUN_DAYS * DAY:
                out.update((name, f"run {run.name} may still be going") for name, _ in pointers.values())
            continue
        m = re.search(r"^- baseline: ([0-9a-f]+)$", head, re.M)
        if m and m[1] in pointers:
            out.setdefault(pointers[m[1]][0], f"used within {KEEP_DAYS} days")
    return out


def write_pointer(path, name, blessed=None):
    """Point a baseline commit to its render set. The file's mtime is the time of the bless and orders the baselines:
    a rebuild (blessed: the ISO date in the baseline) keeps the time of the pointer it replaces, else takes that date."""
    when = None
    if blessed:
        when = path.stat().st_mtime if path.exists() else time.mktime(time.strptime(blessed, "%Y-%m-%d"))
    path.parent.mkdir(exist_ok=True)
    tmp = path.with_suffix(".part")
    tmp.write_text(json.dumps({"renders": name}))
    if when is not None:
        os.utime(tmp, (when, when))
    os.replace(tmp, path)


def _remove(d, gone):
    """Delete a render set (or finish deleting one, d == gone), its marker last."""
    marker = gone / REMOVING_MARKER
    if d != gone:
        (d / REMOVING_MARKER).touch()
        d.rename(gone)
    for p in gone.iterdir():
        if p != marker:
            shutil.rmtree(p) if _real_dir(p) else p.unlink()
    marker.unlink()
    gone.rmdir()


def _protected(root, current, commits, now):
    """{set name: why it stays}, without the checks that need the set's lock."""
    pointers = _pointers(root)
    keep = _legacy_use(root, pointers, now)
    blessed = {}
    for name, when in pointers.values():
        blessed[name] = max(when, blessed.get(name, 0))
    needed = {pointers[c][0] for c in commits if c in pointers}
    newest_needed = max((blessed[n] for n in needed), default=float("inf"))
    if needed:   # a rebuilt baseline knows only its day: the order within a day is unknown, so the whole day stays
        newest_needed = time.mktime(time.strptime(time.strftime("%Y-%m-%d", time.localtime(newest_needed)), "%Y-%m-%d"))
    before = 0
    for name in sorted(blessed, key=blessed.get, reverse=True):
        if name in needed:
            keep[name] = "baseline of this checkout"
        elif blessed[name] >= newest_needed:
            keep[name] = "blessed on the day of this checkout's baseline or later"
        elif before < KEEP_BLESSED and _real_dir(root / "renders" / name):
            keep[name] = "one of the last blessed sets before"
            before += 1
    keep.update((d.name, "this run") for d in current if d.parent.parent == root)
    return keep


def _gb(n):
    return f"{n / 1e9:.1f} GB" if n >= 5e7 else f"{n / 1e6:.1f} MB"


def _clean_sets(root, label, keep, now, dry_run, log):
    renders = root / "renders"
    freed = 0
    for d in sorted(renders.iterdir()):
        leftover = d.name.removeprefix(REMOVING) if d.name.startswith(REMOVING) else None
        if leftover is not None:
            if not SET_NAME.fullmatch(leftover) or not _real_dir(d) or not (d / REMOVING_MARKER).is_file():
                continue
        elif not is_render_set(d):
            continue
        name = leftover or d.name
        try:
            if leftover is None and name in keep:
                if dry_run:
                    log(f"cleanup: keeps {label}/{name}: {keep[name]}")
                continue
            with _exclusive(root, name, dry_run) as last_lock:
                if last_lock is None:
                    log(f"cleanup: keeps {label}/{name}: a running gate uses it")
                    continue
                size, shared, newest = _scan(d)
                used = max(newest, last_lock)
                if leftover is None and now - used <= KEEP_DAYS * DAY:
                    if dry_run:
                        log(f"cleanup: keeps {label}/{name}: used within {KEEP_DAYS} days")
                    continue
                what = f"{label}/{d.name} ({_gb(size)}" + (f", {_gb(shared)} of it shared with other sets" if shared else "")
                what += f", last used {time.strftime('%Y-%m-%d', time.localtime(used))})"
                if dry_run:
                    log(f"cleanup: would remove {what}")
                else:
                    _remove(d, renders / (REMOVING + name))
                    log(f"cleanup: removed {what}")
                freed += size
        except OSError as e:   # one set's trouble does not stop the others
            log(f"cleanup: could not remove {label}/{d.name}: {type(e).__name__}: {e}")
    return freed


def _clean_temps(work, label, now, dry_run, log):
    """Temporary files a killed CLI left directly in the work folder."""
    freed = 0
    for p in sorted(work.iterdir()):
        try:
            st = p.lstat()
            if (not p.name.startswith(TEMP_PREFIX) or not stat.S_ISREG(st.st_mode)
                    or now - st.st_mtime <= KEEP_DAYS * DAY):
                continue
            if not dry_run:
                p.unlink()
            size = st.st_blocks * 512
            log(f"cleanup: {'would remove' if dry_run else 'removed'} {label}/{p.name} ({_gb(size)})")
            freed += size
        except OSError as e:
            log(f"cleanup: could not remove {label}/{p.name}: {type(e).__name__}: {e}")
    return freed


def clean(refs, current, commits, log, dry_run=False):
    """Remove unneeded render sets and stale temporary files below refs and refs/fresh. current: render set folders
    of this run; commits: the baseline commits of this checkout. Never raises on a problem with the files; returns
    whether both folders could be judged."""
    ok, freed = True, 0
    now = time.time()
    for root, prefix in ((refs, ""), (refs / "fresh", "fresh/")):
        if root.is_symlink():
            log(f"cleanup: skips {prefix} (a symlink)")
            continue
        try:
            if _real_dir(root / "renders"):
                keep = _protected(root, current, commits, now)
                freed += _clean_sets(root, prefix + "renders", keep, now, dry_run, log)
            if _real_dir(root / "work"):
                freed += _clean_temps(root / "work", prefix + "work", now, dry_run, log)
        except (OSError, ValueError, KeyError, TypeError, AttributeError) as e:
            log(f"cleanup: nothing more removed in {prefix or 'the reference folder'}: {type(e).__name__}: {e}")
            ok = False
    if freed or dry_run:
        log(f"cleanup: {'would remove' if dry_run else 'removed'} {_gb(freed)} in total")
    return ok
