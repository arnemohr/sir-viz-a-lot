// @pattern energy_swirl "Energy swirl"
// @description A slow swirl that swells with the music's energy and breathes on an idle LFO in silence.
// @param speed "Speed" 0 1 0.08 cyc/s
// @param arms "Arms" 1 8 3
// @param twist "Twist" -6 6 1.5 turns
// @param gain "Audio gain" 0 4 1.5
// @param gate "Gate" 0 0.5 0.05
// @param push "Energy push" 0 1 0.35
// @param idle_level "Idle level" 0 1 0.5
// @param idle_speed "Idle speed" 0.01 0.5 0.05 cyc/s
// @param brightness "Brightness" 0 1 1
// @palette ember
//
// Per 004-phase-5-strip-effect-audio-decision.md: energy-following, not
// beat-firing. Audio `level` (flags bit 0 set) is gated and gained into an
// energy `e` that raises brightness, sharpens the arms and pushes the bands
// outward; below the gate — or with no audio at all — `e` crossfades to a
// slow sine LFO, so the swirl never goes dead between sets.
//
// Rotation stays on the clock (`phase(speed, 0)`): the uniform carries no
// accumulated phase, so an audio-driven *speed* would jump the swirl
// (time · Δspeed). Energy moves the field radially instead, which is
// bounded and reads as a surge.

fn pattern(p: PatternIn) -> vec4<f32> {
    let speed = param(0u);
    let arms = max(round(param(1u)), 1.0);
    let twist = param(2u);
    let gain = param(3u);
    let gate = param(4u);
    let push = param(5u);
    let idle_level = param(6u);
    let idle_speed = param(7u);
    let brightness = clamp(param(8u), 0.0, 1.0);

    let lfo = idle_level * (0.6 + 0.4 * sin(TAU * rem_euclid(rmap.time * idle_speed, 1.0)));
    var e = lfo;
    if (audio_active()) {
        let level = rmap.audio.w;
        let live = clamp(level * gain, 0.0, 1.0);
        e = mix(lfo, live, smoothstep01(gate, gate + 0.1, level));
    }

    let pr = polar(p.uv);
    let r = pr.x - push * 0.25 * e;
    let arg = arms * pr.y + twist * TAU * r - TAU * phase(speed, 0.0);
    let edge = mix(0.9, 0.35, e);
    let v = soft_edge(0.5 + 0.5 * cos(arg), edge) * (1.0 - smoothstep01(0.0, 0.75, pr.x * (1.0 - 0.4 * e)));
    let lift = mix(0.35, 1.0, e);
    return vec4<f32>(palette(v).rgb * brightness * lift, 1.0);
}
