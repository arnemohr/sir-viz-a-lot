//! `booth_core` — 010-T1.5, the port of WLED's `mode_booth_core`
//! (module file `pump.rs`: a module named `core` would shadow the `core` crate
//! inside `booth::` and make any `core::` path there ambiguous).
//! (`$W/wled00/FX.cpp:7529-7733`: header comment 7529-7548, body 7549-7731,
//! metadata 7733).
//!
//! The booth's **peak-time pump, on the radial axis**. Every other effect in
//! the family moves *along* the rows; this one moves *out from the middle*.
//! A pulse is born at the centre of the longest row and every pixel runs the
//! same flash envelope delayed by its distance from that centre, so
//! brightness emanates from the core and floods to the ends — a pump, not a
//! wipe.
//!
//! The lopsided geometry is the whole point. The three rows are different
//! lengths (150 / 88 / 34), so one wavefront reaches three ends at three
//! different times: the short top row pings first, the long centre last, and
//! the wings sit one row out (`wing_offset_px`) so they ping later still.
//! What would be a problem to paper over becomes the feature.
//!
//! Warm amber throughout. The only white is the optional warm-white core pop
//! on the downbeat — a beat accent bought with colour *temperature*, added
//! after the blur so it stays a crisp point rather than a haze
//! (`$W/CLAUDE.md`: "frequency / beat accents are WHITE").
//!
//! ## What was dropped (spec 010 decision 3, plan §B intro / §B5)
//!
//! - **The whole mic beat engine** — `ibi[16]` / median / octave fold,
//!   `period`, `phase`, `beatCount`, the `gridOffset` easing onto DJ-Link and
//!   the `djValid` fallback. The show clock *is* the grid, so a pulse is born
//!   on `shared::crossed(input, 1.0)` and the pump period is `60/bpm`.
//! - **`prevFft[16]` / `bassBase` / `bassFluxN`** — WLED derived its own
//!   bass-flux onset from the raw FFT bins because the mic was its only beat
//!   source. rmap has a real onset detector (010-T0.4), so the "Flux assist"
//!   checkbox is **kept but re-based**: `kick_pumps` now spends
//!   `AudioBands::kick_seq` through a [`SeqTracker`]. Same musical function
//!   (an extra pump on a kick that does not sit on the grid), one detector
//!   instead of two, and it is no longer a crutch for a missing clock.
//! - **`djValid` and its factors.** The mic path's 0.75 non-downbeat amp
//!   factor survives on the kick path (the grid path's is 0.7, as in the
//!   C++); what changes is that `down` now comes from the show grid
//!   (`is_downbeat(floor(beats))`) instead of a mic-derived beat counter. The
//!   `cflash` decay picks the deck-locked 260 ms and drops the mic 360 ms.
//! - **The "WLED palette" checkbox** (`check3`, off in the preset). In rmap
//!   the fixture's palette *is* the palette: `bf_color(useWled, φ)` becomes
//!   `palette.sample(φ)`.
//! - **`Pulse::down`** — verified write-only in the C++: `BC_EMIT` stores it
//!   and nothing ever reads it back. The downbeat matters at birth (the amp
//!   factor and `cflash`) and nowhere later, so the field leaves.
//! - **`prevBeatInt` / `haveBeat`** — `crossed` computes the same edge from
//!   `prev_t_secs`, and the runtime seeds `prev_t_secs == t_secs` on a
//!   fixture's first frame, which is WLED's `haveBeat` guard for free.
//!
//! ## Deviations worth naming
//!
//! - **`half_span` is derived, not hard-coded.** The C++ writes `74.5f` in
//!   three places (the ms-per-pixel model, the LUT size, the colour
//!   gradient) because the booth's longest row is 150 px. Here it is
//!   `0.5·(longest_row.len − 1)` — 74.5 on the booth, something sane on any
//!   other fixture — so the pump still crosses the *widest* row in
//!   `pump_beats` beats whatever the wood turns out to be.
//! - **Pulse ages, not timestamps.** WLED stored `t0 = strip.now` and
//!   computed `now − t0`. rmap has no absolute millisecond clock, and an f32
//!   show-clock timestamp loses sub-millisecond resolution after an hour, so
//!   each pulse carries its own `age`, advanced by `dt_secs`. A pulse born
//!   this frame has `age == 0` and contributes nothing until the next one —
//!   exactly what `tau = now − t0 = 0` did. Likewise the 120 ms kick
//!   refractory is a countdown (`kick_hold_s`) rather than a `lastKick`
//!   timestamp.
//! - **Bass is `AudioBands::bass`, not a band-table slice** (010-T3.3). The
//!   C++ reads `fft[0]` — the SUB band alone, the kick rather than a
//!   rolling bassline. rmap's band 0 spans FFT bins 0..3 *including DC*, so
//!   the port's first cut (`0.5·(bands[0] + bands[1])`) carried a DC offset
//!   under every amplitude. The detector computes the DC-free `bass` from
//!   bins `1..=4` inside the worker, where the bins still exist.
//! - **The kick tracker is primed on the first step** (010-T3.3). A fresh
//!   `CoreState` — a cue recall, or a director cutting into Core — would
//!   otherwise `take` the whole night's `kick_seq` on its first frame and
//!   emit a pump nothing played.
//!
//! ## Rows and coordinates
//!
//! Distance from the centre is computed in **visual** pixels (`0` is the
//! row's visually leftmost pixel whichever way it was wired) and mapped to
//! the buffer with [`RowView::buf_from_visual`] at the last moment — exactly
//! where the C++ wrote `row.reversed ? start + (len−1−i) : start + i`.
//! `out` is in buffer order, so `blur1d` runs on the row's contiguous slice
//! as it does in WLED. `out` is a fresh buffer every step (spec 010), so it
//! is filled black first and every pixel written.

use super::shared::{
    SeqTracker, WARM_HEAD, black_floor_rgb, blur1d, ema, nscale8, rows_or_single, smootherstep,
    warm_add,
};
use crate::rig::effects::shared::phase::{beats, crossed, is_downbeat};
use crate::rig::effects::{EffectInput, Palette, ParamDesc, Params, Rgb, StepEffect};

/// Overlapping pulses held in the ring (`constexpr uint8_t NP = 6`). Six at
/// 0.5–1.6 beats of travel covers a bar and a half of overlap; a seventh
/// would be inaudible under the sixth.
const NP: usize = 6;

/// Pulse attack, seconds (`constexpr float ATK = 30.0f` ms). Quick enough to
/// read as a hit, slow enough not to be a strobe edge.
const ATK_S: f32 = 0.030;

/// Per-row `blur1d` amount (a FastLED `fract8` amount, not a radius).
const BLUR_AMOUNT: u8 = 24;

/// Radius of the soft pool around the centre that the sub-bass sustain
/// floor fills, in pixels (`1.0f - d / 24.0f`).
const CORE_POOL_PX: f32 = 24.0;

/// How much of the smoothed sub-bass level reaches that pool. The point of
/// the floor is that the core *embers* with the low end between kicks
/// instead of going dark, and returns to true black in silence.
const BASS_SUSTAIN: f32 = 0.30;

/// Time constant of the sub-bass envelope, seconds (`KTAU(300)`).
const BASS_ENV_TAU_S: f32 = 0.300;

/// Minimum spacing between pulses, seconds (`now - st.lastKick > 120`).
/// Applies to *any* emit, grid or kick, exactly as `BC_EMIT` did.
const EMIT_REFRACTORY_S: f32 = 0.120;

/// Centre-pop envelope decay, seconds. WLED had 260 ms on a locked deck and
/// 360 ms on the mic fallback; only the locked value survives.
const CFLASH_DECAY_S: f32 = 0.260;

/// Seconds for one full walk of the palette (`palPhase += dt / 60000.0f`).
const PAL_WALK_S: f32 = 60.0;

/// How far the palette is swept from centre to the end of the widest row —
/// a faint warm gradient outward, not a rainbow.
const GRAD_SPREAD: f32 = 0.05;

/// Peak amplitude of the warm-white core pop, in colour units
/// (`cf * fall * 200.0f`).
const POP_PEAK: f32 = 200.0;

/// Core's black floor, per channel and descending `r > g > b` because a dim
/// amber speck is mostly red (`if (c.r <= 40 && c.g <= 16 && c.b <= 4)`).
const FLOOR_RGB: (u8, u8, u8) = (40, 16, 4);

/// Non-downbeat amp factor on the grid path (`amp *= 0.7f`).
const ACCENT_GRID: f32 = 0.7;

/// Non-downbeat amp factor on the kick path (`amp *= 0.75f`). The C++ used
/// two different numbers for its two sources and both survive; only the
/// *definition of the downbeat* was unified onto the show grid.
const ACCENT_KICK: f32 = 0.75;

/// Params, in picker order. Ranges and defaults are WLED's `@` string
/// (`sx=140,ix=210,c1=120,c2=90,c3=12,o1=1,o2=1,o3=0`) pushed through the
/// C++'s own `mapf` calls:
///
/// | key | WLED slot | C++ | range | exact | default |
/// |---|---|---|---|---|---|
/// | `pump_beats` | `speed` 140 | `mapf(sx,0,255,1.6,0.5)` | 0.5–1.6 beats | 0.9961 | 1.00 |
/// | `brightness` | `intensity` 210 | `ix/255` | 0–1 | 0.8235 | 0.82 |
/// | `glow_ms` | `custom1` 120 | `mapf(c1,0,255,180,600)` | 180–600 ms | 377.65 | 378 |
/// | `wing_offset_px` | `custom2` 90 | `mapf(c2,0,255,0,40)` | 0–40 px | 14.12 | 14 |
/// | `centre_flash` | `custom3` 12 | `c3/20` | 0–1 | 0.60 | 0.6 |
/// | `kick_pumps` | `check1` 1 | bool | off/on | — | on |
/// | `downbeat_accent` | `check2` 1 | bool | off/on | — | on |
///
/// **`pump_beats` inverts WLED's slider.** `mapf(speed, 0, 255, 1.6, 0.5)`
/// runs *downward*: a higher "Pump speed" meant fewer beats of travel, i.e.
/// a faster wavefront. Exposing the slider as-is would give a control that
/// reads backwards from its own name, so the param is the physical quantity
/// — beats for the wavefront to cross half of the widest row — with 0.5 at
/// the fast end and 1.6 at the slow one.
///
/// `centre_flash` is the 5-bit `custom3` over 20, so the C++ value could
/// reach 1.55; both readers clamp it (`coreFlash > 1.0f ? 1.0f : coreFlash`)
/// and the raw value is only ever compared against `> 0.01`, so the range is
/// `0..1` here with nothing lost — the same reduction Comet made for
/// `impact_bloom`.
///
/// `kick_pumps` is WLED's "Flux assist" renamed: it no longer *assists* a
/// beat detector (there is none), it adds a pump on a detected kick that the
/// grid did not already cover.
const PARAMS: [ParamDesc; 7] = [
    ParamDesc {
        key: "pump_beats",
        label: "Pump travel",
        min: 0.5,
        max: 1.6,
        default: 1.0,
        unit: "beats",
        ..ParamDesc::BASE
    },
    ParamDesc {
        key: "brightness",
        label: "Brightness",
        min: 0.0,
        max: 1.0,
        default: 0.82,
        unit: "",
        ..ParamDesc::BASE
    },
    ParamDesc {
        key: "glow_ms",
        label: "Glow length",
        min: 180.0,
        max: 600.0,
        default: 378.0,
        unit: "ms",
        ..ParamDesc::BASE
    },
    ParamDesc {
        key: "wing_offset_px",
        label: "Wing offset",
        min: 0.0,
        max: 40.0,
        default: 14.0,
        unit: "px",
        ..ParamDesc::BASE
    },
    ParamDesc {
        key: "centre_flash",
        label: "Centre flash",
        min: 0.0,
        max: 1.0,
        default: 0.6,
        unit: "",
        ..ParamDesc::BASE
    },
    ParamDesc {
        key: "kick_pumps",
        label: "Kick pumps",
        min: 0.0,
        max: 1.0,
        default: 1.0,
        unit: "",
        choices: &["off", "on"],
    },
    ParamDesc {
        key: "downbeat_accent",
        label: "Downbeat accent",
        min: 0.0,
        max: 1.0,
        default: 1.0,
        unit: "",
        choices: &["off", "on"],
    },
];

/// One wavefront in flight. `age` is seconds since birth (see the module
/// doc); `amp` is `0.0` for an unused ring slot, which is also the C++'s
/// `if (st.pulses[p].amp <= 0.0f) continue`.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
struct Pulse {
    age: f32,
    amp: f32,
}

/// Core's per-fixture state, owned by `RigRuntime` (010-T0.2).
#[derive(Default)]
pub struct CoreState {
    /// Ring of overlapping pulses, oldest overwritten first.
    pulses: [Pulse; NP],
    /// Next ring slot to write.
    p_head: usize,
    /// Smoothed sub-bass level (τ [`BASS_ENV_TAU_S`]) — the sustain floor.
    bass_env: f32,
    /// Seconds of emit refractory still to run (WLED's `lastKick`).
    kick_hold_s: f32,
    /// Centre warm-white pop envelope, `1.0` at birth decaying to `0.0`.
    cflash: f32,
    /// Slow palette walk, one lap per [`PAL_WALK_S`].
    pal_phase: f32,
    /// Per-frame envelope lookup, indexed by integer distance from the
    /// centre. Reused across frames: the size only changes when
    /// `wing_offset_px` or the row layout does.
    env_lut: Vec<f32>,
    /// Consumes `AudioBands::kick_seq` (the detector runs at ~43 Hz, frames
    /// at ~60 Hz, so a boolean would double-count or miss). **Primed on the
    /// first step** — see [`CoreState::have_edge`].
    kicks: SeqTracker,
    /// WLED's `haveEdge`: `false` until this state has taken one step.
    ///
    /// 010-T3.3 — a fresh `CoreState` (cue recall, a director cutting into
    /// Core) starts with `kicks` at 0 while the detector's `kick_seq` is
    /// wherever the night left it, so the first `take` would return a large
    /// count and fire a pump that no kick caused. Priming the tracker to
    /// the sequence *as of the first frame* makes "how many since I last
    /// looked" mean what it says from the start.
    have_edge: bool,
}

impl CoreState {
    /// `BC_EMIT`: write a pulse into the ring, arm the refractory, and light
    /// the centre pop if this is a downbeat and the pop is enabled.
    fn emit(&mut self, amp: f32, down: bool, centre_flash: f32) {
        self.pulses[self.p_head] = Pulse {
            age: 0.0,
            amp: if amp.is_finite() {
                amp.clamp(0.0, 1.0)
            } else {
                0.0
            },
        };
        self.p_head = (self.p_head + 1) % NP;
        self.kick_hold_s = EMIT_REFRACTORY_S;
        if down && centre_flash > 0.01 {
            self.cflash = 1.0;
        }
    }
}

pub struct Core;

impl StepEffect for Core {
    type State = CoreState;

    fn id(&self) -> &'static str {
        "booth_core"
    }

    fn name(&self) -> &'static str {
        "Booth Core"
    }

    fn description(&self) -> &'static str {
        "A warm pump born at the centre, flooding outward on every beat."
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
        // `out` is a fresh buffer every step; anything outside a row would
        // otherwise keep unspecified contents.
        out.fill(Rgb(0, 0, 0));

        let pump_beats = params.get(&PARAMS[0]);
        let bright = params.get(&PARAMS[1]);
        let glow_s = (params.get(&PARAMS[2]) / 1000.0).max(1e-4);
        let wing_offset = params.get(&PARAMS[3]).max(0.0);
        let centre_flash = params.get(&PARAMS[4]);
        let kick_pumps = params.get(&PARAMS[5]) >= 0.5;
        let downbeat_accent = params.get(&PARAMS[6]) >= 0.5;

        let dt = if input.dt_secs.is_finite() {
            input.dt_secs.max(0.0)
        } else {
            0.0
        };

        // ---- audio -------------------------------------------------------
        // `bass` is the instantaneous low end that sets a pulse's amplitude
        // — WLED's `fft[0]`, the SUB band alone. 010-T3.3: it is
        // `AudioBands::bass`, the detector's own FFT bins `1..=4`, which is
        // **DC-free**. The band table cannot supply that: its band 0 spans
        // bins 0..3 *including DC*, so the old `0.5·(bands[0] + bands[1])`
        // let a DC offset sit under every pulse amplitude. `bands` also
        // reaches ~690 Hz by band 2, which is why nothing wider is used.
        let audio = input.audio;
        let bass = audio.map(|a| a.bass).unwrap_or(0.0).clamp(0.0, 1.0);

        // ---- first frame -------------------------------------------------
        // Prime the kick tracker before anything reads it, so a fresh state
        // never sees the whole night's worth of `kick_seq` as "new".
        if !st.have_edge {
            st.have_edge = true;
            st.kicks = SeqTracker::new(audio.map_or(0, |a| a.kick_seq));
        }
        st.bass_env = ema(st.bass_env, bass, BASS_ENV_TAU_S, dt);

        // ---- age the ring and run down the refractory --------------------
        for p in st.pulses.iter_mut() {
            if p.amp > 0.0 {
                p.age += dt;
            }
        }
        st.kick_hold_s = (st.kick_hold_s - dt).max(0.0);

        // ---- emit pulses -------------------------------------------------
        // Source 1: the show clock's beat grid (always valid — that is
        // decision 3), amplitude from the live bass.
        let beat_now = beats(input);
        let down = if beat_now.is_finite() {
            is_downbeat(beat_now.floor() as i64)
        } else {
            false
        };
        if crossed(input, 1.0).is_some() {
            let mut amp = 0.45 + 0.55 * bass;
            if downbeat_accent && !down {
                amp *= ACCENT_GRID;
            }
            st.emit(amp, down, centre_flash);
        }
        // Source 2: a detected kick that the grid did not already cover.
        // The tracker is spent once per frame however many events it
        // returns — a resumed show clock hands back a burst, and a burst is
        // still one pump.
        let kicked = st.kicks.take(audio.map_or(0, |a| a.kick_seq)) > 0;
        if kick_pumps && kicked && st.kick_hold_s <= 0.0 {
            let mut amp = (0.4 + 0.6 * bass).clamp(0.0, 1.0);
            if downbeat_accent && !down {
                amp *= ACCENT_KICK;
            }
            st.emit(amp, down, centre_flash);
        }

        // ---- slow visual state (C++ order: emit, walk, then decay) -------
        st.pal_phase = (st.pal_phase + dt / PAL_WALK_S).rem_euclid(1.0);
        if st.cflash > 0.0 {
            st.cflash = (st.cflash - dt / CFLASH_DECAY_S).max(0.0);
        }

        // ---- geometry ----------------------------------------------------
        let rows = rows_or_single(input, n);
        // The wavefront model is anchored to the **longest** row: it crosses
        // that row's half-span in `pump_beats` beats, and every other row
        // reads the same envelope at its own smaller distances. WLED
        // hard-coded the booth's 74.5.
        let longest = rows.iter().map(|r| r.len).max().unwrap_or(0);
        let half_span = 0.5 * (longest.max(1) - 1) as f32;
        // Only as a divisor: a one-pixel fixture has no span to cross.
        let span_div = half_span.max(1.0);

        let period_s = 60.0 / input.bpm.max(1.0);
        let s_per_px = pump_beats * period_s / span_div;
        let max_d = (half_span + wing_offset) as usize + 2;

        // ---- per-frame envelope LUT --------------------------------------
        // The envelope depends only on the integer distance from the centre
        // (delay = d·s_per_px), so one combined LUT per frame makes the pixel
        // loop a lookup. Walking outward, tau falls by `s_per_px` per step,
        // so in the decay region the envelope grows by a constant factor and
        // the whole table costs ~1 `exp` per live pulse instead of NP per
        // pixel.
        let lut_len = max_d + 1;
        if st.env_lut.len() != lut_len {
            st.env_lut.clear();
            st.env_lut.resize(lut_len, 0.0);
        } else {
            st.env_lut.fill(0.0);
        }
        // `min` before `exp` so an absurd tempo/geometry combination cannot
        // produce `inf` (and then `0 * inf = NaN`) in the incremental step.
        let k_step = (s_per_px / glow_s).min(88.0).exp();
        let pulses = st.pulses;
        for p in pulses.iter() {
            if p.amp <= 0.0 {
                continue;
            }
            // Wavefront age at d = 0. A pulse born this frame is 0 and
            // contributes nothing until the next one.
            let mut tau = p.age;
            if tau <= 0.0 {
                continue;
            }
            let mut e = if tau < ATK_S {
                tau / ATK_S
            } else {
                (-(tau - ATK_S) / glow_s).exp()
            };
            for slot in st.env_lut.iter_mut() {
                *slot += p.amp * e;
                tau -= s_per_px;
                if tau <= 0.0 {
                    // The wavefront has not reached farther pixels yet.
                    break;
                }
                e = if tau < ATK_S { tau / ATK_S } else { e * k_step };
                if e > 1.0 {
                    // Rounding overshoot at the attack/decay seam.
                    e = 1.0;
                }
            }
        }

        // ---- render ------------------------------------------------------
        let cf = if st.cflash > 0.0 {
            smootherstep(st.cflash) * centre_flash.min(1.0)
        } else {
            0.0
        };

        for (r, row) in rows.iter().enumerate() {
            if row.len == 0 {
                continue;
            }
            // Physical centre of this row, in visual pixels.
            let ctr = 0.5 * (row.len - 1) as f32;
            // The wings sit one row out: radially further from the core, so
            // their wavefront arrives later. Row 0 is the core row.
            let r_gap = if r == 0 { 0.0 } else { wing_offset };

            for i in 0..row.len {
                let d = r_gap + (i as f32 - ctr).abs();
                // `as usize` truncates toward zero and saturates, so a
                // negative or NaN `d` lands on 0 rather than panicking.
                let di = (d as usize).min(max_d);
                let mut lvl = st.env_lut[di].clamp(0.0, 1.0);
                // Soft pool around the centre, filled by the sub-bass
                // sustain floor: the core embers with the low end between
                // kicks and returns to true black in silence.
                let core_glow = smootherstep(1.0 - d / CORE_POOL_PX);
                lvl = (lvl + BASS_SUSTAIN * st.bass_env * core_glow).clamp(0.0, 1.0);
                let c = palette.sample(st.pal_phase + GRAD_SPREAD * (d / span_div));
                // Truncated to a byte exactly where the C++ casts, so the
                // pump fades cleanly to true black.
                let scaled = nscale8(c, ((lvl * bright).clamp(0.0, 1.0) * 255.0) as u8);
                out[row.buf_from_visual(i)] = scaled;
            }

            let slice = &mut out[row.start..row.start + row.len];
            blur1d(slice, BLUR_AMOUNT);

            // Warm-white core pop, a few pixels wide, added **after** the
            // blur so it stays a point. The only white in the effect.
            if cf > 0.02 {
                let cpx = (ctr + 0.5) as usize;
                let half = ((row.len as f32 * 0.05) as usize).max(1);
                let lo = cpx.saturating_sub(half);
                let hi = (cpx + half).min(row.len - 1);
                for li in lo..=hi {
                    let k = li as i64 - cpx as i64;
                    let fall = 1.0 - k.unsigned_abs() as f32 / (half + 1) as f32;
                    // `w` is truncated to a byte *before* the per-channel
                    // ratios, as the C++ does: `uint8_t w` then
                    // `(uint8_t)(w*0.88f)`. `WARM_HEAD` is that (1, .88, .6).
                    let w = (cf * fall * POP_PEAK).clamp(0.0, 255.0) as u8;
                    let idx = row.buf_from_visual(li);
                    out[idx] = warm_add(out[idx], w as f32, WARM_HEAD);
                }
            }
        }

        for px in out.iter_mut() {
            *px = black_floor_rgb(*px, FLOOR_RGB.0, FLOOR_RGB.1, FLOOR_RGB.2);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::rig::effects::booth::shared::RowView;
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
    /// 120 BPM: one beat is 0.5 s, i.e. 30 frames.
    const BEAT_FRAMES: usize = 30;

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
        st: &mut CoreState,
        out: &mut [Rgb],
        t: f32,
        prev_t: f32,
        dt: f32,
        rows: &[RowView],
        audio: Option<&AudioBands>,
        p: &HashMap<String, f32>,
    ) {
        Core.step(
            st,
            &frame(t, prev_t, dt, rows, audio),
            &Params::new(p),
            pal(),
            out,
        );
    }

    /// Frame `k` of a 60 Hz run starting at `t = 0`; frame 0 has the
    /// runtime's first-frame semantics (`dt = 0`, `prev_t == t`).
    fn run_frames(
        st: &mut CoreState,
        out: &mut [Rgb],
        frames: usize,
        rows: &[RowView],
        p: &HashMap<String, f32>,
    ) {
        for k in 0..=frames {
            let t = k as f32 * DT;
            if k == 0 {
                step(st, out, t, t, 0.0, rows, None, p);
            } else {
                step(st, out, t, t - DT, DT, rows, None, p);
            }
        }
    }

    /// Frame index at which `probe` first exceeds `thresh` on the red
    /// channel, over a 60 Hz run of `frames` frames.
    fn first_lit(
        p: &HashMap<String, f32>,
        probe: usize,
        frames: usize,
        thresh: u8,
    ) -> Option<usize> {
        let (mut st, mut out) = (CoreState::default(), vec![Rgb::default(); N]);
        for k in 0..=frames {
            let t = k as f32 * DT;
            if k == 0 {
                step(&mut st, &mut out, t, t, 0.0, &ROWS, None, p);
            } else {
                step(&mut st, &mut out, t, t - DT, DT, &ROWS, None, p);
            }
            if out[probe].0 > thresh {
                return Some(k);
            }
        }
        None
    }

    /// The step contract: no panic at any length, `out.len()` untouched.
    #[test]
    fn any_length_and_no_geometry() {
        let p = params(&[]);
        for n in [0usize, 1, 60, 1000] {
            let mut st = CoreState::default();
            let mut out = vec![Rgb(9, 9, 9); n];
            for k in 0..3 {
                let t = k as f32 * DT;
                let prev = if k == 0 { t } else { t - DT };
                let dt = if k == 0 { 0.0 } else { DT };
                // No rows at all: the degrade rule gives one row of `n`.
                step(&mut st, &mut out, t, prev, dt, &[], None, &p);
                assert_eq!(out.len(), n, "n = {n}, step {k}");
            }
        }
        // Rows that do not match the pixel count degrade, they never index
        // past the end.
        let mut st = CoreState::default();
        let mut out = vec![Rgb::default(); 60];
        run_frames(&mut st, &mut out, 3, &ROWS, &p);
        assert_eq!(out.len(), 60);
    }

    /// Step-deterministic: same history in, same bytes out.
    #[test]
    fn two_identical_runs_agree() {
        let p = params(&[]);
        let run = || {
            let (mut st, mut out) = (CoreState::default(), vec![Rgb::default(); N]);
            run_frames(&mut st, &mut out, 100, &ROWS, &p);
            out
        };
        assert_eq!(run(), run());
    }

    /// The lopsided geometry *is* the feature: one wavefront, three ends,
    /// three arrival times. The 34-px top row's end lights before the 88,
    /// which lights before the 150.
    #[test]
    fn the_short_row_reaches_its_end_first() {
        let p = params(&[("wing_offset_px", 0.0)]);
        let ends: Vec<usize> = ROWS.iter().map(|r| r.buf_from_visual(r.len - 1)).collect();
        let lit: Vec<usize> = ends
            .iter()
            .map(|&i| first_lit(&p, i, 150, 20).unwrap_or_else(|| panic!("pixel {i} never lit")))
            .collect();
        assert!(
            lit[2] < lit[1] && lit[1] < lit[0],
            "arrival order should be 34 -> 88 -> 150, got {lit:?}"
        );
        // And the pulse is born on the beat, not on frame 0.
        assert!(lit[2] > BEAT_FRAMES, "lit before the first beat: {lit:?}");
    }

    /// `wing_offset_px` moves the wings radially outward, so their whole row
    /// arrives later — and leaves the core row untouched.
    #[test]
    fn the_wing_offset_delays_only_the_wings() {
        let near = params(&[("wing_offset_px", 0.0)]);
        let far = params(&[("wing_offset_px", 40.0)]);
        // Centre pixel of the 88-px wing.
        let probe = ROWS[1].buf_from_visual(ROWS[1].len / 2);
        let a = first_lit(&near, probe, 200, 20).expect("wing lights");
        let b = first_lit(&far, probe, 200, 20).expect("offset wing lights");
        assert!(b > a, "offset wing lit at {b}, un-offset at {a}");

        // The core row does not carry the gap, so it is byte-identical.
        let render = |p: &HashMap<String, f32>| {
            let (mut st, mut out) = (CoreState::default(), vec![Rgb::default(); N]);
            run_frames(&mut st, &mut out, 70, &ROWS, p);
            out
        };
        let (x, y) = (render(&near), render(&far));
        assert_eq!(
            x[..ROWS[0].len],
            y[..ROWS[0].len],
            "the wing offset must not touch the core row"
        );
    }

    /// The incremental LUT is an optimisation, not a different envelope:
    /// it must agree with the direct `Σ amp · exp(−(τ − d·s_per_px − ATK)/glow)`.
    #[test]
    fn env_lut_matches_the_brute_force_envelope() {
        let p = params(&[("wing_offset_px", 14.0)]);
        let (mut st, mut out) = (CoreState::default(), vec![Rgb::default(); N]);
        let glow_s = 0.378;
        let half_span = 74.5f32;
        let s_per_px = 1.0 * 0.5 / half_span;

        let mut checked = 0;
        for k in 0..=130 {
            let t = k as f32 * DT;
            if k == 0 {
                step(&mut st, &mut out, t, t, 0.0, &ROWS, None, &p);
            } else {
                step(&mut st, &mut out, t, t - DT, DT, &ROWS, None, &p);
            }
            if ![40usize, 70, 95, 130].contains(&k) {
                continue;
            }
            assert!(
                st.pulses.iter().filter(|q| q.amp > 0.0).count() >= 1,
                "frame {k}: nothing in flight to check"
            );
            for (d, got) in st.env_lut.iter().enumerate() {
                let mut want = 0.0f32;
                for q in st.pulses.iter() {
                    if q.amp <= 0.0 || q.age <= 0.0 {
                        continue;
                    }
                    let tau = q.age - d as f32 * s_per_px;
                    if tau <= 0.0 {
                        continue;
                    }
                    want += q.amp
                        * if tau < ATK_S {
                            tau / ATK_S
                        } else {
                            (-(tau - ATK_S) / glow_s).exp()
                        };
                }
                assert!(
                    (got - want).abs() < 1e-3,
                    "frame {k}, d = {d}: lut {got}, brute force {want}"
                );
            }
            checked += 1;
        }
        assert_eq!(checked, 4);
    }

    /// With `kick_pumps` off the ring advances on beat crossings and nothing
    /// else, however loudly the detector is firing.
    #[test]
    fn kick_pumps_off_leaves_only_grid_pulses() {
        let p = params(&[("kick_pumps", 0.0)]);
        let (mut st, mut out) = (CoreState::default(), vec![Rgb::default(); N]);
        let mut emits = 0;
        let mut prev_head = st.p_head;
        // 120 frames = 2 s = beats 1, 2, 3, 4 crossed.
        for k in 0..=120 {
            let t = k as f32 * DT;
            let bands = AudioBands {
                bands: [0.6; 8],
                kick_seq: k as u32 + 1,
                ..Default::default()
            };
            if k == 0 {
                step(&mut st, &mut out, t, t, 0.0, &ROWS, Some(&bands), &p);
            } else {
                step(&mut st, &mut out, t, t - DT, DT, &ROWS, Some(&bands), &p);
            }
            if st.p_head != prev_head {
                emits += 1;
                prev_head = st.p_head;
            }
        }
        assert_eq!(emits, 4, "one pulse per beat crossing, no more");
    }

    /// A kick event adds exactly one pulse, once per frame, even when the
    /// counter jumped by three — and the 120 ms refractory holds the next
    /// one off.
    #[test]
    fn a_kick_seq_burst_adds_exactly_one_pulse() {
        let p = params(&[]);
        let (mut st, mut out) = (CoreState::default(), vec![Rgb::default(); N]);
        // Park inside beat 1..2 so no grid line is ever crossed.
        let quiet = AudioBands {
            bands: [0.5; 8],
            kick_seq: 0,
            ..Default::default()
        };
        let t0 = 0.55;
        step(&mut st, &mut out, t0, t0, 0.0, &ROWS, Some(&quiet), &p);
        assert_eq!(st.p_head, 0, "the first frame must not fire");

        let burst = AudioBands {
            kick_seq: 3,
            ..quiet
        };
        let t1 = t0 + DT;
        step(&mut st, &mut out, t1, t0, DT, &ROWS, Some(&burst), &p);
        assert_eq!(st.p_head, 1, "a jump of 3 is still one pump");

        // Refractory: the very next frame's event is swallowed.
        let more = AudioBands {
            kick_seq: 4,
            ..quiet
        };
        let t2 = t1 + DT;
        step(&mut st, &mut out, t2, t1, DT, &ROWS, Some(&more), &p);
        assert_eq!(st.p_head, 1, "120 ms refractory should hold");

        // ... and released once 120 ms have passed.
        let mut t = t2;
        for _ in 0..9 {
            let prev = t;
            t += DT;
            step(&mut st, &mut out, t, prev, DT, &ROWS, Some(&more), &p);
        }
        let later = AudioBands {
            kick_seq: 5,
            ..quiet
        };
        let prev = t;
        t += DT;
        step(&mut st, &mut out, t, prev, DT, &ROWS, Some(&later), &p);
        assert_eq!(st.p_head, 2, "the refractory should have released");
    }

    /// 010-T3.3 — a **fresh** state that meets a detector mid-night must not
    /// read the accumulated `kick_seq` as a burst of new events. The tracker
    /// is primed on the first step, so frame one is silent and the *next*
    /// increment is the first pump.
    #[test]
    fn a_fresh_state_primes_the_kick_tracker() {
        let p = params(&[]);
        let (mut st, mut out) = (CoreState::default(), vec![Rgb::default(); N]);
        // Park inside beat 1..2 so no grid line is ever crossed: every pulse
        // in this test comes from the kick path alone.
        let mid_night = AudioBands {
            bands: [0.5; 8],
            kick_seq: 17,
            ..Default::default()
        };
        let t0 = 0.55;
        step(&mut st, &mut out, t0, t0, 0.0, &ROWS, Some(&mid_night), &p);
        assert_eq!(
            st.p_head, 0,
            "a fresh state must not pump on the sequence it started at"
        );
        assert!(
            out.iter().all(|c| *c == Rgb(0, 0, 0)),
            "and the frame must be black"
        );

        // Now a real kick: one increment, one pump.
        let kicked = AudioBands {
            kick_seq: 18,
            ..mid_night
        };
        let t1 = t0 + DT;
        step(&mut st, &mut out, t1, t0, DT, &ROWS, Some(&kicked), &p);
        assert_eq!(st.p_head, 1, "the next increment is the first pump");
    }

    /// The warm-white pop is the effect's only white, it lands on a downbeat
    /// and it stays inside the centre ~10 % of each row (it is added after
    /// the blur, so it cannot smear outward). Differencing two otherwise
    /// identical runs isolates it exactly.
    #[test]
    fn the_centre_pop_stays_in_the_centre() {
        // Frame 120 = t 2.0 s = beat 4, a downbeat.
        let render = |flash: f32| {
            let (mut st, mut out) = (CoreState::default(), vec![Rgb::default(); N]);
            let p = params(&[("centre_flash", flash)]);
            run_frames(&mut st, &mut out, 120, &ROWS, &p);
            (st.cflash, out)
        };
        let (cflash, with) = render(0.6);
        let (_, without) = render(0.0);
        assert!(cflash > 0.9, "the downbeat should have lit the pop");

        let mut differing = 0;
        for row in ROWS.iter() {
            let ctr = 0.5 * (row.len - 1) as f32;
            let cpx = (ctr + 0.5) as usize;
            let half = ((row.len as f32 * 0.05) as usize).max(1);
            let window: Vec<usize> = (cpx.saturating_sub(half)..=(cpx + half).min(row.len - 1))
                .map(|li| row.buf_from_visual(li))
                .collect();
            for i in 0..row.len {
                let idx = row.start + i;
                if with[idx] == without[idx] {
                    continue;
                }
                differing += 1;
                assert!(
                    window.contains(&idx),
                    "pop leaked to pixel {i} of the {}-px row",
                    row.len
                );
            }
            // It must actually land.
            let centre = row.buf_from_visual(cpx);
            assert!(
                with[centre].0 > without[centre].0,
                "no pop at the centre of the {}-px row",
                row.len
            );
        }
        assert!(differing > 10, "only {differing} pixels changed");
    }

    /// Black in silence: no audio, the show clock parked past a beat, three
    /// seconds of `dt`. The sustain floor is zero, every pulse has decayed
    /// past the byte floor and the pop envelope has run out, so every pixel
    /// is *exactly* black.
    #[test]
    fn silence_reaches_exact_black() {
        let p = params(&[]);
        let (mut st, mut out) = (CoreState::default(), vec![Rgb::default(); N]);
        run_frames(&mut st, &mut out, 121, &ROWS, &p);
        assert!(
            out.iter().any(|c| c.0 > 0),
            "it must light in the first place"
        );

        let t = 121.0 * DT;
        for _ in 0..180 {
            step(&mut st, &mut out, t, t, DT, &ROWS, None, &p);
        }
        assert_eq!(st.cflash, 0.0, "the pop envelope must reach zero");
        assert_eq!(st.bass_env, 0.0, "the sustain floor must reach zero");
        assert!(
            out.iter().all(|c| *c == Rgb(0, 0, 0)),
            "not black: {:?}",
            out.iter().find(|c| **c != Rgb(0, 0, 0))
        );
    }

    /// The booth stays warm. `booth_festival`'s purple whisper (entry 14) is
    /// the only cool stop and `pal_phase` walks at 1/60 s⁻¹, so a run this
    /// long never reaches it; the pop is `WARM_HEAD`, not white.
    #[test]
    fn never_cooler_than_the_palette() {
        let p = params(&[]);
        let (mut st, mut out) = (CoreState::default(), vec![Rgb::default(); N]);
        for k in 0..=200 {
            let t = k as f32 * DT;
            let bands = AudioBands {
                bands: [0.7; 8],
                kick_seq: (k / 7) as u32,
                ..Default::default()
            };
            if k == 0 {
                step(&mut st, &mut out, t, t, 0.0, &ROWS, Some(&bands), &p);
            } else {
                step(&mut st, &mut out, t, t - DT, DT, &ROWS, Some(&bands), &p);
            }
            assert!(
                out.iter().all(|c| c.2 as f32 <= 1.25 * c.0 as f32 + 1.0),
                "cold pixel at frame {k}: {:?}",
                out.iter().find(|c| c.2 as f32 > 1.25 * c.0 as f32 + 1.0)
            );
        }
        assert!(out.iter().any(|c| c.0 > 100), "and it must actually light");
    }

    #[test]
    fn registered_as_a_stateful_effect() {
        let e = crate::rig::effects::find("booth_core").expect("registered");
        assert!(matches!(e, EffectRef::Stateful(_)));
        assert!(e.is_stateful());
        assert_eq!(e.default_palette(), Some("booth_festival"));
        assert_eq!(e.params().len(), PARAMS.len());
        for d in e.params() {
            assert!(d.min <= d.default && d.default <= d.max, "{}", d.key);
        }
        // `pump_beats` is the physical quantity, not WLED's inverted slider:
        // the low end is the *fast* pump.
        assert_eq!(PARAMS[0].min, 0.5);
        assert_eq!(PARAMS[0].max, 1.6);
    }
}
