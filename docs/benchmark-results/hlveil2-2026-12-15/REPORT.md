# HLVEIL2, 2026-12-15

Park after two rounds. The final candidate meets the contrast target on val.
It raises Halo90 on chk by 0.269 L*, darkens chk by 1.32 L* beyond the
reference and reduces skin contrast retention on both sets.

This is an experimental branch only. Do not merge it. Saved edits with
negative Highlights from tone version 24 onwards can change on this branch.
Under the pre-1.0 rendering rule in AGENTS.md, an intended pixel change
replaces the existing behaviour only after passing and blessing the photo
gate. No new recipe version is introduced.

## Highlights −100

Medians across photos, measured on the Mac mini with Metal. Drop and Halo90
are in L*. K and skin K are contrast after the edit divided by contrast
before it. Skin ΔL* is the median absolute change in the skin colour mask,
which can include other objects. Skin measures cover 72 val and 31 chk
photos with enough matching pixels.

| Set | Render | Drop | K | Micro | Halo90 | Skin ΔL* | Skin K |
| --- | --- | ---: | ---: | ---: | ---: | ---: | ---: |
| val (86) | Camera Raw | 11.49 | 1.142 | 1.205 | 1.684 | 3.940 | 0.925 |
| val | main fa31ffd7d | 8.99 | 1.000 | 1.288 | 1.680 | 0.729 | 0.920 |
| val | 40f8c0a64 | 6.32 | 0.963 | 1.061 | 0.909 | 0.053 | 0.947 |
| val | f9f7d39d6 | 11.16 | 1.149 | 1.317 | 1.589 | 1.470 | 0.897 |
| chk (35) | Camera Raw | 9.79 | 1.168 | 1.253 | 1.552 | 2.797 | 0.893 |
| chk | main fa31ffd7d | 8.75 | 1.019 | 1.305 | 1.341 | 0.836 | 0.943 |
| chk | f9f7d39d6 | 11.11 | 1.175 | 1.452 | 1.610 | 2.111 | 0.929 |

Both rounds use a bilateral base with 32 samples out to 32 × short side /
1080 px, range 0.8 EV and edge-damped detail before the display curve.
The correction uses scene EV relative to baseline exposure. The first
round pulled too little and missed the val K range. On val alone, the
second round moved the transition from [−2.75, 0] to [−3.25, −0.25] EV,
raised the pull from 0.85 to 1.05 EV and the gain from 0.30 to 0.80.
Parameters were frozen before chk. K increased over main on 67/86 val and
32/35 chk photos. Halo90 increased on 42/86 and 18/35 respectively.

## Reproduction and limits

Use the release CLI of each commit and photo-gate's `render_all` with
the frozen def and hl-100 rows for photos having both edits (89 val,
36 chk). Use `hlveil1n_study.py` from dc1c2e6e7 in scripts/photo-gate,
mode `fixed` with the corresponding split, references and render folder.
Read the RT rows for the actual shader results. The fixed rows are a
separate simulation in display space. The study registers the defaults,
keeps a fixed mask above L* 70 in the Camera Raw default, skips small
masks and undefined contrast ratios, and measures K in 11 × 11 windows
after a Gaussian blur of σ 1.5 px.

The 125 reduced defaults matched main byte for byte. The full-resolution
16-bit RGB buffers matched main by SHA-256 on c000 and c007 at default,
Exposure +1 and Highlights +50 (six comparisons per candidate).
The four targeted native GPU tests passed, including preview versus export
within one 8-bit code with Highlights −100 alone and with Exposure +2.
The lit-stroke rim at +2 and −100 measured 0.75 L* in round two (limit 1).

The standalone series gate passed on round two with no regressions across
300 comparisons. Worst p95 / maximum were 0.12 / 0.40 L* for hl-100 and
0.13 / 0.44 L* for exph. All 50 comparisons per changed edit met budget.
There were 57 existing limit misses on other edits. The two-round stop
precluded a full photo gate, fresh, fresh-check, blessing and shipping.
