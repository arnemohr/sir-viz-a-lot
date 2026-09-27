// @pattern amber_swirl "Amber swirl"
// @description A centred spiral turning one way forever, black to amber. GPU port of the CPU strip pattern.
// @param speed "Speed" 0 2 0.1 cyc/s
// @param sync "Sync" 0 4 0 choices="Free|1 bar|2 bars|4 bars|8 bars"
// @param arms "Arms" 1 8 2
// @param twist "Twist" -6 6 2 turns
// @param edge "Edge softness" 0.02 1 0.5
// @param brightness "Brightness" 0 1 1
// @param distort "Distortion" 0 0.5 0
// @palette amber
//
// Same field as src/rig/effects/amber_swirl.rs (stage space only — a canvas
// layer is one shared field). Time enters only through `phase()` unless
// distort > 0, so the frame at t = 0 and t = 1 (speed 1) is identical.

fn pattern(p: PatternIn) -> vec4<f32> {
    let speed = param(0u);
    let sync = param(1u);
    let arms = max(round(param(2u)), 1.0);
    let twist = param(3u);
    let edge = param(4u);
    let brightness = clamp(param(5u), 0.0, 1.0);
    let distort = param(6u);

    let ph = phase(speed, sync);
    let pr = polar(p.uv);
    var r = pr.x;
    if (distort > 0.0) {
        r = r + distort * fbm3(vec3<f32>(p.uv * 3.0, rmap.time * 0.05), 2u, rmap.seed);
    }
    let arg = arms * pr.y + twist * TAU * r - TAU * ph;
    let v = soft_edge(0.5 + 0.5 * cos(arg), edge);
    return vec4<f32>(palette(v).rgb * brightness, 1.0);
}
