# SHMAG1 signed RAW shadows

Study code for comparing current full-size defaults with a signed CFA and
demosaic through colour NR. Use a clean, disposable checkout of the study
branch. The shipped sources are unmodified by this commit.

1. Build `cargo build --release --locked -p rawtonic-cli` and copy the
   resulting CLI to scratch as `stock-cli`.
2. Apply `git apply --unidiff-zero scripts/studies/shmag1/signed.patch`,
   rebuild and copy the resulting CLI to scratch as `signed-cli`.
   Reverse the patch with `git apply -R --unidiff-zero scripts/studies/shmag1/signed.patch`.
3. Use NumPy, OpenCV and tifffile. Copy RAW files into scratch under
   `inputs/<id>.<extension>` and the corresponding frozen sRGB reference
   rasters into `refs/<id>.png`. For synthetic inputs run
   `python scripts/studies/shmag1/synthetic.py SCRATCH/inputs`.
4. Run `python scripts/studies/shmag1/render.py SCRATCH/stock-cli SCRATCH/inputs SCRATCH/stock`
   and the same command with `signed-cli` and `signed`. Then run
   `python scripts/studies/shmag1/score.py SCRATCH` for per-patch JSON lines.
   The two real-photo renders use the gate default, except LouveFire 6400,
   where the existing G17 reference uses +2.38 EV in both editors.

The patch removes CFA clipping, switches the CPU and GPU demosaics to signed
square root and signed square, bypasses the gain-based shadow mean restoration
and moves the working-gamut floor after the detail stage's NR call. The chroma
pyramid still uses its existing signed encoding. The luminance branch keeps
its nonnegative guides and reconstruction. The patch is for full-size study
exports; draft/legacy paths and non-default recipes require separate validation.
