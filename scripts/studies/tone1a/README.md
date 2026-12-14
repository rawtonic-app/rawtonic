# TONE1A measurement

A disposable experiment on the photo gate at 6a8edfc97. The build script
extracts HEAD to an empty scratch directory and changes the shader there.
Never use this CLI to edit or deliver photos. It replaces Highlights only
for the tested negative amounts and does not implement the positive slider.

Use the gate venv and reference folder on the baseline host. Set STUDY to
a new absolute private directory outside the checkout. Start in the repository
root. Keep the same checkout, binary and references throughout. Never reuse
scratch across studies. Delete it after retaining the aggregate results.

```sh
export RAYON_NUM_THREADS=3 OMP_NUM_THREADS=1
py="$RAWTONIC_PHOTO_GATE_REFS/.venv/bin/python"
dir=scripts/studies/tone1a
bash "$dir/build.sh" "$STUDY"
"$py" "$dir/test_study.py"
"$py" "$dir/run.py" val sweep
"$py" "$dir/score.py" sweep
"$py" "$dir/score.py" oracle
"$py" "$dir/score.py" val
"$py" "$dir/score.py" extra
"$py" "$dir/run.py" fresh fixed
"$py" "$dir/score.py" fresh
```

After freezing the rule, repeat the last two commands once each with chk
and fresh-check in place of fresh. Each scoring appends its check log to
the checkout. Do not rerun on check sets to tune the experiment.

The sweep repurposes the Highlights amount as the gain coefficient for
the reference's full negative slider. Levels 25/50/75/100 give an asymptotic
0.5/1/1.5/2 EV pull. Zero reuses the corresponding neutral or exposure
render. Minimize the gate change median plus a quarter of the change p95,
separately for the two edits. The oracle takes the best of five per photo.
The fixed rule minimizes the median of that loss on val among the four
nonzero settings. Interpolate coefficients with smoothstep from 0 to 2 EV
for a continuous extension. Only the endpoints are measured. The shoulder
is fixed in both cases. Series uses the same coefficients on the gate's
fixed pixels and swapped statistics.

Stats in order are count, absolute median, change median, change p95,
projected effect, Halo90, reference Halo90, bright-band error, HL0 Z,
partial clipping outliers (clipp_more above 0.5 pp), gate parity count.
Aggregates are medians of available photo values. Z uses masked local
contrast at sigma 12 in small bright regions of the reference batch default.
Directed decisions apply to the four columns only. FLIP is omitted.
The spot and window rules, frame checks and budgets use the gate modules.
No blessing, full gate pass, visual preference or slider sweep is implied.
