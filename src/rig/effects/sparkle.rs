//! `sparkle` — random pixels flash and decay, palette-coloured.
//!
//! Deterministic and state-free: rather than tracking which pixels are
//! "currently sparking" across frames, each pixel looks back over the last
//! [`LOOKBACK`] time buckets (bucket width `1/speed` seconds) and finds the
//! most recent bucket that hashed below `density` for that
//! `(seed, bucket, pixel)` triple — that's when it last sparked, and its
//! brightness decays geometrically by `decay` per bucket since then.

use super::{
    EffectInput, Palette, ParamDesc, Params, Rgb, StripEffect, hash01, pixel_pos, scale_rgb,
};

/// How many time buckets back a pixel checks for its most recent spark.
/// `decay^LOOKBACK` at the default `decay` (0.85) is already under 1%, so
/// a spark older than this is visually indistinguishable from "none" —
/// bounding the lookback keeps `render` O(n * LOOKBACK) instead of O(n *
/// elapsed frames).
const LOOKBACK: i64 = 12;

const PARAMS: [ParamDesc; 4] = [
    ParamDesc {
        key: "density",
        label: "Density",
        min: 0.0,
        max: 1.0,
        default: 0.15,
        unit: "",
        ..ParamDesc::BASE
    },
    ParamDesc {
        key: "decay",
        label: "Decay",
        min: 0.0,
        max: 0.999,
        default: 0.85,
        unit: "",
        ..ParamDesc::BASE
    },
    ParamDesc {
        key: "speed",
        label: "Speed",
        min: 0.5,
        max: 30.0,
        default: 8.0,
        unit: "Hz",
        ..ParamDesc::BASE
    },
    ParamDesc {
        key: "base_glow",
        label: "Base glow",
        min: 0.0,
        max: 1.0,
        default: 0.03,
        unit: "",
        ..ParamDesc::BASE
    },
];

/// Mix `(seed, bucket, pixel)` into one hashable `u64`.
fn mix(seed: u64, bucket: i64, pixel: usize) -> u64 {
    seed ^ (bucket as u64).wrapping_mul(0x9E37_79B9_7F4A_7C15)
        ^ (pixel as u64).wrapping_mul(0xBF58_476D_1CE4_E5B9)
}

pub struct Sparkle;

impl StripEffect for Sparkle {
    fn id(&self) -> &'static str {
        "sparkle"
    }

    fn name(&self) -> &'static str {
        "Sparkle"
    }

    fn description(&self) -> &'static str {
        "Random pixels flash and decay, coloured from the palette."
    }

    fn params(&self) -> &'static [ParamDesc] {
        &PARAMS
    }

    fn render(&self, input: &EffectInput, params: &Params, palette: &Palette, out: &mut [Rgb]) {
        let density = params.get(&PARAMS[0]);
        let decay = params.get(&PARAMS[1]);
        let speed = params.get(&PARAMS[2]);
        let base_glow = params.get(&PARAMS[3]);

        let n = out.len();
        let bucket_f = input.t_secs * speed;
        let current_bucket = bucket_f.floor() as i64;
        let local_t = bucket_f - bucket_f.floor();

        for (i, px) in out.iter_mut().enumerate() {
            let mut spark_intensity = 0.0_f32;
            let mut spark_key: Option<u64> = None;
            for back in 0..LOOKBACK {
                let bucket = current_bucket - back;
                if bucket < 0 {
                    break;
                }
                let key = mix(input.seed, bucket, i);
                if hash01(key) < density {
                    let age = back as f32 + local_t;
                    spark_intensity = decay.powf(age);
                    spark_key = Some(key);
                    break;
                }
            }
            let color = match spark_key {
                Some(key) => {
                    // A second, independently-mixed hash picks where along
                    // the palette this spark's colour sits.
                    palette.sample(hash01(key.wrapping_mul(0xD6E8_FEB8_6659_FD93)))
                }
                None => palette.sample(pixel_pos(i, n)),
            };
            let brightness = base_glow + (1.0 - base_glow) * spark_intensity;
            *px = scale_rgb(color, brightness.clamp(0.0, 1.0));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashMap;

    fn input(t: f32, seed: u64) -> EffectInput<'static> {
        EffectInput {
            t_secs: t,
            beat_phase: 0.0,
            bar_phase: 0.0,
            bpm: 120.0,
            audio: None,
            seed,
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
            Sparkle.render(&input(1.0, 42), &p, pal, &mut out);
            assert_eq!(out.len(), n);
            assert!(out.iter().any(|&c| c != Rgb(0, 0, 0)));
        }
    }

    #[test]
    fn same_seed_same_output() {
        let map = HashMap::new();
        let p = Params(&map);
        let pal = super::super::palettes::find("spectrum").unwrap();
        let mut a = vec![Rgb::default(); 60];
        let mut b = vec![Rgb::default(); 60];
        Sparkle.render(&input(5.5, 7), &p, pal, &mut a);
        Sparkle.render(&input(5.5, 7), &p, pal, &mut b);
        assert_eq!(a, b);
    }

    #[test]
    fn different_seed_different_output() {
        let map = HashMap::new();
        let p = Params(&map);
        let pal = super::super::palettes::find("spectrum").unwrap();
        let mut a = vec![Rgb::default(); 60];
        let mut b = vec![Rgb::default(); 60];
        Sparkle.render(&input(5.5, 7), &p, pal, &mut a);
        Sparkle.render(&input(5.5, 99), &p, pal, &mut b);
        assert_ne!(a, b);
    }

    #[test]
    fn param_ranges_sane() {
        for p in Sparkle.params() {
            assert!(p.min <= p.default && p.default <= p.max);
        }
    }
}
