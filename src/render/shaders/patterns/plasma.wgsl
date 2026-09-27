// @pattern plasma "Plasma"
// @description Classic sum-of-sines plasma, slow and liquid.
// @param speed "Speed" 0 2 0.3
// @param scale "Scale" 1 30 12
// @param warp "Warp" 0 1 0.5
// @param brightness "Brightness" 0 1 1
// @palette magenta_gold
//
// Four sine fields — two axis waves, one diagonal, one radial around a
// wandering centre — averaged to −1..1. `warp` bends the coordinates with a
// slow sine field so the interference never settles into a visible grid.

fn pattern(p: PatternIn) -> vec4<f32> {
    let t = rmap.time * param(0u);
    let f = param(1u);
    let warp = param(2u);
    let brightness = clamp(param(3u), 0.0, 1.0);

    // A slow sine warp (no noise: plasma stays the cheap built-in).
    let w = warp * 0.12 * vec2<f32>(
        sin(p.uv.y * 3.1 + t * 0.6 + f32(rmap.seed & 255u)),
        cos(p.uv.x * 2.7 - t * 0.4),
    );
    let uv = p.uv + w;
    let c = 0.25 * vec2<f32>(cos(t * 0.37), sin(t * 0.29));
    var v = sin(uv.x * f + t);
    v = v + sin(uv.y * f * 0.8 - t * 1.3);
    v = v + sin((uv.x + uv.y) * f * 0.6 + t * 0.7);
    v = v + sin(length(uv - c) * f * 1.5 - t);
    let x = 0.5 + 0.125 * v;
    return vec4<f32>(palette(x).rgb * brightness, 1.0);
}
