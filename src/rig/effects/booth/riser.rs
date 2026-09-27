//! `booth_riser` — 010-T1.6, the port of WLED's `mode_booth_riser`
//! (`$W/wled00/FX.cpp:7084-7314`, header comment 7084-7106, metadata 7314).
//!
//! The **build register** the rest of the family is missing. Every other
//! booth effect reacts to what just happened; Riser reads the grid *ahead*
//! and shows the room where the "1" is. Over the last N bars of a phrase a
//! warm lit region climbs out from the centre of each row, its leading edge
//! reaching the row ends exactly on the downbeat, eased so it starts slow
//! and accelerates into the boundary. On the boundary a warm-white bloom
//! fires, the fill recedes back to centre *under cover of the bloom* (the
//! `release` tail — there is no hard cut anywhere), and the picture relaxes
//! to a calm three-lobe rest field. Then it climbs again.
//!
//! Foresight, not reaction; warm, slow, non-strobe (`$W/CLAUDE.md`). The
//! climb is the event, which is why the rest field is *ducked* by
//! `1 − 0.35·rise` while it runs: the contrast makes the build read bigger
//! than raw brightness ever could.
//!
//! ## Where the picture comes from
//!
//! Riser reuses Booth Field 2's spine verbatim (`FX.cpp:6125-6330`): the
//! `K = 3` interfering lobes whose amplitudes and centres cycle on
//! `lobe_beats · {1,2,3}` and `{2,3,4}` with the offsets `{0.10, 0.37,
//! 0.71}` / `{0.13, 0.58, 0.86}`, width `0.34`, normalised by `1.5`, times
//! a gentle macro breath. Riser's lobe falloff is the **smoothstep** form
//! `g²(3−2g)` rather than Field 2's raised cosine — a deliberate WLED
//! change (identical after the blur, and it kills a `cosf` per pixel).
//! On top of that spine come the three things that make it Riser: the climb
//! fraction, the centre-out fill mask, and the bloom-and-settle release.
//!
//! ## What was dropped (spec 010 decision 3, plan §B intro)
//!
//! - **The whole mic beat engine** — `ibi[16]` / median / octave fold,
//!   `period`, `phase`, `beatCount`, and with it `prevPeak`. The show clock
//!   *is* the grid, so `beats` comes from `shared::phase::beats` and the
//!   phrase boundary from `shared::crossed`, both always valid.
//! - **`djValid`, `gridOffset` and the deck-lock easing.** Nothing to ease
//!   onto any more.
//! - **The "Cause A" and "Cause C" first-frame seeds**
//!   (`$W` commit `310806ba`: `if (!st.inited) st.gridOffset = e;` and
//!   `st.period = 60000/djBpm;`). Both existed *only* to seed the mic beat
//!   tracker and the grid offset so the first visible frame was not drawn
//!   from a cold `period = 500 ms` / `gridOffset = 0` — they are moot here,
//!   because neither quantity exists: the show clock is correct on frame
//!   one. `st.inited` goes with them. The third seed, **"Cause B"**
//!   (`if (!st.inited) st.fluxBase = flux;`), is handled *upstream*: the
//!   flux baseline lives in the onset detector, which seeds it on the first
//!   hop that carries any flux (010-T0.4 implementation log — and that fix
//!   is strictly better than WLED's, which seeded it to a zero spectrum).
//!   So [`RiserState`] keeps no `prevFft` / `fluxBase` of its own and reads
//!   `AudioBands::flux_norm` directly.
//! - **The `djValid ? 1.0 : 0.7` mic-mode factors** on the bloom magnitude
//!   and the `djValid ? 320 : 440 ms` flash decay → the deck values (1.0,
//!   320 ms). There is no degraded clock to apologise for.
//! - **The "WLED palette" checkbox.** In rmap the fixture's palette *is*
//!   the palette: `bf_color(useWled, phase)` becomes `palette.sample(phase)`
//!   (`bf_color`'s Night-Arc remap branch is data in 010, not a global, and
//!   does not exist at this level).
//! - `prevPf` / `prevBarCount`, the two wrap detectors. `crossed(input,
//!   phrase_beats)` is the same edge computed on unclamped show time, so it
//!   also survives a stalled frame that skipped a whole phrase. `have_edge`
//!   stays: the first frame must not fire a boundary.
//!
//! ## Phrase origin
//!
//! WLED's honest limit was "with DJ-Link locked the climb lands on the
//! deck's TRUE downbeat; on mic the phrase origin is arbitrary, so the
//! climb is plausibly spaced but its '1' is a guess." In rmap that caveat
//! becomes a different, smaller one: the phrase origin is **bar 0 of the
//! show clock**, so *the tap sets the 1*. Tap on the downbeat and the climb
//! lands on the downbeat; tap anywhere else and it lands wherever you
//! tapped. A re-anchoring tap moves musical time by at most a bar, which
//! can double or skip one boundary — same as every other bar-locked pattern
//! in the tree.
//!
//! ## Rows and coordinates
//!
//! `x` is **visual** (`shared::row_x`, so a `reversed` row reads
//! left-to-right as the audience sees it) and the write goes to the buffer
//! offset, exactly as Comet does. The lobe field and the centre-out mask are
//! both symmetric about `x = 0.5`, so this only matters for a reversed row —
//! where it matters correctly, unlike WLED's own double flip
//! (`x = 1 − i/(len−1)` *and* `idx = start + len−1−i`), which cancels out to
//! wire order.

use super::shared::{
    WARM_BLOOM, WARM_WHITE, black_floor_sum, blend, blur1d, ema, nscale8, row_offset, row_x,
    rows_or_single, smootherstep, warm_add,
};
use crate::rig::effects::shared::phase::{beats, crossed};
use crate::rig::effects::{EffectInput, Palette, ParamDesc, Params, Rgb, StepEffect};

/// `BR_BARS[3]` — phrase length in bars.
const BARS: [f32; 3] = [4.0, 8.0, 16.0];

/// `BR_SPAN[3]` — the climb occupies the last N bars of the phrase.
const SPAN: [f32; 3] = [2.0, 4.0, 8.0];

/// Beats per bar. 4/4 throughout the family, matching `shared::is_downbeat`.
const BEATS_PER_BAR: f32 = 4.0;

/// `K = 3` interfering lobes, their amplitude/centre cycle multipliers and
/// phase offsets (`FX.cpp:7250-7253`, identical to Field 2's at 6256-6259).
const AMP_MUL: [f32; 3] = [1.0, 2.0, 3.0];
const CTR_MUL: [f32; 3] = [2.0, 3.0, 4.0];
const AMP_OFF: [f32; 3] = [0.10, 0.37, 0.71];
const CTR_OFF: [f32; 3] = [0.13, 0.58, 0.86];

/// Half-width of one lobe in row-fraction (`constexpr float WIDTH`).
const WIDTH: f32 = 0.34;

/// Lobe-sum normaliser (`field / 1.5`). Field 2 narrows this with its build
/// fraction; Riser holds it constant — its build is the *climb*, not a
/// denser field.
const FIELD_DIV: f32 = 1.5;

/// Soft leading edge of the centre-out fill, in row-fraction
/// (`constexpr float FEATHER`). Also the reason "the edge reaches the ends
/// on the 1" is true to within 6 % of the row rather than to the pixel.
const FEATHER: f32 = 0.06;

/// Per-row `blur1d` amount (a FastLED `fract8` amount, not a radius).
const BLUR_AMOUNT: u8 = 40;

/// Riser's black floor: channel **sum** at or below 8 snaps to true black.
/// The per-channel form would eat ~86 % of the rest field's range on amber
/// and leave a visible band (`bf_black_floor`'s own comment, `FX.cpp:5893`;
/// `$W` commit `92c68264` — the rest-field lobe stutter this fixed was the
/// *floor*, not the entry seeding).
const BLACK_FLOOR_SUM: u16 = 8;

/// Seconds for one full walk of the palette (`palPhase += dt / 60000.0f`).
const PAL_WALK_S: f32 = 60.0;

/// `1 / BF_PAL_N` (`FX.cpp:5872`: `BF_PAL` has 4 anchors) — one flux drop
/// steps the palette on by a quarter lap, so a drop changes the *colour* of
/// the room, not just its brightness.
const PAL_DROP_STEP: f32 = 0.25;

/// Bloom envelope decay, seconds: the bounded "hit" vs the gentle settle.
/// WLED's third value (440 ms on the mic fallback) left with `djValid`.
const FLASH_DECAY_HIT_S: f32 = 0.150;
const FLASH_DECAY_SETTLE_S: f32 = 0.320;

/// The release tail runs for two beats — half a bar — so the fill has
/// receded to centre well before the next climb starts
/// (`releaseMs = period * 2`).
const RELEASE_BEATS: f32 = 2.0;

/// Flux-drop gate: `flux_norm` above this, with the fast level above
/// [`DROP_LEVEL_GATE`], no more than once per [`DROP_REFRACTORY_S`].
/// Tuned on WLED's 16 bins / 0..255; rmap's 8 bands will want a bench
/// retune (plan §E risks).
const DROP_FLUX_N: f32 = 1.8;
const DROP_LEVEL_GATE: f32 = 0.35;
const DROP_REFRACTORY_S: f32 = 6.0;

/// Level envelope time constants (`KTAU(500)` / `KTAU(3000)`, in seconds).
const LEVEL_FAST_TAU_S: f32 = 0.5;
const LEVEL_SLOW_TAU_S: f32 = 3.0;

/// Choice `v` into a three-entry table, clamping instead of panicking on an
/// out-of-range or NaN param (a modulator can drive a choice anywhere).
#[inline]
fn pick3(table: [f32; 3], v: f32) -> f32 {
    let i = if v.is_finite() { v.round() } else { 0.0 };
    table[i.clamp(0.0, 2.0) as usize]
}

/// The climb fraction at phrase position `pf`: `0` until the last
/// `span_frac` of the phrase, then smootherstep to `1` at the boundary.
///
/// Split out of `step` so a test can probe "`rise == 0` outside the span"
/// directly rather than inferring it from pixels. The `is_nan` arm spells
/// out what WLED's `if (pf > 1 - spanFrac)` did by accident: a NaN phrase
/// position must leave the climb dark, not light it.
#[inline]
fn rise_at(pf: f32, span_frac: f32) -> f32 {
    let start = 1.0 - span_frac;
    if span_frac <= 0.0 || pf.is_nan() || pf <= start {
        return 0.0;
    }
    smootherstep((pf - start) / span_frac)
}

/// Params, in picker order. Ranges and defaults are WLED's `@` string
/// (`sx=128,ix=210,c1=128,c2=40,c3=14,o1=1,o2=0,o3=0`) pushed through the
/// C++'s own decoding:
///
/// | key | WLED slot | C++ | range | default |
/// |---|---|---|---|---|
/// | `phrase_bars` | `speed` 128 | `BR_BARS[(128·3)/256] = BR_BARS[1]` | choice {4,8,16} | 8 bars (index 1) |
/// | `build_depth` | `intensity` 210 | `intensity/255` | 0–1 | 0.82 |
/// | `build_span` | `custom1` 128 | `BR_SPAN[(128·3)/256] = BR_SPAN[1]` | choice {2,4,8} | 4 bars (index 1) |
/// | `rest_level` | `custom2` 40 | `custom2/255` | 0–1 | 0.16 |
/// | `bloom` | `custom3` 14 | `custom3/20` | 0–1 | 0.70 |
/// | `flux_drops` | `check1` 1 | bool | off/on | on |
/// | `release_hit` | `check2` 0 | bool | off/on | off |
///
/// `build_span` is clamped to `phrase_bars` **at use**, not here: the two
/// are independent choices and the UI must not silently rewrite one when
/// the other moves. `bloom`'s WLED slider is the 5-bit `custom3`, so
/// `c3/20` could reach 1.55 — its only reader clamps it (`flashAmt > 1 ? 1
/// : flashAmt`), so `0..1` loses nothing. `check3` ("WLED palette") is gone:
/// in rmap the fixture's palette is the palette.
const PARAMS: [ParamDesc; 7] = [
    ParamDesc {
        key: "phrase_bars",
        label: "Phrase",
        min: 0.0,
        max: 2.0,
        default: 1.0,
        unit: "",
        choices: &["4 bars", "8 bars", "16 bars"],
    },
    ParamDesc {
        key: "build_depth",
        label: "Build depth",
        min: 0.0,
        max: 1.0,
        default: 0.82,
        unit: "",
        ..ParamDesc::BASE
    },
    ParamDesc {
        key: "build_span",
        label: "Build span",
        min: 0.0,
        max: 2.0,
        default: 1.0,
        unit: "",
        choices: &["2 bars", "4 bars", "8 bars"],
    },
    ParamDesc {
        key: "rest_level",
        label: "Rest level",
        min: 0.0,
        max: 1.0,
        default: 0.16,
        unit: "",
        ..ParamDesc::BASE
    },
    ParamDesc {
        key: "bloom",
        label: "Bloom",
        min: 0.0,
        max: 1.0,
        default: 0.70,
        unit: "",
        ..ParamDesc::BASE
    },
    ParamDesc {
        key: "flux_drops",
        label: "Flux drops",
        min: 0.0,
        max: 1.0,
        default: 1.0,
        unit: "",
        choices: &["off", "on"],
    },
    ParamDesc {
        key: "release_hit",
        label: "Release hit",
        min: 0.0,
        max: 1.0,
        default: 0.0,
        unit: "",
        choices: &["off", "on"],
    },
];

/// Riser's per-fixture state, owned by `RigRuntime` (010-T0.2).
///
/// Small, because the rest field is **closed-form in `beats`** — the lobes
/// carry no state at all, which is what lets a scrubbed or re-anchored show
/// clock land Riser in a coherent picture immediately. What is left is the
/// two envelopes (`flash`, `release`), the palette walk, the two level
/// smoothers and the drop refractory.
#[derive(Default)]
pub struct RiserState {
    /// Bloom envelope, `1.0` on a phrase boundary or a drop, decaying to 0.
    flash: f32,
    /// Post-boundary fill collapse, eased `1 → 0` over [`RELEASE_BEATS`].
    release: f32,
    /// Slow palette walk, one lap per [`PAL_WALK_S`], plus a quarter lap per
    /// flux drop.
    pal_phase: f32,
    /// Level EMA, τ 0.5 s (`KTAU(500)`).
    level_fast: f32,
    /// Level EMA, τ 3 s (`KTAU(3000)`).
    level_slow: f32,
    /// Show time of the last flux drop; `None` until the first one, so the
    /// refractory does not suppress it.
    last_drop_t: Option<f32>,
    /// `false` only on the very first step: suppresses the phrase boundary
    /// (WLED's `haveEdge`).
    have_edge: bool,
}

pub struct Riser;

impl StepEffect for Riser {
    type State = RiserState;

    fn id(&self) -> &'static str {
        "booth_riser"
    }

    fn name(&self) -> &'static str {
        "Booth Riser"
    }

    fn description(&self) -> &'static str {
        "A warm region climbs out of the centre and lands on the phrase."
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
        // `out` is a fresh buffer every step: pixels outside every row would
        // otherwise keep whatever was there.
        out.fill(Rgb(0, 0, 0));

        let phrase_bars = pick3(BARS, params.get(&PARAMS[0]));
        let build_depth = params.get(&PARAMS[1]).clamp(0.0, 1.0);
        let span_bars = pick3(SPAN, params.get(&PARAMS[2])).min(phrase_bars);
        let rest_level = params.get(&PARAMS[3]).clamp(0.0, 1.0);
        let bloom = params.get(&PARAMS[4]).clamp(0.0, 1.0);
        let flux_drops = params.get(&PARAMS[5]) >= 0.5;
        let release_hit = params.get(&PARAMS[6]) >= 0.5;

        let dt = if input.dt_secs.is_finite() {
            input.dt_secs.max(0.0)
        } else {
            0.0
        };
        let phrase_beats = phrase_bars * BEATS_PER_BAR;
        let span_frac = (span_bars * BEATS_PER_BAR) / phrase_beats;

        // ---- audio ------------------------------------------------------
        // `flux_norm` is the detector's baseline-normalised spectral flux
        // (010-T0.4), which is why Riser carries no `prevFft`/`fluxBase`.
        // With no audio provider both are 0: the field still breathes on
        // `energy = 0.55`, and no drop can fire.
        let (level, flux_norm) = input
            .audio
            .map_or((0.0, 0.0), |a| (a.level.clamp(0.0, 1.0), a.flux_norm));
        st.level_fast = ema(st.level_fast, level, LEVEL_FAST_TAU_S, dt);
        st.level_slow = ema(st.level_slow, level, LEVEL_SLOW_TAU_S, dt);

        // ---- phrase position + climb ------------------------------------
        let cycles = beats(input) / phrase_beats;
        let pf = if cycles.is_finite() {
            cycles - cycles.floor()
        } else {
            0.0
        };
        let rise = rise_at(pf, span_frac);

        // ---- phrase boundary -> bloom + release -------------------------
        // Once per frame, on the show clock's own grid line: a stalled frame
        // that swallowed a whole phrase still fires exactly one boundary.
        if st.have_edge && crossed(input, phrase_beats).is_some() {
            st.flash = 1.0;
            st.release = 1.0;
        }
        st.have_edge = true;

        // Bonus: a genuine flux drop, with its own refractory and a palette
        // step. WLED's `djValid ||` short-circuit on the level gate went
        // with `djValid`, so the gate always applies. A show clock scrubbed
        // *backwards* re-arms rather than locking the drop out for 6 s.
        let t = input.t_secs;
        let refractory_ok = st
            .last_drop_t
            .is_none_or(|p| !(0.0..DROP_REFRACTORY_S).contains(&(t - p)));
        if flux_drops && flux_norm > DROP_FLUX_N && st.level_fast > DROP_LEVEL_GATE && refractory_ok
        {
            st.flash = 1.0;
            st.last_drop_t = Some(t);
            st.pal_phase += PAL_DROP_STEP;
        }

        // ---- slow visual state (C++ order: set, then decay) -------------
        st.pal_phase = (st.pal_phase + dt / PAL_WALK_S).rem_euclid(1.0);
        let flash_decay_s = if release_hit {
            FLASH_DECAY_HIT_S
        } else {
            FLASH_DECAY_SETTLE_S
        };
        if st.flash > 0.0 {
            st.flash = (st.flash - dt / flash_decay_s).max(0.0);
        }
        // The fill recedes over two beats of *musical* time, so it still
        // covers half a bar when the tempo changes.
        let period_s = 60.0 / input.bpm.max(1.0);
        if st.release > 0.0 {
            st.release = (st.release - dt / (RELEASE_BEATS * period_s)).max(0.0);
        }

        // Effective fill: the climb while it is rising, then the receding
        // release tail — which is what covers the collapse, so the boundary
        // is a bloom and a settle rather than a cut.
        let fill = if st.release > rise {
            smootherstep(st.release)
        } else {
            rise
        };

        // ---- calm rest field (Booth Field 2's spine) --------------------
        let macro_breath = 0.7 + 0.3 * smootherstep(0.5 - 0.5 * (std::f32::consts::TAU * pf).cos());
        // `lobe_beats` is the shared field renderer's floor (`FX.cpp:5793`):
        // never cycle the lobes faster than 16 beats. A no-op for all three
        // phrase choices (16/32/64), kept so the lobes stay identical if a
        // shorter phrase is ever added.
        let lobe_beats = phrase_beats.max(16.0);
        let tb = beats(input);
        let mut amp = [0.0f32; 3];
        let mut ctr = [0.0f32; 3];
        for k in 0..3 {
            let ap = tb / (lobe_beats * AMP_MUL[k]) + AMP_OFF[k];
            amp[k] = smootherstep(0.5 - 0.5 * (std::f32::consts::TAU * ap).cos());
            let cp = tb / (lobe_beats * CTR_MUL[k]) + CTR_OFF[k];
            ctr[k] = 0.5 + 0.45 * (std::f32::consts::TAU * cp).sin();
        }
        let lvl = 0.5 * st.level_fast + 0.5 * st.level_slow;
        let energy = 0.55 + 0.45 * lvl;

        // ---- render, per row --------------------------------------------
        let rows = rows_or_single(input, n);
        for (r, row) in rows.iter().enumerate() {
            if row.len == 0 {
                continue;
            }
            let off = row_offset(r);
            let slice = &mut out[row.start..row.start + row.len];
            for (i, px) in slice.iter_mut().enumerate() {
                let x = row_x(i, row);
                let xs = x + off;

                // Calm rest field: three smoothstep lobes, normalised.
                let mut field = 0.0f32;
                for k in 0..3 {
                    let dxn = (xs - ctr[k]).abs() / WIDTH;
                    if dxn < 1.0 {
                        let g = 1.0 - dxn;
                        field += amp[k] * g * g * (3.0 - 2.0 * g);
                    }
                }
                let field = (field / FIELD_DIV).clamp(0.0, 1.0);
                // Duck the rest field as the climb rises: the contrast is
                // what makes the build read bigger.
                let base = (field * macro_breath * energy).clamp(0.0, 1.0)
                    * rest_level
                    * (1.0 - 0.35 * rise);

                // Centre-out climb: the lit region grows from x = 0.5 and
                // its leading edge reaches the ends on the "1".
                // `smootherstep` clamps, which is `bf_smooth(bf_clamp01(..))`.
                let edge = 0.5 * fill;
                let d = (x - 0.5).abs();
                let fill_mask = smootherstep((edge - d) / FEATHER);

                // Screen blend: the climb rises OUT of the warm field, it
                // never hard-overwrites it.
                let bri = (base + fill_mask * build_depth * (1.0 - base)).clamp(0.0, 1.0);
                let mut c = palette.sample(st.pal_phase + 0.12 * x);
                // Edge heat: quadratic in `rise`, so the leading edge only
                // warms toward white near the top of the climb.
                let heat = (fill_mask * rise * rise * 90.0) as u8;
                if heat > 0 {
                    c = blend(c, WARM_WHITE, heat);
                }
                // Non-video scale: warm colour fades cleanly to true black.
                *px = nscale8(c, (bri * 255.0) as u8);
            }
            blur1d(&mut out[row.start..row.start + row.len], BLUR_AMOUNT);
        }

        // ---- warm-white bloom on the "1", additive AFTER the blur -------
        // (so the white is not smeared away), then the speck floor.
        let fmag = if release_hit { 1.4 } else { 1.0 };
        let fv = if st.flash > 0.0 {
            (smootherstep(st.flash) * bloom * fmag * 200.0).min(255.0) as u8
        } else {
            0
        };
        for px in out.iter_mut() {
            let mut c = *px;
            // Skip the degenerate red tail: below 5, `fv·0.6` is 2 and the
            // "white" is just a red speck.
            if fv > 4 {
                c = warm_add(c, fv as f32, WARM_BLOOM);
            }
            *px = black_floor_sum(c, BLACK_FLOOR_SUM);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::rig::effects::shared::rows::RowView;
    use crate::rig::effects::{AudioBands, EffectRef, palettes};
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
    /// Defaults at 120 BPM: an 8-bar phrase is 32 beats = 16 s = 960 frames.
    const PHRASE_FRAMES: usize = 960;

    fn pal() -> &'static Palette {
        palettes::find("booth_festival").expect("builtin")
    }

    fn params(p: &[(&str, f32)]) -> HashMap<String, f32> {
        p.iter().map(|(k, v)| (k.to_string(), *v)).collect()
    }

    fn frame<'a>(
        t: f32,
        prev_t: f32,
        dt: f32,
        rows: &'a [RowView],
        audio: Option<&'a AudioBands>,
    ) -> EffectInput<'a> {
        EffectInput {
            t_secs: t,
            prev_t_secs: prev_t,
            dt_secs: dt,
            bpm: 120.0,
            rows,
            audio,
            ..EffectInput::STILL
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn step(
        st: &mut RiserState,
        out: &mut [Rgb],
        t: f32,
        prev_t: f32,
        dt: f32,
        rows: &[RowView],
        p: &HashMap<String, f32>,
        audio: Option<&AudioBands>,
    ) {
        Riser.step(
            st,
            &frame(t, prev_t, dt, rows, audio),
            &Params::new(p),
            pal(),
            out,
        );
    }

    /// Frame `k` of a 60 Hz run from `t = 0`; frame 0 has the runtime's
    /// first-frame semantics (`dt = 0`, `prev_t == t`).
    fn one(
        st: &mut RiserState,
        out: &mut [Rgb],
        k: usize,
        rows: &[RowView],
        p: &HashMap<String, f32>,
        audio: Option<&AudioBands>,
    ) {
        let t = k as f32 * DT;
        if k == 0 {
            step(st, out, t, t, 0.0, rows, p, audio);
        } else {
            step(st, out, t, t - DT, DT, rows, p, audio);
        }
    }

    /// Run frames `0..=frames` and return the last picture.
    fn run(frames: usize, rows: &[RowView], p: &HashMap<String, f32>) -> Vec<Rgb> {
        let (mut st, mut out) = (RiserState::default(), vec![Rgb::default(); N]);
        for k in 0..=frames {
            one(&mut st, &mut out, k, rows, p, None);
        }
        out
    }

    fn sum(c: Rgb) -> f32 {
        c.0 as f32 + c.1 as f32 + c.2 as f32
    }

    /// The step contract: no panic at any length, `out.len()` untouched.
    #[test]
    fn any_length_and_no_geometry() {
        let p = params(&[]);
        for n in [0usize, 1, 60, 1000] {
            let mut st = RiserState::default();
            let mut out = vec![Rgb(9, 9, 9); n];
            for k in 0..3 {
                // No rows at all: the degrade rule gives one row of `n`.
                one(&mut st, &mut out, k, &[], &p, None);
                assert_eq!(out.len(), n, "n = {n}, step {k}");
            }
        }
        // Rows that do not match the pixel count degrade, they never index
        // past the end.
        let mut st = RiserState::default();
        let mut out = vec![Rgb::default(); 60];
        for k in 0..3 {
            one(&mut st, &mut out, k, &ROWS, &p, None);
        }
        assert_eq!(out.len(), 60);
    }

    /// Step-determinism: the same history gives the same bytes, which is
    /// what makes a golden hold.
    #[test]
    fn deterministic_for_the_same_history() {
        let p = params(&[]);
        for at in [240usize, PHRASE_FRAMES, PHRASE_FRAMES + 12] {
            assert_eq!(run(at, &ROWS, &p), run(at, &ROWS, &p), "frame {at}");
        }
    }

    /// `rise` is exactly 0 for the whole phrase up to the span, and rises
    /// monotonically to 1 inside it.
    #[test]
    fn rise_is_zero_outside_the_span() {
        // Default: an 8-bar phrase with a 4-bar span -> the last half.
        let span = 0.5;
        for k in 0..=50 {
            let pf = k as f32 / 100.0; // 0.00 .. 0.50
            assert_eq!(rise_at(pf, span), 0.0, "pf = {pf}");
        }
        assert!(rise_at(0.75, span) > 0.49 && rise_at(0.75, span) < 0.51);
        assert!(rise_at(0.999, span) > 0.999);
        let mut prev = 0.0;
        for k in 50..=100 {
            let v = rise_at(k as f32 / 100.0, span);
            assert!(v >= prev - 1e-6, "not monotone at {k}");
            prev = v;
        }
        // A degenerate span never lights the climb.
        assert_eq!(rise_at(0.99, 0.0), 0.0);
    }

    /// ...and with no climb the build depth changes nothing at all: outside
    /// the span the picture is the rest field, byte for byte.
    #[test]
    fn outside_the_span_build_depth_is_inert() {
        // pf = 0.25 of the default 8-bar phrase, well before the span.
        let at = PHRASE_FRAMES / 4;
        let deep = run(at, &ROWS, &params(&[("build_depth", 0.82)]));
        let flat = run(at, &ROWS, &params(&[("build_depth", 0.0)]));
        assert_eq!(deep, flat, "the climb leaked outside its span");
        assert!(
            deep.iter().any(|c| sum(*c) > 0.0),
            "and the rest field must actually be lit"
        );
    }

    /// The fill edge is exactly where the maths says: at `rise = 0.5` the
    /// lit region covers the middle half, so the outer quarter of every row
    /// is still pure rest field; on the last frame before the boundary the
    /// climb has reached the outermost 6 %.
    #[test]
    fn the_fill_edge_reaches_the_row_ends_on_the_boundary() {
        let deep = params(&[("build_depth", 0.82)]);
        let flat = params(&[("build_depth", 0.0)]);

        // --- mid-climb: pf = 0.75, rise = smootherstep(0.5) = 0.5 ---------
        let mid = PHRASE_FRAMES * 3 / 4;
        let (a, b) = (run(mid, &ROWS, &deep), run(mid, &ROWS, &flat));
        for row in &ROWS {
            // `edge = 0.25`, so the mask is 0 for x < 0.25; one pixel of
            // blur bleed either side.
            let outer = ((0.24 * (row.len - 1) as f32) as usize).saturating_sub(1);
            for i in 0..outer {
                assert_eq!(
                    a[row.start + i],
                    b[row.start + i],
                    "row at {}: the fill reached x = {:.3} at rise 0.5",
                    row.start,
                    row_x(i, row)
                );
            }
            // ...and it is unmistakably present just inside the edge.
            let inside = (0.30 * (row.len - 1) as f32) as usize;
            assert!(
                sum(a[row.start + inside]) > sum(b[row.start + inside]) + 8.0,
                "row at {}: no climb just inside the edge",
                row.start
            );
        }

        // --- the frame before the boundary: rise ~ 1, edge ~ 0.5 ----------
        let last = PHRASE_FRAMES - 1;
        let (a, b) = (run(last, &ROWS, &deep), run(last, &ROWS, &flat));
        for row in &ROWS {
            // The outermost 6 % is the feather: lit, but not at full depth.
            let probe = (0.03 * (row.len - 1) as f32).round() as usize;
            for i in [probe, row.len - 1 - probe] {
                assert!(
                    sum(a[row.start + i]) > sum(b[row.start + i]),
                    "row at {}: the climb never reached x = {:.3}",
                    row.start,
                    row_x(i, row)
                );
            }
        }
    }

    /// The boundary arms both envelopes, once, on the grid line itself.
    #[test]
    fn the_phrase_boundary_fires_the_bloom_and_the_release() {
        let p = params(&[]);
        let (mut st, mut out) = (RiserState::default(), vec![Rgb::default(); N]);
        for k in 0..PHRASE_FRAMES {
            one(&mut st, &mut out, k, &ROWS, &p, None);
        }
        assert_eq!(st.flash, 0.0, "nothing should have fired yet");
        assert_eq!(st.release, 0.0);
        one(&mut st, &mut out, PHRASE_FRAMES, &ROWS, &p, None);
        assert!(st.flash > 0.9, "the boundary must light the bloom");
        assert!(st.release > 0.9, "and start the collapse");
    }

    /// The release tail covers the collapse: after the boundary the centre
    /// pixel never drops by more than 40 % of its peak in one frame, and it
    /// holds near full for the first half-second — the bloom fires, the fill
    /// recedes under it, there is no hard cut.
    #[test]
    fn the_release_covers_the_collapse() {
        let p = params(&[]);
        let (mut st, mut out) = (RiserState::default(), vec![Rgb::default(); N]);
        const PROBE: usize = 74; // centre of row 0 (x = 0.497)

        for k in 0..PHRASE_FRAMES {
            one(&mut st, &mut out, k, &ROWS, &p, None);
        }
        let before = sum(out[PROBE]);
        assert!(before > 100.0, "the climb should be at full here");

        // Two beats at 120 BPM = 1 s = 60 frames.
        let mut series = Vec::with_capacity(61);
        for k in PHRASE_FRAMES..=PHRASE_FRAMES + 60 {
            one(&mut st, &mut out, k, &ROWS, &p, None);
            series.push(sum(out[PROBE]));
        }
        let peak = series[0];
        assert!(peak >= before, "the boundary should bloom, not dim");

        let worst = series
            .windows(2)
            .map(|w| (w[0] - w[1]).max(0.0))
            .fold(0.0f32, f32::max);
        assert!(
            worst <= 0.40 * peak,
            "single-frame collapse of {worst:.1} exceeds 40 % of the {peak:.1} peak"
        );
        // Held up for the first half-second (the bloom plus a full fill).
        for (k, v) in series.iter().take(30).enumerate() {
            assert!(
                *v >= 0.8 * before,
                "frame {k} after the boundary dropped to {v:.1} (pre-boundary {before:.1})"
            );
        }
        // ...and it does eventually recede to centre.
        assert!(
            series[60] < 0.5 * before,
            "the fill never collapsed: {:.1}",
            series[60]
        );
    }

    /// `rest_level = 0` with no climb and no bloom is *exact* black — the
    /// sum floor snaps the residue, it does not leave a dim amber haze.
    #[test]
    fn rest_level_zero_is_exact_black() {
        let at = PHRASE_FRAMES / 4; // pf = 0.25, rise = 0
        let dark = run(at, &ROWS, &params(&[("rest_level", 0.0)]));
        assert!(
            dark.iter().all(|c| *c == Rgb(0, 0, 0)),
            "residue: {:?}",
            dark.iter().find(|c| **c != Rgb(0, 0, 0))
        );
        // The same frame at the default rest level is not black, so the
        // assertion above is about `rest_level` and not about the frame.
        let lit = run(at, &ROWS, &params(&[]));
        assert!(lit.iter().any(|c| *c != Rgb(0, 0, 0)));
    }

    /// A flux drop fires the bloom and steps the palette a quarter lap,
    /// once, then holds off for six seconds.
    #[test]
    fn flux_drops_fire_once_then_respect_the_refractory() {
        // A 16-bar phrase at 120 BPM is 32 s, so no phrase boundary can
        // interfere with the window under test.
        let p = params(&[("phrase_bars", 2.0), ("flux_drops", 1.0)]);
        let quiet = AudioBands {
            level: 1.0,
            ..AudioBands::default()
        };
        let hit = AudioBands {
            level: 1.0,
            flux_norm: 2.5,
            ..AudioBands::default()
        };

        let (mut st, mut out) = (RiserState::default(), vec![Rgb::default(); N]);
        // Warm the level envelope past the 0.35 gate (~13 frames at τ 0.5 s).
        for k in 0..60 {
            one(&mut st, &mut out, k, &ROWS, &p, Some(&quiet));
        }
        assert!(st.level_fast > DROP_LEVEL_GATE, "level gate not warmed");
        assert_eq!(st.flash, 0.0, "nothing should have fired on flux 0");
        let pal_before = st.pal_phase;

        one(&mut st, &mut out, 60, &ROWS, &p, Some(&hit));
        assert!(st.flash > 0.9, "the drop must light the bloom");
        let stepped = st.pal_phase - pal_before;
        assert!(
            (stepped - (PAL_DROP_STEP + DT / PAL_WALK_S)).abs() < 1e-5,
            "palette stepped by {stepped} (want a quarter lap plus one frame of walk)"
        );

        // Held flux for the next four seconds: exactly one more step would
        // be a double fire, none is correct.
        let pal_after = st.pal_phase;
        for k in 61..=300 {
            one(&mut st, &mut out, k, &ROWS, &p, Some(&hit));
        }
        let walked = st.pal_phase - pal_after;
        assert!(
            (walked - 240.0 * DT / PAL_WALK_S).abs() < 1e-3,
            "the refractory let a second drop through: {walked}"
        );

        // Past six seconds it re-arms.
        for k in 301..=420 {
            one(&mut st, &mut out, k, &ROWS, &p, Some(&hit));
        }
        let rearmed = st.pal_phase - pal_after;
        assert!(
            rearmed > PAL_DROP_STEP,
            "the drop never re-armed after the refractory: {rearmed}"
        );

        // With the toggle off nothing fires however loud the flux.
        let off = params(&[("phrase_bars", 2.0), ("flux_drops", 0.0)]);
        let (mut st, mut out) = (RiserState::default(), vec![Rgb::default(); N]);
        for k in 0..=200 {
            one(&mut st, &mut out, k, &ROWS, &off, Some(&hit));
        }
        assert_eq!(st.flash, 0.0);
        assert!(st.pal_phase < 0.25, "the palette stepped with drops off");
    }

    /// `release_hit` is the bounded "hit": a shorter, brighter bloom.
    #[test]
    fn release_hit_shortens_the_flash() {
        let run_to = |hit: f32, extra: usize| {
            let p = params(&[("release_hit", hit)]);
            let (mut st, mut out) = (RiserState::default(), vec![Rgb::default(); N]);
            for k in 0..=PHRASE_FRAMES + extra {
                one(&mut st, &mut out, k, &ROWS, &p, None);
            }
            (st.flash, out)
        };
        // 12 frames = 0.2 s: past the 150 ms hit, well inside the 320 ms settle.
        let (hit_flash, _) = run_to(1.0, 12);
        let (settle_flash, _) = run_to(0.0, 12);
        assert_eq!(hit_flash, 0.0, "the hit should be spent by 0.2 s");
        assert!(
            settle_flash > 0.3,
            "the settle should still be running: {settle_flash}"
        );
        // ...and brighter while it lasts (fmag 1.4).
        let (_, hit_px) = run_to(1.0, 1);
        let (_, settle_px) = run_to(0.0, 1);
        let brighter = hit_px
            .iter()
            .zip(&settle_px)
            .filter(|(a, b)| sum(**a) > sum(**b))
            .count();
        assert!(
            brighter > N / 2,
            "the hit bloom was not brighter: {brighter}"
        );
    }

    /// The booth stays warm: on `booth_festival` no pixel ever goes cool.
    /// The bloom is warm white (255, 224, 170) and the palette's purple
    /// whisper is entry 14, which a two-phrase run's palette walk never
    /// reaches — this pins both.
    #[test]
    fn never_cooler_than_the_palette() {
        let p = params(&[]);
        let (mut st, mut out) = (RiserState::default(), vec![Rgb::default(); N]);
        for k in 0..=PHRASE_FRAMES + 30 {
            one(&mut st, &mut out, k, &ROWS, &p, None);
            assert!(
                out.iter().all(|c| (c.2 as f32) <= 1.25 * c.0 as f32 + 1.0),
                "cold pixel at frame {k}: {:?}",
                out.iter().find(|c| (c.2 as f32) > 1.25 * c.0 as f32 + 1.0)
            );
        }
        assert!(out.iter().any(|c| c.0 > 100), "and it must actually light");
    }

    #[test]
    fn choices_decode_to_the_wled_tables() {
        assert_eq!(pick3(BARS, 0.0), 4.0);
        assert_eq!(pick3(BARS, 1.0), 8.0);
        assert_eq!(pick3(BARS, 2.0), 16.0);
        assert_eq!(pick3(SPAN, 0.0), 2.0);
        assert_eq!(pick3(SPAN, 1.0), 4.0);
        assert_eq!(pick3(SPAN, 2.0), 8.0);
        // Out of range and NaN clamp instead of panicking.
        assert_eq!(pick3(BARS, -7.0), 4.0);
        assert_eq!(pick3(BARS, 99.0), 16.0);
        assert_eq!(pick3(SPAN, f32::NAN), 2.0);
        assert_eq!(PARAMS[0].choices.len(), BARS.len());
        assert_eq!(PARAMS[2].choices.len(), SPAN.len());
    }

    /// `build_span` is clamped to the phrase at use: an 8-bar span inside a
    /// 4-bar phrase climbs across the whole phrase, it does not wrap.
    #[test]
    fn build_span_clamps_to_the_phrase() {
        // 4-bar phrase (16 beats = 8 s = 480 frames), 8-bar span.
        let p = params(&[("phrase_bars", 0.0), ("build_span", 2.0)]);
        let quarter = run(120, &ROWS, &p); // pf = 0.25, inside a full-phrase span
        let flat = run(
            120,
            &ROWS,
            &params(&[
                ("phrase_bars", 0.0),
                ("build_span", 2.0),
                ("build_depth", 0.0),
            ]),
        );
        assert_ne!(
            quarter, flat,
            "a span clamped to the phrase should already be climbing at pf 0.25"
        );
    }

    #[test]
    fn registered_as_a_stateful_effect() {
        let e = crate::rig::effects::find("booth_riser").expect("registered");
        assert!(matches!(e, EffectRef::Stateful(_)));
        assert!(e.is_stateful());
        assert_eq!(e.default_palette(), Some("booth_festival"));
        assert_eq!(e.params().len(), PARAMS.len());
        for d in e.params() {
            assert!(d.min <= d.default && d.default <= d.max, "{}", d.key);
        }
    }
}
