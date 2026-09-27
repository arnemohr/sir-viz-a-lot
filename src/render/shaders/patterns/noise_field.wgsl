// @pattern noise_field "Noise field"
// @description Endless drifting fbm clouds — never repeats, no loop point.
// @param scale "Scale" 0.5 8 2.5
// @param evolve "Evolve" 0 1 0.08 /s
// @param drift "Drift" 0 0.5 0.03 /s
// @param octaves "Detail" 1 6 3
// @param contrast "Contrast" 0.5 3 1.6
// @param brightness "Brightness" 0 1 1
// @palette ocean
//
// 3D noise sliced along time: `evolve` moves the slice (the shapes morph),
// `drift` slides the field sideways. Both read `rmap.time` directly, so the
// look never loops — that is the point of this one.

fn pattern(p: PatternIn) -> vec4<f32> {
    let scale = param(0u);
    let evolve = param(1u);
    let drift = param(2u);
    let octaves = u32(round(param(3u)));
    let contrast = param(4u);
    let brightness = clamp(param(5u), 0.0, 1.0);

    let q = vec3<f32>(p.uv * scale + vec2<f32>(rmap.time * drift, 0.0), rmap.time * evolve);
    let n = fbm3(q, octaves, rmap.seed);
    let v = clamp(0.5 + 0.5 * n * contrast, 0.0, 1.0);
    return vec4<f32>(palette(v).rgb * brightness, 1.0);
}
