"""Step 3b: Final TUNE refinement (decoupled tau1/tau2 + calibrated guard + scale-invariant Chroma).
Strictly TUNE split (9 frames) + controls (c162, dz_19, c269, synth_stars). Blind stays untouched!
"""
import json
import sys
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parent))
import metrics as M  # noqa: E402
import step1_baseline_and_noise as S1  # noqa: E402
import step3_gpu_tune as S3  # noqa: E402

S = M.S
RES = S / "results"
CACHE = S / "tune_cache"


def main():
    tune = json.loads((S / "nind_frames.json").read_text())
    c269_off = M.oklab(M.to_lin(M.load16(CACHE / "c269__off.tif")))
    c269_coords, c269_peaks = S1.extract_c269_lights(c269_off)
    stars_dng, stars_meta = S1.prepare_synth_stars()

    configs = [
        ("D2_t37_115_r25",   "mode=dct2w,stride=2,shrink=0,tau1=3.7,tau2=1.15,rho=0.25,pfloor=0.50,glo=7.5,ghi=10.5,gbl=0.75"),
        ("B4_t37_115_r25",   "mode=bm3d,stride=4,shrink=0,tau1=3.7,tau2=1.15,rho=0.25,pfloor=0.50,glo=7.5,ghi=10.5,gbl=0.75"),
        ("B4_t37_115_r25+C", "mode=bm3d,stride=4,shrink=0,tau1=3.7,tau2=1.15,rho=0.25,pfloor=0.50,glo=7.5,ghi=10.5,gbl=0.75,chroma=1,csigl=1.1,csigc=2.6,cscales=6"),
        ("D2_t37_115_r25+C", "mode=dct2w,stride=2,shrink=0,tau1=3.7,tau2=1.15,rho=0.25,pfloor=0.50,glo=7.5,ghi=10.5,gbl=0.75,chroma=1,csigl=1.1,csigc=2.6,cscales=6"),
        ("B4_t39_120_r15+C", "mode=bm3d,stride=4,shrink=0,tau1=3.9,tau2=1.20,rho=0.15,pfloor=0.55,glo=7.5,ghi=10.5,gbl=0.75,chroma=1,csigl=1.1,csigc=2.6,cscales=6"),
    ]

    print("=== STEP 3B: DECOUPLED TAU1/TAU2 + CHROMA6 TUNE CHECK (n=9 + controls) ===", flush=True)
    all_res = []
    for label, env_str in configs:
        all_res.append(S3.eval_gpu_config(label, env_str, tune, c269_coords, c269_peaks, stars_meta, stars_dng))

    (RES / "gpu_tune_v2.json").write_text(json.dumps(all_res, indent=1))
    print("STEP3B_DONE", flush=True)


if __name__ == "__main__":
    main()
