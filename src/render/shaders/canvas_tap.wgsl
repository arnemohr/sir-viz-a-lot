// 008-T1.3/T1.11 — canvas-tap reduce chain + master-tone pass (spec 008 GPU
// half, `src/render/canvas_tap.rs`).
//
// Downsamples the shared post-warp, pre-gamma canvas (`warp_rt`, full
// projector resolution) to the fixed 192x108 LED-tap thumbnail
// (`CanvasTap::WIDTH/HEIGHT`) as a *chain* of full-screen quads, each one
// reducing by ~2x (T1.11). The single-pass N x N variant this replaced ran
// 49-64 dependent `textureSampleLevel` calls on only ~20 k fragments and was
// latency-bound at ~1 ms; every pass here does exactly four compile-time
// taps, and every pass but the last has enough fragments in flight to hide
// the texture latency. See `plan_chain` in `canvas_tap.rs`.
//
// Two entry points, two pipelines, one bind-group layout:
//
//   * `fs_reduce` — intermediate steps. Writes linear `Rgba16Float`: no sRGB
//     re-encode between steps (that would quantise twice and shift the
//     averages), and no tone (the tone curve is not distributive over an
//     average, so it must run exactly once, at the end).
//   * `fs_final`  — the last step into the sRGB-matched tap texture. Applies
//     the master tone curve and forces alpha 1.
//
// ## The four taps, and why they never bleed
//
// `u.off.xy` is *half* the spacing between the four bilinear taps, in the
// destination's UV units (source and destination UV are the same normalised
// space — every pass maps the whole texture onto the whole target). The CPU
// side sets it to `0.25 / dst_dim` when the reduction ratio R = src/dst is
// >= 2, and to 0 otherwise (R < 2 degenerates to a single bilinear tap:
// four identical fetches, which the compiler collapses).
//
// At `off = 0.25 / dst`, the taps sit at source-pixel offsets `R/4` and
// `3R/4` inside the destination texel's R-pixel footprint. For R = 2 they
// land exactly on source texel centres (an exact 2x2 box); for R = 4 exactly
// between them (an exact 4x4 box). In between they stay inside the footprint
// to within half a texel, which is what keeps a hard colour edge that is
// aligned to the destination grid from bleeding into its neighbour — the
// property `tests/golden/canvas_tap.png` pins (crisp quadrant boundaries,
// crisp band, and a 1-px checker that averages to exactly linear 0.5).
//
// The tone maths below is copied verbatim from `gamma.wgsl:45-49` (the
// render-authoritative master gamma pass) — do not let the two drift. This
// is a second, independent instance of the same formula sampling a
// different render target at a different resolution.
//
// Bind group layout (shared by both pipelines):
//   @binding(0)  texture_2d<f32>              — source (warp_rt view, or the
//                                               previous step's intermediate)
//   @binding(1)  sampler                      — filtering (bilinear) sampler
//   @binding(2)  uniform<TapUniforms>          — tone + tap offset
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
    // Same top-left-origin convention as gamma.wgsl / feedback_blit.wgsl:
    // clip space's +y is up, texture space's +y is down, so the formula
    // below cancels the two and the mapping target-row -> source-row is the
    // identity. That is what makes the reduce chain safe to stack: each
    // step is orientation-preserving, so N steps still land upright.
    o.uv = vec2<f32>(p.x * 0.5 + 0.5, 0.5 - p.y * 0.5);
    return o;
}

@group(0) @binding(0) var t_src: texture_2d<f32>;
@group(0) @binding(1) var s_src: sampler;

// 32-byte uniform: tone (gamma, brightness, contrast, _) + off (half the
// tap spacing in UV, x and y; the last two lanes are padding). Layout
// pinned by `ToneParams::uniform_bytes` in canvas_tap.rs.
struct TapUniforms {
    tone: vec4<f32>,
    off: vec4<f32>,
}
@group(0) @binding(2) var<uniform> u: TapUniforms;

// Four bilinear taps at uv +/- off, averaged. Unconditional and unrolled —
// no runtime loop bound, which is exactly what made the previous
// single-pass version un-schedulable.
fn box4(uv: vec2<f32>, off: vec2<f32>) -> vec3<f32> {
    let a = textureSampleLevel(t_src, s_src, uv + vec2<f32>(-off.x, -off.y), 0.0).rgb;
    let b = textureSampleLevel(t_src, s_src, uv + vec2<f32>(off.x, -off.y), 0.0).rgb;
    let c = textureSampleLevel(t_src, s_src, uv + vec2<f32>(-off.x, off.y), 0.0).rgb;
    let d = textureSampleLevel(t_src, s_src, uv + vec2<f32>(off.x, off.y), 0.0).rgb;
    return (a + b + c + d) * 0.25;
}

/// Intermediate reduce step — linear in, linear out, no tone.
@fragment
fn fs_reduce(in: VsOut) -> @location(0) vec4<f32> {
    return vec4<f32>(box4(in.uv, u.off.xy), 1.0);
}

/// Final step into the tap texture: reduce, then the master tone curve.
@fragment
fn fs_final(in: VsOut) -> @location(0) vec4<f32> {
    let c = box4(in.uv, u.off.xy);

    // --- gamma.wgsl:45-49, verbatim (master tone) -------------------------
    let g = max(u.tone.x, 0.01);
    let bri = u.tone.y;
    let con = u.tone.z;
    let rgb = pow(max(c, vec3<f32>(0.0)), vec3<f32>(1.0 / g));
    let toned = rgb * con + vec3<f32>(bri);
    // --- end gamma.wgsl:45-49 ----------------------------------------------

    return vec4<f32>(toned, 1.0);
}
