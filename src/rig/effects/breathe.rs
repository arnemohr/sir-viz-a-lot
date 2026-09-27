//! `breathe` — whole-strip brightness follows a smooth curve (sine,
//! triangle, or exp), one colour drawn from the palette at `hue_drift`.

use super::{EffectInput, Palette, ParamDesc, Params, Rgb, StripEffect, scale_rgb};

const SHAPE_SINE: f32 = 0.0;
const SHAPE_TRIANGLE: f32 = 1.0;
const SHAPE_EXP: f32 = 2.0;

const PARAMS: [ParamDesc; 4] = [
    ParamDesc {
        key: "beats",
        label: "Beats",
        min: 0.5,
        max: 16.0,
        default: 4.0,
        unit: "beats",
        ..ParamDesc::BASE
    },
    ParamDesc {
        key: "shape",
        label: "Shape",
        min: SHAPE_SINE,
        max: SHAPE_EXP,
        default: SHAPE_SINE,
        unit: "",
        ..ParamDesc::BASE
    },
    ParamDesc {
        key: "hue_drift",
        label: "Hue drift",
        min: 0.0,
        max: 360.0,
        default: 0.0,
        unit: "deg",
        ..ParamDesc::BASE
    },
    ParamDesc {
        key: "min_level",
        label: "Min level",
        min: 0.0,
        max: 1.0,
        default: 0.05,
        unit: "",
        ..ParamDesc::BASE
    },
];

/// Rising-then-falling envelope in `0..1` for `phase` in `0..1`:
/// - sine: `0` at phase 0, `1` at phase 0.5 (a raised cosine, not a plain
///   sine, so the two phases are actually distinguishable — see the
///   `sine_zero_at_phase_zero_peak_at_half` test).
/// - triangle: linear ramp up then down.
/// - exp: triangle cubed, for a snappier attack/release.
fn envelope(shape: f32, phase: f32) -> f32 {
    let triangle = if phase < 0.5 {
        phase * 2.0
    } else {
        2.0 - phase * 2.0
    };
    if shape < (SHAPE_SINE + SHAPE_TRIANGLE) / 2.0 {
        0.5 - 0.5 * (phase * std::f32::consts::TAU).cos()
    } else if shape < (SHAPE_TRIANGLE + SHAPE_EXP) / 2.0 {
        triangle
    } else {
        triangle.powf(3.0)
    }
}

pub struct Breathe;

impl StripEffect for Breathe {
    fn id(&self) -> &'static str {
        "breathe"
    }

    fn name(&self) -> &'static str {
        "Breathe"
    }

    fn description(&self) -> &'static str {
        "The whole strip's brightness rises and falls in a smooth cycle."
    }

    fn params(&self) -> &'static [ParamDesc] {
        &PARAMS
    }

    fn render(&self, input: &EffectInput, params: &Params, palette: &Palette, out: &mut [Rgb]) {
        let beats = params.get(&PARAMS[0]);
        let shape = params.get(&PARAMS[1]);
        let hue_drift = params.get(&PARAMS[2]);
        let min_level = params.get(&PARAMS[3]);

        // 011-T0.5 — one breath per `beats` beats of the clock's grid.
        let period_beats = beats.max(0.05) as f64;
        let phase = (super::shared::phase::beats_f64(input) / period_beats).rem_euclid(1.0) as f32;
        let level = min_level + (1.0 - min_level) * envelope(shape, phase);

        let color = palette.sample(hue_drift / 360.0);
        out.fill(scale_rgb(color, level));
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
            Breathe.render(&input(1.0), &p, pal, &mut out);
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
        Breathe.render(&input(1.7), &p, pal, &mut a);
        Breathe.render(&input(1.7), &p, pal, &mut b);
        assert_eq!(a, b);
    }

    #[test]
    fn sine_brightness_at_phase_zero_less_than_phase_half() {
        // beats=1 at bpm=120 -> period = 0.5 s. t=0.0 -> phase 0;
        // t=0.25 -> phase 0.5.
        let mut map = HashMap::new();
        map.insert("beats".to_string(), 1.0);
        map.insert("shape".to_string(), SHAPE_SINE);
        map.insert("min_level".to_string(), 0.0);
        let p = Params(&map);
        let pal = super::super::palettes::find("spectrum").unwrap();

        let mut at_zero = vec![Rgb::default(); 1];
        let mut at_half = vec![Rgb::default(); 1];
        Breathe.render(&input(0.0), &p, pal, &mut at_zero);
        Breathe.render(&input(0.25), &p, pal, &mut at_half);

        let sum = |c: Rgb| c.0 as u32 + c.1 as u32 + c.2 as u32;
        assert!(
            sum(at_zero[0]) < sum(at_half[0]),
            "expected brightness at phase 0 < phase 0.5, got {:?} vs {:?}",
            at_zero[0],
            at_half[0]
        );
    }

    #[test]
    fn param_ranges_sane() {
        for p in Breathe.params() {
            assert!(p.min <= p.default && p.default <= p.max);
        }
    }
}
