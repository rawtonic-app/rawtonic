struct Transform {
    rect: vec4<f32>,
    clip: vec4<f32>,
    window: vec2<f32>,
    image_size: vec2<f32>,
    texture_size: vec2<f32>,
    pixelated: f32,
    // Clockwise image rotation about the rect's centre, radians.
    rotation: f32,
    bg_primary: vec4<f32>,
    bg_secondary: vec4<f32>,
    // Mask overlay: colour (rgb) and opacity (a); mode.x 0 none, 1 colour, 2 grayscale.
    overlay_color: vec4<f32>,
    overlay_mode: vec4<f32>,
    region: vec4<f32>,
    // Screen area that may show the image; zero width means rect only.
    box_rect: vec4<f32>,
    // Before/after: x enabled, y screen divider, z 1 for top/bottom.
    // Before occupies the left or top side; both use the same photo UV.
    // w > 0: side by side, the before pane left of the divider (y) shows the
    // whole before placed like the after, moved left by w screen pixels.
    split: vec4<f32>,
    // The part of the region's texture that is rendered (x, y, w, h in the
    // texture's pixels): its pan margin follows the visible part.
    region_shown: vec4<f32>,
    // The frame moved to a newer perspective (moved_frame.rs): from a
    // position on screen to the photograph before its perspective, and from
    // there to the frame. moved.x: on; moved.y: outside the photograph 0
    // what the frame shows, 1 its edge pixels, 2 its colour at moved.zw,
    // 3 black.
    to_photo: mat3x3<f32>,
    to_frame: mat3x3<f32>,
    moved: vec4<f32>,
};

@group(0) @binding(0) var<uniform> transform: Transform;
@group(0) @binding(1) var tex: texture_2d<f32>;
@group(0) @binding(2) var samp: sampler;
// The active mask layer at the image's size (1×1 and unused without an overlay).
@group(0) @binding(3) var overlay_tex: texture_2d<f32>;
@group(0) @binding(4) var backdrop: texture_2d<f32>;
// The split view's unedited render at its own resolution, covering the same
// photograph rect as `tex` (1×1 and unused without a split).
@group(1) @binding(0) var before_tex: texture_2d<f32>;

// The monitor's display transform (monitor_transform.rs): `levels` maps an
// encoded colour to a grey level per channel, `curve` (one row) the level
// to the monitor's value. enabled 0: values pass through unchanged.
struct Monitor {
    enabled: f32,
    size: f32,
    curve_size: f32,
    _pad: f32,
};
@group(2) @binding(0) var<uniform> monitor: Monitor;
@group(2) @binding(1) var monitor_levels: texture_3d<f32>;
@group(2) @binding(2) var monitor_curve: texture_2d<f32>;
@group(2) @binding(3) var monitor_samp: sampler;

struct VertexOutput {
    @builtin(position) pos: vec4<f32>,
    @location(0) uv: vec2<f32>,
    @location(1) screen: vec2<f32>,
};

@vertex
fn vs_main(@builtin(vertex_index) id: u32) -> VertexOutput {
    let uvs = array<vec2<f32>, 4>(
        vec2<f32>(0.0, 0.0), vec2<f32>(1.0, 0.0),
        vec2<f32>(0.0, 1.0), vec2<f32>(1.0, 1.0)
    );
    let pos = uvs[id];

    let uv_x = transform.clip.x + pos.x * transform.clip.z;
    let uv_y = transform.clip.y + pos.y * transform.clip.w;

    let half_pixel_x = 0.5;
    let half_pixel_y = 0.5;
    let outset_x = (pos.x * 2.0 - 1.0) * half_pixel_x;
    let outset_y = (pos.y * 2.0 - 1.0) * half_pixel_y;

    let screen_x = uv_x + outset_x;
    let screen_y = uv_y + outset_y;

    let ndc_x = (screen_x / transform.window.x) * 2.0 - 1.0;
    let ndc_y = 1.0 - (screen_y / transform.window.y) * 2.0;

    var out: VertexOutput;
    out.pos = vec4<f32>(ndc_x, ndc_y, 0.0, 1.0);

    out.uv = vec2<f32>(
        (uv_x - transform.rect.x) / transform.rect.z,
        (uv_y - transform.rect.y) / transform.rect.w
    );
    out.screen = vec2<f32>(uv_x, uv_y);

    return out;
}

// The overlay is blended in display-encoded values, as the webview composited
// the earlier PNG overlay over the image: colour at coverage × opacity, or the
// mask itself as an opaque grayscale image.
fn with_overlay(color: vec4<f32>, uv: vec2<f32>) -> vec4<f32> {
    let mode = transform.overlay_mode.x;
    if (mode < 0.5) {
        return color;
    }
    let size = transform.image_size;
    var overlay_uv = clamp(uv, vec2<f32>(0.5) / size, vec2<f32>(1.0) - vec2<f32>(0.5) / size);
    if (transform.pixelated > 0.5) {
        overlay_uv = (floor(uv * size) + vec2<f32>(0.5)) / size;
    }
    let coverage = textureSampleLevel(overlay_tex, samp, overlay_uv, 0.0).r;
    if (mode > 1.5) {
        return vec4<f32>(coverage, coverage, coverage, 1.0);
    }
    let amount = coverage * transform.overlay_color.a;
    return vec4<f32>(mix(color.rgb, transform.overlay_color.rgb, amount), color.a);
}

// Crop editing: the image turns about the rect's centre (as the webview's
// rotate() did) and is clipped to its unrotated box.
fn crop_edit_uv(screen: vec2<f32>) -> vec2<f32> {
    let b = transform.box_rect;
    if (screen.x < b.x || screen.y < b.y || screen.x > b.x + b.z || screen.y > b.y + b.w) {
        return vec2<f32>(-1.0);
    }
    let half_size = transform.rect.zw * 0.5;
    let d = screen - (transform.rect.xy + half_size);
    let c = cos(transform.rotation);
    let s = sin(transform.rotation);
    let local = vec2<f32>(d.x * c + d.y * s, -d.x * s + d.y * c);
    return (local + half_size) / transform.rect.zw;
}

// The unedited render; it fills its texture, so uv maps onto it directly.
fn sample_before(uv: vec2<f32>, screen: vec2<f32>) -> vec4<f32> {
    let size = vec2<f32>(textureDimensions(before_tex));
    var before_uv = clamp(uv, vec2<f32>(0.5) / size, vec2<f32>(1.0) - vec2<f32>(0.5) / size);
    if (transform.pixelated <= 0.5 && shown_at_own_size(size)) {
        before_uv = clamp(own_size_texel(screen) / size, vec2<f32>(0.5) / size, vec2<f32>(1.0) - vec2<f32>(0.5) / size);
    }
    if (transform.pixelated > 0.5) {
        before_uv = (floor(clamp(uv, vec2<f32>(0.0), vec2<f32>(1.0)) * size) + vec2<f32>(0.5)) / size;
        before_uv = min(before_uv, vec2<f32>(1.0) - vec2<f32>(0.5) / size);
    }
    return textureSampleLevel(before_tex, samp, before_uv, 0.0);
}

// A frame of `size` texels fills the image's rect at one texel per device
// pixel (within a pixel), unrotated and not crop-edited.
fn shown_at_own_size(size: vec2<f32>) -> bool {
    return all(abs(transform.rect.zw - size) < vec2<f32>(1.0))
        && transform.box_rect.z <= 0.0
        && transform.rotation == 0.0;
}

// The texel under device pixel `screen` of a frame shown at its own size:
// whole texels, as an export at this size has them. Bilinear reads at a
// placement between device pixels (a fit view starting at x = 105.1)
// blended each pixel with its neighbour, 0.9 of film grain's strength and
// fine detail.
fn own_size_texel(screen: vec2<f32>) -> vec2<f32> {
    return floor(screen - round(transform.rect.xy)) + vec2<f32>(0.5);
}

// Converts a drawn colour (display-encoded, premultiplied) into the
// monitor's values, keeping its coverage.
fn to_monitor(color: vec4<f32>) -> vec4<f32> {
    if (monitor.enabled < 0.5 || color.a <= 0.0) {
        return color;
    }
    let rgb = clamp(color.rgb / color.a, vec3<f32>(0.0), vec3<f32>(1.0));
    let n = monitor.size;
    let level = textureSampleLevel(monitor_levels, monitor_samp, (rgb * (n - 1.0) + 0.5) / n, 0.0).rgb;
    let m = monitor.curve_size;
    let at = (level * (m - 1.0) + 0.5) / m;
    let out = vec3<f32>(
        textureSampleLevel(monitor_curve, monitor_samp, vec2<f32>(at.r, 0.5), 0.0).r,
        textureSampleLevel(monitor_curve, monitor_samp, vec2<f32>(at.g, 0.5), 0.0).g,
        textureSampleLevel(monitor_curve, monitor_samp, vec2<f32>(at.b, 0.5), 0.0).b,
    );
    return vec4<f32>(out * color.a, color.a);
}

@fragment
fn fs_main(in: VertexOutput) -> @location(0) vec4<f32> {
    return to_monitor(shade(in));
}

fn shade(in: VertexOutput) -> vec4<f32> {
    var uv = in.uv;
    var screen = in.screen;
    if (transform.box_rect.z > 0.0) {
        uv = crop_edit_uv(in.screen);
    }
    // Side by side: left of the divider is the before pane, placed like the
    // after pane; the after never reaches into it at a zoom. While the
    // before is on its way (on a computer that first compiles its shader:
    // seconds) the pane shows the edited frame in the before's place
    // rather than staying empty (G76/COLD4).
    if (transform.split.w > 0.0 && in.screen.x < transform.split.y) {
        screen = vec2<f32>(in.screen.x + transform.split.w, in.screen.y);
        let before_uv = (screen - transform.rect.xy) / transform.rect.zw;
        if (before_uv.x < 0.0 || before_uv.x > 1.0 || before_uv.y < 0.0 || before_uv.y > 1.0) {
            return transform.bg_secondary;
        }
        if (transform.split.x > 0.5) {
            return sample_before(before_uv, screen);
        }
        uv = before_uv;
    }
    if (uv.x < 0.0 || uv.x > 1.0 || uv.y < 0.0 || uv.y > 1.0) {
        return transform.bg_secondary;
    }
    if (transform.moved.x > 0.5) {
        let photo = transform.to_photo * vec3<f32>(uv, 1.0);
        var at = photo.xy / photo.z;
        let inside = clamp(at, vec2<f32>(0.0), vec2<f32>(1.0));
        let outside = transform.moved.y > 1.5 && any(at != inside);
        if (outside && transform.moved.y > 2.5) {
            return vec4<f32>(0.0, 0.0, 0.0, 1.0);
        }
        at = select(at, inside, transform.moved.y > 0.5);
        let frame = transform.to_frame * vec3<f32>(at, 1.0);
        uv = select(frame.xy / frame.z, transform.moved.zw, outside);
    }
    let split_axis = select(screen.x, screen.y, transform.split.z > 0.5);
    if (transform.split.x > 0.5 && transform.split.w <= 0.0 && split_axis < transform.split.y) {
        return sample_before(uv, screen);
    }

    // A native zoom keeps just the visible pixels and a pan margin.
    // Sample the last matching whole view beyond it until the pan settles.
    if (transform.region.z > 0.5) {
        var pixel = uv * transform.image_size;
        if (transform.pixelated > 0.5) {
            pixel = floor(pixel) + vec2<f32>(0.5);
        } else if (shown_at_own_size(transform.image_size)) {
            pixel = own_size_texel(screen);
        }
        let local = pixel - transform.region.xy;
        let shown = transform.region_shown;
        if (any(local < shown.xy) || any(local >= shown.xy + shown.zw)) {
            if (transform.region.w < 0.5) {
                return transform.bg_secondary;
            }
            return with_overlay(textureSampleLevel(backdrop, samp, uv, 0.0), uv);
        }
        return with_overlay(textureSampleLevel(tex, samp, local / transform.texture_size, 0.0), uv);
    }
    let adjusted_uv = uv * (transform.image_size / transform.texture_size);
    let half_texel = vec2<f32>(0.5, 0.5) / transform.texture_size;

    let min_uv = half_texel;
    let max_uv = (transform.image_size / transform.texture_size) - half_texel;

    if (transform.pixelated > 0.5) {
        let texel_coords = floor(adjusted_uv * transform.texture_size);
        let nearest_uv = (texel_coords + vec2<f32>(0.5, 0.5)) / transform.texture_size;

        let clamped_nearest = clamp(nearest_uv, min_uv, max_uv);
        return with_overlay(textureSample(tex, samp, clamped_nearest), uv);
    } else if (shown_at_own_size(transform.image_size)) {
        let clamped_uv = clamp(own_size_texel(screen) / transform.texture_size, min_uv, max_uv);
        return with_overlay(textureSample(tex, samp, clamped_uv), uv);
    } else {
        let clamped_uv = clamp(adjusted_uv, min_uv, max_uv);
        return with_overlay(textureSample(tex, samp, clamped_uv), uv);
    }
}
