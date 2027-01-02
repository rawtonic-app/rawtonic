"""Measures and decisions of the speed gate (standard library only; tests: test_logic.py, run by scripts/check.sh).

A turn is one launch of one build. `measure` turns its app log and the list of its drags into samples; `compare`
turns the samples of all turns into one row per cell and measure; `verdict` decides. Nothing here reads a stored
number of another day: every row compares two builds measured in turns within one run."""
import json
import math
import statistics

# Niels 2026-12-22, evening: a drag frame is slower when it costs more than 10 % and more than 3 ms more than in the
# reference, a wait when it takes more than 25 ms longer (a step of a 60 Hz display is 16.7 ms); both only beyond the
# control scatter, what the launches of one and the same build differ by within the run.
FRAME_SHARE, FRAME_MS, WAIT_MS = 0.10, 3.0, 25.0
FRAME, WAIT = "frame", "wait"
LIMITS = {
    "export": "export",
    "gpu": FRAME,         # GPU time per drag frame
    "pace": FRAME,        # time between two frames of the drag, CPU work and waits included
    "first": WAIT,        # press to the first frame of the drag
    "release": WAIT,      # release to the first settled frame
    "next": WAIT,         # first frame of the next slider, pressed right after a release or as the saved thumbnail of
                          # that release starts to render
    "switch": WAIT,       # first frame of the next photo, clicked 50 ms after a release
    "thumbnail": None,    # how long the saved thumbnail works after a release: reported, no limit of its own
    "gap": None,          # longest gap between two frames of a drag: reported, no limit of its own
}
LABELS = {"export": "folder export", "gpu": "GPU per frame", "pace": "time per frame", "first": "first frame", "release": "release to settled",
          "next": "next slider", "switch": "photo switch", "thumbnail": "saved thumbnail",
          "gap": "longest gap"}
MIN_FRAMES = 3
MIN_MOVES = 50


class Invalid(Exception):
    """The measurement cannot be used; never a pass."""


class Log:
    """The records of one app log a drag is measured with."""

    def __init__(self, lines):
        self.presents, self.jobs, self.spans, self.selected, self.pointers, self.missed = [], [], [], [], [], []
        self.thumbnails, self.bound = [], []   # bound: a frame the viewer took over (it refuses one of an old photo)
        for line in lines:
            if "[gpu-span] " in line:
                start, end = line.split("[gpu-span] ", 1)[1].strip().split("|")
                self.spans.append((float(start), float(end)))
            elif "[PERF" in line and "{" in line:
                try:
                    record = json.loads(line[line.index("{"):])
                except ValueError:
                    continue
                stage = record.get("stage")
                if record.get("thread") == "saved-thumbnail" and "epoch_ms" in record:
                    self.thumbnails.append((record["epoch_ms"] - record.get("ms", 0.0), record["epoch_ms"]))
                if stage == "display_present":
                    self.presents.append(record["epoch_ms"])
                elif stage == "display_present_missed":
                    self.missed.append(record["epoch_ms"])
                elif stage == "preview_job" and record.get("ok", True):
                    self.jobs.append((record["start_epoch_ms"], record["end_epoch_ms"], bool(record.get("interactive"))))
                elif stage == "display_frame_bound":
                    self.bound.append(record["epoch_ms"])
                elif stage == "photo_selected":
                    self.selected.append(record["at_epoch_ms"])
                elif stage == "pointer_session":
                    self.pointers.append(record)
        for rows in (self.presents, self.jobs, self.spans, self.selected, self.bound):
            rows.sort()

    def shown(self, job):
        """When the frame of a preview job went to the window server."""
        return max((p for p in self.presents if job[0] <= p <= job[1] + 5), default=None)

    def gpu_busy(self, start, end):
        """GPU time of the command buffers begun in the window, overlaps counted once."""
        busy, reached = 0.0, 0.0
        for a, b in self.spans:
            if a < start or a > end:
                continue
            busy += max(b - max(a, reached), 0.0)
            reached = max(reached, b)
        return busy


def drag_samples(log, start, end, until):
    """Measures of the drag from `start` (press) to `end` (release); its settled frame comes before `until`."""
    frames = [p for p in log.presents if start <= p <= end]
    if len(frames) < MIN_FRAMES:
        raise Invalid(f"{len(frames)} frames in a drag of {end - start:.0f} ms (hidden window or stalled app)")
    if any(start <= m <= until for m in log.missed):
        raise Invalid("a frame did not reach the window (hidden or covered window)")
    drawn = [j for j in log.jobs if j[2] and start <= j[0] <= end]
    if not drawn:
        raise Invalid("no drag frame was rendered")
    busy = log.gpu_busy(start, end)
    if busy <= 0:
        raise Invalid("no GPU times in the log (built without the probe?)")
    first = log.shown(drawn[0])
    settled = next((j for j in log.jobs if not j[2] and end <= j[0] < until), None)
    shown = settled and log.shown(settled)
    if first is None or shown is None:
        raise Invalid("the first or the settled frame was not shown")
    gaps = [b - a for a, b in zip(frames, frames[1:])]
    saved = [t for t in log.thumbnails if end < t[0] and t[1] < until]
    return {
        "thumbnail": max(b for _, b in saved) - min(a for a, _ in saved) if saved else 0.0,
        "gpu": busy / len(frames),
        "pace": (frames[-1] - frames[0]) / len(gaps),
        "gap": max(gaps),
        "first": first - start,
        "release": release_wait(end, shown, drawn[-1]),
    }


def release_wait(end, shown, last):
    """Release to the settled frame. The frame running at the release ends at a random moment of its own time (up to
    200 ms with geometry sliders); its remaining time counts with its expected value, half its own time, so the
    chance of where the release fell is not taken for a difference between the builds."""
    if last[1] <= end:
        return shown - end
    return shown - last[1] + (last[1] - last[0]) / 2


def measure(events, log):
    """Samples [(cell, measure, value)] of a turn. An event is {"kind", "cell", "measured", "count"}: `count` is how
    many pointer sessions (one per drag) it made; "switch" also has one photo selection after its drag."""
    drags = [(p["start_epoch_ms"], p["end_epoch_ms"], p.get("moves", 0)) for p in log.pointers
             if p.get("mask_type") == "slider"]
    wanted = sum(e["count"] for e in events)
    if len(drags) != wanted:
        raise Invalid(f"{len(drags)} drags in the log, {wanted} were made")
    out, at = [], 0
    for event in events:
        own = drags[at:at + event["count"]]
        at += event["count"]
        until = drags[at][0] if at < len(drags) else own[-1][1] + 1500
        if any(moves < MIN_MOVES for _, _, moves in own):
            raise Invalid(f"{event['cell']}: pointer moves were lost ({[m for _, _, m in own]})")
        try:
            if event["kind"] == "drag":
                samples = drag_samples(log, own[0][0], own[0][1], until)
            elif event["kind"] in ("next", "late"):
                if event["kind"] == "late":
                    begun_while_saving(log, own[0][1], own[1][0])
                second = drag_samples(log, own[1][0], own[1][1], until)
                samples = {"next": second["first"]}
            else:
                samples = {"switch": switch_wait(log, own[0][1], until)}
        except Invalid as error:
            raise Invalid(f"{event['cell']}: {error}") from None
        if event["measured"]:
            out += [(event["cell"], name, value) for name, value in samples.items()]
    return out


def begun_while_saving(log, release, press):
    """The press has to fall on the start of the saved thumbnail, in both builds alike."""
    begun = next((b for a, b in sorted(log.thumbnails) if a > release), None)
    if begun is None or not -5 <= press - begun <= 50:
        raise Invalid("the second drag did not begin as the saved thumbnail did"
                      + (f" ({press - begun:.0f} ms after)" if begun else ""))


def switch_wait(log, release, until):
    clicked = next((t for t in log.selected if t >= release - 5), None)
    if clicked is None or clicked > release + 200:
        raise Invalid("no photo was selected right after the release")
    # Not the last settled frame of the old photo, which may still start after the click and is refused.
    job = next((j for j in log.jobs if not j[2] and clicked <= j[0] < until
                and any(j[0] <= b <= j[1] + 5 for b in log.bound)), None)
    shown = job and log.shown(job)
    if shown is None:
        raise Invalid("the next photo was not shown")
    return shown - clicked


# --- comparison --------------------------------------------------------------

# 97.5 % points of Student's t.
T975 = {2: 4.30, 3: 3.18, 4: 2.78, 5: 2.57, 6: 2.45, 8: 2.31, 10: 2.23, 12: 2.18, 14: 2.14, 18: 2.10, 22: 2.07}


def scatter(reference, candidate):
    """Control scatter: how far the means of the two sides fall apart by chance (95 %), from what the launches of the
    same build differ by. A launch is one value."""
    free = len(reference) + len(candidate) - 2
    within = sum(statistics.variance(side) * (len(side) - 1) for side in (reference, candidate)) / free
    return T975[max(k for k in T975 if k <= free)] * math.sqrt(within * (1 / len(reference) + 1 / len(candidate)))


def limit(name, reference):
    """The allowed change in ms, or None."""
    return {FRAME: max(FRAME_SHARE * reference, FRAME_MS), WAIT: WAIT_MS, None: None}[LIMITS[name]]


def compare(turns):
    """turns: [{"side": "reference"|"candidate", "samples": [(cell, measure, value)]}] -> rows, all in ms."""
    cells = {}
    for number, turn in enumerate(turns):
        for cell, name, value in turn["samples"]:
            sides = cells.setdefault((cell, name), {"reference": {}, "candidate": {}})
            sides[turn["side"]].setdefault(number, []).append(value)
    rows = []
    for (cell, name), sides in cells.items():
        reference, candidate = list(sides["reference"].values()), list(sides["candidate"].values())
        row = {"cell": cell, "measure": name, "launches": [len(reference), len(candidate)], "state": "missing"}
        if len(reference) >= 2 and len(candidate) >= 2:
            # Every launch makes the same drags (there and back differ by up to 8 %), so their mean compares like with
            # like; a launch that lacks one would not.
            if len({len(t) for t in reference + candidate}) != 1:
                raise Invalid(f"{cell}, {name}: the launches do not hold the same drags")
            a, b = [statistics.fmean(t) for t in reference], [statistics.fmean(t) for t in candidate]
            row.update(reference=statistics.fmean(a), candidate=statistics.fmean(b), scatter=scatter(a, b))
            row.update(change=row["candidate"] - row["reference"], limit=limit(name, row["reference"]))
            row["state"] = state(row)
        rows.append(row)
    return rows


def export_row(cell, reference, candidate):
    """Median wall times in ms. Reject a within-build range above the budget on either side."""
    sides = (reference, candidate)
    if len(reference) != len(candidate) or len(reference) < 3 or any(
            not 0 < t < 30000 for values in sides for t in values):
        raise Invalid(f"{cell}: need equal counts of at least three exports under 30 seconds on each side")
    ref, cand = map(statistics.median, sides)
    spread = max(max(values) - min(values) for values in sides)
    limit = ref * 0.05
    if spread > limit:
        status = "over" if min(candidate) - max(reference) > limit else "unclear"
    else:
        status = "over" if cand - ref > limit else "ok"
    return dict(cell=cell, measure="export", launches=[len(reference), len(candidate)], reference=ref, candidate=cand,
                change=cand - ref, scatter=spread, limit=limit, state=status, samples=sides)


def state(row):
    """over: beyond the limit and beyond the scatter. unclear: the scatter is larger than the limit and a change over it
    could hide in it (one so much faster that even the scatter does not reach the limit is decided). A row without a
    limit is a note."""
    if row["limit"] is None:
        return "note"
    if row["change"] > row["limit"] and row["change"] > row["scatter"]:
        return "over"
    hidden = row["scatter"] > row["limit"] and row["change"] + row["scatter"] > row["limit"]
    return "unclear" if hidden else "ok"


def covered(row, accepted):
    """Whether the user approved this very value: {(cell, measure): approved change in ms}, plus the run's scatter."""
    approved = accepted.get((row["cell"], row["measure"]))
    return approved is not None and row["state"] == "over" and row["change"] - row["scatter"] <= approved


def verdict(rows, expected, accepted={}):
    """("pass"|"accepted"|"fail"|"invalid", reasons). `expected`: every (cell, measure) the matrix has to deliver. A
    value over its limit fails whatever else is unclear; without one, anything unclear or missing is no result."""
    got = {(r["cell"], r["measure"]): r for r in rows}
    missing = [k for k in expected if k not in got or got[k]["state"] == "missing"]
    over = [r for r in rows if r["state"] == "over"]
    unclear = [r for r in rows if r["state"] == "unclear"]
    reasons = [describe(r) + (" [approved]" if covered(r, accepted) else "") for r in over]
    reasons += ["too noisy: " + describe(r) for r in unclear]
    reasons += [f"not measured: {c}, {LABELS[m]}" for c, m in missing]
    if missing or not expected:
        return "invalid", reasons or ["nothing was to be measured"]
    if any(not covered(r, accepted) for r in over):
        return "fail", reasons
    if unclear:
        return "invalid", reasons
    return ("accepted" if over else "pass"), reasons


def undecided(rows):
    """Cells that need more launches."""
    return {r["cell"] for r in rows if r["state"] in ("missing", "unclear")}


def percentage(row):
    digits = 2 if row["measure"] == "export" else 0
    return f"{row['change'] / max(row['reference'], 0.1) * 100:+.{digits}f} %"


def describe(row):
    share = f", {percentage(row)}" if LIMITS[row["measure"]] in (FRAME, "export") else ""
    return (f"{row['cell']}, {LABELS[row['measure']]}: {row['reference']:.1f} -> {row['candidate']:.1f} ms, "
            f"{row['change']:+.1f} ms{share} (scatter {row['scatter']:.1f}"
            + (f", limit +{row['limit']:.1f})" if row["limit"] else ")"))


MARK = {"over": "OVER", "unclear": "UNCLEAR", "missing": "MISSING", "ok": "ok", "note": ""}


def table(rows):
    lines = ["| cell | measure | reference | candidate | change | scatter | limit | launches | |", "|---" * 9 + "|"]
    for r in sorted(rows, key=lambda r: (r["cell"], list(LIMITS).index(r["measure"]))):
        head, launches = f"| {r['cell']} | {LABELS[r['measure']]} |", "+".join(map(str, r["launches"]))
        if r["state"] == "missing":
            lines.append(f"{head} | | | | | {launches} | MISSING |")
            continue
        most = f"+{r['limit']:.1f} ms" if r["limit"] else "–"
        lines.append(f"{head} {r['reference']:.1f} ms | {r['candidate']:.1f} ms | {r['change']:+.1f} ms "
                     f"({percentage(r)}) | {r['scatter']:.1f} ms | {most} | "
                     f"{launches} | {MARK[r['state']]} |")
    return "\n".join(lines)
