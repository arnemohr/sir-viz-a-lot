// 008-T1.3 — canvas-tap box-filter + master-tone pass (spec 008 GPU half,
// `src/render/canvas_tap.rs`).
//
// Downsamples the shared post-warp, pre-gamma canvas (`warp_rt`, full
// projector resolution) to the fixed 192x108 LED-tap thumbnail
// (`CanvasTap::WIDTH/HEIGHT`) by rendering a full-screen quad into a
// 192x108 target. Each fragment box-filters an N x N grid of bilinear taps
// inside its own destination texel (N = `dims.z`, computed on the CPU side
// by `taps_for` in `canvas_tap.rs`) and then applies the project's master
// tone curve.
//
// The tone maths below is copied verbatim from `gamma.wgsl:45-49` (the
// render-authoritative master gamma pass) — do not let the two drift. This
// is a second, independent instance of the same formula sampling a
// different render target at a different resolution.
//
// Bind group layout:
//   @binding(0)  texture_2d<f32>              — source (warp_rt view)
//   @binding(1)  sampler                      — filtering (bilinear) sampler
//   @binding(2)  uniform<TapUniforms>          — tone + dims
//
// Validated at build time by build.rs (naga). If this file fails to parse
// or validate, `cargo build` fails before any binary is produced.

struct VsOut {
    @builtin(position) pos: vec4<f32>,
    @location(0) uv: vec2<f32>,
}

@vertex
fn vs_main(@builtin(vertex_index) vi: u32) -> VsOut {
    let positions = array<vec2<f32>, 6>(
        vec2<f32>(-1.0, -1.0),
        vec2<f32>(1.0, -1.0),
        vec2<f32>(-1.0, 1.0),
        vec2<f32>(-1.0, 1.0),
        vec2<f32>(1.0, -1.0),
        vec2<f32>(1.0, 1.0),
    );
    let p = positions[vi];
    var o: VsOut;
    o.pos = vec4<f32>(p, 0.0, 1.0);
    // Same top-left-origin flip as gamma.wgsl / feedback_blit.wgsl: clip
    // space's +y is up, texture space's +y is down.
    o.uv = vec2<f32>(p.x * 0.5 + 0.5, 0.5 - p.y * 0.5);
    return o;
}

@group(0) @binding(0) var t_src: texture_2d<f32>;
@group(0) @binding(1) var s_src: sampler;

// 32-byte uniform: tone (gamma, brightness, contrast, _) + dims (tap
// width, tap height, taps-per-side N, _). Layout pinned by
// `ToneParams::uniform_bytes` in canvas_tap.rs.
struct TapUniforms {
    tone: vec4<f32>,
    dims: vec4<f32>,
}
@group(0) @binding(2) var<uniform> u: TapUniforms;

@fragment
fn fs_main(in: VsOut) -> @location(0) vec4<f32> {
    let n = max(u32(u.dims.z), 1u);
    let nf = f32(n);

    // `in.uv` is already the destination texel's centre (this pass renders
    // into a 192x108 target, so the fullscreen quad's interpolated UV at
    // each fragment equals (px + 0.5) / dims). Step back to the texel's
    // top-left corner in source UV space, then walk an N x N grid of
    // (i+0.5)/N sub-positions across the texel's footprint.
    let texel_size = vec2<f32>(1.0 / u.dims.x, 1.0 / u.dims.y);
    let top_left = in.uv - 0.5 * texel_size;

    var sum = vec3<f32>(0.0, 0.0, 0.0);
    for (var j: u32 = 0u; j < n; j = j + 1u) {
        for (var i: u32 = 0u; i < n; i = i + 1u) {
            let sub = vec2<f32>((f32(i) + 0.5) / nf, (f32(j) + 0.5) / nf) * texel_size;
            let sample_uv = top_left + sub;
            sum = sum + textureSampleLevel(t_src, s_src, sample_uv, 0.0).rgb;
        }
    }
    let c = sum / (nf * nf);

    // --- gamma.wgsl:45-49, verbatim (master tone) -------------------------
    let g = max(u.tone.x, 0.01);
    let bri = u.tone.y;
    let con = u.tone.z;
    let rgb = pow(max(c, vec3<f32>(0.0)), vec3<f32>(1.0 / g));
    let toned = rgb * con + vec3<f32>(bri);
    // --- end gamma.wgsl:45-49 ----------------------------------------------

    return vec4<f32>(toned, 1.0);
}
