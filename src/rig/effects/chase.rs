//! `chase` — `n_heads` bright heads with a `tail` falloff, moving over a
//! dim `background`, coloured from the palette.

use super::{EffectInput, Palette, ParamDesc, Params, Rgb, StripEffect, pixel_pos, scale_rgb};

const PARAMS: [ParamDesc; 5] = [
    ParamDesc {
        key: "n_heads",
        label: "Heads",
        min: 1.0,
        max: 8.0,
        default: 3.0,
        unit: "",
        ..ParamDesc::BASE
    },
    ParamDesc {
        key: "tail",
        label: "Tail",
        min: 0.0,
        max: 1.0,
        default: 0.6,
        unit: "",
        ..ParamDesc::BASE
    },
    ParamDesc {
        key: "speed",
        label: "Speed",
        min: -100.0,
        max: 100.0,
        default: 10.0,
        unit: "px/s",
        ..ParamDesc::BASE
    },
    ParamDesc {
        key: "background",
        label: "Background",
        min: 0.0,
        max: 1.0,
        default: 0.05,
        unit: "",
        ..ParamDesc::BASE
    },
    ParamDesc {
        key: "sync_bpm",
        label: "Sync to BPM",
        min: 0.0,
        max: 1.0,
        default: 0.0,
        unit: "bool",
        ..ParamDesc::BASE
    },
];

/// Shortest distance between two positions on a strip of length `n`
/// pixels, wrapping at the ends (a strip is treated as a closed loop for
/// chase-head falloff purposes, avoiding a visible seam).
fn circular_dist(a: f32, b: f32, n: f32) -> f32 {
    let n = n.max(1.0);
    let d = (a - b).abs().rem_euclid(n);
    d.min(n - d)
}

pub struct Chase;

impl StripEffect for Chase {
    fn id(&self) -> &'static str {
        "chase"
    }

    fn name(&self) -> &'static str {
        "Chase"
    }

    fn description(&self) -> &'static str {
        "Bright heads chasing down the strip over a dim background."
    }

    fn params(&self) -> &'static [ParamDesc] {
        &PARAMS
    }

    fn render(&self, input: &EffectInput, params: &Params, palette: &Palette, out: &mut [Rgb]) {
        let n_heads = params.get(&PARAMS[0]).round().max(1.0) as usize;
        let tail = params.get(&PARAMS[1]);
        let speed = params.get(&PARAMS[2]);
        let background = params.get(&PARAMS[3]);
        let sync_bpm = params.get(&PARAMS[4]) > 0.5;

        let n = out.len();
        let n_f = (n as f32).max(1.0);

        let travel = if sync_bpm {
            // 011-T0.5 — the clock's beat count, never `t_secs × bpm`.
            let beats = super::shared::phase::beats(input);
            speed * beats
        } else {
            speed * input.t_secs
        };

        let head_spacing = n_f / n_heads as f32;
        let tail_px = (tail * head_spacing).max(0.5);

        for (i, px) in out.iter_mut().enumerate() {
            let mut intensity: f32 = background;
            for h in 0..n_heads {
                let head_pos = (travel + h as f32 * head_spacing).rem_euclid(n_f);
                let dist = circular_dist(i as f32, head_pos, n_f);
                let falloff = (1.0 - dist / tail_px).max(0.0);
                intensity = intensity.max(falloff);
            }
            let base = palette.sample(pixel_pos(i, n));
            *px = scale_rgb(base, intensity.clamp(0.0, 1.0));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashMap;

    fn input(t: f32) -> EffectInput<'static> {
        EffectInput {
            t_secs: t,
            beat_phase: 0.0,
            bar_phase: 0.0,
            bpm: 120.0,
            audio: None,
            seed: 1,
            ..crate::rig::effects::EffectInput::STILL
        }
    }

    #[test]
    fn renders_without_panicking_at_various_lengths() {
        let map = HashMap::new();
        let p = Params(&map);
        let pal = super::super::palettes::find("spectrum").unwrap();
        for &n in &[1usize, 60, 1000] {
            let mut out = vec![Rgb::default(); n];
            Chase.render(&input(1.0), &p, pal, &mut out);
            assert_eq!(out.len(), n);
            assert!(out.iter().any(|&c| c != Rgb(0, 0, 0)));
        }
    }

    #[test]
    fn deterministic() {
        let map = HashMap::new();
        let p = Params(&map);
        let pal = super::super::palettes::find("spectrum").unwrap();
        let mut a = vec![Rgb::default(); 60];
        let mut b = vec![Rgb::default(); 60];
        Chase.render(&input(4.2), &p, pal, &mut a);
        Chase.render(&input(4.2), &p, pal, &mut b);
        assert_eq!(a, b);
    }

    #[test]
    fn moves_over_time() {
        let map = HashMap::new();
        let p = Params(&map);
        let pal = super::super::palettes::find("spectrum").unwrap();
        let mut a = vec![Rgb::default(); 60];
        let mut b = vec![Rgb::default(); 60];
        Chase.render(&input(0.0), &p, pal, &mut a);
        Chase.render(&input(1.0), &p, pal, &mut b);
        assert_ne!(a, b);
    }

    #[test]
    fn param_ranges_sane() {
        for p in Chase.params() {
            assert!(p.min <= p.default && p.default <= p.max);
        }
    }
}
