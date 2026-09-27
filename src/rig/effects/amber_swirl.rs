//! `amber_swirl` — 009-T1.4, the acceptance pattern of spec 009.
//!
//! A centred spiral that turns in one direction at constant angular speed,
//! forever: no loop points, cuts or reversals. It is a 2D field evaluated at
//! each LED's stage position, so the same strip placed differently on the
//! plan shows a different slice of the spiral, and with `space = stage`
//! several fixtures form one picture.
//!
//! Field, per pixel (`uv` from `shared::pattern_uv`, `(r, θ)` = polar):
//! ```text
//! r'  = r + distort · fbm3(3·uv, 0.05·t)            (endless drift, optional)
//! arg = arms·θ + twist·2π·r' − 2π·phase
//! v   = soft_edge(0.5 + 0.5·cos(arg), edge)
//! rgb = palette.sample_clamped(v) · brightness
//! ```
//! One `phase` period advances `arg` by exactly 2π, i.e. rotates the spiral
//! by `360°/arms` — the loop the seam test pins. Time enters **only**
//! through `phase` unless `distort > 0`, which is what makes the frame at
//! `t = 0` and `t = 1` (speed 1.0) byte-identical.

use std::f32::consts::TAU;

use super::shared::{Space, Sync, fbm3, pattern_uv, phase, polar, scale_rgb, soft_edge};
use super::{EffectInput, Palette, ParamDesc, Params, Rgb, StripEffect};

const PARAMS: [ParamDesc; 8] = [
    ParamDesc {
        key: "speed",
        label: "Speed",
        min: 0.0,
        max: 2.0,
        default: 0.1,
        unit: "cyc/s",
        ..ParamDesc::BASE
    },
    ParamDesc {
        key: "sync",
        label: "Sync",
        min: 0.0,
        max: 4.0,
        default: 0.0,
        unit: "",
        choices: &["Free", "1 bar", "2 bars", "4 bars", "8 bars"],
    },
    ParamDesc {
        key: "arms",
        label: "Arms",
        min: 1.0,
        max: 8.0,
        default: 2.0,
        unit: "",
        ..ParamDesc::BASE
    },
    ParamDesc {
        key: "twist",
        label: "Twist",
        min: -6.0,
        max: 6.0,
        default: 2.0,
        unit: "turns",
        ..ParamDesc::BASE
    },
    ParamDesc {
        key: "edge",
        label: "Edge softness",
        min: 0.02,
        max: 1.0,
        default: 0.5,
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
    ParamDesc {
        key: "distort",
        label: "Distortion",
        min: 0.0,
        max: 0.5,
        default: 0.0,
        unit: "",
        ..ParamDesc::BASE
    },
    ParamDesc {
        key: "space",
        label: "Space",
        min: 0.0,
        max: 1.0,
        default: 0.0,
        unit: "",
        choices: &["Fixture", "Stage"],
    },
];

pub struct AmberSwirl;

impl StripEffect for AmberSwirl {
    fn id(&self) -> &'static str {
        "amber_swirl"
    }

    fn name(&self) -> &'static str {
        "Amber swirl"
    }

    fn description(&self) -> &'static str {
        "A centred spiral turning one way forever, black to amber."
    }

    fn params(&self) -> &'static [ParamDesc] {
        &PARAMS
    }

    fn default_palette(&self) -> Option<&'static str> {
        Some("amber")
    }

    fn render(&self, input: &EffectInput, params: &Params, palette: &Palette, out: &mut [Rgb]) {
        let speed = params.get(&PARAMS[0]);
        let sync = Sync::from_param(params.get(&PARAMS[1]));
        let arms = params.get(&PARAMS[2]).round().max(1.0);
        let twist = params.get(&PARAMS[3]);
        let edge = params.get(&PARAMS[4]);
        let brightness = params.get(&PARAMS[5]);
        let distort = params.get(&PARAMS[6]);
        let space = Space::from_param(params.get(&PARAMS[7]));

        let ph = phase(input, speed, sync);
        let n = out.len();
        for (i, px) in out.iter_mut().enumerate() {
            let uv = pattern_uv(input, space, i, n);
            let (mut r, theta) = polar(uv);
            if distort > 0.0 {
                r += distort
                    * fbm3(
                        [uv[0] * 3.0, uv[1] * 3.0, input.t_secs * 0.05],
                        2,
                        input.seed,
                    );
            }
            let arg = arms * theta + twist * TAU * r - TAU * ph;
            let v = soft_edge(0.5 + 0.5 * arg.cos(), edge);
            *px = scale_rgb(palette.sample_clamped(v), brightness);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::rig::effects::{FixtureFrame, palettes};
    use crate::rig::mapper::PixelPos;
    use std::collections::HashMap;

    fn amber() -> &'static Palette {
        palettes::find("amber").unwrap()
    }

    fn render(input: &EffectInput, p: &[(&str, f32)], n: usize) -> Vec<Rgb> {
        let map: HashMap<String, f32> = p.iter().map(|(k, v)| (k.to_string(), *v)).collect();
        let mut out = vec![Rgb::default(); n];
        AmberSwirl.render(input, &Params::new(&map), amber(), &mut out);
        out
    }

    /// A 16×16 grid of positions filling a centred square fixture.
    fn panel_positions() -> Vec<PixelPos> {
        (0..16 * 16)
            .map(|k| {
                let (c, r) = ((k % 16) as f32, (k / 16) as f32);
                PixelPos {
                    xy: [0.3 + (c + 0.5) / 16.0 * 0.4, 0.3 + (r + 0.5) / 16.0 * 0.4],
                }
            })
            .collect()
    }

    fn panel_input(pos: &[PixelPos], t: f32) -> EffectInput<'_> {
        EffectInput {
            t_secs: t,
            positions: pos,
            frame: FixtureFrame {
                centre: [0.5, 0.5],
                size: [0.4, 0.4],
                rotation_deg: 0.0,
            },
            stage_aspect: 1.0,
            ..EffectInput::STILL
        }
    }

    #[test]
    fn deterministic() {
        let pos = panel_positions();
        let i = panel_input(&pos, 3.7);
        let p = [("distort", 0.3)];
        assert_eq!(render(&i, &p, pos.len()), render(&i, &p, pos.len()));
    }

    #[test]
    fn loop_seam_is_byte_identical() {
        let pos = panel_positions();
        let p = [("speed", 1.0), ("distort", 0.0)];
        let a = render(&panel_input(&pos, 0.0), &p, pos.len());
        let b = render(&panel_input(&pos, 1.0), &p, pos.len());
        assert_eq!(a, b, "phase 0 and phase 1 must be the same frame");
        let mid = render(&panel_input(&pos, 0.5), &p, pos.len());
        assert_ne!(a, mid, "and the pattern must actually move");
    }

    #[test]
    fn black_is_exactly_zero() {
        let pos = panel_positions();
        let out = render(&panel_input(&pos, 0.0), &[("edge", 0.3)], pos.len());
        assert!(out.contains(&Rgb(0, 0, 0)), "dark arms must be true black");
        assert!(
            out.iter().any(|c| c.0 > 200),
            "and bright arms near full amber"
        );
        // Nothing in the pattern may add blue: the ramp is black → amber.
        assert!(out.iter().all(|c| c.2 == 0));
    }

    #[test]
    fn slow_speed_has_no_flicker() {
        let pos = panel_positions();
        for (p, bound) in [
            (vec![("speed", 0.05)], 8),
            (vec![("speed", 0.05), ("distort", 0.3)], 16),
        ] {
            let mut prev = render(&panel_input(&pos, 10.0), &p, pos.len());
            for f in 1..120 {
                let cur = render(&panel_input(&pos, 10.0 + f as f32 / 60.0), &p, pos.len());
                for (a, b) in prev.iter().zip(&cur) {
                    let d = [a.0.abs_diff(b.0), a.1.abs_diff(b.1), a.2.abs_diff(b.2)];
                    assert!(d.iter().all(|&x| x <= bound), "jump {d:?} at frame {f}");
                }
                prev = cur;
            }
        }
    }

    #[test]
    fn any_length_and_degrade_path() {
        for n in [0, 1, 60, 1000] {
            // No geometry at all: falls back to the 1D line.
            let out = render(&EffectInput::STILL, &[], n);
            assert_eq!(out.len(), n);
        }
        // Geometry of the wrong length is treated as absent, never indexed.
        let pos = panel_positions();
        let i = panel_input(&pos[..10], 0.0);
        assert_eq!(render(&i, &[], 60).len(), 60);
    }

    #[test]
    fn fixture_and_stage_space_differ_off_centre() {
        // A strip in the top-left quarter: in fixture space it sees the
        // spiral's centre, in stage space an outer ring.
        let pos: Vec<PixelPos> = (0..30)
            .map(|i| PixelPos {
                xy: [0.1 + i as f32 / 29.0 * 0.2, 0.2],
            })
            .collect();
        let i = EffectInput {
            positions: &pos,
            frame: FixtureFrame {
                centre: [0.2, 0.2],
                size: [0.2, 0.02],
                rotation_deg: 0.0,
            },
            ..EffectInput::STILL
        };
        let fixture = render(&i, &[("space", 0.0)], pos.len());
        let stage = render(&i, &[("space", 1.0)], pos.len());
        assert_ne!(fixture, stage);
    }

    #[test]
    fn arms_follow_the_param() {
        // Around a ring at the panel centre, `arms` bright lobes appear.
        let ring: Vec<PixelPos> = (0..360)
            .map(|d| {
                let a = (d as f32).to_radians();
                PixelPos {
                    xy: [0.5 + 0.1 * a.cos(), 0.5 + 0.1 * a.sin()],
                }
            })
            .collect();
        for arms in [1.0, 3.0, 5.0] {
            let out = render(
                &panel_input(&ring, 0.0),
                &[("arms", arms), ("twist", 0.0), ("edge", 0.1)],
                ring.len(),
            );
            let lit: Vec<bool> = out.iter().map(|c| c.0 > 128).collect();
            let rises = (0..lit.len())
                .filter(|&k| lit[k] && !lit[(k + lit.len() - 1) % lit.len()])
                .count();
            assert_eq!(rises, arms as usize, "arms = {arms}");
        }
    }

    /// 009-T1.7 — the content picker builds its rows from the registry
    /// alone; this is the whole "UI change" a pattern needs.
    #[test]
    fn registered_with_sync_and_space_rows() {
        let e = crate::rig::effects::find("amber_swirl").expect("registered");
        for key in ["sync", "space"] {
            let d = e.params().iter().find(|d| d.key == key).expect(key);
            assert!(d.min <= d.default && d.default <= d.max, "{key}");
            // 009-T5.2 — both are combos now.
            assert!(!d.choices.is_empty(), "{key} is a choice param");
        }
        // The Sync combo's indices are exactly `Sync::from_param`'s values.
        let sync = e.params().iter().find(|d| d.key == "sync").unwrap();
        use crate::rig::effects::shared::Sync;
        let want = [
            Sync::Free,
            Sync::Bars(1),
            Sync::Bars(2),
            Sync::Bars(4),
            Sync::Bars(8),
        ];
        for (i, w) in want.iter().enumerate() {
            assert_eq!(
                Sync::from_param(sync.choice_value(i)),
                *w,
                "{}",
                sync.choices[i]
            );
        }
    }

    #[test]
    fn default_palette_is_amber() {
        assert_eq!(AmberSwirl.default_palette(), Some("amber"));
    }
}
