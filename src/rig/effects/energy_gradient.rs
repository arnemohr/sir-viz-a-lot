//! `energy_gradient` — audio-reactive VU-meter-style fill: length and
//! brightness follow the selected audio band (or overall `level`), with a
//! gentle idle LFO sweep when there's no audio or the signal is below
//! `gate`.
//!
//! This effect is state-free by construction: it does not (and cannot)
//! smooth the incoming band value itself across frames — there is nowhere
//! to keep that state between `render` calls. The caller is expected to
//! pass an already-smoothed `AudioBands` (the modulator/audio system's
//! one-pole low-pass, per `crate::modulators::audio`); this effect only
//! applies a `gamma` response curve on top of whatever it's given.

use super::{
    AudioBands, EffectInput, Palette, ParamDesc, Params, Rgb, StripEffect, pixel_pos, scale_rgb,
};

const PARAMS: [ParamDesc; 5] = [
    ParamDesc {
        key: "gamma",
        label: "Gamma",
        min: 0.1,
        max: 4.0,
        default: 1.6,
        unit: "",
        ..ParamDesc::BASE
    },
    ParamDesc {
        key: "band",
        label: "Band",
        min: 0.0,
        max: 3.0,
        default: 0.0,
        unit: "", // 0=level, 1=low, 2=mid, 3=high
        ..ParamDesc::BASE
    },
    ParamDesc {
        key: "gate",
        label: "Gate",
        min: 0.0,
        max: 1.0,
        default: 0.05,
        unit: "",
        ..ParamDesc::BASE
    },
    ParamDesc {
        key: "idle_level",
        label: "Idle level",
        min: 0.0,
        max: 1.0,
        default: 0.15,
        unit: "",
        ..ParamDesc::BASE
    },
    ParamDesc {
        key: "idle_speed",
        label: "Idle speed",
        min: 0.0,
        max: 2.0,
        default: 0.1,
        unit: "Hz",
        ..ParamDesc::BASE
    },
];

fn selected_band(bands: &AudioBands, band: f32) -> f32 {
    match band.round() as i32 {
        1 => bands.low,
        2 => bands.mid,
        3 => bands.high,
        _ => bands.level,
    }
}

pub struct EnergyGradient;

impl StripEffect for EnergyGradient {
    fn id(&self) -> &'static str {
        "energy_gradient"
    }

    fn name(&self) -> &'static str {
        "Energy Gradient"
    }

    fn description(&self) -> &'static str {
        "Audio-reactive VU meter; idles with a gentle sweep when silent."
    }

    fn params(&self) -> &'static [ParamDesc] {
        &PARAMS
    }

    fn render(&self, input: &EffectInput, params: &Params, palette: &Palette, out: &mut [Rgb]) {
        let gamma = params.get(&PARAMS[0]).max(0.01);
        let band = params.get(&PARAMS[1]);
        let gate = params.get(&PARAMS[2]);
        let idle_level = params.get(&PARAMS[3]);
        let idle_speed = params.get(&PARAMS[4]);

        let n = out.len();
        let raw = input
            .audio
            .map(|bands| selected_band(bands, band).clamp(0.0, 1.0));

        match raw {
            Some(v) if v >= gate => {
                let fill = v.powf(gamma);
                let lit_count = (fill * n as f32).round().clamp(0.0, n as f32) as usize;
                for (i, px) in out.iter_mut().enumerate() {
                    let pos = pixel_pos(i, n);
                    let brightness = if i < lit_count { fill.max(0.05) } else { 0.02 };
                    *px = scale_rgb(palette.sample(pos), brightness);
                }
            }
            _ => {
                // No audio provider, or the signal is below the gate:
                // idle sweep. `0.6 + 0.4*sin` keeps the level strictly
                // positive (range `[0.2*idle_level, idle_level]`) so the
                // strip never goes fully black while idling.
                let idle_phase = (input.t_secs * idle_speed).rem_euclid(1.0);
                let level = idle_level * (0.6 + 0.4 * (idle_phase * std::f32::consts::TAU).sin());
                for (i, px) in out.iter_mut().enumerate() {
                    let pos = pixel_pos(i, n);
                    *px = scale_rgb(palette.sample(pos), level);
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashMap;

    fn input(t: f32, audio: Option<&AudioBands>) -> EffectInput<'_> {
        EffectInput {
            t_secs: t,
            beat_phase: 0.0,
            bar_phase: 0.0,
            bpm: 120.0,
            audio,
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
            EnergyGradient.render(&input(1.0, None), &p, pal, &mut out);
            assert_eq!(out.len(), n);
            assert!(out.iter().any(|&c| c != Rgb(0, 0, 0)));
        }
    }

    #[test]
    fn deterministic() {
        let map = HashMap::new();
        let p = Params(&map);
        let pal = super::super::palettes::find("spectrum").unwrap();
        let bands = AudioBands {
            low: 0.3,
            mid: 0.4,
            high: 0.5,
            level: 0.6,
            ..Default::default()
        };
        let mut a = vec![Rgb::default(); 60];
        let mut b = vec![Rgb::default(); 60];
        EnergyGradient.render(&input(2.0, Some(&bands)), &p, pal, &mut a);
        EnergyGradient.render(&input(2.0, Some(&bands)), &p, pal, &mut b);
        assert_eq!(a, b);
    }

    #[test]
    fn no_audio_is_idle_sweep_and_nonblack() {
        let map = HashMap::new();
        let p = Params(&map);
        let pal = super::super::palettes::find("spectrum").unwrap();
        for t in [0.0_f32, 1.0, 3.7, 9.3] {
            let mut out = vec![Rgb::default(); 30];
            EnergyGradient.render(&input(t, None), &p, pal, &mut out);
            assert!(
                out.iter().any(|&c| c != Rgb(0, 0, 0)),
                "idle sweep went fully black at t={t}"
            );
        }
    }

    #[test]
    fn higher_level_lights_more_pixels() {
        let map = HashMap::new();
        let p = Params(&map);
        let pal = super::super::palettes::find("spectrum").unwrap();

        let loud = AudioBands {
            low: 1.0,
            mid: 1.0,
            high: 1.0,
            level: 1.0,
            ..Default::default()
        };
        let quiet = AudioBands {
            low: 0.2,
            mid: 0.2,
            high: 0.2,
            level: 0.2,
            ..Default::default()
        };

        let mut out_loud = vec![Rgb::default(); 60];
        let mut out_quiet = vec![Rgb::default(); 60];
        EnergyGradient.render(&input(0.0, Some(&loud)), &p, pal, &mut out_loud);
        EnergyGradient.render(&input(0.0, Some(&quiet)), &p, pal, &mut out_quiet);

        let luminance: fn(&[Rgb]) -> u32 = |px| {
            px.iter()
                .map(|c| c.0 as u32 + c.1 as u32 + c.2 as u32)
                .sum()
        };
        assert!(
            luminance(&out_loud) > luminance(&out_quiet),
            "expected level=1.0 to light more/brighter pixels than level=0.2"
        );
    }

    #[test]
    fn below_gate_falls_back_to_idle() {
        let mut map = HashMap::new();
        map.insert("gate".to_string(), 0.5);
        let p = Params(&map);
        let pal = super::super::palettes::find("spectrum").unwrap();
        let quiet = AudioBands {
            low: 0.1,
            mid: 0.1,
            high: 0.1,
            level: 0.1,
            ..Default::default()
        };
        let mut with_gate = vec![Rgb::default(); 30];
        let mut idle = vec![Rgb::default(); 30];
        EnergyGradient.render(&input(0.0, Some(&quiet)), &p, pal, &mut with_gate);
        EnergyGradient.render(&input(0.0, None), &p, pal, &mut idle);
        assert_eq!(
            with_gate, idle,
            "below-gate audio should match the idle sweep"
        );
    }

    #[test]
    fn param_ranges_sane() {
        for p in EnergyGradient.params() {
            assert!(p.min <= p.default && p.default <= p.max);
        }
    }
}
