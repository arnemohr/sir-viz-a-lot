//! `gradient` — the palette spread along the strip, optionally scrolling
//! (free-running in cycles/sec, or BPM-synced to one cycle per N bars).

use super::{EffectInput, Palette, ParamDesc, Params, Rgb, StripEffect, pixel_pos};

/// Beats per bar assumed for BPM sync. The schema has no time-signature
/// field yet, so 4/4 is the fixed assumption (matches the rest of the
/// codebase's BPM handling).
const BEATS_PER_BAR: f32 = 4.0;

const PARAMS: [ParamDesc; 5] = [
    ParamDesc {
        key: "spread",
        label: "Spread",
        min: 0.1,
        max: 8.0,
        default: 1.0,
        unit: "x",
        ..ParamDesc::BASE
    },
    ParamDesc {
        key: "scroll",
        label: "Scroll",
        min: -4.0,
        max: 4.0,
        default: 0.1,
        unit: "cyc/s",
        ..ParamDesc::BASE
    },
    ParamDesc {
        key: "offset",
        label: "Offset",
        min: 0.0,
        max: 1.0,
        default: 0.0,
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
    ParamDesc {
        key: "bars",
        label: "Bars",
        min: 1.0,
        max: 8.0,
        default: 1.0,
        unit: "bars",
        ..ParamDesc::BASE
    },
];

pub struct Gradient;

impl StripEffect for Gradient {
    fn id(&self) -> &'static str {
        "gradient"
    }

    fn name(&self) -> &'static str {
        "Gradient"
    }

    fn description(&self) -> &'static str {
        "The palette spread along the strip, scrolling free or BPM-synced."
    }

    fn params(&self) -> &'static [ParamDesc] {
        &PARAMS
    }

    fn render(&self, input: &EffectInput, params: &Params, palette: &Palette, out: &mut [Rgb]) {
        let spread = params.get(&PARAMS[0]);
        let scroll = params.get(&PARAMS[1]);
        let offset = params.get(&PARAMS[2]);
        let sync_bpm = params.get(&PARAMS[3]) > 0.5;
        let bars = params.get(&PARAMS[4]);

        let phase = if sync_bpm {
            // 011-T0.5 — cycles of `bars` bars on the clock's beat grid.
            let period_beats = (bars * BEATS_PER_BAR).max(0.05) as f64;
            (super::shared::phase::beats_f64(input) / period_beats) as f32
        } else {
            input.t_secs * scroll
        };

        let n = out.len();
        for (i, px) in out.iter_mut().enumerate() {
            let pos = pixel_pos(i, n);
            *px = palette.sample(pos * spread + phase + offset);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashMap;

    fn input(t: f32, bpm: f32) -> EffectInput<'static> {
        EffectInput {
            t_secs: t,
            beat_phase: 0.0,
            bar_phase: 0.0,
            bpm,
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
            Gradient.render(&input(1.0, 120.0), &p, pal, &mut out);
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
        Gradient.render(&input(2.5, 120.0), &p, pal, &mut a);
        Gradient.render(&input(2.5, 120.0), &p, pal, &mut b);
        assert_eq!(a, b);
    }

    #[test]
    fn bpm_sync_changes_output_vs_free_scroll() {
        let mut synced = HashMap::new();
        synced.insert("sync_bpm".to_string(), 1.0);
        synced.insert("scroll".to_string(), 0.0);
        let mut free = HashMap::new();
        free.insert("sync_bpm".to_string(), 0.0);
        free.insert("scroll".to_string(), 1.0);

        let pal = super::super::palettes::find("spectrum").unwrap();
        let mut out_synced = vec![Rgb::default(); 30];
        let mut out_free = vec![Rgb::default(); 30];
        Gradient.render(&input(1.0, 120.0), &Params(&synced), pal, &mut out_synced);
        Gradient.render(&input(1.0, 120.0), &Params(&free), pal, &mut out_free);
        assert_ne!(out_synced, out_free);
    }

    #[test]
    fn param_ranges_sane() {
        for p in Gradient.params() {
            assert!(p.min <= p.default && p.default <= p.max);
        }
    }
}
