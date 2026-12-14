"""Write a study-only patch to stdout. Run from the worktree root in a clean clone.

Apply with git apply, rebuild the release CLI. Only use this binary in the study
worktree. It reloads four tracked WGSL files at startup. Restore the Rust files
with git apply -R, keep the checkout intact for the measurements.
WINDEF_DUMP = fresh filename for the linear RGB f32 decode.
Use only with a single 16-bit TIFF export. WINDEF_POINTS = space-separated
x,y pairs (uncropped, non-rotated RAW).
"""

from difflib import unified_diff
from pathlib import Path


def patch(path, changes):
    src = Path(path).read_text(encoding="utf-8")
    result = src
    for old, new in changes:
        assert result.count(old) == 1, old
        result = result.replace(old, new)
    print(
        "".join(
            unified_diff(
                src.splitlines(True), result.splitlines(True), "a/" + path, "b/" + path
            )
        ),
        end="",
    )


points = """std::env::var("WINDEF_POINTS").unwrap_or_default()
        .split_whitespace().map(|p| {
            let (x,y) = p.split_once(',').unwrap();
            (x.parse::<usize>().unwrap(), y.parse::<usize>().unwrap())
        })"""


def live(name):
    return f'std::fs::read_to_string(concat!(env!("CARGO_MANIFEST_DIR"),"/src/shaders/{name}.wgsl")).unwrap()'


patch(
    "crates/engine/src/warp_gpu.rs",
    [
        ('include_str!("shaders/warp.wgsl").into()', live("warp") + ".into()"),
        ("fn map<T>(", "pub(crate) fn map<T>("),
        (
            "#[derive(Clone, Copy, Default, bytemuck::Pod, bytemuck::Zeroable)]\nstruct Params",
            "#[derive(Debug, Clone, Copy, Default, bytemuck::Pod, bytemuck::Zeroable)]\nstruct Params",
        ),
        (
            "    (params, table_data)",
            """    eprintln!("PARAM {params:?} {table_data:?}");
    (params, table_data)""",
        ),
        (
            "    let source = SourceRows::whole(source.as_raw(), width, height);",
            """    if let Some(path) = std::env::var_os("WINDEF_DUMP") {
        assert!(rawtonic_fs::write_if_unchanged(std::path::Path::new(&path), None, bytemuck::cast_slice(source.as_raw())).unwrap());
    }
    let source = SourceRows::whole(source.as_raw(), width, height);""",
        ),
    ],
)

patch(
    "crates/engine/src/edge_fringe/gpu.rs",
    [
        (
            'include_str!("../shaders/edge_fringe.wgsl").into()',
            live("edge_fringe") + ".into()",
        ),
        (
            "            let mut input = 0;",
            """            let points: Vec<_> = POINTS
                .filter(|&(x,y)| (ox0..ox1).contains(&x) && (oy0..oy1).contains(&y)).collect();
            let trace = (!points.is_empty()).then(|| device.create_buffer(&wgpu::BufferDescriptor {
                label: Some("trace"),
                size: points.len() as u64 * 16 * 4,
                usage: wgpu::BufferUsages::MAP_READ | wgpu::BufferUsages::COPY_DST,
                mapped_at_creation: false,
            }));
            let mut stages = 0;
            let mut record = |encoder: &mut wgpu::CommandEncoder, input: usize| {
                if let Some(t) = &trace {
                    for (index, &(x,y)) in points.iter().enumerate() {
                        encoder.copy_buffer_to_buffer(&buffers[input],
                            (((y-top)*in_w+x-left)*16) as u64, t, ((stages*points.len()+index)*16) as u64, 16);
                    }
                    stages += 1;
                }
            };
            let mut input = 0;""".replace("POINTS", points),
        ),
        (
            "                for &(pipeline, group, beyond, writes) in &passes {",
            """                if trace.is_some() {
                    drop(pass);
                    record(&mut encoder, input);
                    pass = encoder.begin_compute_pass(&Default::default());
                }
                for &(pipeline, group, beyond, writes) in &passes {""",
        ),
        (
            "                        input = 1 - input;",
            """                        input = 1 - input;
                        if trace.is_some() {
                            drop(pass);
                            record(&mut encoder, input);
                            pass = encoder.begin_compute_pass(&Default::default());
                        }""",
        ),
        (
            """                let (sender, done) = std::sync::mpsc::channel();
                queue.on_submitted_work_done""",
            """                if let Some(t) = &trace {
                    crate::warp_gpu::map(device, t, |bytes| {
                        let rgb: &[f32] = bytemuck::cast_slice(bytes);
                        for (index, &(x,y)) in points.iter().enumerate() {
                            for k in 0..stages {
                                let i = 4*(k*points.len()+index);
                                eprintln!("TRACE {x} {y} {k} {:?}", &rgb[i..i+3]);
                            }
                        }
                    })?;
                }
                let (sender, done) = std::sync::mpsc::channel();
                queue.on_submitted_work_done""",
        ),
    ],
)

patch(
    "crates/gpu/src/gpu_processing.rs",
    [
        (
            'include_str!("shaders/color_noise.wgsl"),',
            "&" + live("color_noise") + ",",
        ),
        (
            "        let Some(stream) = self.stream.as_mut() else {",
            """    for (x,y) in POINTS {
        if (tile.x..tile.x+tile.width).contains(&(x as u32)) && (tile.y..tile.y+tile.height).contains(&(y as u32)) {
            let i = (y - tile.y as usize) * stride + (x - tile.x as usize) * 16;
            let rgb: Vec<_> = rows[i..i+12].chunks_exact(4).map(|v| f32::from_ne_bytes(v.try_into().unwrap())).collect();
            eprintln!("TRACE {x} {y} out {rgb:?}");
        }
    }
        let Some(stream) = self.stream.as_mut() else {""".replace("POINTS", points),
        ),
        (
            '        let shader_module = create_shader(device, "Image Processing Shader", shader_source)?;',
            "        let study = "
            + live("shader")
            + """;
        let shader_source = if shader_source == include_str!("shaders/shader.wgsl") { study.as_str() } else { shader_source };
        let shader_module = create_shader(device, "Image Processing Shader", shader_source)?;""",
        ),
    ],
)
