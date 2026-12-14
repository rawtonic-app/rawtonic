"""Apply only to a disposable study checkout. Restore gpu_processing.rs after build."""

from pathlib import Path

p = Path("crates/gpu/src/gpu_processing.rs")
s = p.read_text()
needle = '        let shader_module = create_shader(device, "Image Processing Shader", shader_source)?;'
assert s.count(needle) == 1 and "STUDY_WGSL" not in s
p.write_text(
    s.replace(
        needle,
        """
        let source = std::env::var_os("STUDY_WGSL")
            .map(std::fs::read_to_string).transpose().map_err(|e| e.to_string())?;
        let shader_source = source.as_deref().unwrap_or(shader_source);\n"""
        + needle,
    )
)
