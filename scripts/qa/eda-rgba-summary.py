"""Summarize one EDA RGBA run without treating missing frames as successes."""

from collections import defaultdict
import csv
from datetime import datetime
import json
from math import ceil
from pathlib import Path
import re
from statistics import median
import sys

run = Path(sys.argv[1])
expected = sys.argv[2]  # image or rgba
verify = "--verify" in sys.argv[3:]
size = (1608, 1072)
lines = (run / "data/cc.rawtonic.qa.eda8/logs/app.log").read_text().splitlines()
pattern = re.compile(r"\[PERF\] (\{.*\})")
events = [json.loads(match[1]) for line in lines if (match := pattern.search(line))]
clocks = []
with (run / "gpu.csv").open() as trace:
    for time, state, sm, memory, _ in csv.reader(trace):
        epoch = datetime.strptime(time, "%Y/%m/%d %H:%M:%S.%f").timestamp() * 1000
        clocks.append((epoch, state.strip(), sm.strip(), memory.strip()))
edits = [(int(index), float(ev), int(mark), float(load))
         for index, ev, mark, load, _, _ in csv.reader((run / "edits.tsv").open(), delimiter="\t")]

metrics = defaultdict(list)
missing = 0
for n, (index, ev, mark, load) in enumerate(edits):
    if index < 2 and not verify:
        continue
    end = edits[n + 1][2] if n + 1 < len(edits) else mark + 3500
    rows = [e for e in events if mark <= e.get("epoch_ms", 0) < end]
    sends = [e for e in rows if e["stage"] == "edit_all_live" and e["patch"]]
    if sends:
        start = sends[0]["sent_epoch_ms"]
        cell = [e for e in rows if e.get("transport") == expected
                and e.get("layer") == "region" and e.get("path", "").endswith(".NEF")
                and e["epoch_ms"] >= start]
        loaded = next((e for e in cell if e["stage"] == "browser_cell_frame"), None)
        # A previous frame's animation callback can arrive after the next
        # edit mark. Require a callback after this frame's ready event.
        raf = next((e for e in cell if e["stage"] == "eda_cell_raf"
                    and loaded and e["epoch_ms"] >= loaded["epoch_ms"]), None)
        state = next((s for t, s, _, _ in reversed(clocks) if start - 150 <= t <= start), "unknown")
    else:
        loaded = raf = None
    if not loaded or not raf:
        missing += 1
        print(f"missing {index} {ev:+g}")
        continue

    dimensions = (loaded.get("width"), loaded.get("height"))
    if dimensions != size:
        missing += 1
        print(f"wrong dimensions {index}: {dimensions}, expected {size}")
        continue
    if verify and not any(e["stage"] == "eda_rgba_equal" and (e["width"], e["height"]) == size for e in rows):
        missing += 1
        print(f"no pixel match {index} {ev:+g}")
        continue
    result = (loaded["epoch_ms"] - start, raf["epoch_ms"] - start)
    metrics[state].append(result)
    metrics["all"].append(result)
    print(f"{index} {ev:+g} load {load:.2f} {state} ready {result[0]} raf {result[1]}")
    if verify:
        print(f"  pixel equality verified at {dimensions}")

for group, items in sorted(metrics.items()):
    stats = [(median(series), sorted(series)[ceil(0.95 * len(series)) - 1]) for series in zip(*items)]
    print(f"{group} n={len(items)} ready p50/p95={stats[0]} raf p50/p95={stats[1]}")
if missing:
    raise SystemExit(f"{missing} missing trials")
