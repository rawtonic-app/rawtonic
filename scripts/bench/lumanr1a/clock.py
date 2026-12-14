"""Use only after prepare.py and building the CLI, in a disposable checkout."""

from pathlib import Path

g = Path("crates/gpu/src/gpu_processing.rs")
t = g.with_name("gpu_processing_tests.rs")
assert "STUDY_WGSL" in g.read_text() and "study_lumanr_clock" not in t.read_text()
g.write_text(
    g.read_text().replace(
        "begin_compute_pass(&Default::default())",
        "begin_compute_pass(&preview_tests::timed_pass())",
    )
)
t.write_text(
    t.read_text().replace(
        "required_features: features,",
        "required_features: features | wgpu::Features::TIMESTAMP_QUERY,",
    )
    + Path(__file__).with_name("timing.rs").read_text()
)
