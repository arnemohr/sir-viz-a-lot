//! `booth_embers` — 010-T1.3, the port of WLED's `mode_booth_embers`
//! (`$W/wled00/FX.cpp:7986-8168`, header comment 7967-7985, the `BE_HEAT`
//! ramp at 7965, metadata `_data_FX_MODE_BOOTH_EMBERS` at 8170).
//!
//! The family's **breakdown / afterglow** register, and the only member
//! that is a field of *points* rather than a wash or a moving locus: coals
//! over a bonfire. A pool of up to [`NE`] sparks drifts slowly along the
//! rows and **cools with age** — pale gold → amber → ember-red → true
//! black over one to three seconds — so a spark's colour *is* its
//! temperature, not a hue rotation. Sparks composite **additively**
//! (`add_sat`), so two embers crossing brighten rather than replace, the
//! way real coals pile up. Spawn density follows the room's energy, which
//! is what makes the field breathe *without* a beat: sparse lonely embers
//! in a deep breakdown, a denser shimmer as the energy returns.
//!
//! ## Kept, dropped, and why
//!
//! **Dropped** (spec 010 decision 3, plan §B intro):
//!
//! - **The whole mic beat engine** — `ibi[16]` / median / octave fold,
//!   `period`, `phase`, `beatCount`, `prevPeak`/`samplePeak`, the
//!   `gridOffset` easing onto DJ-Link and every `djValid` branch. The show
//!   clock *is* the grid, so the 8th-note spawn lock is
//!   `shared::crossed(input, 0.5)` and is *always* available — in WLED the
//!   quantise checkbox only did anything when a deck was locked
//!   (`if (quantise && djValid)`), here it is a plain taste switch between
//!   a grid and a free accumulator.
//! - **`prevFft[16]` / `fluxBase`.** 010-T0.4's detector computes
//!   half-wave-rectified spectral flux over its own baseline once, in the
//!   FFT worker, and hands it over as `AudioBands::flux_norm`; recomputing
//!   it per effect would only disagree with everyone else's.
//! - **The "WLED palette" checkbox** (`check3`, default off). In rmap the
//!   fixture's palette *is* the palette, and this effect's default is
//!   `booth_heat` — the port of `BE_HEAT`, WLED's dedicated fire ramp
//!   (`FX.cpp:7965`). `bf_color(true, heat)` becomes "point the fixture at
//!   `booth_festival` instead", which is a worse picture (festival carries
//!   dusty pink, which is not fire) but is now the user's call.
//! - **`prev_eighth` / `have_eighth`** (plan §B3's state list). `crossed`
//!   is the sanctioned edge detector and is silent on a fixture's first
//!   frame by construction (`prev_t_secs == t_secs`), so remembering the
//!   last 8th index would be both dead state and the exact "compare
//!   against a remembered phase" the stateful-effect contract forbids: a
//!   stalled frame skips a whole 8th and a re-anchored clock moves time
//!   backwards.
//! - **`onsets: SeqTracker`** (plan §B3). Verified in the C++: Embers'
//!   only readers of `samplePeak`/`fluxN` are the mic beat detector
//!   (dropped) and the **drop gate**, which reads the per-frame `fluxN`
//!   *level*, not an event. A tracker here would have no `take` site.
//!
//! **Kept:**
//!
//! - `quantise` — 8th-note grid versus free accumulator. Two genuinely
//!   different textures: on the grid the shimmer sits in time, free it is
//!   a Poisson-ish drizzle. A taste param, not a crutch.
//! - `flux_burst` — the drop burst: a volley of 8–10 sparks from the
//!   centre of their rows, blooming outward at 2.5× drift. The gate is
//!   AGC-relative exactly as in the C++: `flux_norm` over 2.4, **and** a
//!   `level` over `1.5·level_slow`, **and** a `level_slow` over 0.04, with
//!   a 6 s refractory. So it works regardless of mic gain, distance or
//!   crowd floor, and cannot fire on a room that is merely
//!   quiet-then-less-quiet.
//!
//! ## Colour: `sample_clamped`, never `sample`
//!
//! `heat` is an **age ramp**, `0` hot → `1` dark, so the palette is
//! sampled with [`Palette::sample_clamped`]. WLED's
//! `ColorFromPalette(BE_HEAT, heat·255, 255, LINEARBLEND)` *wraps*: index
//! 255 blends entry 15 back toward entry 0, i.e. a dying ember flashes
//! bright gold on its last frame. That is a FastLED artefact, not the
//! intent ("fades to true black" is the header comment's own claim), and
//! 010-T0.6 built `booth_heat` for the clamped reading.
//!
//! ## Silence
//!
//! `egate = smootherstep(clamp01(level / 0.06))` gates every spawn path,
//! and `level` is a 400 ms envelope of `AudioBands::level`. **With
//! `audio: None` the target is `0`**, so the envelope decays, `egate`
//! follows it down and the field goes to true black — by design (spec 010
//! D2 supersedes 004-phase-5's "never blackout" *for this family*): an
//! ember field in a silent room is a contradiction. The never-dark idle
//! belongs to a director's QUIET mode (Aurora), not here. The fade is not
//! instant: the envelope needs a couple of time constants to cross the
//! gate's knee, then the last-spawned spark still has its life to run, so
//! "silent room → black" takes roughly `3·0.4 s + spark_life`.
//!
//! ## Rows and coordinates
//!
//! A spark belongs to exactly one row for its whole life and its `x` is
//! **row-normalised visual** `0..1`, mapped to a buffer index with
//! `RowView::buf_from_visual` at the last moment — which is why a spark
//! can never leak across the 150/88/34 seams. Drift is authored in
//! **pixels per second** and converted to row-fraction/s *per row*, so
//! every row drifts at the same physical speed and the 34-px top row does
//! not turn to syrup.

use super::shared::{
    Rng32, RowView, add_sat, black_floor_max, blur1d, ema, nscale8, rows_or_single, smootherstep,
    weighted_row,
};
use crate::rig::effects::shared::phase::crossed;
use crate::rig::effects::{EffectInput, Palette, ParamDesc, Params, Rgb, StepEffect};

/// Live spark slots (`static const uint8_t NE = 24`). A hard pool, not a
/// `Vec`: the spawner recycles the most-decayed slot rather than
/// allocating, so a runaway density costs brightness, never memory.
const NE: usize = 24;

/// Level envelope time constant, seconds (WLED `KTAU(400)`).
const LEVEL_TAU_S: f32 = 0.4;

/// Slow level baseline, seconds (`KTAU(4000)`) — the drop gate's reference.
const LEVEL_SLOW_TAU_S: f32 = 4.0;

/// Room energy at which the silence gate is fully open (`energy / 0.06f`).
/// Below it the field thins out and then stops; at `0` it is black.
const SILENCE_KNEE: f32 = 0.06;

/// Fraction of a spark's life spent in the linear attack; the rest is a
/// smootherstep cool-down (`a < 0.12f ? a/0.12f : bf_smooth(...)`).
const ATTACK_FRAC: f32 = 0.12;

/// Per-spark hue jitter added to `heat` (`0.06f · (seed/255 − 0.5)`), so a
/// handful of coals never read as one synchronised ramp.
const HEAT_JITTER: f32 = 0.06;

/// Drop gate: spectral flux over its own baseline.
const DROP_FLUX_N: f32 = 2.4;
/// Drop gate: how much louder than the 4 s baseline the room must be.
const DROP_LEVEL_RATIO: f32 = 1.5;
/// Drop gate: the "not actually silence" floor on the slow baseline.
const DROP_LEVEL_SLOW_FLOOR: f32 = 0.04;
/// Drop gate: refractory window, seconds of show time.
const DROP_REFRACTORY_S: f32 = 6.0;
/// Drop burst speed multiplier (`driftPx * 2.5f`).
const DROP_SPEED_MUL: f32 = 2.5;
/// Drop burst life scale (`spawnOne(..., 0.8f)`).
const DROP_LIFE_SCALE: f32 = 0.8;

/// Most sparks one 8th-note crossing may spawn (`if (n > 3) n = 3`) — the
/// cap that stops a loud bar oversubscribing 24 slots against a ~2 s life.
const MAX_QUANTISED_SPAWNS: u32 = 3;

/// Per-row `blur1d` amount (a FastLED `fract8` amount, not a radius).
const BLUR_AMOUNT: u8 = 26;

/// Embers' black floor: brightest channel `<= 20` snaps to true black — a
/// gentle snap, because `booth_heat` is already near-black by then.
const BLACK_FLOOR: u8 = 20;

/// Params, in picker order. Ranges and defaults are WLED's `@` string
/// (`sx=90,ix=180,c1=150,c2=140,c3=11,o1=1,o2=1,o3=0`) pushed through the
/// C++'s own `mapf` calls:
///
/// | key | WLED slot | C++ | range | default |
/// |---|---|---|---|---|
/// | `drift_px_s` | `speed` 90 | `mapf(sx,0,255,3,30)` | 3–30 px/s | 12.53 |
/// | `brightness` | `intensity` 180 | `intensity/255` | 0–1 | 0.71 |
/// | `density` | `custom1` 150 | `custom1/255` | 0–1 | 0.59 |
/// | `spark_life_s` | `custom2` 140 | `mapf(c2,0,255,1000,3000)` ms | 1–3 s | 2.1 |
/// | `spark_size_px` | `custom3` 11 | `mapf(c3,0,**31**,1.5,4)` | 1.5–4 px | 2.39 |
/// | `quantise` | `check2` 1 | bool | off/on | on |
/// | `flux_burst` | `check1` 1 | bool | off/on | on |
///
/// Two things to know before touching the numbers. `custom3` is WLED's
/// **5-bit** slider, so its `mapf` divides by 31, not 255 — mapping it as
/// a byte would put the default spark at 1.6 px instead of 2.4 px and
/// shrink the whole size range to 1.5–1.6. And the C++'s `check3` ("WLED
/// palette") is gone: the fixture's palette is the palette here, which is
/// why `default_palette` is `booth_heat`.
const PARAMS: [ParamDesc; 7] = [
    ParamDesc {
        key: "drift_px_s",
        label: "Drift",
        min: 3.0,
        max: 30.0,
        default: 12.53,
        unit: "px/s",
        ..ParamDesc::BASE
    },
    ParamDesc {
        key: "brightness",
        label: "Brightness",
        min: 0.0,
        max: 1.0,
        default: 0.71,
        unit: "",
        ..ParamDesc::BASE
    },
    ParamDesc {
        key: "density",
        label: "Density",
        min: 0.0,
        max: 1.0,
        default: 0.59,
        unit: "",
        ..ParamDesc::BASE
    },
    ParamDesc {
        key: "spark_life_s",
        label: "Spark life",
        min: 1.0,
        max: 3.0,
        default: 2.1,
        unit: "s",
        ..ParamDesc::BASE
    },
    ParamDesc {
        key: "spark_size_px",
        label: "Spark size",
        min: 1.5,
        max: 4.0,
        default: 2.39,
        unit: "px",
        ..ParamDesc::BASE
    },
    ParamDesc {
        key: "quantise",
        label: "Beat-quantise",
        min: 0.0,
        max: 1.0,
        default: 1.0,
        unit: "",
        choices: &["off", "on"],
    },
    ParamDesc {
        key: "flux_burst",
        label: "Drop burst",
        min: 0.0,
        max: 1.0,
        default: 1.0,
        unit: "",
        choices: &["off", "on"],
    },
];

/// One coal. `x` is **visual** row-normalised `0..1` and `vx` is
/// row-fraction per second (converted from px/s at spawn, per row), so a
/// spark's motion is in its own row's coordinates for its whole life.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
struct Ember {
    /// Visual position along its row, `0..1`.
    x: f32,
    /// Velocity in row-fractions per second, signed.
    vx: f32,
    /// Seconds since birth.
    age_s: f32,
    /// Total lifetime, seconds (`spark_life_s · 0.7..1.3`).
    life_s: f32,
    /// Index into this frame's rows.
    row: u8,
    /// Per-spark hue jitter source (`hw_random8`).
    seed: u8,
    active: bool,
}

/// Embers' per-fixture state, owned by `RigRuntime` (010-T0.2).
///
/// `last_drop_t` starts at −∞ rather than `0.0` so the first genuine drop
/// after a show starts is not swallowed by the 6 s refractory (WLED got
/// this for free: its `strip.now` was already minutes into the boot).
pub struct EmbersState {
    /// The spark pool. Fixed size; the spawner recycles.
    embers: [Ember; NE],
    /// Fractional spawn credit carried between frames (free mode only).
    spawn_acc: f32,
    /// Room level, 400 ms envelope of `AudioBands::level`.
    level: f32,
    /// Room level, 4 s baseline — the drop gate's "louder than lately".
    level_slow: f32,
    /// Show time of the last drop burst, seconds.
    last_drop_t: f32,
    /// Deterministic spark field, seeded from `EffectInput::seed`.
    rng: Rng32,
    /// `false` until the first step has seeded [`Self::rng`].
    seeded: bool,
}

impl Default for EmbersState {
    fn default() -> Self {
        Self {
            embers: [Ember::default(); NE],
            spawn_acc: 0.0,
            level: 0.0,
            level_slow: 0.0,
            last_drop_t: f32::NEG_INFINITY,
            rng: Rng32::default(),
            seeded: false,
        }
    }
}

pub struct Embers;

impl StepEffect for Embers {
    type State = EmbersState;

    fn id(&self) -> &'static str {
        "booth_embers"
    }

    fn name(&self) -> &'static str {
        "Booth Embers"
    }

    fn description(&self) -> &'static str {
        "Drifting coals that cool from gold to black; density follows the room."
    }

    fn params(&self) -> &'static [ParamDesc] {
        &PARAMS
    }

    fn default_palette(&self) -> Option<&'static str> {
        Some("booth_heat")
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
        // The C++ `memset(buf, 0, ...)` — Embers keeps no phosphor, every
        // frame is stamped fresh, and `out`'s previous contents are
        // unspecified (010-T0.2's fresh-buffer rule).
        out.fill(Rgb(0, 0, 0));

        if !st.seeded {
            st.rng = Rng32::new(input.seed);
            st.seeded = true;
        }

        let drift_px_s = params.get(&PARAMS[0]);
        let bright = params.get(&PARAMS[1]);
        let density = params.get(&PARAMS[2]);
        // Guarded against a NaN out of a modulator: `f32::max` returns the
        // non-NaN operand, so both of these stay usable divisors.
        let life_s = params.get(&PARAMS[3]).max(1e-3);
        let spark_r = params.get(&PARAMS[4]).max(1e-3);
        let quantise = params.get(&PARAMS[5]) >= 0.5;
        let flux_burst = params.get(&PARAMS[6]) >= 0.5;
        let dt = if input.dt_secs.is_finite() {
            input.dt_secs.max(0.0)
        } else {
            0.0
        };

        let rows = rows_or_single(input, n);

        // ---- room energy -------------------------------------------------
        // `audio: None` means a silent room, not "hold the last value":
        // both envelopes decay toward 0 and the gate closes behind them.
        let vol = input.audio.map_or(0.0, |a| a.level);
        let vol = if vol.is_finite() {
            vol.clamp(0.0, 1.0)
        } else {
            0.0
        };
        st.level = ema(st.level, vol, LEVEL_TAU_S, dt);
        st.level_slow = ema(st.level_slow, vol, LEVEL_SLOW_TAU_S, dt);
        let energy = st.level.clamp(0.0, 1.0);
        // `smootherstep` clamps its own argument (and eats NaN).
        let egate = smootherstep(energy / SILENCE_KNEE);

        // ---- spawn -------------------------------------------------------
        if quantise {
            // One 8th note. `crossings() > 1` (a stalled frame) still
            // spawns once: a spawner acts once per frame, always.
            if crossed(input, 0.5).is_some() {
                let expct = egate * density * (0.4 + 3.2 * energy);
                let floor = if expct.is_finite() {
                    expct.floor()
                } else {
                    0.0
                };
                let mut count = if floor > 0.0 { floor as u32 } else { 0 };
                // Drawn unconditionally, as the C++ does, so the RNG stream
                // does not depend on whether the fraction happened to be 0.
                if st.rng.chance(expct - floor) {
                    count += 1;
                }
                for _ in 0..count.min(MAX_QUANTISED_SPAWNS) {
                    spawn_random(st, &rows, drift_px_s, life_s);
                }
            }
        } else {
            if !st.spawn_acc.is_finite() {
                st.spawn_acc = 0.0;
            }
            st.spawn_acc += dt * egate * (0.4 + 11.0 * energy) * density;
            let mut guard = 0;
            while st.spawn_acc >= 1.0 && guard < NE {
                st.spawn_acc -= 1.0;
                spawn_random(st, &rows, drift_px_s, life_s);
                guard += 1;
            }
        }

        // ---- drop burst --------------------------------------------------
        // AGC-relative, like the rest of the family: a surge against the
        // room's own recent loudness, with a not-silence floor under it.
        let flux_n = input.audio.map_or(0.0, |a| a.flux_norm);
        if flux_burst
            && density > 0.001
            && flux_n > DROP_FLUX_N
            && st.level > st.level_slow * DROP_LEVEL_RATIO
            && st.level_slow > DROP_LEVEL_SLOW_FLOOR
            // 010-T3.3 — the refractory is a *forward* window, as in
            // `riser.rs`: a show clock scrubbed or re-anchored **backwards**
            // re-arms the drop instead of locking it out for up to 6 s (a
            // plain `>` test reads a negative delta as "too soon").
            && !(0.0..DROP_REFRACTORY_S).contains(&(input.t_secs - st.last_drop_t))
        {
            st.last_drop_t = input.t_secs;
            let burst = 8 + st.rng.below(3);
            for b in 0..burst {
                let row = weighted_row(&mut st.rng, &rows);
                let sign = if b & 1 == 1 { -1.0 } else { 1.0 };
                let vx_px = drift_px_s * DROP_SPEED_MUL * sign * (0.6 + st.rng.unit());
                let vx = px_to_row_fraction(vx_px, &rows[row]);
                spawn_one(st, 0.5, vx, row, life_s * DROP_LIFE_SCALE);
            }
        }

        // ---- age, move, render -------------------------------------------
        // Order matters and is the C++'s: a spark spawned this frame is
        // aged by this frame's `dt` before it is drawn.
        for i in 0..NE {
            if !st.embers[i].active {
                continue;
            }
            let e = &mut st.embers[i];
            e.age_s += dt;
            e.x += e.vx * dt;
            let row_idx = e.row as usize;
            // `x` leaves through a 5 % margin either side so a spark dies
            // off-row rather than piling up on the end pixel.
            if e.age_s >= e.life_s
                || !e.x.is_finite()
                || e.x < -0.05
                || e.x > 1.05
                || row_idx >= rows.len()
            {
                e.active = false;
                continue;
            }
            let row = rows[row_idx];
            if row.len == 0 {
                continue;
            }

            let a = e.age_s / e.life_s;
            // Quick attack, smooth cool-down.
            let env = if a < ATTACK_FRAC {
                a / ATTACK_FRAC
            } else {
                smootherstep(1.0 - (a - ATTACK_FRAC) / (1.0 - ATTACK_FRAC))
            };
            // Age IS the temperature: young → gold, old → near-black
            // ember-red. Clamped, never wrapped (see the module docs).
            let heat = (a + HEAT_JITTER * (e.seed as f32 / 255.0 - 0.5)).clamp(0.0, 1.0);
            let col = palette.sample_clamped(heat);

            let span = if row.len > 1 {
                (row.len - 1) as f32
            } else {
                0.0
            };
            let head_px = e.x * span;
            let lo = ((head_px - spark_r).floor() as i64).max(0);
            let hi = ((head_px + spark_r).ceil() as i64).min(row.len as i64 - 1);
            let mut j = lo;
            while j <= hi {
                let dpx = (j as f32 - head_px).abs();
                let fall = 1.0 - dpx / spark_r;
                if fall > 0.0 {
                    // Squared: a soft bump, not a cone.
                    let fall = fall * fall;
                    // Truncated to a byte before the scale, as the C++'s
                    // `(uint8_t)(bf_clamp01(...) * 255.0f)` does.
                    let sc = ((env * fall * bright).clamp(0.0, 1.0) * 255.0) as u8;
                    if sc != 0 {
                        let idx = row.buf_from_visual(j as usize);
                        // Additive: overlapping embers brighten.
                        out[idx] = add_sat(out[idx], nscale8(col, sc));
                    }
                }
                j += 1;
            }
        }

        // Soften the per-pixel grain so a diffused cover reads as glowing
        // coals rather than lit dies — per row, so the blur never bleeds
        // across a seam.
        for row in rows.iter() {
            if row.len == 0 {
                continue;
            }
            blur1d(&mut out[row.start..row.start + row.len], BLUR_AMOUNT);
        }
        for px in out.iter_mut() {
            *px = black_floor_max(*px, BLACK_FLOOR);
        }
    }
}

/// px/s → row-fraction/s for one row, so every row drifts at the same
/// **physical** speed (`toNorm`, FX.cpp:8098). Without it the 34-px top row
/// would crawl at a quarter of the centre row's speed.
#[inline]
fn px_to_row_fraction(vx_px_s: f32, row: &RowView) -> f32 {
    let span = if row.len > 1 {
        (row.len - 1) as f32
    } else {
        1.0
    };
    vx_px_s / span
}

/// Light a spark in a free slot, or recycle the most-decayed one
/// (`spawnOne`, FX.cpp:8082). Returns the slot it used.
///
/// The recycle rule is "highest `age/life`", not "oldest in seconds": a
/// short-lived spark that is nearly out is a better thing to steal than a
/// long-lived one that is only halfway through.
fn spawn_one(st: &mut EmbersState, x0: f32, vx: f32, row: usize, life_s: f32) -> usize {
    let mut slot = 0usize;
    let mut oldest = -1.0f32;
    for (i, e) in st.embers.iter().enumerate() {
        if !e.active {
            slot = i;
            break;
        }
        let a = if e.life_s > 0.0 {
            e.age_s / e.life_s
        } else {
            1.0
        };
        if a > oldest {
            oldest = a;
            slot = i;
        }
    }
    // `hw_random8()`, drawn here so the stream order matches the C++.
    let seed = (st.rng.next_u32() >> 24) as u8;
    st.embers[slot] = Ember {
        x: x0,
        vx,
        age_s: 0.0,
        life_s,
        row: row as u8,
        seed,
        active: true,
    };
    slot
}

/// A spark somewhere on the fixture (`spawnRandom`, FX.cpp:8100): a row
/// picked in proportion to its **pixel count** (not uniformly per row, or
/// the 34-px row would be as crowded as the 150-px one), a uniform
/// position, a random direction at 0.5–1.5× drift, and a life scattered
/// ±30 % so the field never pulses in unison. Returns the slot it used.
fn spawn_random(st: &mut EmbersState, rows: &[RowView], drift_px_s: f32, life_s: f32) -> usize {
    let row = weighted_row(&mut st.rng, rows);
    let x0 = st.rng.unit();
    let sign = if st.rng.below(256) < 128 { -1.0 } else { 1.0 };
    let vx_px = drift_px_s * sign * (0.5 + st.rng.unit());
    let life_scale = 0.7 + 0.6 * st.rng.unit();
    let vx = px_to_row_fraction(vx_px, &rows[row]);
    spawn_one(st, x0, vx, row, life_s * life_scale)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::rig::effects::booth::shared::mapf;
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

    fn pal() -> &'static Palette {
        palettes::find("booth_heat").expect("builtin")
    }

    fn params(p: &[(&str, f32)]) -> HashMap<String, f32> {
        p.iter().map(|(k, v)| (k.to_string(), *v)).collect()
    }

    /// A steady room at `level`, no flux event.
    fn audio(level: f32) -> AudioBands {
        AudioBands {
            level,
            ..AudioBands::default()
        }
    }

    fn frame<'a>(
        t: f32,
        prev_t: f32,
        dt: f32,
        rows: &'a [RowView],
        a: Option<&'a AudioBands>,
    ) -> EffectInput<'a> {
        EffectInput {
            t_secs: t,
            prev_t_secs: prev_t,
            dt_secs: dt,
            bpm: 120.0,
            rows,
            audio: a,
            seed: 0xB0_07,
            ..EffectInput::STILL
        }
    }

    /// One 60 Hz frame; `k == 0` gets the runtime's first-frame semantics
    /// (`dt = 0`, `prev_t == t`), which is what keeps every edge silent.
    fn step_k(
        st: &mut EmbersState,
        out: &mut [Rgb],
        k: usize,
        rows: &[RowView],
        a: Option<&AudioBands>,
        p: &HashMap<String, f32>,
    ) {
        let t = k as f32 * DT;
        let (prev, dt) = if k == 0 { (t, 0.0) } else { (t - DT, DT) };
        Embers.step(
            st,
            &frame(t, prev, dt, rows, a),
            &Params::new(p),
            pal(),
            out,
        );
    }

    fn run(
        st: &mut EmbersState,
        out: &mut [Rgb],
        range: std::ops::Range<usize>,
        rows: &[RowView],
        a: Option<&AudioBands>,
        p: &HashMap<String, f32>,
    ) {
        for k in range {
            step_k(st, out, k, rows, a, p);
        }
    }

    /// Sparks born on the frame that just ran: `age_s` is incremented by
    /// `dt` immediately after birth, so a newborn sits at exactly `dt`
    /// while everything older is at `2·dt` or more.
    fn newborns(st: &EmbersState, dt: f32) -> Vec<Ember> {
        st.embers
            .iter()
            .filter(|e| e.active && e.age_s <= dt * 1.5)
            .copied()
            .collect()
    }

    fn active(st: &EmbersState) -> usize {
        st.embers.iter().filter(|e| e.active).count()
    }

    // ---------------------------------------------------------------
    // Contract
    // ---------------------------------------------------------------

    /// The step contract: no panic at any length, `out.len()` untouched,
    /// and rows that do not match the pixel count degrade rather than
    /// index past the end.
    #[test]
    fn any_length_and_no_geometry() {
        let p = params(&[]);
        let a = audio(0.5);
        for n in [0usize, 1, 60, 1000] {
            let mut st = EmbersState::default();
            let mut out = vec![Rgb(9, 9, 9); n];
            for k in 0..3 {
                // No rows at all: the degrade rule gives one row of `n`.
                step_k(&mut st, &mut out, k, &[], Some(&a), &p);
                assert_eq!(out.len(), n, "n = {n}, step {k}");
            }
        }
        // Booth rows against a 60-px buffer: mismatched, so they degrade.
        let mut st = EmbersState::default();
        let mut out = vec![Rgb::default(); 60];
        run(&mut st, &mut out, 0..3, &ROWS, Some(&a), &p);
        assert_eq!(out.len(), 60);
    }

    /// Step-deterministic given the seed, and a different seed draws a
    /// different spark field (the whole point of `Rng32`).
    #[test]
    fn deterministic_per_seed() {
        let p = params(&[]);
        let a = audio(0.5);
        let render = |seed: u64| {
            let (mut st, mut out) = (EmbersState::default(), vec![Rgb::default(); N]);
            for k in 0..200 {
                let t = k as f32 * DT;
                let (prev, dt) = if k == 0 { (t, 0.0) } else { (t - DT, DT) };
                let mut input = frame(t, prev, dt, &ROWS, Some(&a));
                input.seed = seed;
                Embers.step(&mut st, &input, &Params::new(&p), pal(), &mut out);
            }
            out
        };
        assert_eq!(render(1), render(1), "same seed, same field");
        assert_ne!(render(1), render(2), "a new seed redraws the field");
    }

    #[test]
    fn registered_as_a_stateful_effect() {
        let e = crate::rig::effects::find("booth_embers").expect("registered");
        assert!(matches!(e, EffectRef::Stateful(_)));
        assert!(e.is_stateful());
        assert_eq!(e.default_palette(), Some("booth_heat"));
        assert_eq!(e.params().len(), PARAMS.len());
        for d in e.params() {
            assert!(d.min <= d.default && d.default <= d.max, "{}", d.key);
        }
    }

    /// Every default is WLED's `@` slider pushed through the C++'s own
    /// `mapf`, rounded to two decimals — including `custom3`'s 0..**31**
    /// range, which is the easy one to get wrong.
    #[test]
    fn defaults_come_from_the_wled_metadata_string() {
        let near = |got: f32, want: f32, key: &str| {
            assert!((got - want).abs() < 0.01, "{key}: {got} vs {want}");
        };
        near(
            PARAMS[0].default,
            mapf(90.0, 0.0, 255.0, 3.0, 30.0),
            "drift",
        );
        near(PARAMS[1].default, 180.0 / 255.0, "brightness");
        near(PARAMS[2].default, 150.0 / 255.0, "density");
        near(
            PARAMS[3].default,
            mapf(140.0, 0.0, 255.0, 1000.0, 3000.0) / 1000.0,
            "spark_life_s",
        );
        near(
            PARAMS[4].default,
            mapf(11.0, 0.0, 31.0, 1.5, 4.0),
            "spark_size_px",
        );
        // o2 = Beat-quantise on, o1 = Flux assist on.
        assert_eq!(PARAMS[5].default, 1.0);
        assert_eq!(PARAMS[6].default, 1.0);
    }

    // ---------------------------------------------------------------
    // Silence
    // ---------------------------------------------------------------

    /// `audio: None` is a silent room: nothing ever spawns and the field
    /// is black from the first frame. (The director's QUIET mode is the
    /// never-dark path, not this effect — spec 010 D2.)
    #[test]
    fn silence_never_spawns_anything() {
        for quantise in [1.0f32, 0.0] {
            let p = params(&[("quantise", quantise)]);
            let (mut st, mut out) = (EmbersState::default(), vec![Rgb::default(); N]);
            for k in 0..600 {
                step_k(&mut st, &mut out, k, &ROWS, None, &p);
                assert_eq!(active(&st), 0, "quantise {quantise}, frame {k}");
                assert!(
                    out.iter().all(|c| *c == Rgb(0, 0, 0)),
                    "quantise {quantise}, frame {k}: not black"
                );
            }
        }
    }

    /// Killing the audio puts the field out. Not instantly: the 400 ms
    /// level envelope has to fall through the gate's knee (~2 s) and the
    /// last spark still owns its life (up to `1.3 · spark_life_s`), so
    /// the honest bound is a few seconds, not `life`.
    #[test]
    fn losing_audio_fades_to_exact_black() {
        let p = params(&[("quantise", 0.0), ("spark_life_s", 2.0)]);
        let loud = audio(0.6);
        let (mut st, mut out) = (EmbersState::default(), vec![Rgb::default(); N]);
        run(&mut st, &mut out, 0..180, &ROWS, Some(&loud), &p);
        assert!(active(&st) > 0, "the loud room should be alight");

        // 6 s of silence: 2 s for the gate to close + 2.6 s max life + margin.
        let mut went_black_at = None;
        for k in 180..180 + 360 {
            step_k(&mut st, &mut out, k, &ROWS, None, &p);
            if out.iter().all(|c| *c == Rgb(0, 0, 0)) && active(&st) == 0 {
                went_black_at.get_or_insert(k);
            } else {
                went_black_at = None;
            }
        }
        let at = went_black_at.expect("the field must reach exact black");
        let secs = (at - 180) as f32 * DT;
        assert!(secs < 5.0, "took {secs:.2} s to go dark");
    }

    // ---------------------------------------------------------------
    // Spawning
    // ---------------------------------------------------------------

    /// Quantised: sparks are born **only** on 8th-note grid lines, at most
    /// three per line. 4 beats at 120 BPM = 2 s = 8 eighths.
    #[test]
    fn quantised_spawns_land_only_on_eighths() {
        let p = params(&[("quantise", 1.0), ("density", 1.0)]);
        let a = audio(0.5);
        let (mut st, mut out) = (EmbersState::default(), vec![Rgb::default(); N]);
        // Frames 0..=120 is t = 0..2 s = beats 0..4. The line at beat 0
        // falls on the first frame, which is silent by contract
        // (`prev_t_secs == t_secs`), so the count is the seven inside plus
        // the one that lands exactly on the last frame.
        let mut lines = 0;
        for k in 0..=120 {
            let t = k as f32 * DT;
            let (prev, dt) = if k == 0 { (t, 0.0) } else { (t - DT, DT) };
            let input = frame(t, prev, dt, &ROWS, Some(&a));
            let on_grid = crossed(&input, 0.5).is_some();
            Embers.step(&mut st, &input, &Params::new(&p), pal(), &mut out);
            let born = newborns(&st, dt).len();
            if on_grid {
                lines += 1;
                assert!(born <= MAX_QUANTISED_SPAWNS as usize, "frame {k}: {born}");
            } else {
                assert_eq!(born, 0, "frame {k}: spawned off the grid");
            }
        }
        assert_eq!(lines, 8, "4 beats at 120 BPM is 8 eighths");
        assert!(active(&st) > 0, "and the grid must actually spawn");
    }

    /// Free-running: over a settled stretch the spawn count tracks
    /// `∫ egate·(0.4 + 11·energy)·density dt`. At level 0.5 the gate is
    /// wide open and `energy = 0.5`, so the rate is
    /// `0.59 · (0.4 + 5.5) = 3.48/s`.
    #[test]
    fn free_running_rate_matches_the_integral() {
        let p = params(&[("quantise", 0.0), ("density", 0.59)]);
        let a = audio(0.5);
        let (mut st, mut out) = (EmbersState::default(), vec![Rgb::default(); N]);
        // 3 s for the 400 ms level envelope to settle on 0.5.
        run(&mut st, &mut out, 0..180, &ROWS, Some(&a), &p);
        let mut born = 0;
        for k in 180..180 + 600 {
            step_k(&mut st, &mut out, k, &ROWS, Some(&a), &p);
            born += newborns(&st, DT).len();
        }
        let expect = 0.59 * (0.4 + 11.0 * 0.5) * 10.0;
        assert!(
            (born as f32 - expect).abs() < expect * 0.15,
            "spawned {born}, expected ≈ {expect:.1}"
        );
    }

    /// Density 0 is off: no spawn path, free or quantised, and no burst.
    #[test]
    fn density_zero_spawns_nothing() {
        for quantise in [1.0f32, 0.0] {
            let p = params(&[("quantise", quantise), ("density", 0.0)]);
            let a = audio(0.6);
            let (mut st, mut out) = (EmbersState::default(), vec![Rgb::default(); N]);
            run(&mut st, &mut out, 0..300, &ROWS, Some(&a), &p);
            assert_eq!(active(&st), 0, "quantise {quantise}");
            assert!(out.iter().all(|c| *c == Rgb(0, 0, 0)));
        }
    }

    /// The drop burst: 8–10 sparks, all from the centre of their rows,
    /// once, and not again inside the 6 s refractory.
    #[test]
    fn a_flux_drop_bursts_from_the_centre() {
        let p = params(&[("quantise", 1.0), ("flux_burst", 1.0)]);
        let steady = audio(0.5);
        let (mut st, mut out) = (EmbersState::default(), vec![Rgb::default(); N]);
        // Warm up so `level_slow` sits at 0.5 — well over the 0.04 floor.
        // Frame 605 (t = 10.083 s, beat 20.167) is deliberately *between*
        // 8th-note grid lines, so the only sparks born on it are the burst.
        run(&mut st, &mut out, 0..605, &ROWS, Some(&steady), &p);

        let drop = AudioBands {
            level: 0.9,
            level_slow: 0.4,
            flux_norm: 3.0,
            ..AudioBands::default()
        };
        // `level`/`level_slow` are this effect's own envelopes; the drop
        // frame's job is to lift `level` over `1.5 · level_slow`.
        let before = st.level_slow;
        st.level = before * 2.0;
        step_k(&mut st, &mut out, 605, &ROWS, Some(&drop), &p);
        let born = newborns(&st, DT);
        assert!(
            (8..=10).contains(&born.len()),
            "burst was {} sparks",
            born.len()
        );
        for e in &born {
            assert!((e.x - 0.5).abs() < 0.05, "burst spark at x = {}", e.x);
        }

        // Refractory: another identical frame a beat later must not burst.
        st.level = st.level_slow * 2.0;
        step_k(&mut st, &mut out, 606, &ROWS, Some(&drop), &p);
        assert!(
            newborns(&st, DT).is_empty(),
            "the 6 s refractory did not hold"
        );
    }

    /// 010-T3.3 — the refractory is a **forward** window, matching Riser.
    /// A tap re-anchor moves musical time by up to a bar and can move it
    /// *backwards*; `t − last_drop_t` then goes negative, which a plain
    /// `delta > 6.0` test reads as "too soon" and which would swallow the
    /// next drop for as long as the clock stays behind.
    #[test]
    fn a_backwards_clock_re_arms_the_drop() {
        let p = params(&[("quantise", 1.0), ("flux_burst", 1.0)]);
        let steady = audio(0.5);
        let (mut st, mut out) = (EmbersState::default(), vec![Rgb::default(); N]);
        run(&mut st, &mut out, 0..605, &ROWS, Some(&steady), &p);

        let drop = AudioBands {
            level: 0.9,
            level_slow: 0.4,
            flux_norm: 3.0,
            ..AudioBands::default()
        };
        st.level = st.level_slow * 2.0;
        step_k(&mut st, &mut out, 605, &ROWS, Some(&drop), &p);
        assert!(!newborns(&st, DT).is_empty(), "the first drop must burst");

        // Frame 485 is two seconds *earlier* on the show clock and still
        // off the 8th-note grid, so a burst there can only be the drop.
        st.level = st.level_slow * 2.0;
        step_k(&mut st, &mut out, 485, &ROWS, Some(&drop), &p);
        assert!(
            !newborns(&st, DT).is_empty(),
            "a backwards clock must re-arm the drop"
        );
    }

    /// The gate is AGC-relative: loud-and-fluxy on top of an equally loud
    /// baseline is not a drop, and neither is a flux spike in a near-silent
    /// room.
    #[test]
    fn the_drop_gate_needs_a_surge_over_the_baseline() {
        let p = params(&[("quantise", 1.0), ("flux_burst", 1.0)]);
        let steady = audio(0.5);
        let (mut st, mut out) = (EmbersState::default(), vec![Rgb::default(); N]);
        run(&mut st, &mut out, 0..605, &ROWS, Some(&steady), &p);

        // Flux, but the room is no louder than it has been. Same
        // off-grid frame, so a quantised spawn cannot be mistaken for a
        // burst.
        let fluxy = AudioBands {
            level: 0.5,
            flux_norm: 3.0,
            ..AudioBands::default()
        };
        st.level = st.level_slow;
        step_k(&mut st, &mut out, 605, &ROWS, Some(&fluxy), &p);
        assert!(newborns(&st, DT).is_empty(), "no surge, no burst");

        // And a spike in a silent room (`level_slow` under the 0.04 floor).
        let (mut st, mut out) = (EmbersState::default(), vec![Rgb::default(); N]);
        let quiet = AudioBands {
            level: 0.03,
            flux_norm: 9.0,
            ..AudioBands::default()
        };
        run(&mut st, &mut out, 0..600, &ROWS, Some(&quiet), &p);
        assert_eq!(active(&st), 0, "a quiet room must not burst");
    }

    /// Rows are picked in proportion to their pixel count, so the 34-px
    /// top row is not as crowded as the 150-px centre.
    #[test]
    fn spawn_rows_are_proportional_to_length() {
        let mut st = EmbersState {
            rng: Rng32::new(0x00E1_BE45),
            ..EmbersState::default()
        };
        let mut hits = [0u32; 3];
        const TRIALS: u32 = 6000;
        for _ in 0..TRIALS {
            let slot = spawn_random(&mut st, &ROWS, 12.0, 2.0);
            hits[st.embers[slot].row as usize] += 1;
        }
        let expect = [150.0 / 272.0, 88.0 / 272.0, 34.0 / 272.0];
        for r in 0..3 {
            let got = hits[r] as f32 / TRIALS as f32;
            assert!(
                (got - expect[r]).abs() < 0.03,
                "row {r}: {got:.3} vs {:.3}",
                expect[r]
            );
        }
    }

    /// Drift is authored in px/s and converted per row, so every row moves
    /// at the same physical speed — the 34-px row is not four times slower.
    #[test]
    fn drift_is_the_same_physical_speed_on_every_row() {
        for row in &ROWS {
            let vx = px_to_row_fraction(12.0, row);
            let px_per_s = vx * (row.len - 1) as f32;
            assert!((px_per_s - 12.0).abs() < 1e-3, "row len {}", row.len);
        }
        // Degenerate rows divide by 1, never by 0.
        let one = RowView {
            start: 0,
            len: 1,
            reversed: false,
        };
        assert_eq!(px_to_row_fraction(12.0, &one), 12.0);
    }

    // ---------------------------------------------------------------
    // Render
    // ---------------------------------------------------------------

    /// Build a state holding exactly one spark, so its pixels can be
    /// attributed. `age_frac` sets where it is in its life.
    fn one_spark(row: usize, x: f32, age_frac: f32, seed: u8) -> EmbersState {
        let mut st = EmbersState {
            seeded: true,
            ..EmbersState::default()
        };
        st.embers[0] = Ember {
            x,
            vx: 0.0,
            age_s: 2.0 * age_frac,
            life_s: 2.0,
            row: row as u8,
            seed,
            active: true,
        };
        st
    }

    /// A spark lights its own row and **nothing** outside it: `x` is
    /// row-normalised and mapped through `buf_from_visual`, so the
    /// 150/88/34 seams cannot be crossed even at the extremes of travel.
    #[test]
    fn a_spark_never_lights_another_row() {
        // No audio, `dt = 0`: nothing spawns, nothing ages, only the one
        // spark is drawn.
        let p = params(&[("spark_size_px", 4.0), ("brightness", 1.0)]);
        for (r, row) in ROWS.iter().enumerate() {
            for x in [-0.04f32, 0.0, 0.3, 0.5, 1.0, 1.04] {
                let mut st = one_spark(r, x, 0.5, 128);
                let mut out = vec![Rgb::default(); N];
                Embers.step(
                    &mut st,
                    &frame(1.0, 1.0, 0.0, &ROWS, None),
                    &Params::new(&p),
                    pal(),
                    &mut out,
                );
                let lit: Vec<usize> = out
                    .iter()
                    .enumerate()
                    .filter(|(_, c)| **c != Rgb(0, 0, 0))
                    .map(|(i, _)| i)
                    .collect();
                if (0.0..=1.0).contains(&x) {
                    assert!(!lit.is_empty(), "row {r}, x {x}: nothing drawn");
                }
                for i in lit {
                    assert!(
                        i >= row.start && i < row.start + row.len,
                        "row {r}, x {x}: lit pixel {i} outside [{}, {})",
                        row.start,
                        row.start + row.len
                    );
                }
            }
        }
    }

    /// Heat orientation: age **is** temperature. A fresh spark is brighter
    /// and more gold; the same spark at 90 % of its life is dim and red —
    /// the `sample_clamped` reading, where WLED's wrapping
    /// `ColorFromPalette` would have flashed it back to gold.
    #[test]
    fn a_fresh_spark_is_brighter_and_warmer_than_an_old_one() {
        let p = params(&[("brightness", 1.0), ("spark_size_px", 3.0)]);
        let peak = |age_frac: f32| {
            let mut st = one_spark(0, 0.5, age_frac, 128);
            let mut out = vec![Rgb::default(); N];
            Embers.step(
                &mut st,
                &frame(1.0, 1.0, 0.0, &ROWS, None),
                &Params::new(&p),
                pal(),
                &mut out,
            );
            out.into_iter()
                .max_by_key(|c| c.0 as u32 + c.1 as u32 + c.2 as u32)
                .expect("pixels")
        };
        let young = peak(0.05);
        let mid = peak(0.60);
        let old = peak(0.90);

        assert!(
            young.0 > mid.0 && mid.0 > old.0,
            "brightness must fall with age: {young:?} {mid:?} {old:?}"
        );
        assert_eq!(old, Rgb(0, 0, 0), "a spark at 90 % of its life is out");
        // Gold → ember-red: the green share of the colour drops.
        let gold = young.1 as f32 / young.0 as f32;
        let ember = mid.1 as f32 / mid.0 as f32;
        assert!(gold > ember + 0.1, "gold {gold:.2} vs ember {ember:.2}");
        assert!(young.2 < young.0, "and it never goes cold");
    }

    /// `dt = 0` with the clock held is Freeze: no ageing, no spawning, the
    /// same bytes.
    #[test]
    fn freeze_repeats_the_frame_exactly() {
        let p = params(&[]);
        let a = audio(0.5);
        let (mut st, mut out) = (EmbersState::default(), vec![Rgb::default(); N]);
        run(&mut st, &mut out, 0..120, &ROWS, Some(&a), &p);
        let before = out.clone();
        let t = 120.0 * DT;
        for _ in 0..3 {
            Embers.step(
                &mut st,
                &frame(t, t, 0.0, &ROWS, Some(&a)),
                &Params::new(&p),
                pal(),
                &mut out,
            );
            assert_eq!(out, before, "a frozen frame must not change");
        }
    }

    /// Brightness 0 is black, however busy the field is.
    #[test]
    fn brightness_zero_is_black() {
        let p = params(&[("brightness", 0.0), ("density", 1.0), ("quantise", 0.0)]);
        let a = audio(0.8);
        let (mut st, mut out) = (EmbersState::default(), vec![Rgb::default(); N]);
        run(&mut st, &mut out, 0..300, &ROWS, Some(&a), &p);
        assert!(active(&st) > 0, "sparks should still exist");
        assert!(out.iter().all(|c| *c == Rgb(0, 0, 0)));
    }
}
