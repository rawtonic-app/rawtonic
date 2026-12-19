// Exact box/area downsample of a source texture to the anchor proxy's
// fixed long edge (`tone_proxy.rs`), as `area_downsample_cpu` does. Writes
// f32 to a buffer: the caller rounds to f16 on the CPU as every input
// upload does (a storage texture's own f16 conversion rounds differently on
// some GPUs and moved the darkest anchor by 0.005 L*).

struct Params {
    src_width: u32,
    src_height: u32,
    dst_width: u32,
    dst_height: u32,
}

@group(0) @binding(0) var src_tex: texture_2d<f32>;
@group(0) @binding(1) var<storage, read_write> dst: array<vec4<f32>>;
@group(0) @binding(2) var<uniform> params: Params;

@compute @workgroup_size(16, 16)
fn main(@builtin(global_invocation_id) id: vec3<u32>) {
    if (id.x >= params.dst_width || id.y >= params.dst_height) {
        return;
    }
    let sx0 = f32(id.x) * f32(params.src_width) / f32(params.dst_width);
    let sx1 = f32(id.x + 1u) * f32(params.src_width) / f32(params.dst_width);
    let sy0 = f32(id.y) * f32(params.src_height) / f32(params.dst_height);
    let sy1 = f32(id.y + 1u) * f32(params.src_height) / f32(params.dst_height);

    let ix0 = u32(floor(sx0));
    let ix1 = min(u32(ceil(sx1)), params.src_width);
    let iy0 = u32(floor(sy0));
    let iy1 = min(u32(ceil(sy1)), params.src_height);

    var acc = vec4<f32>(0.0);
    var wsum = 0.0;
    for (var y = iy0; y < iy1; y = y + 1u) {
        let wy = min(f32(y + 1u), sy1) - max(f32(y), sy0);
        for (var x = ix0; x < ix1; x = x + 1u) {
            let wx = min(f32(x + 1u), sx1) - max(f32(x), sx0);
            let w = wx * wy;
            let px = textureLoad(src_tex, vec2<i32>(i32(x), i32(y)), 0);
            acc += px * w;
            wsum += w;
        }
    }
    let avg = select(vec4<f32>(0.0, 0.0, 0.0, 1.0), acc / wsum, wsum > 0.0);
    dst[id.y * params.dst_width + id.x] = avg;
}
