// @pattern palette_orbit "Palette orbit"
// @description The palette wrapped around the centre and turning — a hue wheel that never seams.
// @param speed "Speed" 0 1 0.05 cyc/s
// @param sync "Sync" 0 4 0 choices="Free|1 bar|2 bars|4 bars|8 bars"
// @param spin "Spin" 0 4 1
// @param rings "Rings" 0 4 1
// @param brightness "Brightness" 0 1 1
// @palette spectrum
//
// Uses the *wrapping* palette lookup (`palette_wrap`, the CPU
// `Palette::sample`): the palette's end joins its start, so pick a palette
// whose ends match (spectrum does). `spin` is rounded to whole turns so the
// angle term has no seam at θ = ±π; the loop phase moves the whole wheel,
// so t = 0 and t = 1 (speed 1) are the same frame.

fn pattern(p: PatternIn) -> vec4<f32> {
    let ph = phase(param(0u), param(1u));
    let spin = round(param(2u));
    let rings = param(3u);
    let brightness = clamp(param(4u), 0.0, 1.0);

    let pr = polar(p.uv);
    let x = spin * pr.y / TAU + rings * pr.x - ph;
    return vec4<f32>(palette_wrap(x).rgb * brightness, 1.0);
}
