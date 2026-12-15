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

// At 1x all four output spaces fit inside radius 127. The clamp
// separates the two additions, including near a half-code boundary.
fn vector_coord(plane: u32, p: vec4u, sign: f32) -> u32 {
    let base = plane * 65792u;
    let delta = terms[base + p.r * 256u + p.g] + terms[base + 65536u + p.b];
    let v = 128.0 + sign * clamp(delta, -127.0, 127.0);
    return u32(v) + u32(fract(v) >= 0.5);
}

fn plot_vector(plane: u32, p: vec4u, weight: u32) {
    let bin = vector_coord(2u, p, -1.0) * 256u + vector_coord(1u, p, 1.0);
    let base = 1025u + plane * 65536u;
    if weight != 0u { atomicAdd(&bins[base + bin], weight); }
    if (p.a & 252u) != 0u {
        let rim = u32(terms[197376u + bin]);
        if rim < 72u { atomicAdd(&bins[base + 65536u + rim], 1u); }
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
                case 4u: { plot_vector(0u, p, w); }
                case 3u, 5u: {
                    plot(0u, col, p.r, w);
                    plot(1u, col, p.g, w);
                    plot(2u, col, p.b, w);
                    if options.mode == 5u {
                        plot(3u, col, l, w);
                        let c = x * 82u / size.x;
                        plot(4u, c, p.r, w);
                        plot(4u, c + 87u, p.g, w);
                        plot(4u, c + 174u, p.b, w);
                        plot_vector(5u, p, w);
                    }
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
