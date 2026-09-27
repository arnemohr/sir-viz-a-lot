// rmap pattern prelude (spec 009 D5) — prepended to every pattern file.
//
// Authors never touch bindings: a pattern is one function
//     fn pattern(p: PatternIn) -> vec4<f32>     // premultiplied RGBA, linear light
// and reads time/BPM/audio/params through `rmap` and the helpers below.
//
// The library is a line-for-line port of `src/rig/effects/shared/` (and
// `effects::hash_u32`); CPU and GPU must agree (009-T2.0/T2.1 parity tests).
// Change one, change both.
//
// Layout of PatternUniform is pinned by build.rs against
// `src/render/patterns/assemble.rs::PATTERN_UNIFORM_LAYOUT` and by a Rust
// `#[repr(C)]` mirror — 128 bytes.

struct PatternUniform {
    time: f32,
    bpm: f32,
    beat_phase: f32,
    bar_phase: f32,
    resolution: vec2<f32>,
    aspect: f32,
    bar_index: f32,
    // low, mid, high, level — the tick_rig fold; all zero when audio is off.
    audio: vec4<f32>,
    seed: u32,
    // bit 0: audio active.
    flags: u32,
    _pad0: u32,
    _pad1: u32,
    // 16 params in manifest declaration order: param i = params[i / 4][i % 4].
    params: array<vec4<f32>, 4>,
};

@group(0) @binding(0) var<uniform> rmap: PatternUniform;
@group(0) @binding(1) var rmap_palette_tex: texture_2d<f32>;
@group(0) @binding(2) var rmap_palette_samp: sampler;

struct PatternIn {
    // Centred, aspect-correct stage coordinate — the CPU `stage_uv`:
    // (0, 0) at the centre, longer axis spans −0.5..0.5, y down.
    uv: vec2<f32>,
    // Stage-normalised position 0..1, y down (the CPU `PixelPos`).
    pos: vec2<f32>,
    // Pixel coordinate (pixel centres at .5) and target resolution.
    px: vec2<f32>,
    res: vec2<f32>,
};

const PI: f32 = 3.14159265358979;
const TAU: f32 = 6.28318530717959;

// ---- uniform access ------------------------------------------------------

fn param(i: u32) -> f32 {
    return rmap.params[min(i, 15u) / 4u][min(i, 15u) % 4u];
}

fn audio_active() -> bool {
    return (rmap.flags & 1u) != 0u;
}

// ---- hash (effects::hash_u32 / unit_f32) ---------------------------------

fn hash_u32(x_in: u32) -> u32 {
    var x = x_in;
    x = x ^ (x >> 16u);
    x = x * 0x7feb352du;
    x = x ^ (x >> 15u);
    x = x * 0x846ca68bu;
    x = x ^ (x >> 16u);
    return x;
}

fn unit_f32(h: u32) -> f32 {
    return f32(h >> 8u) * (1.0 / 16777216.0);
}

fn hash01(x: u32) -> f32 {
    return unit_f32(hash_u32(x));
}

// ---- coords (shared/coords.rs) -------------------------------------------

fn stage_uv(pos: vec2<f32>, aspect: f32) -> vec2<f32> {
    let a = max(aspect, 1e-6);
    let m = max(a, 1.0);
    return vec2<f32>((pos.x - 0.5) * a / m, (pos.y - 0.5) / m);
}

// (r, theta); theta in (−π, π], measured on screen (y down).
fn polar(uv: vec2<f32>) -> vec2<f32> {
    return vec2<f32>(length(uv), atan2(uv.y, uv.x));
}

fn rem_euclid(x: f32, m: f32) -> f32 {
    return x - m * floor(x / m);
}

fn kaleido(theta: f32, n: u32) -> f32 {
    let wedge = TAU / f32(max(n, 1u));
    let t = rem_euclid(theta, wedge);
    return min(t, wedge - t);
}

fn smoothstep01(edge0: f32, edge1: f32, x: f32) -> f32 {
    let t = clamp((x - edge0) / max(edge1 - edge0, 1e-6), 0.0, 1.0);
    return t * t * (3.0 - 2.0 * t);
}

// Exactly 0 for x <= 0.5 − width/2 (true black).
fn soft_edge(x: f32, width: f32) -> f32 {
    let w = clamp(width, 1e-3, 1.0) * 0.5;
    return smoothstep01(0.5 - w, 0.5 + w, x);
}

// ---- noise (shared/noise.rs) ---------------------------------------------

// The 12 cube-edge gradients of `shared::noise::GRADS`, selected by
// arithmetic instead of a local array (an indexed `array<vec3, 12>` can be
// rebuilt per call). Index layout (h % 12): 0–3 (±1, ±1, 0),
// 4–7 (±1, 0, ±1), 8–11 (0, ±1, ±1); bit 0 flips the first non-zero axis,
// bit 1 the second.
fn grad_of_hash(h: u32) -> vec3<f32> {
    let g = h % 12u;
    let a = select(1.0, -1.0, (g & 1u) != 0u);
    let b = select(1.0, -1.0, (g & 2u) != 0u);
    // Branch-free: lo = (a, b, 0), mid = (a, 0, b), hi = (0, a, b).
    let lo = g < 4u;
    let hi = g >= 8u;
    return vec3<f32>(
        select(a, 0.0, hi),
        select(select(0.0, a, hi), b, lo),
        select(b, 0.0, lo),
    );
}

// The CPU `lattice_grad`: nested hash x ^ h(y ^ h(z ^ seed)).
fn lattice_grad(i: vec3<i32>, seed: u32) -> vec3<f32> {
    return grad_of_hash(hash_u32(bitcast<u32>(i.x) ^ hash_u32(bitcast<u32>(i.y) ^ hash_u32(bitcast<u32>(i.z) ^ seed))));
}

fn noise_fade(t: f32) -> f32 {
    return t * t * t * (t * (t * 6.0 - 15.0) + 10.0);
}

// 3D gradient noise in −1..1, endless. Same values as the CPU `noise3`
// (bit-identical hashes): the nested hash is factored so the 8 corners
// share their z and (y, z) partial hashes — 14 hashes instead of 24.
fn noise3(p: vec3<f32>, seed: u32) -> f32 {
    let fl = floor(p);
    let i = vec3<i32>(fl);
    let f = p - fl;
    let u = noise_fade(f.x);
    let v = noise_fade(f.y);
    let w = noise_fade(f.z);

    let x0 = bitcast<u32>(i.x);
    let x1 = bitcast<u32>(i.x + 1);
    let y0 = bitcast<u32>(i.y);
    let y1 = bitcast<u32>(i.y + 1);
    let hz0 = hash_u32(bitcast<u32>(i.z) ^ seed);
    let hz1 = hash_u32(bitcast<u32>(i.z + 1) ^ seed);
    let h00 = hash_u32(y0 ^ hz0);
    let h10 = hash_u32(y1 ^ hz0);
    let h01 = hash_u32(y0 ^ hz1);
    let h11 = hash_u32(y1 ^ hz1);

    let f1 = f - vec3<f32>(1.0);
    let c000 = dot(grad_of_hash(hash_u32(x0 ^ h00)), f);
    let c100 = dot(grad_of_hash(hash_u32(x1 ^ h00)), vec3<f32>(f1.x, f.y, f.z));
    let c010 = dot(grad_of_hash(hash_u32(x0 ^ h10)), vec3<f32>(f.x, f1.y, f.z));
    let c110 = dot(grad_of_hash(hash_u32(x1 ^ h10)), vec3<f32>(f1.x, f1.y, f.z));
    let c001 = dot(grad_of_hash(hash_u32(x0 ^ h01)), vec3<f32>(f.x, f.y, f1.z));
    let c101 = dot(grad_of_hash(hash_u32(x1 ^ h01)), vec3<f32>(f1.x, f.y, f1.z));
    let c011 = dot(grad_of_hash(hash_u32(x0 ^ h11)), vec3<f32>(f.x, f1.y, f1.z));
    let c111 = dot(grad_of_hash(hash_u32(x1 ^ h11)), f1);

    let x00 = mix(c000, c100, u);
    let x10 = mix(c010, c110, u);
    let x01 = mix(c001, c101, u);
    let x11 = mix(c011, c111, u);
    return clamp(mix(mix(x00, x10, v), mix(x01, x11, v), w), -1.0, 1.0);
}

// Fractal sum, octaves clamped 1..=6, octave o uses seed + o.
fn fbm3(p: vec3<f32>, octaves: u32, seed: u32) -> f32 {
    var sum = 0.0;
    var amp = 1.0;
    var norm = 0.0;
    var freq = 1.0;
    let n = clamp(octaves, 1u, 6u);
    for (var o = 0u; o < n; o = o + 1u) {
        sum = sum + amp * noise3(p * freq, seed + o);
        norm = norm + amp;
        amp = amp * 0.5;
        freq = freq * 2.0;
    }
    return sum / norm;
}

// Loopable: phase 0 and phase 1 are the same sample.
fn circle_noise(ph: f32, radius: f32, seed: u32) -> f32 {
    let a = rem_euclid(ph, 1.0) * TAU;
    return noise3(vec3<f32>(radius * cos(a), radius * sin(a), 0.0), seed);
}

// ---- phase (shared/phase.rs) ---------------------------------------------

// `sync`: 0 free, 1/2/3/4 → 1/2/4/8 bars (the CPU `Sync::from_param`).
fn sync_bars(sync: f32) -> f32 {
    let s = i32(round(sync));
    if (s <= 0) { return 0.0; }
    if (s == 1) { return 1.0; }
    if (s == 2) { return 2.0; }
    if (s == 3) { return 4.0; }
    return 8.0;
}

// Loop position in [0, 1). Free: `speed` loops per second; bar-locked
// ignores `speed`.
fn phase(speed: f32, sync: f32) -> f32 {
    let bars = sync_bars(sync);
    if (bars == 0.0) {
        return rem_euclid(rmap.time * speed, 1.0);
    }
    return rem_euclid(rmap.bar_index / bars, 1.0);
}

// ---- palette -------------------------------------------------------------

// Clamped ramp lookup (the CPU `Palette::sample_clamped`), linear light.
// Row 0 of the 256×2 texture holds sample_clamped(i / 255); t = 0 and t = 1
// land on texel centres 0 and 255 exactly.
fn palette(t: f32) -> vec4<f32> {
    let x = (clamp(t, 0.0, 1.0) * 255.0 + 0.5) / 256.0;
    return textureSampleLevel(rmap_palette_tex, rmap_palette_samp, vec2<f32>(x, 0.25), 0.0);
}

// Wrapping lookup for hue cycles (the CPU `Palette::sample`): row 1 holds
// sample(i / 256), interpolated here with a wrapping neighbour so the
// last stop blends back into the first with no seam.
fn palette_wrap(t: f32) -> vec4<f32> {
    let x = rem_euclid(t, 1.0) * 256.0;
    let i0 = u32(floor(x)) % 256u;
    let i1 = (i0 + 1u) % 256u;
    let a = textureLoad(rmap_palette_tex, vec2<u32>(i0, 1u), 0);
    let b = textureLoad(rmap_palette_tex, vec2<u32>(i1, 1u), 0);
    return mix(a, b, fract(x));
}
