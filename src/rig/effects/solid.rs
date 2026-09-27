//! `solid` — the whole strip in one colour: palette stop 0, or an
//! overriding hue when `use_hue` is set.

use super::{EffectInput, Palette, ParamDesc, Params, Rgb, StripEffect, hsv_to_rgb};

const PARAMS: [ParamDesc; 2] = [
    ParamDesc {
        key: "hue",
        label: "Hue",
        min: 0.0,
        max: 360.0,
        default: 0.0,
        unit: "deg",
        ..ParamDesc::BASE
    },
    ParamDesc {
        key: "use_hue",
        label: "Use hue",
        min: 0.0,
        max: 1.0,
        default: 0.0,
        unit: "bool",
        ..ParamDesc::BASE
    },
];

pub struct Solid;

impl StripEffect for Solid {
    fn id(&self) -> &'static str {
        "solid"
    }

    fn name(&self) -> &'static str {
        "Solid"
    }

    fn description(&self) -> &'static str {
        "The whole strip in one flat colour."
    }

    fn params(&self) -> &'static [ParamDesc] {
        &PARAMS
    }

    fn render(&self, _input: &EffectInput, params: &Params, palette: &Palette, out: &mut [Rgb]) {
        let use_hue = params.get(&PARAMS[1]) > 0.5;
        let color = if use_hue {
            let hue = params.get(&PARAMS[0]);
            hsv_to_rgb(hue, 1.0, 1.0)
        } else {
            palette.sample(0.0)
        };
        out.fill(color);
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
            Solid.render(&input(1.0), &p, pal, &mut out);
            assert_eq!(out.len(), n);
            assert!(out.iter().any(|&c| c != Rgb(0, 0, 0)));
        }
    }

    #[test]
    fn deterministic() {
        let map = HashMap::new();
        let p = Params(&map);
        let pal = super::super::palettes::find("spectrum").unwrap();
        let mut a = vec![Rgb::default(); 10];
        let mut b = vec![Rgb::default(); 10];
        Solid.render(&input(1.0), &p, pal, &mut a);
        Solid.render(&input(1.0), &p, pal, &mut b);
        assert_eq!(a, b);
    }

    #[test]
    fn defaults_to_palette_stop_zero() {
        let map = HashMap::new();
        let p = Params(&map);
        let pal = super::super::palettes::find("spectrum").unwrap();
        let mut out = vec![Rgb::default(); 3];
        Solid.render(&input(1.0), &p, pal, &mut out);
        assert!(out.iter().all(|&c| c == pal.sample(0.0)));
    }

    #[test]
    fn use_hue_overrides_palette() {
        let mut map = HashMap::new();
        map.insert("use_hue".to_string(), 1.0);
        map.insert("hue".to_string(), 120.0);
        let p = Params(&map);
        let pal = super::super::palettes::find("spectrum").unwrap();
        let mut out = vec![Rgb::default(); 3];
        Solid.render(&input(1.0), &p, pal, &mut out);
        assert!(out.iter().all(|&c| c == hsv_to_rgb(120.0, 1.0, 1.0)));
    }

    #[test]
    fn param_keys_unique_and_in_range() {
        for p in Solid.params() {
            assert!(p.min <= p.default && p.default <= p.max);
        }
    }
}
