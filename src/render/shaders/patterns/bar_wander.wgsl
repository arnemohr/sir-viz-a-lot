// @pattern bar_wander "Wandering bar"
// @description A soft vertical bar sweeping left to right forever, wrapping round, with an optional loopable sway.
// @param speed "Speed" 0 2 0.1 cyc/s
// @param sync "Sync" 0 4 0 choices="Free|1 bar|2 bars|4 bars|8 bars"
// @param width "Width" 0.005 0.5 0.1
// @param softness "Edge softness" 0 0.3 0.08
// @param wander "Wander" 0 0.1 0.02
// @param brightness "Brightness" 0 1 1
// @palette amber
//
// `p.pos.x` is the canvas position, 0 at the left edge, 1 at the right.
// One phase period moves the bar exactly one canvas width, so it leaves on
// the right and re-enters on the left with no jump (the distance below is
// measured around the wrap). `wander` sways the bar around its sweep using
// `circle_noise` keyed on the same phase, so the loop stays seamless: the
// frame at phase 0 equals the frame at phase 1. Keep `wander` small (≤ 0.1)
// or the sway can outrun the sweep and the bar briefly moves right-to-left.
// Pixels outside `width/2 + softness` are exactly 0, i.e. true black.

fn pattern(p: PatternIn) -> vec4<f32> {
    let speed = param(0u);
    let sync = param(1u);
    let half_w = 0.5 * param(2u);
    let soft = max(param(3u), 0.0);
    let wander = param(4u);
    let brightness = clamp(param(5u), 0.0, 1.0);

    let ph = phase(speed, sync);
    let centre = rem_euclid(ph + wander * circle_noise(ph, 1.5, rmap.seed), 1.0);

    // Horizontal distance from the bar centre, taken around the wrap so the
    // bar is whole while it crosses the right/left edge.
    let d = abs(rem_euclid(p.pos.x - centre + 0.5, 1.0) - 0.5);

    var v = 0.0;
    if (d <= half_w) {
        v = 1.0;
    } else if (soft > 0.0 && d < half_w + soft) {
        v = 1.0 - smoothstep01(half_w, half_w + soft, d);
    }
    return vec4<f32>(palette(v).rgb * brightness, 1.0);
}
