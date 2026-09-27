//! `rainbow` — full-hue sweep along the strip, ignoring the fixture's
//! palette (a rainbow's whole point is not to be constrained to a
//! palette's stops).

use super::{EffectInput, Palette, ParamDesc, Params, Rgb, StripEffect, hsv_to_rgb, pixel_pos};

const PARAMS: [ParamDesc; 4] = [
    ParamDesc {
        key: "cycles",
        label: "Cycles",
        min: 0.1,
        max: 8.0,
        default: 1.0,
        unit: "x",
        ..ParamDesc::BASE
    },
    ParamDesc {
        key: "speed",
        label: "Speed",
        min: -4.0,
        max: 4.0,
        default: 0.15,
        unit: "cyc/s",
        ..ParamDesc::BASE
    },
    ParamDesc {
        key: "saturation",
        label: "Saturation",
        min: 0.0,
        max: 1.0,
        default: 1.0,
        unit: "",
        ..ParamDesc::BASE
    },
    ParamDesc {
        key: "brightness",
        label: "Brightness",
        min: 0.0,
        max: 1.0,
        default: 1.0,
        unit: "",
        ..ParamDesc::BASE
    },
];

pub struct Rainbow;

impl StripEffect for Rainbow {
    fn id(&self) -> &'static str {
        "rainbow"
    }

    fn name(&self) -> &'static str {
        "Rainbow"
    }

    fn description(&self) -> &'static str {
        "A full-hue sweep along the strip."
    }

    fn params(&self) -> &'static [ParamDesc] {
        &PARAMS
    }

    fn render(&self, input: &EffectInput, params: &Params, _palette: &Palette, out: &mut [Rgb]) {
        let cycles = params.get(&PARAMS[0]);
        let speed = params.get(&PARAMS[1]);
        let saturation = params.get(&PARAMS[2]);
        let brightness = params.get(&PARAMS[3]);

        let n = out.len();
        for (i, px) in out.iter_mut().enumerate() {
            let pos = pixel_pos(i, n);
            let hue = (pos * cycles + input.t_secs * speed) * 360.0;
            *px = hsv_to_rgb(hue, saturation, brightness);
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
            Rainbow.render(&input(1.0), &p, pal, &mut out);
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
        Rainbow.render(&input(3.3), &p, pal, &mut a);
        Rainbow.render(&input(3.3), &p, pal, &mut b);
        assert_eq!(a, b);
    }

    #[test]
    fn endpoints_differ_in_hue_at_one_cycle() {
        let mut map = HashMap::new();
        map.insert("cycles".to_string(), 1.0);
        let p = Params(&map);
        let pal = super::super::palettes::find("spectrum").unwrap();
        let n = 60;
        let mut out = vec![Rgb::default(); n];
        Rainbow.render(&input(1.0), &p, pal, &mut out);
        assert_ne!(out[0], out[n / 2]);
    }

    #[test]
    fn param_ranges_sane() {
        for p in Rainbow.params() {
            assert!(p.min <= p.default && p.default <= p.max);
        }
    }
}
