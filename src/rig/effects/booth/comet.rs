//! `booth_comet` — 010-T1.2, the port of WLED's `mode_booth_comet`
//! (`$W/wled00/FX.cpp:7316-7527`, header comment 7316-7339).
//!
//! The booth's "where do my eyes go" register: one bright focal point per
//! row launches from one end and arrives at the far end exactly on the next
//! grid line (one bar by default), dragging a warm trail that decays to
//! true black behind it. The centre row runs one way and the wings
//! counter-run, so on every arrival two comets slam opposite ends together
//! and the impact lands a warm-white bloom on the "1". The trail is a
//! per-pixel **phosphor buffer** — intensity stamped at the head each
//! frame, decayed in *time*, not a positional function — which is what
//! makes it fade to true black, survive the wrap with no hard cut, and
//! occupy the same *fraction* of every row despite the 150/88/34 length
//! asymmetry. Hue walks with intensity: warm-white-hot at the head, amber
//! down the trail, into black (contrast by colour temperature, white only
//! at the head and the impact — `$W/CLAUDE.md`).
//!
//! **First `StepEffect` in the tree: this port is what validates the
//! 010-T0.1 / T0.2 path** — a typed `State` the runtime owns, `dt_secs`
//! driving the decay, `shared::crossed` supplying the musical edge.
//!
//! ## What was dropped (spec 010 decision 3, plan §B intro)
//!
//! - **The whole mic beat engine** — `ibi[16]` / median / octave fold,
//!   `period`, `phase`, `beatCount`, the `gridOffset` easing onto DJ-Link
//!   and the `djValid` fallback. The show clock *is* the grid here, so
//!   `f` comes from `shared::phase::beats` and the arrival from
//!   `shared::crossed`, both always valid.
//! - **`prevFft[16]` / `fluxBase` / "Flux assist"** — verified in the C++:
//!   `fluxN` has exactly one reader, the mic beat detector's
//!   `bool fluxBeat = fluxAssist && (fluxN > 1.8f)`. Comet uses spectral
//!   flux for nothing else, so the whole flux block leaves with the beat
//!   engine and this effect reads no audio at all.
//! - **The `djValid ? 1.0 : 0.7` brightness factors** on the impact bloom
//!   and the arrival pre-glow (→ 1.0), and the `djValid ? 300 : 420 ms`
//!   flash decay (→ the deck-locked 300 ms). There is no degraded clock to
//!   apologise for any more.
//! - **The "WLED palette" checkbox.** In rmap the fixture's palette *is*
//!   the palette; `bf_color(useWled, phase)` becomes `palette.sample(phase)`.
//!   (`bf_color`'s Night-Arc remap branch is data in 010, not a global —
//!   it does not exist at this level.)
//! - `prevF`, the C++'s `f < prevF − 0.5` wrap detector. `crossed(input,
//!   traverse_beats)` is the same edge computed on unclamped show time, so
//!   it also survives a stalled frame that skipped a whole traverse.
//!   `have_edge` stays, because `freshStart = firstFrame || impact` needs
//!   to know it is frame one.
//!
//! ## Rows and coordinates
//!
//! Everything spatial is computed in **visual** coordinates — `0` is the
//! row's visually leftmost pixel, `len − 1` its rightmost, whichever way
//! the row was wired — and mapped to the buffer with `RowView::global`
//! (`visual_to_buf`) at the last moment, exactly where the C++ wrote
//! `row.reversed ? start + (len−1−j) : start + j`. The phosphor buffer and
//! `out` are indexed in *buffer* order, so `blur1d` runs on the row's
//! contiguous slice as it does in WLED.

use smallvec::SmallVec;

use super::shared::{
    RowView, WARM_HEAD, WARM_WHITE, black_floor_max, blend, blur1d, nscale8, rows_or_single,
    smootherstep, warm_add,
};
use crate::rig::effects::shared::phase::{beats, crossed};
use crate::rig::effects::{EffectInput, Palette, ParamDesc, Params, Rgb, StepEffect};

/// Head core radius in pixels (`constexpr float CORE_R`, FX.cpp:7464):
/// full intensity across the swept segment, triangular falloff for two
/// pixels past each of its ends.
const CORE_R: f32 = 2.0;

/// Impact-bloom envelope decay, seconds. WLED had 300 ms on a locked deck
/// and 420 ms on the mic fallback; only the locked value survives.
const FLASH_DECAY_S: f32 = 0.300;

/// Seconds for one full walk of the palette (`palPhase += dt / 60000.0f`).
const PAL_WALK_S: f32 = 60.0;

/// Per-row `blur1d` amount (a FastLED `fract8` amount, not a radius).
const BLUR_AMOUNT: u8 = 18;

/// Comet's black floor: brightest channel `<= 40` snaps to true black.
const BLACK_FLOOR: u8 = 40;

/// Trail intensity below which the pixel is black and the palette lookup,
/// blend and scale are skipped (`if (I < 0.004f)`).
const DARK_CUTOFF: f32 = 0.004;

/// `BC_TRAV[3]` — beats to cross the row. All three divide the 4/4 bar, so
/// an arrival always coincides with a downbeat.
const TRAV: [f32; 3] = [2.0, 4.0, 8.0];

/// Beats-to-traverse for the `traverse_beats` choice index.
#[inline]
fn traverse_beats(v: f32) -> f32 {
    let i = if v.is_finite() { v.round() } else { 0.0 };
    TRAV[i.clamp(0.0, (TRAV.len() - 1) as f32) as usize]
}

/// Buffer index of a row's `v`-th pixel **in visual order** — the port of
/// `row.reversed ? (row.start + (row.len-1-j)) : (row.start + j)`, which
/// the C++ spells out at all three of its stamping/blooming sites.
///
/// A thin alias for [`RowView::global`] so the visual → buffer step is
/// named at every call site rather than inferred from a method name.
#[inline]
fn visual_to_buf(row: &RowView, v: usize) -> usize {
    row.global(v)
}

/// Params, in picker order. Ranges and defaults are WLED's `@` string
/// (`sx=128,ix=220,c1=150,c2=70,c3=12,o1=1,o2=1,o3=0`) pushed through the
/// C++'s own `mapf` calls:
///
/// | key | WLED slot | C++ | range | default |
/// |---|---|---|---|---|
/// | `traverse_beats` | `speed` 128 | `BC_TRAV[(speed·3)/256]` | choice {2,4,8} | 4 beats (index 1) |
/// | `brightness` | `intensity` 220 | `intensity/255` | 0–1 | 0.86 |
/// | `trail_ms` | `custom1` 150 | `mapf(c1,0,255,120,600)` | 120–600 ms | 402 |
/// | `hue_spread` | `custom2` 70 | `(c2/255)·0.45` | 0–0.45 | 0.12 |
/// | `impact_bloom` | `custom3` 12 | `c3/20` | 0–1 | 0.6 |
/// | `counter_run` | `check2` 1 | bool | off/on | on |
///
/// `impact_bloom`'s WLED slider is the 5-bit `custom3`, so `c3/20` could
/// reach 1.55 — but both readers clamp it (`bloomAmt > 1.0f ? 1.0f :
/// bloomAmt`) and the only use of the raw value is the `> 0.01` on/off
/// gate, so the range is `0..1` here with nothing lost.
const PARAMS: [ParamDesc; 6] = [
    ParamDesc {
        key: "traverse_beats",
        label: "Traverse",
        min: 0.0,
        max: 2.0,
        default: 1.0,
        unit: "",
        choices: &["2 beats", "4 beats", "8 beats"],
    },
    ParamDesc {
        key: "brightness",
        label: "Brightness",
        min: 0.0,
        max: 1.0,
        default: 0.86,
        unit: "",
        ..ParamDesc::BASE
    },
    ParamDesc {
        key: "trail_ms",
        label: "Trail length",
        min: 120.0,
        max: 600.0,
        default: 402.0,
        unit: "ms",
        ..ParamDesc::BASE
    },
    ParamDesc {
        key: "hue_spread",
        label: "Hue spread",
        min: 0.0,
        max: 0.45,
        default: 0.12,
        unit: "",
        ..ParamDesc::BASE
    },
    ParamDesc {
        key: "impact_bloom",
        label: "Impact bloom",
        min: 0.0,
        max: 1.0,
        default: 0.6,
        unit: "",
        ..ParamDesc::BASE
    },
    ParamDesc {
        key: "counter_run",
        label: "Counter-run",
        min: 0.0,
        max: 1.0,
        default: 1.0,
        unit: "",
        choices: &["off", "on"],
    },
];

/// Comet's per-fixture state, owned by `RigRuntime` (010-T0.2).
///
/// `trail` is the phosphor buffer, one intensity per pixel in **buffer**
/// order, lazily sized to `out.len()` — a size mismatch can only mean the
/// runtime already reset us, so it is simply re-allocated at zero.
/// `prev_head_px` is last frame's head position per row, in visual pixels,
/// which is what lets a slow frame sweep-fill instead of leaving a gap.
#[derive(Default)]
pub struct CometState {
    /// Phosphor intensity per pixel, buffer order, `0..1`.
    trail: Vec<f32>,
    /// Last frame's head position per row, visual pixels.
    prev_head_px: SmallVec<[f32; 4]>,
    /// `false` only on the very first step: suppresses the impact and
    /// forces `fresh_start` (WLED's `haveEdge` / `firstFrame`).
    have_edge: bool,
    /// Impact bloom envelope, `1.0` on arrival decaying to `0.0`.
    flash: f32,
    /// Slow palette walk, one lap per [`PAL_WALK_S`].
    pal_phase: f32,
}

pub struct Comet;

impl StepEffect for Comet {
    type State = CometState;

    fn id(&self) -> &'static str {
        "booth_comet"
    }

    fn name(&self) -> &'static str {
        "Booth Comet"
    }

    fn description(&self) -> &'static str {
        "A warm head per row, arriving on the beat with a white bloom."
    }

    fn params(&self) -> &'static [ParamDesc] {
        &PARAMS
    }

    fn default_palette(&self) -> Option<&'static str> {
        Some("booth_festival")
    }

    fn step(
        &self,
        st: &mut Self::State,
        input: &EffectInput,
        params: &Params,
        palette: &Palette,
        out: &mut [Rgb],
    ) {
        let n = out.len();
        // Pixels outside every row would otherwise keep last frame's
        // colour; the C++ drew into a buffer it owned entirely.
        out.fill(Rgb(0, 0, 0));

        let traverse = traverse_beats(params.get(&PARAMS[0]));
        let bright = params.get(&PARAMS[1]);
        let trail_tau = (params.get(&PARAMS[2]) / 1000.0).max(1e-4);
        let hue_spread = params.get(&PARAMS[3]);
        let bloom = params.get(&PARAMS[4]);
        let counter_run = params.get(&PARAMS[5]) >= 0.5;
        let dt = if input.dt_secs.is_finite() {
            input.dt_secs.max(0.0)
        } else {
            0.0
        };

        // ---- cycle fraction + arrival ------------------------------------
        // `f` is 0 at launch and → 1 at arrival; the arrival is the grid
        // line itself, read off the show clock rather than detected as a
        // wrap, so a stalled frame cannot swallow it.
        let cycles = beats(input) / traverse;
        let f = if cycles.is_finite() {
            cycles - cycles.floor()
        } else {
            0.0
        };
        let impact = st.have_edge && crossed(input, traverse).is_some();
        // WLED's `freshStart`: on the frame the cycle wraps, stamp only at
        // the new head instead of sweeping to it — otherwise the head
        // smears back across the whole row.
        let fresh_start = !st.have_edge || impact;
        st.have_edge = true;
        if impact && bloom > 0.01 {
            st.flash = 1.0;
        }

        // ---- slow visual state (C++ order: set flash, then decay it) -----
        st.pal_phase = (st.pal_phase + dt / PAL_WALK_S).rem_euclid(1.0);
        if st.flash > 0.0 {
            st.flash = (st.flash - dt / FLASH_DECAY_S).max(0.0);
        }

        // Phosphor decay. Time-based, so the trail is the same fraction of
        // every row; `dt == 0` (paused, or the first frame) holds it.
        if st.trail.len() != n {
            st.trail.clear();
            st.trail.resize(n, 0.0);
        }
        if dt > 0.0 {
            let decay_mul = (-dt / trail_tau).exp();
            for v in st.trail.iter_mut() {
                *v *= decay_mul;
            }
        }

        // ---- render, per row ---------------------------------------------
        let rows = rows_or_single(input, n);
        if st.prev_head_px.len() != rows.len() {
            st.prev_head_px.clear();
            st.prev_head_px.resize(rows.len(), 0.0);
        }
        let flash_v = if st.flash > 0.0 {
            smootherstep(st.flash) * bloom.min(1.0)
        } else {
            0.0
        };

        for (r, row) in rows.iter().enumerate() {
            if row.len == 0 || row.start + row.len > n {
                continue;
            }
            // The wings counter-run the centre row.
            let forward = !(counter_run && r != 0);
            // Quadratic ease-in: launch gently, SLAM into the arrival.
            // Endpoints are preserved, so the arrival stays grid-locked.
            let fe = f * f;
            let head_frac = if forward { fe } else { 1.0 - fe };
            let span = if row.len > 1 {
                (row.len - 1) as f32
            } else {
                0.0
            };
            let head_px = head_frac * span;

            // Stamp the head into the phosphor buffer, sweeping from last
            // frame's position: a stalled frame or a fast traverse can move
            // the head by more than CORE_R, and stamping only the core left
            // unlit gaps in the trail.
            let prev_head = st.prev_head_px[r];
            let (seg_lo, seg_hi) = if fresh_start {
                (head_px, head_px)
            } else {
                (prev_head.min(head_px), prev_head.max(head_px))
            };
            let lo = ((seg_lo - CORE_R).floor() as i64).max(0);
            let hi = ((seg_hi + CORE_R).ceil() as i64).min(row.len as i64 - 1);
            let mut j = lo;
            while j <= hi {
                let jf = j as f32;
                let d = if jf < seg_lo {
                    seg_lo - jf
                } else if jf > seg_hi {
                    jf - seg_hi
                } else {
                    0.0
                };
                // Full value across the swept segment, triangular falloff
                // past its ends.
                let v = 1.0 - d / CORE_R;
                if v > 0.0 {
                    let idx = visual_to_buf(row, j as usize);
                    if st.trail[idx] < v {
                        st.trail[idx] = v;
                    }
                }
                j += 1;
            }
            st.prev_head_px[r] = head_px;

            // Colour the trail: hue walks with intensity, head warm-white
            // → amber → black.
            let slice = &mut out[row.start..row.start + row.len];
            for (i, px) in slice.iter_mut().enumerate() {
                let intensity = st.trail[row.start + i].clamp(0.0, 1.0);
                if intensity.is_nan() || intensity < DARK_CUTOFF {
                    // Most of the row is black most of the time: skip the
                    // palette lookup, the blend and the scale.
                    *px = Rgb(0, 0, 0);
                    continue;
                }
                let hue_off = hue_spread * (1.0 - intensity);
                let mut c = palette.sample(st.pal_phase + hue_off);
                let head_blend = smootherstep(((intensity - 0.80) / 0.20).clamp(0.0, 1.0));
                if head_blend > 0.0 {
                    c = blend(c, WARM_WHITE, (head_blend * 255.0) as u8);
                }
                // Fades cleanly to true black.
                *px = nscale8(c, ((intensity * bright).clamp(0.0, 1.0) * 255.0) as u8);
            }
            // Light blur: smooth the grain, keep the point.
            blur1d(&mut out[row.start..row.start + row.len], BLUR_AMOUNT);

            // Impact bloom: warm white at the ARRIVAL end (the far end of
            // travel) on the downbeat.
            if flash_v > 0.02 {
                bloom_end(out, row, forward, flash_v);
            }
            // Arrival pre-glow: the destination warms over the last 15 % of
            // the traverse, so the room sees where the light is going
            // before the arrival lands. Same geometry, additive, gentle,
            // never white-hot.
            if f > 0.85 && bloom > 0.01 {
                let a = (f - 0.85) / 0.15;
                bloom_end(out, row, forward, a * a * bloom.min(1.0) * 0.35);
            }
        }

        // Snap near-black pixels to true black by whichever channel is
        // brightest, not just red: WS2812 dies do not all turn on at the
        // same minimum PWM, so a residual this dim reads as a stray red,
        // green or blue speck depending on hue.
        for px in out.iter_mut() {
            *px = black_floor_max(*px, BLACK_FLOOR);
        }
    }
}

/// Add a warm-white wedge over the last 10 % of `row` at its **arrival**
/// end — the high visual end when the row runs forward, the low end when it
/// counter-runs. `v` is the envelope; the wedge is brightest at the very
/// end and falls linearly to zero.
///
/// The impact bloom and the arrival pre-glow are the same wedge with a
/// different envelope (`FX.cpp:7490-7500` and `7505-7517` are duplicated
/// verbatim in the C++), so they share one function here.
fn bloom_end(out: &mut [Rgb], row: &RowView, forward: bool, v: f32) {
    let span = ((row.len as f32 * 0.10) as usize).max(2);
    for k in 0..span.min(row.len) {
        let fall = 1.0 - k as f32 / span as f32;
        // Truncated to a byte *before* the per-channel ratios, as the C++
        // does — `uint8_t w` then `(uint8_t)(w*0.88f)`.
        let w = (v * fall * 200.0).clamp(0.0, 255.0) as u8;
        let local = if forward { row.len - 1 - k } else { k };
        let idx = visual_to_buf(row, local);
        out[idx] = warm_add(out[idx], w as f32, WARM_HEAD);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::rig::effects::{EffectRef, palettes};
    use std::collections::HashMap;

    /// The booth canvas: 272 px wired as 150 centre / 88 bottom / 34 top.
    const ROWS: [RowView; 3] = [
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
    const N: usize = 272;
    const DT: f32 = 1.0 / 60.0;
    /// 120 BPM, 4 beats to traverse → one lap is 2 s, i.e. 120 frames.
    const LAP_FRAMES: usize = 120;

    fn pal() -> &'static Palette {
        palettes::find("booth_festival").expect("builtin")
    }

    fn params(p: &[(&str, f32)]) -> HashMap<String, f32> {
        p.iter().map(|(k, v)| (k.to_string(), *v)).collect()
    }

    fn frame<'a>(t: f32, prev_t: f32, dt: f32, rows: &'a [RowView]) -> EffectInput<'a> {
        EffectInput {
            t_secs: t,
            prev_t_secs: prev_t,
            dt_secs: dt,
            bpm: 120.0,
            rows,
            ..EffectInput::STILL
        }
    }

    fn step(
        st: &mut CometState,
        out: &mut [Rgb],
        t: f32,
        prev_t: f32,
        dt: f32,
        rows: &[RowView],
        p: &HashMap<String, f32>,
    ) {
        Comet.step(st, &frame(t, prev_t, dt, rows), &Params::new(p), pal(), out);
    }

    /// Frame `k` of a 60 Hz run starting at `t = 0`; frame 0 has the
    /// runtime's first-frame semantics (`dt = 0`, `prev_t == t`).
    fn run_frames(
        st: &mut CometState,
        out: &mut [Rgb],
        frames: usize,
        rows: &[RowView],
        p: &HashMap<String, f32>,
    ) {
        for k in 0..=frames {
            let t = k as f32 * DT;
            if k == 0 {
                step(st, out, t, t, 0.0, rows, p);
            } else {
                step(st, out, t, t - DT, DT, rows, p);
            }
        }
    }

    fn is_black(c: Rgb) -> bool {
        c == Rgb(0, 0, 0)
    }

    /// The step contract: no panic at any length, `out.len()` untouched.
    #[test]
    fn any_length_and_no_geometry() {
        let p = params(&[]);
        for n in [0usize, 1, 60, 1000] {
            let mut st = CometState::default();
            let mut out = vec![Rgb(9, 9, 9); n];
            for k in 0..3 {
                let t = k as f32 * DT;
                let prev = if k == 0 { t } else { t - DT };
                let dt = if k == 0 { 0.0 } else { DT };
                // No rows at all: the degrade rule gives one row of `n`.
                step(&mut st, &mut out, t, prev, dt, &[], &p);
                assert_eq!(out.len(), n, "n = {n}, step {k}");
            }
        }
        // Rows that do not match the pixel count degrade, they never index
        // past the end.
        let mut st = CometState::default();
        let mut out = vec![Rgb::default(); 60];
        run_frames(&mut st, &mut out, 3, &ROWS, &p);
        assert_eq!(out.len(), 60);
    }

    /// One full lap with the booth layout, run twice: with the impact bloom
    /// and without. The difference must land at each row's **arrival** end
    /// and nowhere else — the far end of the centre row, the near end of
    /// the counter-running wings.
    ///
    /// A plain "last 10 % is brighter than first 10 %" cannot say this: on
    /// the arrival frame the head has already relaunched from the *other*
    /// end and is the brightest thing on the row. Differencing two
    /// otherwise identical runs isolates the bloom exactly (the phosphor
    /// buffer does not depend on it).
    #[test]
    fn impact_bloom_lands_at_the_arrival_end() {
        for counter_run in [1.0f32, 0.0] {
            let with = {
                let (mut st, mut out) = (CometState::default(), vec![Rgb::default(); N]);
                let p = params(&[("counter_run", counter_run), ("impact_bloom", 0.6)]);
                run_frames(&mut st, &mut out, LAP_FRAMES, &ROWS, &p);
                out
            };
            let without = {
                let (mut st, mut out) = (CometState::default(), vec![Rgb::default(); N]);
                let p = params(&[("counter_run", counter_run), ("impact_bloom", 0.0)]);
                run_frames(&mut st, &mut out, LAP_FRAMES, &ROWS, &p);
                out
            };

            for (r, row) in ROWS.iter().enumerate() {
                let forward = !(counter_run >= 0.5 && r != 0);
                let span = (row.len as f32 * 0.10) as usize;
                let far: Vec<usize> = (0..span).map(|k| row.start + row.len - 1 - k).collect();
                let near: Vec<usize> = (0..span).map(|k| row.start + k).collect();
                let (arrival, launch) = if forward { (far, near) } else { (near, far) };

                let lit = arrival
                    .iter()
                    .filter(|&&i| with[i].0 > without[i].0)
                    .count();
                assert!(
                    lit > span / 2,
                    "row {r}, counter_run {counter_run}: only {lit}/{span} arrival pixels bloomed"
                );
                for &i in &launch {
                    assert_eq!(
                        with[i], without[i],
                        "row {r}, counter_run {counter_run}: bloom leaked to the launch end at {i}"
                    );
                }
            }
        }
    }

    /// Once the head has passed a pixel its phosphor intensity only ever
    /// falls, frame after frame, until the next pass.
    #[test]
    fn trail_decays_monotonically_after_the_head_passes() {
        const PROBE: usize = 10; // buffer == visual index on row 0
        let p = params(&[]);
        let (mut st, mut out) = (CometState::default(), vec![Rgb::default(); N]);
        let mut history = Vec::with_capacity(LAP_FRAMES);
        for k in 0..LAP_FRAMES {
            let t = k as f32 * DT;
            if k == 0 {
                step(&mut st, &mut out, t, t, 0.0, &ROWS, &p);
            } else {
                step(&mut st, &mut out, t, t - DT, DT, &ROWS, &p);
            }
            history.push(st.trail[PROBE]);
        }
        let peak = history
            .iter()
            .enumerate()
            .max_by(|a, b| a.1.total_cmp(b.1))
            .map(|(i, _)| i)
            .expect("frames");
        assert!(
            history[peak] > 0.99,
            "the head should stamp the probe pixel at full intensity"
        );
        assert!(peak < LAP_FRAMES - 1, "and pass it well before the arrival");
        for k in peak..LAP_FRAMES - 1 {
            assert!(
                history[k + 1] <= history[k],
                "trail rose at frame {k} ({} -> {})",
                history[k],
                history[k + 1]
            );
        }
        assert!(
            history[LAP_FRAMES - 1] < history[peak] * 0.05,
            "and it should be nearly gone by the arrival"
        );
    }

    /// A stalled frame (`dt` clamped to 0.25 s, `t` jumped the same) moves
    /// the head further than the core radius. The sweep fill must leave no
    /// dark pixel between the old and the new head.
    #[test]
    fn a_stall_leaves_no_gap() {
        let p = params(&[]);
        let (mut st, mut out) = (CometState::default(), vec![Rgb::default(); N]);
        // Settle mid-lap, well away from the arrival.
        let settle = 30; // t = 0.5 s
        run_frames(&mut st, &mut out, settle, &ROWS, &p);
        let t0 = settle as f32 * DT;
        let t1 = t0 + 0.25;
        step(&mut st, &mut out, t1, t0, 0.25, &ROWS, &p);

        // Head position on row 0 (forward, 149 px of span) at both times.
        let head = |t: f32| {
            let c = t * 120.0 / 60.0 / 4.0;
            let f = c - c.floor();
            f * f * (ROWS[0].len - 1) as f32
        };
        let (a, b) = (head(t0), head(t1));
        assert!(
            b - a > CORE_R * 2.0,
            "the stall must outrun the core radius"
        );
        let swept = (a.ceil() as usize)..=(b.floor() as usize);
        for (i, px) in out.iter().enumerate() {
            if !swept.contains(&i) {
                continue;
            }
            assert!(
                !is_black(*px),
                "gap at pixel {i} between heads {a:.2} and {b:.2}"
            );
            assert!(
                st.trail[i] > 0.99,
                "pixel {i} was swept but not stamped at full"
            );
        }
    }

    /// `dt = 0` with the clock held is Freeze: nothing decays, nothing
    /// advances, the picture is the same bytes.
    #[test]
    fn freeze_repeats_the_frame_exactly() {
        let p = params(&[]);
        let (mut st, mut out) = (CometState::default(), vec![Rgb::default(); N]);
        run_frames(&mut st, &mut out, 40, &ROWS, &p);
        let before = out.clone();
        let t = 40.0 * DT;
        for _ in 0..3 {
            step(&mut st, &mut out, t, t, 0.0, &ROWS, &p);
            assert_eq!(out, before, "a frozen frame must not change");
        }
    }

    /// With the head parked and time still flowing, everything the head is
    /// not touching decays to **exact** black — the bloom envelope runs out
    /// and the phosphor floor snaps the residue to zero. (The head itself
    /// keeps being stamped, so its own few pixels stay lit; that is the
    /// comet, not a leak.)
    #[test]
    fn everything_off_the_head_reaches_exact_black() {
        let p = params(&[]);
        let (mut st, mut out) = (CometState::default(), vec![Rgb::default(); N]);
        // Run to just past an arrival so `flash` is at full.
        run_frames(&mut st, &mut out, LAP_FRAMES, &ROWS, &p);
        assert!(st.flash > 0.5, "the arrival should have lit the bloom");
        // Park the show clock, keep handing it time: 3 s of decay.
        let t = LAP_FRAMES as f32 * DT;
        for _ in 0..180 {
            step(&mut st, &mut out, t, t, DT, &ROWS, &p);
        }
        assert_eq!(st.flash, 0.0, "the bloom envelope must reach zero");

        for (r, row) in ROWS.iter().enumerate() {
            let head = {
                let c = t * 120.0 / 60.0 / 4.0;
                let f = c - c.floor();
                let fe = f * f;
                let frac = if r == 0 { fe } else { 1.0 - fe };
                frac * (row.len - 1) as f32
            };
            for i in 0..row.len {
                if (i as f32 - head).abs() <= CORE_R + 2.0 {
                    continue;
                }
                assert!(
                    is_black(out[row.start + i]),
                    "row {r} pixel {i} is {:?}, head at {head:.1}",
                    out[row.start + i]
                );
            }
        }
        // Brightness 0 with the bloom off is black everywhere, head
        // included. (`brightness` scales the phosphor trail only — the
        // impact bloom is its own additive layer, exactly as in WLED.)
        let dark = params(&[("brightness", 0.0), ("impact_bloom", 0.0)]);
        let (mut st, mut out) = (CometState::default(), vec![Rgb::default(); N]);
        run_frames(&mut st, &mut out, LAP_FRAMES + 5, &ROWS, &dark);
        assert!(out.iter().copied().all(is_black));
    }

    /// The booth stays warm: with `booth_festival` at its defaults no pixel
    /// ever has more blue than red. (The palette's purple whisper is entry
    /// 14; `pal_phase` walks at 1/60 s⁻¹ and `hue_spread` reaches 0.12, so
    /// a lap never gets near it — this pins that.)
    #[test]
    fn never_cooler_than_the_palette() {
        let p = params(&[]);
        let (mut st, mut out) = (CometState::default(), vec![Rgb::default(); N]);
        for k in 0..=LAP_FRAMES + 10 {
            let t = k as f32 * DT;
            if k == 0 {
                step(&mut st, &mut out, t, t, 0.0, &ROWS, &p);
            } else {
                step(&mut st, &mut out, t, t - DT, DT, &ROWS, &p);
            }
            assert!(
                out.iter().all(|c| c.2 <= c.0),
                "cold pixel at frame {k}: {:?}",
                out.iter().find(|c| c.2 > c.0)
            );
        }
        assert!(out.iter().any(|c| c.0 > 100), "and it must actually light");
    }

    #[test]
    fn traverse_choices_are_two_four_eight() {
        assert_eq!(traverse_beats(0.0), 2.0);
        assert_eq!(traverse_beats(1.0), 4.0);
        assert_eq!(traverse_beats(2.0), 8.0);
        // Out of range and NaN clamp instead of panicking.
        assert_eq!(traverse_beats(-3.0), 2.0);
        assert_eq!(traverse_beats(99.0), 8.0);
        assert_eq!(traverse_beats(f32::NAN), 2.0);
        assert_eq!(PARAMS[0].choices.len(), TRAV.len());
    }

    /// A shorter traverse arrives sooner: 2 beats wraps at 1 s, 4 at 2 s.
    #[test]
    fn traverse_sets_the_lap_length() {
        for (choice, lap) in [(0.0f32, 60usize), (1.0, 120), (2.0, 240)] {
            let p = params(&[("traverse_beats", choice)]);
            let (mut st, mut out) = (CometState::default(), vec![Rgb::default(); N]);
            run_frames(&mut st, &mut out, lap - 1, &ROWS, &p);
            assert_eq!(st.flash, 0.0, "choice {choice}: arrived early");
            let t = lap as f32 * DT;
            step(&mut st, &mut out, t, t - DT, DT, &ROWS, &p);
            assert!(st.flash > 0.5, "choice {choice}: missed the arrival");
        }
    }

    #[test]
    fn registered_as_a_stateful_effect() {
        let e = crate::rig::effects::find("booth_comet").expect("registered");
        assert!(matches!(e, EffectRef::Stateful(_)));
        assert!(e.is_stateful());
        assert_eq!(e.default_palette(), Some("booth_festival"));
        assert_eq!(e.params().len(), PARAMS.len());
        for d in e.params() {
            assert!(d.min <= d.default && d.default <= d.max, "{}", d.key);
        }
    }
}
