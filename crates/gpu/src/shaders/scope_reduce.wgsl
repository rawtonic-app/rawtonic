// RG partial sums and blue terms, rounded once each on the CPU as in Tables.
// Adding just two f32 values prevents reassociation across the three channels.
@group(0) @binding(0) var frame: texture_2d<f32>;
@group(0) @binding(1) var<storage, read> terms: array<f32>;
@group(0) @binding(2) var<storage, read_write> bins: array<atomic<u32>>;
struct Options { mode: u32, step: u32 }
@group(0) @binding(3) var<uniform> options: Options;

var<workgroup> hist: array<atomic<u32>, 1025>;

fn plot(plane: u32, col: u32, value: u32, weight: u32) {
    let n = select(weight, 1u, value == 0u || value == 255u);
    if n != 0u {
        atomicAdd(&bins[1025u + plane * 65536u + (255u - value) * 256u + col], n);
    }
}

@compute @workgroup_size(256)
fn reduce(@builtin(workgroup_id) group: vec3u, @builtin(local_invocation_index) i: u32) {
    let size = textureDimensions(frame);
    // One group covers a 256 by 16 strip. Every lane reaches the barrier.
    let x = group.x * 256u + i;
    let first = group.y * 16u;
    if x < size.x {
        for (var y = first; y < min(first + 16u, size.y); y++) {
            let p = vec4u(round(textureLoad(frame, vec2u(x,y), 0) * 255.0));
            let v = terms[p.r * 256u + p.g] + terms[65536u + p.b];
            // Rust f32::round rounds half up for these nonnegative values.
            let l = min(255u, u32(v) + u32(fract(v) >= 0.5));
            atomicAdd(&hist[p.r], 1u);
            atomicAdd(&hist[256u + p.g], 1u);
            atomicAdd(&hist[512u + p.b], 1u);
            atomicAdd(&hist[768u + l], 1u);
            atomicOr(&hist[1024], p.a);
            let w = select(0u, options.step, y % options.step == 0u);
            let col = x * 256u / size.x;
            switch options.mode {
                case 1u: { plot(0u, col, l, w); }
                case 2u: {
                    let c = x * 82u / size.x;
                    plot(0u, c, p.r, w);
                    plot(0u, c + 87u, p.g, w);
                    plot(0u, c + 174u, p.b, w);
                }
                case 3u: {
                    plot(0u, col, p.r, w);
                    plot(1u, col, p.g, w);
                    plot(2u, col, p.b, w);
                }
                default: {}
            }
        }
    }
    workgroupBarrier();
    for (var j = i; j < 1024u; j += 256u) {
        let n = atomicLoad(&hist[j]);
        if n != 0u { atomicAdd(&bins[j], n); }
    }
    if i == 0u { atomicOr(&bins[1024], atomicLoad(&hist[1024])); }
}
