//! `booth_aurora` — 010-T1.1, the port of WLED's `mode_booth_aurora`
//! (`$W/wled00/FX.cpp:7895-7960`, header comment + effect + its `@` string).
//!
//! The quiet hour: the one booth effect that is **beat-agnostic and works in
//! silence**, so it carries the between-tracks, breakdown and late-night
//! moments on generative movement alone. Three slow interfering sine fields
//! drift across each row with a per-row phase offset, so the light seems to
//! flow vertically across the booth — a soft warm aurora, heavily blurred,
//! warm palette, no beats and no FFT dependency. Audio is optional and off
//! by default: at `audio_lift = 0` the field runs identically with no music
//! at all.
//!
//! Field, per pixel of row `r` (`x` = `shared::row_x`, visual `0..1`):
//! ```text
//! a1  = 3x + 0.07·t·drift + 0.9r
//! a2  = 5x − 0.05·t·drift + 1.53r
//! a3  = 2(x + 0.37) + 0.11·t·drift
//! n   = 0.5 + 0.5·(sin a1 + sin a2 + sin a3)/3            (0..1)
//! bri = (1 − depth) + depth · smootherstep(n)
//! rgb = nscale8(palette.sample(palPhase + 0.22n + 0.08r), bri · overall)
//! ```
//! then `blur1d(row, 44)` per row and `black_floor_rgb(c, 24, 10, 3)` per
//! pixel. `palPhase = t / palette_period_s` plus a ±0.04 noise wander, so
//! the colour drift never feels clocked over hours.
//!
//! **Dropped from the C++** (spec 010 §B): the ~25 Hz frame cap
//! (`SEGENV.step`, an ESP32 CPU saving — rmap ticks at 60 Hz and the cost is
//! trivial), the "WLED palette" check (the fixture's palette *is* that
//! choice now), `perlin8(now >> 9)` (→ `shared::noise3` on `t/0.512`; a slow
//! non-metronomic wander where only smoothness matters) and the hard-coded
//! `BF_ROWS` table (→ `shared::rows_or_single`, so the effect works on any
//! fixture and degrades to one row without geometry).
//!
//! **CPU vs GPU** (spec 010 §C): Aurora is the only booth child that is
//! **stateless**, so it stays a [`StripEffect`] rather than a `StepEffect` —
//! a WGSL twin can follow later. It is kept on the CPU for now because the
//! directors must call it in-process, and a canvas layer sampled through
//! `CanvasSample` would lose row identity (a 34-px row reads ~17 tap pixels
//! at 192×108) and add a frame of latency.

use super::shared::{black_floor_rgb, blur1d, nscale8, smootherstep};
use crate::rig::effects::shared::{noise3, row_x, rows_or_single};
use crate::rig::effects::{EffectInput, Palette, ParamDesc, Params, Rgb, StripEffect};

/// Ranges and defaults are WLED's, run through its `mapf` at the `@`
/// string's slider defaults (`sx=90, ix=170, c1=40, c2=120, c3=0`):
///
/// | key | C++ | default |
/// |---|---|---|
/// | `drift` | `mapf(speed, 0, 255, 0.30, 1.8)` | `sx=90` → 0.8294 |
/// | `brightness` | `intensity / 255` | `ix=170` → 0.6667 |
/// | `palette_period_s` | `mapf(custom1, 0, 255, 60000, 15000)` ms | `c1=40` → 52.94 s |
/// | `depth` | `mapf(custom2, 0, 255, 0.20, 0.85)` | `c2=120` → 0.5059 |
/// | `audio_lift` | `custom3 / 31` (`custom3` is `0..31`) | `c3=0` → 0.0 |
///
/// `palette_period_s` is the one inversion: WLED's slider is a *speed* that
/// maps to a shorter period, rmap names the period itself, so the range
/// reads 15–60 s low-to-high instead of 60000–15000 ms.
const PARAMS: [ParamDesc; 5] = [
    ParamDesc {
        key: "drift",
        label: "Drift",
        min: 0.30,
        max: 1.8,
        default: 0.829_411_8,
        unit: "×",
        ..ParamDesc::BASE
    },
    ParamDesc {
        key: "brightness",
        label: "Brightness",
        min: 0.0,
        max: 1.0,
        default: 0.666_666_7,
        unit: "",
        ..ParamDesc::BASE
    },
    ParamDesc {
        key: "palette_period_s",
        label: "Palette period",
        min: 15.0,
        max: 60.0,
        default: 52.941_18,
        unit: "s",
        ..ParamDesc::BASE
    },
    ParamDesc {
        key: "depth",
        label: "Depth",
        min: 0.20,
        max: 0.85,
        default: 0.505_882_4,
        unit: "",
        ..ParamDesc::BASE
    },
    ParamDesc {
        key: "audio_lift",
        label: "Audio lift",
        min: 0.0,
        max: 1.0,
        default: 0.0,
        unit: "",
        ..ParamDesc::BASE
    },
];

pub struct BoothAurora;

impl StripEffect for BoothAurora {
    fn id(&self) -> &'static str {
        "booth_aurora"
    }

    fn name(&self) -> &'static str {
        "Booth Aurora"
    }

    fn description(&self) -> &'static str {
        "Slow warm plasma across the rows — beat-agnostic, works in silence."
    }

    fn params(&self) -> &'static [ParamDesc] {
        &PARAMS
    }

    fn default_palette(&self) -> Option<&'static str> {
        Some("booth_festival")
    }

    fn render(&self, input: &EffectInput, params: &Params, palette: &Palette, out: &mut [Rgb]) {
        let drift = params.get(&PARAMS[0]);
        let bright = params.get(&PARAMS[1]);
        let palette_period_s = params.get(&PARAMS[2]);
        let depth = params.get(&PARAMS[3]);
        let audio_lift = params.get(&PARAMS[4]);

        let t = input.t_secs;
        // `audio_lift = 0` must be bit-identical with and without audio, so
        // the level is only ever a multiplier — never a branch.
        let level = input.audio.map_or(0.0, |a| a.level).clamp(0.0, 1.0);
        let overall = (bright * (1.0 + audio_lift * level * 0.6)).min(1.0);
        // WLED: `0.08 · (perlin8(now >> 9)/255 − 0.5)`, i.e. ±0.04 around
        // the metronomic phase. `now >> 9` is ~`t/0.512` s; `noise3` returns
        // −1..1, so half of it is the same ±0.5 swing.
        let wander = 0.08 * 0.5 * noise3([t / 0.512, 0.0, 0.0], input.seed);
        let pal_phase = t / palette_period_s + wander;
        let floor_n = 1.0 - depth;

        let n = out.len();
        for (r, row) in rows_or_single(input, n).iter().enumerate() {
            let end = (row.start + row.len).min(n);
            if row.start >= end {
                continue;
            }
            let row_p = r as f32 * 0.9; // vertical flow offset between rows
            for i in 0..(end - row.start) {
                let x = row_x(i, row);
                let a1 = x * 3.0 + t * 0.07 * drift + row_p;
                let a2 = x * 5.0 - t * 0.05 * drift + row_p * 1.7;
                let a3 = (x + 0.37) * 2.0 + t * 0.11 * drift;
                let v = (a1.sin() + a2.sin() + a3.sin()) / 3.0; // −1..1
                let nv = 0.5 + 0.5 * v; // 0..1
                let bri_n = floor_n + (1.0 - floor_n) * smootherstep(nv);
                // The fixture palette replaces `bf_color`'s festival/WLED
                // branch; `sample` wraps, as `ColorFromPalette` does.
                let c = palette.sample(pal_phase + 0.22 * nv + 0.08 * r as f32);
                let s = ((bri_n * overall).clamp(0.0, 1.0) * 255.0) as u8;
                out[row.start + i] = nscale8(c, s);
            }
            blur1d(&mut out[row.start..end], 44); // soft, continuous aurora
        }
        for px in out.iter_mut() {
            *px = black_floor_rgb(*px, 24, 10, 3);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::rig::effects::shared::RowView;
    use crate::rig::effects::{AudioBands, palettes};
    use std::collections::HashMap;

    /// The booth's three physical rows (150 centre, 88 bottom, 34 top).
    const BOOTH: [RowView; 3] = [
        RowView {
            start: 0,
            len: 150,
            reversed: false,
        },
        RowView {
            start: 150,
            len: 88,
            reversed: false,
        },
        RowView {
            start: 238,
            len: 34,
            reversed: false,
        },
    ];
    const BOOTH_N: usize = 272;

    fn festival() -> &'static Palette {
        palettes::find("booth_festival").unwrap()
    }

    fn render(input: &EffectInput, p: &[(&str, f32)], n: usize) -> Vec<Rgb> {
        let map: HashMap<String, f32> = p.iter().map(|(k, v)| (k.to_string(), *v)).collect();
        let mut out = vec![Rgb::default(); n];
        BoothAurora.render(input, &Params::new(&map), festival(), &mut out);
        out
    }

    fn booth_input(t: f32) -> EffectInput<'static> {
        EffectInput {
            t_secs: t,
            rows: &BOOTH,
            ..EffectInput::STILL
        }
    }

    #[test]
    fn deterministic() {
        let i = booth_input(37.5);
        assert_eq!(render(&i, &[], BOOTH_N), render(&i, &[], BOOTH_N));
    }

    #[test]
    fn any_length_never_panics() {
        for n in [0, 1, 60, 1000] {
            // No geometry: degrades to one row spanning everything.
            assert_eq!(render(&EffectInput::STILL, &[], n).len(), n);
            // Rows of the wrong total length degrade the same way.
            assert_eq!(render(&booth_input(11.0), &[], n).len(), n);
        }
    }

    /// The point of the per-row phase offset: three rows of one fixture are
    /// three different slices of the field, not one row copied down.
    #[test]
    fn rows_are_not_copies_of_each_other() {
        let out = render(&booth_input(9.25), &[], BOOTH_N);
        let slice = |r: &RowView| out[r.start..r.start + 34].to_vec();
        for (a, b) in [(0, 1), (0, 2), (1, 2)] {
            assert_ne!(
                slice(&BOOTH[a]),
                slice(&BOOTH[b]),
                "row {a} and row {b} render identically"
            );
        }
    }

    /// Heavily blurred slow plasma: no single-pixel spikes anywhere, which
    /// is what lets a voile cover read it as a continuous glow.
    #[test]
    fn rows_are_continuous() {
        for t in [0.0, 4.5, 31.0, 120.0, 600.0] {
            let out = render(&booth_input(t), &[], BOOTH_N);
            for row in &BOOTH {
                for i in row.start + 1..row.start + row.len {
                    let (a, b) = (out[i - 1], out[i]);
                    let d = [a.0.abs_diff(b.0), a.1.abs_diff(b.1), a.2.abs_diff(b.2)];
                    assert!(
                        d.iter().all(|&x| x <= 24),
                        "spike {d:?} at pixel {i}, t = {t}"
                    );
                }
            }
        }
    }

    #[test]
    fn brightness_zero_is_black() {
        for t in [0.0, 17.0, 250.0] {
            let out = render(&booth_input(t), &[("brightness", 0.0)], BOOTH_N);
            assert!(out.iter().all(|c| *c == Rgb(0, 0, 0)), "t = {t}");
        }
    }

    /// Aesthetic rule 1: the light layer stays warm. `booth_festival`'s one
    /// cool entry is the purple whisper (index 14, `(150, 55, 175)`), and it
    /// must stay a *whisper*. Measured over 2000 frames spanning several
    /// palette periods: blue exceeds red on **1.4 %** of pixels and never by
    /// more than a factor **1.21** — the entry's own 175/150 = 1.17 plus the
    /// rounding `blur1d` adds. Both are pinned with a little headroom; a
    /// change that lets the purple spread, or lets anything *else* turn
    /// blue, moves these numbers a long way, not a little.
    #[test]
    fn warm_only_on_booth_festival() {
        let (mut cool, mut total) = (0usize, 0usize);
        for k in 0..2000 {
            let out = render(&booth_input(k as f32 * 0.37), &[], BOOTH_N);
            for c in &out {
                total += 1;
                assert!(
                    c.2 as f32 <= 1.25 * c.0 as f32 + 1.0,
                    "blue ran away from red at {c:?}"
                );
                if c.2 > c.0 {
                    cool += 1;
                }
            }
        }
        let share = cool as f32 / total as f32;
        assert!(share < 0.03, "purple whisper is not confined: {share}");
    }

    #[test]
    fn audio_lift_zero_ignores_audio() {
        let loud = AudioBands {
            level: 1.0,
            ..AudioBands::default()
        };
        let with = EffectInput {
            audio: Some(&loud),
            ..booth_input(21.0)
        };
        assert_eq!(
            render(&booth_input(21.0), &[("audio_lift", 0.0)], BOOTH_N),
            render(&with, &[("audio_lift", 0.0)], BOOTH_N)
        );
    }

    #[test]
    fn audio_lift_brightens_with_level() {
        let loud = AudioBands {
            level: 1.0,
            ..AudioBands::default()
        };
        let with = EffectInput {
            audio: Some(&loud),
            ..booth_input(21.0)
        };
        let p = [("audio_lift", 1.0), ("brightness", 0.5)];
        let sum =
            |v: Vec<Rgb>| -> u64 { v.iter().map(|c| c.0 as u64 + c.1 as u64 + c.2 as u64).sum() };
        let silent = sum(render(&booth_input(21.0), &p, BOOTH_N));
        let lifted = sum(render(&with, &p, BOOTH_N));
        assert!(lifted > silent, "{lifted} should exceed {silent}");
    }

    #[test]
    fn registered_with_the_festival_palette() {
        let e = crate::rig::effects::find("booth_aurora").expect("registered");
        assert_eq!(e.default_palette(), Some("booth_festival"));
        assert!(!e.is_stateful(), "Aurora is stateless by design (010 §C)");
        for d in e.params() {
            assert!(d.min <= d.default && d.default <= d.max, "{}", d.key);
        }
    }
}
