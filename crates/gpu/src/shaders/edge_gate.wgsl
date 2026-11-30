// The gate of tone version 25's side level (shader.wgsl `edge_v25_side`,
// crate module `edge_gate`): per block of the input, whether no pixel the
// side level of a pixel in it reads lies near the sensor's clip. There the
// side level cannot come in, and the main pass skips its sixteen samples.

struct Params {
    // Block side (pixels).
    block: u32,
    // Blocks either side a pixel's outer ring reaches.
    reach: u32,
    blocks_x: u32,
    blocks_y: u32,
    // Linear luminance at or below which a block's reach counts as closed.
    threshold: f32,
    _pad0: u32,
    _pad1: u32,
    _pad2: u32,
}

@group(0) @binding(0) var source: texture_2d<f32>;
@group(0) @binding(1) var destination: texture_storage_2d<r32float, write>;
@group(0) @binding(2) var<uniform> params: Params;

// The luminance the side level reads (shader.wgsl `edge_v25_log` before its
// log: negative channels floored).
fn luminance(c: vec3<f32>) -> f32 {
    return dot(max(c, vec3<f32>(0.0)), vec3<f32>(0.2126, 0.7152, 0.0722));
}

// The brightest luminance of each block of the input.
@compute @workgroup_size(8, 8, 1)
fn reduce_blocks(@builtin(global_invocation_id) id: vec3<u32>) {
    if (id.x >= params.blocks_x || id.y >= params.blocks_y) { return; }
    let dims = textureDimensions(source);
    let start = id.xy * params.block;
    let end = min(start + vec2<u32>(params.block), dims);
    var light = 0.0;
    for (var y = start.y; y < end.y; y = y + 1u) {
        for (var x = start.x; x < end.x; x = x + 1u) {
            light = max(light, luminance(textureLoad(source, vec2<u32>(x, y), 0).rgb));
        }
    }
    textureStore(destination, id.xy, vec4<f32>(light, 0.0, 0.0, 0.0));
}

// The brightest block within `reach` blocks along the rows.
@compute @workgroup_size(8, 8, 1)
fn dilate_horizontal(@builtin(global_invocation_id) id: vec3<u32>) {
    if (id.x >= params.blocks_x || id.y >= params.blocks_y) { return; }
    let lo = max(i32(id.x) - i32(params.reach), 0);
    let hi = min(i32(id.x) + i32(params.reach), i32(params.blocks_x) - 1);
    var light = 0.0;
    for (var x = lo; x <= hi; x = x + 1) {
        light = max(light, textureLoad(source, vec2<i32>(x, i32(id.y)), 0).r);
    }
    textureStore(destination, id.xy, vec4<f32>(light, 0.0, 0.0, 0.0));
}

// Along the columns, then the gate: 1 where the brightest block within
// reach stays at or below the threshold (closed), else 0 (open; also an
// unwritten or placeholder texture's zero).
@compute @workgroup_size(8, 8, 1)
fn dilate_vertical(@builtin(global_invocation_id) id: vec3<u32>) {
    if (id.x >= params.blocks_x || id.y >= params.blocks_y) { return; }
    let lo = max(i32(id.y) - i32(params.reach), 0);
    let hi = min(i32(id.y) + i32(params.reach), i32(params.blocks_y) - 1);
    var light = 0.0;
    for (var y = lo; y <= hi; y = y + 1) {
        light = max(light, textureLoad(source, vec2<i32>(i32(id.x), y), 0).r);
    }
    textureStore(destination, id.xy, vec4<f32>(select(0.0, 1.0, light <= params.threshold), 0.0, 0.0, 0.0));
}
