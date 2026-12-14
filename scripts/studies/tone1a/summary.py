"""Audit tradeoffs and the headroom even with a separate choice per goal."""
import json
import numpy as np
from run import S, logic, inputs


def headroom():
    _, _, _, items = inputs("val")
    data = [json.loads((S / "exports" / pid / "sweep.json").read_text()) for pid in items]
    for edit in ("exph", "hl-100"):
        grid = [[s for k, s in row[edit].items() if k != "main"] for row in data if edit in row]
        halos = [min(s["halo"] - s["halo_cr"] for s in group) for group in grid if group[0]["halo"] is not None]
        z = [max(s["Z"] for s in group) for group in grid if group[0]["Z"] is not None]
        print(edit, "any parity", sum(any(map(logic.parity, group)) for group in grid), "/", len(grid),
              "all above CR halo", sum(d > 0 for d in halos), "/", len(halos),
              "independent best Z", np.median(z), len(z))


def report(split):
    payload = json.loads((S / split / "results.json").read_text())
    print(split, len(payload["failures"]), "failures")
    for edit in ("def", "exp+2", "exph", "hl-100"):
        for side in ("base", "study"):
            rows = [v for k, v in payload[side].items() if k.split("/")[1] == edit]
            fields = ("median", "chg_median", "effect", "halo", "halo_cr", "tone_hi", "hi_detail", "Z")
            values = [[v[f] for v in rows if v.get(f) is not None] for f in fields]
            if not all(np.isfinite(x).all() for x in values):
                raise ValueError("non-finite score")
            print(edit, side, len(rows), *[round(float(np.median(x)), 3) if x else "-" for x in values],
                  sum(v["clipp_more"] > .5 for v in rows), sum(map(logic.parity, rows)))


if __name__ == "__main__":
    headroom()
    for split in ("oracle", "val", "fresh", "chk", "fresh-check"):
        if (S / split / "results.json").exists():
            report(split)
