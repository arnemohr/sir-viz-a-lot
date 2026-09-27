//! `night_arc` — the **Night Arc**: the timeline math as pure functions
//! (010-T2.2a, the score) plus [`BoothNightArc`], the director that plays it
//! (010-T2.2b, the band).
//!
//! **The effect.** `booth_night_arc` is [`BoothVj2`](super::director::BoothVj2)
//! with the operator's hands taken off three sliders. The same
//! [`DirectorCore`] runs the same six children, the same mode machine and
//! the same freeze-dissolve; what changes is that **dwell, variety, dissolve,
//! ring membership, the cut quantum, the quiet threshold and the colour are
//! all functions of the time of night** rather than of a param. Over the
//! eight hours from 20:30 the show walks the six movements below by itself:
//! long 24-bar dwells and soft 4.5-beat crossfades in a wide warm palette at
//! Ankunft, down to 9-bar dwells, near-cuts and a narrow white-hot amber at
//! Weissglut, and back out through the ember afterglow of Glutnest.
//! Concretely, per frame:
//!
//! - **Position** `p` from the wall clock ([`read_head_window`] over the
//!   `window_start_min` / `window_end_min` params) — or from `night_pos`,
//!   which above 0 is a **manual scrub** so the arc can be rehearsed at four
//!   in the afternoon. Outside the window, or with no clock, the effect is in
//!   **standby**: it holds `p = 0`, the Ankunft calm, and never goes black.
//!   rmap has **no free-run** (`NA-FR-ARC-6` dropped, plan A4) — a laptop has
//!   a clock; no clock means the show is not running, which is what
//!   `dmx_show.py` does with the pars.
//! - **Lanes** [`dwell`] + [`plateau_wander`], [`variety`], [`dissolve`] fill
//!   the core's `DirectorInputs`, overriding what VJ 2 reads from its
//!   sliders; `quiet_sense` is scaled by `1 − 0.45·N` ([`night_depth`]), so
//!   the peak of the night resists dropping into the quiet register.
//! - **Gear** (`NA-FR-VJ-3`): ring cuts quantise to 32 beats until
//!   `p ≥ 0.44`, then to 16 — a discrete change at Weissglut, not a lerp.
//!   `phrase_lock` (default **off** here, on in VJ 2) pins 32 all night.
//! - **Ring membership** (`NA-FR-VJ-4`): [`ring_draw`] samples four distinct
//!   children from the movement's weights, queued into the core and adopted
//!   at the next **lap seam** — a movement boundary never cuts mid-lap.
//! - **Colour**: [`night_palette`] re-derived at most once a second and
//!   passed as the core's `palette_override`, so every child that would have
//!   sampled `booth_festival` samples the night's palette instead (Embers
//!   keeps `booth_heat`, by the core's rule).
//!
//! **What the arc is.** One wall-clock read-head `p ∈ [0, 1]` walks the
//! night from **20:30 to 04:30** (8 h) and every lane the director drives —
//! dwell, variety, dissolve, palette window, warm-white lift, cool
//! crossfade, ring membership, plateau wander — is a function of that one
//! number. Six named movements sit on it:
//!
//! | # | movement | `p <` | feel |
//! |---|---|---|---|
//! | 0 | Ankunft | 0.12 | calm, warm, wide palette, Core out |
//! | 1 | Lampionlicht | 0.31 | the designed backbone |
//! | 2 | Bummelgroove | 0.44 | building; Aurora drops out |
//! | 3 | Weissglut | 0.75 | the peak; Aurora+Embers excluded, cool crossfade |
//! | 4 | Glutnest | 0.90 | ember afterglow; Embers then Aurora re-admitted |
//! | 5 | Morgengrauen | 1.01 | mirrors Ankunft |
//!
//! **This file mirrors two others and must stay in lockstep** (`NA-DEC-7`,
//! "mirrored constants, not a telemetry packet"): the firmware
//! `$W/wled00/booth_night_arc.h` and the laptop `$W/logging_server/dmx_show.py`.
//! Only the *timeline* is shared across all three — window `S`/`E`, the bell
//! `N`, the movement thresholds and the energy floor/ceiling scalars. The
//! per-instrument lanes below ([`DWELL_BARS`], [`VARIETY`], [`DISSOLVE_B`],
//! the colour and ring tables) are the **strip's** lanes and live only here
//! and in the header; the pars' own lanes live only in `dmx_show.py`. The
//! header's parity harness is `$W/logging_server/check_night_arc_firmware.py`
//! and its assertions are ported into this file's tests.
//!
//! **Two deliberate deviations from the header** (plan A4 / A5, to carry
//! into spec 010):
//!
//! - **No free-run.** `NA-FR-ARC-6` (clockless free-run off uptime, 8 h per
//!   lap, wrapping) exists because an ESP32 can boot without a clock and
//!   would otherwise freeze at the Ankunft anchor all night. A laptop always
//!   has a clock, so rmap does what `dmx_show.py` does: no clock, or a clock
//!   outside the window, → **standby** ([`read_head`] returns `None`, the
//!   director holds Ankunft calm; `NA-FR-ARC-2`). [`free_run`] is ported
//!   anyway so the parity tests can still pin it.
//! - **The colour remap is data, not a global hook.** In the firmware
//!   `NA-FR-COL-1` injects the remap inside `bf_color` behind a
//!   `g_bfNightRemap` global (`$W/wled00/FX.cpp:5905-5925`). Here it is
//!   [`night_palette`]: the same arithmetic, evaluated once per second into
//!   a 64-stop derived [`Palette`] that the director substitutes wherever a
//!   child would have sampled `booth_festival`. Same pixels, no globals.
//!
//! Requirements covered: `NA-FR-ARC-1..5` (read-head, standby, bell `N`,
//! colour on `p`), `NA-FR-COL-2..5` (warm cap, purple mask, chromatic-warm
//! lift, cool crossfade), `NA-FR-VJ-4` (night-weighted ring pool).
//! `NA-FR-VJ-3` (the `q 32→16` gear change) belongs to the director, not
//! here.
use super::director::{Child, DirectorCore, DirectorInputs, DirectorTuning};
use super::shared::{Rng32, blend, qadd8};
use crate::rig::effects::{EffectInput, Palette, ParamDesc, Params, Rgb, StepEffect, palettes};

// ---------------------------------------------------------------------------
// Window and energy envelope — SHARED with `dmx_show.py` (NA-DEC-7).
// ---------------------------------------------------------------------------

/// Show-window start, seconds of day: **20:30** (`NA_SOD_START`, mirrors
/// `dmx_show.NIGHT_START_MIN * 60`). `NA-FR-ARC-1`.
pub const SOD_START: i64 = 20 * 3600 + 30 * 60; // 73800

/// Show-window end, seconds of day **unwrapped past midnight**: 28:30, i.e.
/// 04:30 the next morning (`NA_SOD_END`, mirrors `dmx_show.NIGHT_END_MIN * 60`).
/// `NA-FR-ARC-1`.
pub const SOD_END: i64 = 28 * 3600 + 30 * 60; // 102600

/// Energy floor at `N = 0` (`NA_E_FLOOR_LO` / `NIGHT_E_FLOOR_LO`).
pub const E_FLOOR_LO: f32 = 0.10;
/// Energy floor at `N = 1` (`NA_E_FLOOR_HI` / `NIGHT_E_FLOOR_HI`).
pub const E_FLOOR_HI: f32 = 0.55;
/// Energy ceiling at `N = 0` (`NA_E_CEIL_LO` / `NIGHT_E_CEIL_LO`).
pub const E_CEIL_LO: f32 = 0.40;
/// Energy ceiling at `N = 1` (`NA_E_CEIL_HI` / `NIGHT_E_CEIL_HI`).
pub const E_CEIL_HI: f32 = 1.00;

/// Movement upper bounds on `p`, index 0..5 = Ankunft..Morgengrauen
/// (`na_movement`'s `TH[6]`, mirrors `dmx_show.NIGHT_MOVEMENTS`). The final
/// `1.01` is a **sentinel**, not a real boundary: it makes `p == 1.0` fall
/// inside Morgengrauen instead of off the end of the table.
pub const MOVEMENT_THRESH: [f32; 6] = [0.12, 0.31, 0.44, 0.75, 0.90, 1.01];

// ---------------------------------------------------------------------------
// Firmware-LOCAL orchestration lanes (the strip's, NOT mirrored on the laptop).
// ---------------------------------------------------------------------------

/// The six lane anchors on `p`, one per movement's centre of mass
/// (`NA_ANCHOR_P`). Every lane below is a [`smoothstep`] crossfade between
/// bracketing anchors, so nothing steps at a movement boundary.
pub const ANCHOR_P: [f32; 6] = [0.06, 0.215, 0.375, 0.595, 0.825, 0.955];

/// Backbone dwell in bars at each anchor (`NA_DWELL_BARS`): 24 bars of calm
/// at the edges, down to 9 at the peak.
pub const DWELL_BARS: [f32; 6] = [24.0, 21.0, 16.0, 9.0, 16.0, 24.0];

/// Ring-shuffle + dwell-jitter amount at each anchor (`NA_VARIETY`).
pub const VARIETY: [f32; 6] = [0.16, 0.39, 0.59, 1.00, 0.43, 0.16];

/// Crossfade length in beats at each anchor (`NA_DISSOLVE_B`): long soft
/// dissolves at the edges, near-cuts at the peak.
pub const DISSOLVE_B: [f32; 6] = [4.5, 4.0, 2.5, 1.0, 3.0, 4.0];

// ---------------------------------------------------------------------------
// Colour arc (T2.2).
// ---------------------------------------------------------------------------

/// Hard cap on the remapped palette phase (`NA_PURPLE_GUARD`).
///
/// `booth_festival` entry 14 is the cool purple whisper `(150, 55, 175)` at
/// palette position ~238, bleeding in from ~208 under linear blend.
/// `0.78 · 255 = 198`, a ~10-index margin below that bleed, so the night arc
/// can **never** sample the purple — warm by construction (`NA-FR-COL-3`).
/// **Coupling:** this guarantee assumes `booth_festival` keeps the purple at
/// entry 14; if a palette retune moves it lower, tighten this.
pub const PURPLE_GUARD: f32 = 0.78;

/// Centre of the movement's palette window at each anchor (`NA_PAL_CENTRE`):
/// peak → narrow on amber (white-hot), Glutnest → coral/rose ember, edges →
/// warm-pale spread.
pub const PAL_CENTRE: [f32; 6] = [0.20, 0.18, 0.15, 0.10, 0.42, 0.18];

/// Half-width of that window at each anchor (`NA_PAL_WIDTH`).
pub const PAL_WIDTH: [f32; 6] = [0.30, 0.28, 0.22, 0.12, 0.18, 0.28];

/// Red component of the chromatic-warm lift at full lift (`NA_LIFT_R`).
/// `R ≫ G > B` is what "white-hot" means here — a warm white, never a
/// daylight white (`NA-FR-COL-4`).
pub const LIFT_R: u8 = 90;
/// Green component of the chromatic-warm lift (`NA_LIFT_G`).
pub const LIFT_G: u8 = 55;
/// Blue component of the chromatic-warm lift (`NA_LIFT_B`).
pub const LIFT_B: u8 = 18;

/// Depth of the Weissglut cool crossfade at full gate (`PEAK_COOL_DEPTH`):
/// "strong shift, cool dominates", with a thin warm undertone left. Bench-tune.
///
/// This **deliberately breaks** the warm-at-all-times rule, for the peak only
/// (`NA-DP-4` / `NA-FR-COL-3` relaxed there), so the strip cools to match the
/// pars across the middle of the night and warms back for Glutnest.
pub const PEAK_COOL_DEPTH: f32 = 0.82;

// ---------------------------------------------------------------------------
// Ring membership (T1.4 / NA-FR-VJ-4) and plateau wander (T1.5).
// ---------------------------------------------------------------------------

/// Ring weights per movement per child (`NA_RING_W`). Child index is the
/// `CH_*` order: 0 Aurora, 1 Embers, 2 Comet, 3 Strokes, 4 Riser, 5 Core.
///
/// Weight `0` **excludes** a child from that movement. Every row has at
/// least four non-zero entries, so [`ring_draw`]'s 4-distinct draw always
/// exists.
pub const RING_W: [[u8; 6]; 6] = [
    //  AUR EMB COM STR RIS COR
    [5, 4, 2, 1, 1, 0], // Ankunft:      calm; Aurora/Embers in, Core out
    [1, 1, 3, 3, 3, 3], // Lampionlicht: the designed backbone
    [0, 1, 3, 3, 4, 3], // Bummelgroove: building; out of Aurora
    [0, 0, 4, 5, 2, 5], // Weissglut:    Core/Strokes/Comet; Aurora+Embers EXCLUDED
    [2, 4, 3, 2, 1, 3], // Glutnest:     re-admit Embers, then Aurora
    [5, 4, 2, 1, 1, 0], // Morgengrauen: mirrors Ankunft
];

/// First plateau-wander period in seconds (`NA_WANDER_T1`).
pub const WANDER_T1: f32 = 37.0;
/// Second plateau-wander period in seconds (`NA_WANDER_T2`). Incommensurate
/// with [`WANDER_T1`], so the sum never repeats on any night-length window.
pub const WANDER_T2: f32 = 61.0;
/// Peak wander amplitude in **bars** of dwell at full gate (`NA_WANDER_AMP`).
pub const WANDER_AMP: f32 = 2.0;

/// One free-run lap in seconds — exactly the show window, 8 h
/// (`NA_FREE_WINDOW_S`). Firmware-only; see [`free_run`].
pub const FREE_RUN_S: u64 = (SOD_END - SOD_START) as u64; // 28800

// ---------------------------------------------------------------------------
// Scalar helpers.
// ---------------------------------------------------------------------------

/// `na_clamp01`. `f32::clamp` is exactly the header's `x < 0 ? 0 : (x > 1 ? 1
/// : x)`, NaN included: the C's two comparisons are both false for NaN and
/// pass it through, and `clamp` documents the same passthrough.
#[inline]
pub fn clamp01(x: f32) -> f32 {
    x.clamp(0.0, 1.0)
}

/// `na_smoothstep(a, b, x)` — the header's own, mirroring `dmx_show._smoothstep`.
///
/// **This is the CUBIC** `t²(3−2t)`, *not* `booth::shared::smootherstep`
/// (the quintic `bf_smooth`). Every other ported booth envelope wants the
/// quintic; every Night Arc lane wants this one, because the laptop's pars
/// compute the cubic and the two machines must land on the same value at the
/// same minute. It also differs from `effects::smoothstep` in the degenerate
/// case: `b <= a` is a **step** at `a`, not a division guarded by `1e-6`.
#[inline]
pub fn smoothstep(a: f32, b: f32, x: f32) -> f32 {
    if b <= a {
        return if x < a { 0.0 } else { 1.0 };
    }
    let t = clamp01((x - a) / (b - a));
    t * t * (3.0 - 2.0 * t)
}

/// `na_night_depth(p)` — the bell `N`, peaking 00:00–02:30 and receding by
/// dawn (`NA-FR-ARC-3`). Shared with the laptop.
///
/// `N = smoothstep(0.10, 0.44, p) − 0.8·smoothstep(0.75, 1.00, p)`, clamped.
/// It never returns to 0 at dawn (it lands at 0.2), which is the point: the
/// last hour is still night, just no longer the peak.
#[inline]
pub fn night_depth(p: f32) -> f32 {
    let n = smoothstep(0.10, 0.44, p) - 0.8 * smoothstep(0.75, 1.00, p);
    clamp01(n)
}

/// `na_night_energy(e_live, N)` — envelope the live energy by night-depth:
/// **floor and ceiling both open up** with `N`, so the music plays in a room
/// that gets louder as the night deepens rather than being scaled by it.
#[inline]
pub fn night_energy(e_live: f32, n: f32) -> f32 {
    let fl = E_FLOOR_LO + (E_FLOOR_HI - E_FLOOR_LO) * n;
    let ce = E_CEIL_LO + (E_CEIL_HI - E_CEIL_LO) * n;
    fl + (ce - fl) * e_live
}

// ---------------------------------------------------------------------------
// Read-head.
// ---------------------------------------------------------------------------

/// The read-head over an **arbitrary** window, in seconds of day
/// (plan A4/B8: rmap exposes `window_start_min` / `window_end_min` as params).
///
/// `end_sod <= start_sod` unwraps past midnight (`+86400`); an already
/// unwrapped end (like [`SOD_END`] = 102600) is left alone, so
/// `read_head_window(sod, v, SOD_START, SOD_END)` and
/// `read_head_window(sod, v, 73800, 16200)` are the same function.
///
/// `None` = **standby**: invalid clock, or a clock outside the window. Not a
/// clamp to the end — the show is simply not running (`NA-FR-ARC-2`).
#[inline]
pub fn read_head_window(sod: i64, clock_valid: bool, start_sod: i64, end_sod: i64) -> Option<f32> {
    if !clock_valid {
        return None;
    }
    let end = if end_sod <= start_sod {
        end_sod + 86_400
    } else {
        end_sod
    };
    let mut sod = sod;
    if sod < start_sod {
        sod += 86_400; // after-midnight unwrap, same branch order as the header
    }
    if sod > end {
        return None;
    }
    Some((sod - start_sod) as f32 / (end - start_sod) as f32)
}

/// `na_read_head(sod, clock_valid)` — the fixed 20:30 → 04:30 read-head
/// (`NA-FR-ARC-1`), mirroring `ShowEngine._arc_p`'s clock branch exactly.
///
/// `None` where the header returns `-1.0f`: **standby**, not a clamp
/// (`NA-FR-ARC-2`). rmap has no free-run fallback (`NA-FR-ARC-6` dropped,
/// plan A4) — an invalid clock is standby too.
#[inline]
pub fn read_head(sod: i64, clock_valid: bool) -> Option<f32> {
    read_head_window(sod, clock_valid, SOD_START, SOD_END)
}

/// `na_movement(p)` — movement index `0..=5` from the read-head, by the
/// shared [`MOVEMENT_THRESH`] table.
#[inline]
pub fn movement(p: f32) -> usize {
    for (i, th) in MOVEMENT_THRESH.iter().enumerate() {
        if p < *th {
            return i;
        }
    }
    5
}

// ---------------------------------------------------------------------------
// Lanes.
// ---------------------------------------------------------------------------

/// `na_lane(p, NA_ANCHOR_P, values)` — 6-anchor [`smoothstep`] interpolation
/// over [`ANCHOR_P`] (T1.1: bracketing movements, crossfaded).
///
/// Flat outside the outer anchors, so `p = 0` and `p = 1` both sit on the
/// calm end of every lane — which is what makes the arc's ends match.
#[inline]
pub fn lane(p: f32, anchors_v: &[f32; 6]) -> f32 {
    if p <= ANCHOR_P[0] {
        return anchors_v[0];
    }
    if p >= ANCHOR_P[5] {
        return anchors_v[5];
    }
    for i in 0..5 {
        if p < ANCHOR_P[i + 1] {
            return anchors_v[i]
                + (anchors_v[i + 1] - anchors_v[i]) * smoothstep(ANCHOR_P[i], ANCHOR_P[i + 1], p);
        }
    }
    anchors_v[5]
}

/// `na_dwell(p)` — backbone dwell in bars ([`DWELL_BARS`]); overrides the
/// operator's rotate slider while the arc runs.
#[inline]
pub fn dwell(p: f32) -> f32 {
    lane(p, &DWELL_BARS)
}

/// `na_variety(p)` — ring shuffle + dwell jitter ([`VARIETY`]).
#[inline]
pub fn variety(p: f32) -> f32 {
    lane(p, &VARIETY)
}

/// `na_dissolve(p)` — crossfade length in beats ([`DISSOLVE_B`]).
#[inline]
pub fn dissolve(p: f32) -> f32 {
    lane(p, &DISSOLVE_B)
}

// ---------------------------------------------------------------------------
// Colour arc.
// ---------------------------------------------------------------------------

/// `na_palette_phase(p, phase01)` — remap a child's own palette phase into
/// the movement's warm window; result in `[0, PURPLE_GUARD]`.
///
/// `ph = centre(p) + (phase01 − 0.5)·2·width(p)`, then clamped low at 0 and
/// high at [`PURPLE_GUARD`]. Narrowing the window is what makes the night arc
/// warm **by construction** rather than by taste (`NA-FR-COL-2/3`): the
/// festival palette's one cool entry is unreachable at every `p`.
#[inline]
pub fn palette_phase(p: f32, phase01: f32) -> f32 {
    let c = lane(p, &PAL_CENTRE);
    let w = lane(p, &PAL_WIDTH);
    let ph = c + (phase01 - 0.5) * 2.0 * w;
    ph.clamp(0.0, PURPLE_GUARD) // hard purple mask: entry 14 unreachable
}

/// `na_white_lift(p)` — the warm-white lift gate, `0..1`.
///
/// **Plateau-peaked on `p`, not on the bell `N`** (`NA-FR-ARC-4`): the
/// asymmetry is the whole point, so Glutnest stays an ember afterglow
/// instead of mirroring the build. Rises 0.40→0.55, falls 0.72→0.82.
#[inline]
pub fn white_lift(p: f32) -> f32 {
    smoothstep(0.40, 0.55, p) * (1.0 - smoothstep(0.72, 0.82, p))
}

/// `na_weissglut_cool(p)` — the Weissglut cool-crossfade gate, `0..1`
/// (operator request 2026-07-28).
///
/// Ramps **in** over the ~15 min before 00:00 (`p` 0.41→0.47, late
/// Bummelgroove) and **out** over Weissglut→Glutnest (`p` 0.72→0.78) — the
/// two smooth transitions that were asked for. At full gate the warm
/// festival colour is crossfaded toward `booth_nightcool` at
/// [`PEAK_COOL_DEPTH`].
#[inline]
pub fn weissglut_cool(p: f32) -> f32 {
    smoothstep(0.41, 0.47, p) * (1.0 - smoothstep(0.72, 0.78, p))
}

// ---------------------------------------------------------------------------
// Ring membership.
// ---------------------------------------------------------------------------

/// `na_ring_weight(mov, child)` — one entry of [`RING_W`], with `mov` and
/// `child` clamped into range (the header clamps `mov`; `usize` makes the
/// negative half impossible here).
#[inline]
pub fn ring_weight(mov: usize, child: usize) -> u8 {
    RING_W[mov.min(5)][child.min(5)]
}

/// `na_ring_draw(mov, out, rng)` — draw **4 distinct children** by weighted
/// sampling *without replacement* from that movement's [`RING_W`] row
/// (`NA-FR-VJ-4`: the night-weighted ring pool replacing VJ 2's uniform
/// Fisher-Yates).
///
/// Each slot sums the remaining weights, draws `r` below that total, walks
/// the cumulative weights to pick the first child whose band contains `r`,
/// emits it and zeroes its weight. A zero-weight child is therefore never
/// drawn, and since every row has ≥4 non-zero entries the fallback branch
/// (`CH_COMET`, index 2) is unreachable — it is kept only because the header
/// keeps it.
///
/// **RNG mapping.** The header takes an `unsigned char (*rng)(void)` (i.e.
/// `hw_random8`) and computes `rng() % tot`. To keep the *distribution*
/// identical — including the modulo bias of folding 256 values onto a total
/// of 13 — this draws a byte with `rng.below(256)` (uniform over `0..=255`,
/// the same support as `hw_random8`) and applies the same `% tot`. Using
/// `rng.below(tot)` directly would be *less* biased and therefore **not** the
/// same distribution.
pub fn ring_draw(mov: usize, rng: &mut super::shared::Rng32) -> [u8; 4] {
    let mut w: [u32; 6] = [0; 6];
    for (c, wc) in w.iter_mut().enumerate() {
        *wc = ring_weight(mov, c) as u32;
    }
    let mut out = [0u8; 4];
    for slot in &mut out {
        let tot: u32 = w.iter().sum();
        if tot == 0 {
            *slot = 2; // fallback CH_COMET; never hit (>=4 non-zero per row)
            continue;
        }
        let r = rng.below(256) % tot;
        let mut acc = 0u32;
        let mut pick = 5usize;
        for (c, wc) in w.iter().enumerate() {
            acc += *wc;
            if *wc > 0 && r < acc {
                pick = c;
                break;
            }
        }
        *slot = pick as u8;
        w[pick] = 0;
    }
    out
}

// ---------------------------------------------------------------------------
// Plateau wander and free-run.
// ---------------------------------------------------------------------------

/// `na_plateau_wander(now_s, p)` — slow non-repeating dwell re-temper across
/// the 00:00–02:30 plateau (T1.5), in **bars**, bounded by ±[`WANDER_AMP`].
///
/// Two incommensurate wall-clock periods (37 s and 61 s) summed and halved,
/// gated to the plateau by `smoothstep(0.44, 0.50) · (1 − smoothstep(0.72,
/// 0.78))`. Outside the plateau it is exactly 0, so the lane table alone
/// decides the dwell at the edges.
#[inline]
pub fn plateau_wander(now_s: f32, p: f32) -> f32 {
    let g = smoothstep(0.44, 0.50, p) * (1.0 - smoothstep(0.72, 0.78, p));
    // The header writes `2.0f * 3.14159265f`; that literal rounds to exactly
    // `f32::consts::PI`, so this is the same product bit for bit.
    let s = 0.5
        * ((2.0 * std::f32::consts::PI * now_s / WANDER_T1).sin()
            + (2.0 * std::f32::consts::PI * now_s / WANDER_T2).sin());
    g * WANDER_AMP * s
}

/// `na_free_run(elapsed_ms)` — the firmware's **clockless** fallback
/// read-head: one lap per [`FREE_RUN_S`] (8 h), wrapping, `[0, 1)`.
///
/// **rmap does not use this** (`NA-FR-ARC-6` dropped, plan A4: a laptop has
/// a clock, so no clock means standby, matching `dmx_show.py`). It is ported
/// so the parity tests against `booth_night_arc.h` stay complete, and so the
/// deviation is visible in the code rather than only in a spec.
///
/// Integer modulo **before** the divide: exact, no float drift, and on the
/// ESP32 it survives the `millis()` rollover at ~49.7 d.
#[inline]
pub fn free_run(elapsed_ms: u64) -> f32 {
    let secs = (elapsed_ms / 1000) % FREE_RUN_S;
    secs as f32 / FREE_RUN_S as f32
}

// ---------------------------------------------------------------------------
// The derived night palette (plan A5 — `NA-FR-COL-1` as data).
// ---------------------------------------------------------------------------

/// Bake the Night Arc colour remap into a 64-stop palette (plan A5).
///
/// This is `bf_color`'s night branch (`$W/wled00/FX.cpp:5905-5925`) evaluated
/// at 64 evenly spaced phases instead of per pixel behind a global flag. For
/// each `raw = k/64`:
///
/// ```text
/// wg  = weissglut_cool(p)
/// col = festival.sample(palette_phase(p, raw))
/// lf  = white_lift(p) · (1 − wg)              // don't warm-white what is about to go cool
/// col = qadd8(col, LIFT_{R,G,B} · lf)         // chromatic-warm, saturating
/// col = blend(col, nightcool.sample(raw), wg · PEAK_COOL_DEPTH · 255)
/// ```
///
/// Note that the cool side samples `nightcool` at the child's **raw** phase,
/// not the remapped one: the purple mask is a festival-palette concern, and
/// `booth_nightcool` is cool everywhere by design.
///
/// The director resamples this roughly once per second and substitutes it
/// wherever a child would have taken `booth_festival`.
pub fn night_palette(p: f32, festival: &Palette, nightcool: &Palette) -> Palette {
    let wg = weissglut_cool(p);
    let lf = white_lift(p) * (1.0 - wg);
    let amount = (wg * PEAK_COOL_DEPTH * 255.0) as u8;
    let mut stops = Vec::with_capacity(64);
    for k in 0..64u32 {
        let raw = k as f32 / 64.0;
        let base = festival.sample(palette_phase(p, raw));
        let mut col = Rgb(
            qadd8(base.0, (LIFT_R as f32 * lf) as u8),
            qadd8(base.1, (LIFT_G as f32 * lf) as u8),
            qadd8(base.2, (LIFT_B as f32 * lf) as u8),
        );
        if wg > 0.0 {
            col = blend(col, nightcool.sample(raw), amount);
        }
        stops.push((raw, col));
    }
    Palette::new("booth_night", "Booth Night", stops)
}

// ---------------------------------------------------------------------------
// The effect (010-T2.2b) — `BoothNightArc` over `DirectorCore`
// ---------------------------------------------------------------------------

/// Salt folded into [`NightArcState::rng`]'s seed.
///
/// The core seeds its own [`Rng32`] from the *same* `EffectInput::seed`, and
/// two counter-hash generators started from one seed walk the same sequence.
/// Salting keeps the ring draw independent of the dwell jitter while both
/// stay replayable.
const RING_RNG_SALT: u64 = 0x004e_415f_5249_4e47; // "NA_RING"

/// Params, in picker order. Ranges and defaults are the WLED `@` string
/// (`sx=0,ix=120,c1=0,c2=0,c3=8,o1=1,o2=0,o3=1`, `FX.cpp:9368`) pushed
/// through the C++'s own `mapf` calls, plus the two rmap additions the
/// firmware could not have (it hard-codes its window):
///
/// | key | WLED slot | C++ | range | default |
/// |---|---|---|---|---|
/// | `night_pos` | `speed` 0 | `sx/255`, 0 = auto | 0–1 | 0 (auto) |
/// | `drop_hold_bars` | `intensity` 120 | `mapf(ix,0,255,4,24)` | 4–24 bars | 13.41 |
/// | `quiet_sense` | `custom3` 8 | `mapf(c3,0,**31**,0.015,0.06)` | 0.015–0.06 | 0.0266 |
/// | `phrase_lock` | `check2` 0 | bool | off/on | **off** |
/// | `drops` | `check3` 1 | bool | off/on | on |
/// | `window_start_min` | — | rmap | 0–1439 min | 1230 (20:30) |
/// | `window_end_min` | — | rmap | 0–1439 min | 270 (04:30) |
///
/// `phrase_lock` defaults **off** where VJ 2 has it on: the arc owns the
/// quantum (`NA-FR-VJ-3`, 32 → 16 at `p ≥ 0.44`) and locking it to 32 all
/// night is the override, not the norm.
///
/// Not present, deliberately: WLED's blank `c1`/`c2` slots — "Variety" and
/// "Dissolve" have no label in the `@` string because the arc drives them
/// ([`variety`], [`dissolve`]) — and `check1` "Flux assist", which only ever
/// fed the removed mic beat tracker.
const PARAMS: [ParamDesc; 7] = [
    ParamDesc {
        key: "night_pos",
        label: "Night pos",
        min: 0.0,
        max: 1.0,
        default: 0.0,
        unit: "",
        ..ParamDesc::BASE
    },
    ParamDesc {
        key: "drop_hold_bars",
        label: "Drop hold",
        min: 4.0,
        max: 24.0,
        default: 13.411_765,
        unit: "bars",
        ..ParamDesc::BASE
    },
    ParamDesc {
        key: "quiet_sense",
        label: "Quiet sense",
        min: 0.015,
        max: 0.06,
        default: 0.026_612_902,
        unit: "",
        ..ParamDesc::BASE
    },
    ParamDesc {
        key: "phrase_lock",
        label: "Phrase lock",
        min: 0.0,
        max: 1.0,
        default: 0.0,
        unit: "",
        choices: &["off", "on"],
    },
    ParamDesc {
        key: "drops",
        label: "Drops",
        min: 0.0,
        max: 1.0,
        default: 1.0,
        unit: "",
        choices: &["off", "on"],
    },
    ParamDesc {
        key: "window_start_min",
        label: "Window start",
        min: 0.0,
        max: 1439.0,
        // The shared timeline's own constant, so the param and the firmware
        // header cannot drift apart silently.
        default: (SOD_START / 60) as f32,
        unit: "min",
        ..ParamDesc::BASE
    },
    ParamDesc {
        key: "window_end_min",
        label: "Window end",
        min: 0.0,
        max: 1439.0,
        // `SOD_END` is unwrapped past midnight (28:30); the param is a
        // wall-clock minute, so it wraps back to 04:30.
        default: ((SOD_END % 86_400) / 60) as f32,
        unit: "min",
        ..ParamDesc::BASE
    },
];

/// Ring cut quantum in beats once the arc reaches Weissglut (`p ≥ 0.44`).
/// `NA-FR-VJ-3`: a **gear change**, not an interpolation.
const GEAR_QUANTUM_BEATS: f32 = 16.0;
/// Ring cut quantum in beats before that, and with `phrase_lock` on: the
/// 8-bar phrase.
const PHRASE_QUANTUM_BEATS: f32 = 32.0;
/// `p` at which the gear changes — the Bummelgroove → Weissglut boundary.
const GEAR_P: f32 = 0.44;
/// How far `quiet_th` is pulled down at full night depth (`NA-FR-ARC-3`'s
/// energy envelope: the peak of the night resists reading as quiet).
const QUIET_N_SCALE: f32 = 0.45;
/// Minimum interval between two derivations of the night palette, seconds of
/// **show** time. The remap is a 64-stop resample of two palettes; `p` moves
/// ~3.5e-5 per second, so anything faster is wasted work.
const PALETTE_REDERIVE_S: f32 = 1.0;
/// `p` must move at least this far before a re-derivation is worth it.
const PALETTE_REDERIVE_DP: f32 = 1e-3;

/// [`BoothNightArc`]'s state: a [`DirectorCore`] plus the three things the
/// arc owns — the derived palette (and when it was derived), the movement
/// the current ring cast was drawn for, and its own RNG.
#[derive(Default)]
pub struct NightArcState {
    core: DirectorCore,
    /// The derived night palette handed to the core as `palette_override`.
    night_palette: Option<Palette>,
    /// `p` it was derived at, and the show time it was derived at.
    palette_p: f32,
    palette_t: f32,
    /// The movement [`ring_draw`] last drew a cast for. `None` = first frame.
    ring_movement: Option<usize>,
    rng: Rng32,
    /// This frame's read-head, `None` in standby — [`NightArcState::arc_position`].
    arc_p: Option<f32>,
    /// 010-T3.3 — what the last `tracing::info!` said about the read-head,
    /// so a transition logs **once** rather than at 60 Hz. `None` = nothing
    /// logged yet (a fresh state always logs its first frame).
    logged_source: Option<ArcSource>,
    /// Test-only derivation counter, so "at most once per second" is a test
    /// rather than a claim.
    #[cfg(test)]
    derivations: u32,
}

/// 010-T3.3 — where this frame's read-head came from. Only the *kind*
/// matters for logging: `p` moves continuously, the source does not.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ArcSource {
    /// No clock, or a clock outside the window: the Ankunft anchor
    /// (`NA-FR-ARC-2`).
    Standby,
    /// `night_pos > 0` — the operator is scrubbing the night by hand.
    Scrub,
    /// The wall clock, inside the window.
    Running,
}

impl ArcSource {
    fn label(self) -> &'static str {
        match self {
            ArcSource::Standby => "standby",
            ArcSource::Scrub => "manual scrub",
            ArcSource::Running => "running",
        }
    }
}

impl NightArcState {
    /// The read-head as of the last step: `Some(p)` while the arc is running
    /// (wall clock inside the window, or a manual `night_pos` scrub), `None`
    /// in **standby**. For tests and, later, telemetry.
    pub fn arc_position(&self) -> Option<f32> {
        self.arc_p
    }

    /// The director underneath — its mode, current child and ring.
    pub fn core(&self) -> &DirectorCore {
        &self.core
    }
}

/// This frame's read-head (`NA-FR-ARC-1/2`), from the params and the wall
/// clock: `night_pos > 0` is a **manual scrub** (bench), `0` hands the arc
/// to `input.wall_clock_sod` over the `window_start_min` /
/// `window_end_min` window. `None` is **standby** — no clock, or a clock
/// outside the window. No free-run (plan A4).
fn read_head_of(input: &EffectInput, params: &Params) -> Option<f32> {
    let night_pos = params.get(&PARAMS[0]);
    if night_pos > 0.0 {
        return Some(clamp01(night_pos));
    }
    let start = params.get(&PARAMS[5]) as i64 * 60;
    let end = params.get(&PARAMS[6]) as i64 * 60;
    let sod = input.wall_clock_sod;
    read_head_window(sod.unwrap_or(0) as i64, sod.is_some(), start, end)
}

/// The arc's lanes as the director's per-frame dials: this is where the
/// Night Arc differs from VJ 2 at all. `pc` is the read-head, `0.0` in
/// standby.
///
/// - dwell, variety and dissolve come from the lane tables, **overriding**
///   the three sliders VJ 2 reads them from (there is no param for them);
/// - `quiet_th` is the operator's `quiet_sense` scaled by `1 − 0.45·N`, so
///   the deep night resists reading as quiet;
/// - the ring quantum is a **gear** (`NA-FR-VJ-3`): 32 beats until
///   `p ≥ 0.44`, 16 after — and 32 all night with `phrase_lock` on (which
///   the core then applies itself through `DirectorTuning::phrase_quantum`).
fn director_inputs(pc: f32, t_secs: f32, params: &Params) -> DirectorInputs {
    let phrase_lock = params.get(&PARAMS[3]) >= 0.5;
    DirectorInputs {
        rotate_bars: dwell(pc) + plateau_wander(t_secs, pc),
        variety: variety(pc),
        dissolve_beats: dissolve(pc),
        quiet_th: params.get(&PARAMS[2]) * (1.0 - QUIET_N_SCALE * night_depth(pc)),
        phrase_lock,
        drops: params.get(&PARAMS[4]) >= 0.5,
        hold_bars: params.get(&PARAMS[1]),
        quantum_ring: if phrase_lock || pc < GEAR_P {
            PHRASE_QUANTUM_BEATS
        } else {
            GEAR_QUANTUM_BEATS
        },
    }
}

/// The booth's **Night Arc**: VJ 2 driven by the clock instead of by
/// sliders. See the module docs for the six movements and what each lane
/// does; `night_pos > 0` scrubs the whole night for a bench rehearsal.
///
/// **The fixture palette does nothing here**, as with VJ 2: every child runs
/// through its own default palette, and the arc substitutes its derived
/// night palette wherever that default is `booth_festival`.
pub struct BoothNightArc;

impl StepEffect for BoothNightArc {
    type State = NightArcState;

    fn id(&self) -> &'static str {
        "booth_night_arc"
    }

    fn name(&self) -> &'static str {
        "Booth Night Arc"
    }

    fn description(&self) -> &'static str {
        "The night as one arc: dwell, colour, cast and cut quantum all follow the wall clock from dusk to dawn."
    }

    fn params(&self) -> &'static [ParamDesc] {
        &PARAMS
    }

    fn default_palette(&self) -> Option<&'static str> {
        Some("booth_festival")
    }

    /// 010-T3.3 — **no**. A director runs every child through the child's
    /// own `default_palette()` (spec D6), so the fixture's palette never
    /// reaches a pixel; the inspector says so rather than drawing a combo
    /// that does nothing. `default_palette()` still reports
    /// `booth_festival` so picking a director leaves the fixture on the
    /// family's home colour.
    fn uses_fixture_palette(&self) -> bool {
        false
    }

    fn step(
        &self,
        st: &mut Self::State,
        input: &EffectInput,
        params: &Params,
        palette: &Palette,
        out: &mut [Rgb],
    ) {
        let p = read_head_of(input, params);
        st.arc_p = p;

        // 010-T3.3 — standby is silent on the strip (it simply holds the
        // Ankunft anchor: calm, warm, not black), so at 20:30 there is no
        // way to tell "the arc is running at p = 0" from "the laptop's time
        // zone is wrong and the arc never started". One line per transition
        // makes that a log check on the show-day checklist (item 17e).
        let source = match (p, params.get(&PARAMS[0]) > 0.0) {
            (None, _) => ArcSource::Standby,
            (Some(_), true) => ArcSource::Scrub,
            (Some(_), false) => ArcSource::Running,
        };
        if st.logged_source != Some(source) {
            st.logged_source = Some(source);
            tracing::info!(
                sod = input.wall_clock_sod,
                window_start_min = params.get(&PARAMS[5]),
                window_end_min = params.get(&PARAMS[6]),
                "night arc: {} p={:.2}",
                source.label(),
                p.unwrap_or(0.0)
            );
        }
        // Standby holds the Ankunft anchor, which is calm and warm — never
        // black, and never a freeze at whatever `p` the clock last showed.
        let pc = p.unwrap_or(0.0);
        let inputs = director_inputs(pc, input.t_secs, params);

        // --------------------------- ring membership -------------------------
        // Re-arm the weighted draw when the movement changes *or* when the
        // core has taken the last one (i.e. once per lap, which is where the
        // C++ calls `na_ring_draw`). The core adopts it at the lap seam, so
        // the running child always plays out its dwell.
        let mov = movement(pc);
        if st.ring_movement != Some(mov) || !st.core.ring_queued() {
            if st.ring_movement.is_none() {
                st.rng = Rng32::new(input.seed ^ RING_RNG_SALT);
            }
            let draw = ring_draw(mov, &mut st.rng);
            st.core
                .queue_ring(draw.map(|c| Child::ALL[(c as usize).min(5)]));
            st.ring_movement = Some(mov);
        }

        // ------------------------------- colour ------------------------------
        // `NA-FR-COL-1` as data (plan A5): resample the remap into a 64-stop
        // palette at most once a second, and only when `p` actually moved.
        let fresh = st.night_palette.is_none();
        let moved = (pc - st.palette_p).abs() > PALETTE_REDERIVE_DP;
        let due = input.t_secs - st.palette_t >= PALETTE_REDERIVE_S;
        if fresh || (moved && due) {
            let festival = palettes::find("booth_festival").unwrap_or(palette);
            let nightcool = palettes::find("booth_nightcool").unwrap_or(festival);
            st.night_palette = Some(night_palette(pc, festival, nightcool));
            st.palette_p = pc;
            st.palette_t = input.t_secs;
            #[cfg(test)]
            {
                st.derivations += 1;
            }
        }

        // ------------------------------ delegate -----------------------------
        // Disjoint field borrows: the palette is read while the core steps.
        let over = st.night_palette.as_ref();
        st.core
            .step(&DirectorTuning::DEFAULT, &inputs, input, palette, over, out);
    }
}

// ===========================================================================

#[cfg(test)]
mod tests {
    use super::*;
    use crate::rig::effects::booth::shared::Rng32;
    use crate::rig::effects::palettes;

    const TOL: f32 = 5e-4;

    fn festival() -> &'static Palette {
        palettes::find("booth_festival").expect("booth_festival builtin")
    }
    fn nightcool() -> &'static Palette {
        palettes::find("booth_nightcool").expect("booth_nightcool builtin")
    }

    /// Seconds of day from a wall clock.
    fn sod(h: i64, m: i64, s: i64) -> i64 {
        h * 3600 + m * 60 + s
    }

    // ---- read-head -------------------------------------------------------

    #[test]
    fn read_head_window_edges_and_standby() {
        assert_eq!(read_head(sod(20, 29, 59), true), None, "one second early");
        assert_eq!(read_head(sod(20, 30, 0), true), Some(0.0));
        // 00:00 is 12600 s past 20:30 of a 28800 s window.
        let midnight = read_head(sod(0, 0, 0), true).unwrap();
        assert!(
            (midnight - 12600.0 / 28800.0).abs() < 1e-7,
            "midnight p {midnight}"
        );
        assert!((midnight - 0.4375).abs() < 1e-7);
        assert_eq!(read_head(sod(4, 30, 0), true), Some(1.0));
        // NA-FR-ARC-2: past the end is STANDBY, not a clamp to 1.0.
        assert_eq!(read_head(sod(4, 30, 1), true), None);
        assert_eq!(read_head(sod(12, 0, 0), true), None, "daytime");
        // NA-FR-ARC-5: the validity gate is load-bearing; rmap has no free-run.
        assert_eq!(read_head(sod(1, 0, 0), false), None);
    }

    /// The exact `sods` table from `check_night_arc_firmware.py`, against the
    /// same `laptop_read_head` arithmetic it compares the header to.
    #[test]
    fn read_head_matches_the_laptop_reference() {
        fn laptop(sod: i64, valid: bool) -> Option<f32> {
            if !valid {
                return None;
            }
            let (s, e) = (SOD_START, SOD_END);
            let sod = if sod < s { sod + 86_400 } else { sod };
            if sod > e {
                return None;
            }
            Some((sod - s) as f32 / (e - s) as f32)
        }
        for sod in [
            0i64, 60000, 73799, 73800, 73801, 86400, 90000, 102600, 102601, 110000,
        ] {
            match (read_head(sod, true), laptop(sod, true)) {
                (None, None) => {}
                (Some(a), Some(b)) => assert!((a - b).abs() < TOL, "sod {sod}: {a} vs {b}"),
                (a, b) => panic!("sod {sod}: {a:?} vs {b:?}"),
            }
        }
        assert_eq!(
            read_head(90000, false),
            None,
            "invalid clock must be standby"
        );
    }

    #[test]
    fn read_head_window_same_day_and_past_midnight() {
        // Same-day window 10:00 -> 18:00 (no unwrap).
        let (s, e) = (sod(10, 0, 0), sod(18, 0, 0));
        assert_eq!(read_head_window(sod(10, 0, 0), true, s, e), Some(0.0));
        assert_eq!(read_head_window(sod(18, 0, 0), true, s, e), Some(1.0));
        assert_eq!(read_head_window(sod(14, 0, 0), true, s, e), Some(0.5));
        assert_eq!(read_head_window(sod(9, 59, 59), true, s, e), None);
        assert_eq!(read_head_window(sod(18, 0, 1), true, s, e), None);
        assert_eq!(read_head_window(sod(14, 0, 0), false, s, e), None);

        // Past-midnight window 22:00 -> 02:00 (end <= start, unwraps).
        let (s, e) = (sod(22, 0, 0), sod(2, 0, 0));
        assert_eq!(read_head_window(sod(22, 0, 0), true, s, e), Some(0.0));
        assert_eq!(read_head_window(sod(0, 0, 0), true, s, e), Some(0.5));
        assert_eq!(read_head_window(sod(2, 0, 0), true, s, e), Some(1.0));
        assert_eq!(read_head_window(sod(2, 0, 1), true, s, e), None);
        assert_eq!(read_head_window(sod(21, 59, 59), true, s, e), None);

        // An already-unwrapped end is left alone: the two spellings of the
        // show window are the same function.
        for sod in [73800i64, 80000, 90000, 102600, 16200, 0] {
            assert_eq!(
                read_head_window(sod, true, SOD_START, SOD_END),
                read_head_window(sod, true, SOD_START, 16200),
                "sod {sod}"
            );
        }
    }

    // ---- bell N and energy ----------------------------------------------

    #[test]
    fn night_depth_peaks_across_the_plateau_and_recedes_by_dawn() {
        assert_eq!(night_depth(0.0), 0.0, "dusk: no night depth yet");
        assert_eq!(night_depth(0.10), 0.0);
        // Full across 00:00 (p .4375) to 02:30 (p .75).
        for i in 0..=100 {
            let p = 0.44 + (0.75 - 0.44) * i as f32 / 100.0;
            assert!(night_depth(p) > 0.999, "N dips inside the plateau at {p}");
        }
        assert!(night_depth(0.4375) > 0.999, "midnight is already the peak");
        // Recedes by dawn, but never back to 0 — the last hour is still night.
        assert!((night_depth(1.0) - 0.2).abs() < 1e-6, "dawn N = 1 - 0.8");
        assert!(night_depth(0.90) < night_depth(0.80));
        assert!(night_depth(1.0) < night_depth(0.90));
        // Monotone rise on the way up.
        let mut prev = -1.0;
        for i in 0..=44 {
            let n = night_depth(i as f32 / 100.0);
            assert!(n >= prev - 1e-7, "N not monotone rising at {i}");
            prev = n;
        }
    }

    #[test]
    fn night_energy_opens_floor_and_ceiling_with_n() {
        assert!((night_energy(0.0, 0.0) - E_FLOOR_LO).abs() < TOL);
        assert!((night_energy(1.0, 0.0) - E_CEIL_LO).abs() < TOL);
        assert!((night_energy(0.0, 1.0) - E_FLOOR_HI).abs() < TOL);
        assert!((night_energy(1.0, 1.0) - E_CEIL_HI).abs() < TOL);
        // The harness's own probe: e_live = 0.4 across the arc.
        for i in 0..=100 {
            let p = i as f32 / 100.0;
            let n = night_depth(p);
            let e = night_energy(0.4, n);
            let (fl, ce) = (
                E_FLOOR_LO + (E_FLOOR_HI - E_FLOOR_LO) * n,
                E_CEIL_LO + (E_CEIL_HI - E_CEIL_LO) * n,
            );
            assert!((fl..=ce).contains(&e), "energy out of envelope at p={p}");
        }
    }

    // ---- movements -------------------------------------------------------

    #[test]
    fn movement_thresholds_are_exclusive_upper_bounds() {
        // `p < th` -> index; so exactly *at* a threshold we are in the next one.
        assert_eq!(movement(0.0), 0);
        for (i, th) in MOVEMENT_THRESH.iter().enumerate() {
            let just_below = th - 1e-4;
            assert_eq!(movement(just_below), i, "just below {th}");
            if i < 5 {
                assert_eq!(movement(*th), i + 1, "at {th} we are in the next movement");
            }
        }
        // The 1.01 sentinel keeps p = 1.0 inside Morgengrauen.
        assert_eq!(movement(1.0), 5);
        assert_eq!(movement(1.5), 5, "past the sentinel still clamps to 5");
    }

    // ---- lanes -----------------------------------------------------------

    #[test]
    fn lanes_hit_their_tables_at_every_anchor() {
        for (i, ap) in ANCHOR_P.iter().enumerate() {
            assert!(
                (dwell(*ap) - DWELL_BARS[i]).abs() < 1e-5,
                "dwell anchor {i}"
            );
            assert!(
                (variety(*ap) - VARIETY[i]).abs() < 1e-5,
                "variety anchor {i}"
            );
            assert!(
                (dissolve(*ap) - DISSOLVE_B[i]).abs() < 1e-5,
                "dissolve anchor {i}"
            );
        }
        // Flat outside the outer anchors: both ends of the arc are calm.
        assert_eq!(dwell(0.0), DWELL_BARS[0]);
        assert_eq!(dwell(1.0), DWELL_BARS[5]);
        assert_eq!(variety(0.0), VARIETY[0]);
        assert_eq!(dissolve(1.0), DISSOLVE_B[5]);
    }

    #[test]
    fn lanes_are_monotone_between_anchors_where_the_table_is() {
        // Every segment of DWELL_BARS/VARIETY/DISSOLVE_B is monotone, so the
        // interpolated lane must be too — a smoothstep crossfade never
        // overshoots its bracketing values.
        let tables: [(&str, &[f32; 6]); 3] = [
            ("dwell", &DWELL_BARS),
            ("variety", &VARIETY),
            ("dissolve", &DISSOLVE_B),
        ];
        for (name, table) in tables {
            for i in 0..5 {
                let (a, b) = (ANCHOR_P[i], ANCHOR_P[i + 1]);
                let rising = table[i + 1] > table[i];
                let mut prev = lane(a, table);
                for k in 1..=200 {
                    let p = a + (b - a) * k as f32 / 200.0;
                    let v = lane(p, table);
                    if rising {
                        assert!(v >= prev - 1e-6, "{name} not rising in segment {i}");
                    } else {
                        assert!(v <= prev + 1e-6, "{name} not falling in segment {i}");
                    }
                    let (lo, hi) = (table[i].min(table[i + 1]), table[i].max(table[i + 1]));
                    assert!(
                        v >= lo - 1e-5 && v <= hi + 1e-5,
                        "{name} overshoots seg {i}"
                    );
                    prev = v;
                }
            }
        }
    }

    // ---- colour ----------------------------------------------------------

    #[test]
    fn palette_phase_never_reaches_the_purple() {
        let mut worst = 0.0f32;
        for i in 0..=400 {
            let p = i as f32 / 400.0;
            for j in 0..=400 {
                let ph = palette_phase(p, j as f32 / 400.0);
                assert!((0.0..=PURPLE_GUARD).contains(&ph), "phase {ph} at p={p}");
                worst = worst.max(ph);
            }
        }
        // The harness's assertion, in palette-index terms: the purple at
        // entry 14 bleeds in from ~208, and 0.78*255 = 198.
        assert!(
            worst * 255.0 < 208.0,
            "purple mask breached: max palette pos {}",
            worst * 255.0
        );
    }

    #[test]
    fn white_lift_is_plateau_peaked_and_off_at_both_edges() {
        for p in [0.0, 0.3, 0.9, 1.0] {
            assert_eq!(white_lift(p), 0.0, "white lift must be off at p={p}");
        }
        assert!(white_lift(0.6) > 0.0);
        // The harness's thresholds.
        assert!(white_lift(0.60) > 0.5, "lift too low at the peak");
        assert!(white_lift(0.90) < 0.05, "lift not off by Glutnest/dawn");
        assert!(white_lift(0.05) < 0.05, "lift on at Ankunft");
    }

    #[test]
    fn weissglut_cool_window_opens_before_midnight_and_closes_at_glutnest() {
        assert!(weissglut_cool(0.35) < 0.05, "cool leaks pre-Weissglut");
        assert!(weissglut_cool(0.55) > 0.9, "cool not full at the peak");
        assert!(weissglut_cool(0.85) < 0.05, "cool not off by Glutnest");
        assert_eq!(weissglut_cool(0.0), 0.0);
        assert_eq!(weissglut_cool(0.41), 0.0);
        assert_eq!(weissglut_cool(1.0), 0.0);
        // Full across the whole Weissglut plateau.
        for i in 0..=100 {
            let p = 0.47 + (0.72 - 0.47) * i as f32 / 100.0;
            assert!(weissglut_cool(p) > 0.999, "cool dips at p={p}");
        }
    }

    // ---- ring ------------------------------------------------------------

    #[test]
    fn ring_weights_match_the_headers_table() {
        // Weissglut excludes Aurora + Embers; Ankunft/Morgengrauen exclude Core.
        assert_eq!((ring_weight(3, 0), ring_weight(3, 1)), (0, 0));
        assert_eq!((ring_weight(0, 5), ring_weight(5, 5)), (0, 0));
        for m in 0..6 {
            let nonzero = (0..6).filter(|c| ring_weight(m, *c) > 0).count();
            assert!(nonzero >= 4, "movement {m} has <4 eligible children");
        }
        // Out-of-range clamps rather than panicking.
        assert_eq!(ring_weight(9, 9), ring_weight(5, 5));
    }

    #[test]
    fn ring_draw_is_four_distinct_eligible_children() {
        let mut rng = Rng32::new(0xC0FF_EE01);
        for _ in 0..2000 {
            for m in 0..6 {
                let out = ring_draw(m, &mut rng);
                let mut seen = [false; 6];
                for c in out {
                    assert!(c < 6, "child index out of range: {c}");
                    assert!(!seen[c as usize], "movement {m} drew {c} twice: {out:?}");
                    seen[c as usize] = true;
                    assert!(
                        ring_weight(m, c as usize) > 0,
                        "movement {m} drew excluded child {c}"
                    );
                }
            }
        }
        // The harness's named exclusions, spelled out.
        let mut rng = Rng32::new(7);
        for _ in 0..500 {
            let w = ring_draw(3, &mut rng);
            assert!(
                !w.contains(&0) && !w.contains(&1),
                "Weissglut drew Aurora/Embers"
            );
            for m in [0usize, 5] {
                let a = ring_draw(m, &mut rng);
                assert!(!a.contains(&5), "Ankunft/Morgengrauen drew Core");
            }
        }
    }

    #[test]
    fn ring_draw_marginals_are_ordered_like_the_weights() {
        const N: usize = 10_000;
        let mut rng = Rng32::new(0x5EED_1234);
        let mut freq = [0usize; 6];
        for _ in 0..N {
            for c in ring_draw(0, &mut rng) {
                freq[c as usize] += 1;
            }
        }
        // Ankunft weights: 5, 4, 2, 1, 1, 0. Four of the five eligible children
        // are drawn every time, so a heavier weight means a lower chance of
        // being the one left out.
        assert_eq!(freq[5], 0, "Core has weight 0 in Ankunft");
        assert!(freq[0] > freq[1], "w5 {} !> w4 {}", freq[0], freq[1]);
        assert!(freq[1] > freq[2], "w4 {} !> w2 {}", freq[1], freq[2]);
        assert!(freq[2] > freq[3], "w2 {} !> w1 {}", freq[2], freq[3]);
        assert!(freq[2] > freq[4], "w2 {} !> w1 {}", freq[2], freq[4]);
        // The two weight-1 children are interchangeable: within 5 % of each other.
        let (a, b) = (freq[3] as f32, freq[4] as f32);
        assert!(
            (a - b).abs() / a.max(b) < 0.05,
            "tied weights split {a} vs {b}"
        );
    }

    // ---- wander and free-run ---------------------------------------------

    #[test]
    fn plateau_wander_is_gated_and_bounded() {
        // Outside the plateau: exactly zero, for any time.
        for p in [0.0, 0.20, 0.44, 0.78, 0.85, 1.0] {
            for t in 0..500 {
                assert_eq!(
                    plateau_wander(t as f32 * 0.37, p),
                    0.0,
                    "wander leaks outside the plateau at p={p}"
                );
            }
        }
        // Inside: bounded by +/- WANDER_AMP, and actually moving.
        let mut worst_peak = 0.0f32;
        for i in 0..=40 {
            let p = i as f32 / 40.0;
            let mut worst = 0.0f32;
            for t in 0..2000 {
                let w = plateau_wander(t as f32 * 0.37, p);
                assert!(w.abs() <= WANDER_AMP + 1e-3, "wander {w} exceeds the bound");
                worst = worst.max(w.abs());
            }
            if (p - 0.60).abs() < 1e-6 {
                worst_peak = worst;
            }
            if p <= 0.20 || p >= 0.85 {
                assert!(worst < 0.05, "wander leaks at p={p}");
            }
        }
        assert!(
            worst_peak > 0.5,
            "wander not active at the peak: {worst_peak}"
        );
    }

    #[test]
    fn free_run_laps_the_window_and_wraps() {
        assert_eq!(FREE_RUN_S, (SOD_END - SOD_START) as u64);
        assert_eq!(FREE_RUN_S, 28_800);
        assert_eq!(free_run(0), 0.0, "free-run starts at Ankunft");
        assert!(free_run((FREE_RUN_S - 1) * 1000) > 0.999);
        assert_eq!(free_run(FREE_RUN_S * 1000), 0.0, "wraps back to Ankunft");
        // 30-minute steps over 24 h of uptime: 3 laps of the 8 h window.
        let f: Vec<f32> = (0..=48).map(|i| free_run(i * 1800 * 1000)).collect();
        assert!(f.iter().all(|v| (0.0..1.0).contains(v)), "p out of [0,1)");
        let laps = (1..=48).filter(|i| f[*i] < f[i - 1]).count();
        assert_eq!(laps, 3, "8 h window should lap 3x in 24 h");
        assert!(f.iter().cloned().fold(0.0f32, f32::max) > 0.93);
        assert!(f.iter().cloned().fold(1.0f32, f32::min) < 0.07);
    }

    // ---- derived palette --------------------------------------------------

    #[test]
    fn night_palette_at_ankunft_is_festival_through_the_warm_window() {
        let (fest, cool) = (festival(), nightcool());
        let pal = night_palette(0.0, fest, cool);
        assert_eq!(pal.id, "booth_night");
        assert_eq!(pal.stops.len(), 64);
        assert_eq!(white_lift(0.0), 0.0, "no lift at Ankunft");
        assert_eq!(weissglut_cool(0.0), 0.0, "no cool at Ankunft");
        for (k, (pos, col)) in pal.stops.iter().enumerate() {
            let raw = k as f32 / 64.0;
            assert!((pos - raw).abs() < 1e-7);
            assert_eq!(*col, fest.sample(palette_phase(0.0, raw)), "stop {k}");
            // Warm by construction: the purple is unreachable, so blue never
            // wins anywhere in the Ankunft palette.
            assert!(col.2 <= col.0, "stop {k} is not warm: {col:?}");
        }
    }

    #[test]
    fn night_palette_at_the_peak_is_fully_cool_and_unlifted() {
        // p = 0.6 is inside BOTH the lift window and the cool window, and the
        // cool gate is full there — so `lf = white_lift * (1 - wg)` is exactly
        // 0. The warm-white lift is suppressed precisely where the strip is
        // supposed to go cool; that is the `1 - wg` factor doing its job.
        assert_eq!(white_lift(0.6), 1.0);
        assert_eq!(weissglut_cool(0.6), 1.0);
        let (fest, cool) = (festival(), nightcool());
        let pal = night_palette(0.6, fest, cool);
        let amount = (PEAK_COOL_DEPTH * 255.0) as u8;
        let mut cooler_than_warm = 0;
        for (k, (_, col)) in pal.stops.iter().enumerate() {
            let raw = k as f32 / 64.0;
            let want = blend(
                fest.sample(palette_phase(0.6, raw)),
                cool.sample(raw),
                amount,
            );
            assert_eq!(*col, want, "stop {k}");
            if col.2 > col.0 {
                cooler_than_warm += 1;
            }
        }
        // `b <= r` is violated only where nightcool contributes — which at the
        // peak is most of the palette, on purpose (NA-FR-COL-3 relaxed here).
        assert!(
            cooler_than_warm > 20,
            "cool crossfade barely lands: {cooler_than_warm}/64 stops"
        );
    }

    #[test]
    fn night_palette_mid_glutnest_ramp_has_both_lift_and_cool() {
        // p = 0.75 sits in the crossfade OUT of the cool window while the lift
        // is still mostly open: the only region where both act at once.
        let p = 0.75;
        let wg = weissglut_cool(p);
        let lf = white_lift(p) * (1.0 - wg);
        assert!(
            wg > 0.4 && wg < 0.6,
            "half-way out of the cool window: {wg}"
        );
        assert!(lf > 0.3, "warm-white lift still open: {lf}");
        let (fest, cool) = (festival(), nightcool());
        let pal = night_palette(p, fest, cool);
        let plain = night_palette_without_lift(p, fest, cool);
        let lifted = pal
            .stops
            .iter()
            .zip(plain.iter())
            .filter(|((_, a), b)| a.0 > b.0 || a.1 > b.1)
            .count();
        assert!(lifted > 40, "the lift barely shows: {lifted}/64 stops");
        let warmer = pal.stops.iter().filter(|(_, c)| c.2 <= c.0).count();
        assert!(warmer > 0, "nothing stayed warm through the crossfade");
    }

    /// The same derivation with the warm-white lift forced off, so a test can
    /// attribute a channel difference to the lift alone.
    fn night_palette_without_lift(p: f32, festival: &Palette, nightcool: &Palette) -> Vec<Rgb> {
        let wg = weissglut_cool(p);
        let amount = (wg * PEAK_COOL_DEPTH * 255.0) as u8;
        (0..64u32)
            .map(|k| {
                let raw = k as f32 / 64.0;
                let col = festival.sample(palette_phase(p, raw));
                if wg > 0.0 {
                    blend(col, nightcool.sample(raw), amount)
                } else {
                    col
                }
            })
            .collect()
    }

    // =======================================================================
    // The effect (010-T2.2b)
    // =======================================================================

    use crate::rig::effects::booth::director::{Mode, preset_params};
    use crate::rig::effects::booth::embers::{Embers, EmbersState};
    use crate::rig::effects::shared::rows::RowView;
    use crate::rig::effects::{AudioBands, EffectRef};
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
    const BPM: f32 = 124.0;

    fn na_params(p: &[(&str, f32)]) -> HashMap<String, f32> {
        p.iter().map(|(k, v)| (k.to_string(), *v)).collect()
    }

    fn na_frame<'a>(
        k: usize,
        rows: &'a [RowView],
        sod: Option<u32>,
        audio: Option<&'a AudioBands>,
    ) -> EffectInput<'a> {
        let t = k as f32 * DT;
        EffectInput {
            t_secs: t,
            prev_t_secs: if k == 0 { t } else { t - DT },
            dt_secs: if k == 0 { 0.0 } else { DT },
            bpm: BPM,
            rows,
            audio,
            wall_clock_sod: sod,
            ..EffectInput::STILL
        }
    }

    /// A steady groove — the only fields the director reads. Enough to keep
    /// every child drawing something, and to keep the mode machine in `Ring`.
    fn groove() -> AudioBands {
        AudioBands {
            level: 0.30,
            // 010-T3.3 — the director's gates read the detector's 250 ms
            // `level_fast`, not the smoothed band fold.
            level_fast: 0.30,
            level_slow: 0.30,
            kick: true,
            bass_env: 0.30,
            bass_base: 0.20,
            high_env: 0.10,
            high_slow: 0.10,
            ..AudioBands::default()
        }
    }

    fn arc_step(
        st: &mut NightArcState,
        out: &mut [Rgb],
        k: usize,
        rows: &[RowView],
        p: &HashMap<String, f32>,
        sod: Option<u32>,
        audio: Option<&AudioBands>,
    ) {
        BoothNightArc.step(
            st,
            &na_frame(k, rows, sod, audio),
            &Params::new(p),
            festival(),
            out,
        );
    }

    /// Seconds of day as a `wall_clock_sod`.
    fn wsod(h: u32, m: u32, s: u32) -> Option<u32> {
        Some(h * 3600 + m * 60 + s)
    }

    // ----------------------------- step contract --------------------------

    #[test]
    fn arc_any_length_and_no_geometry() {
        let p = na_params(&[]);
        for n in [0usize, 1, 60, 1000] {
            let mut st = NightArcState::default();
            let mut out = vec![Rgb(9, 9, 9); n];
            for k in 0..3 {
                arc_step(&mut st, &mut out, k, &[], &p, wsod(23, 0, 0), None);
                assert_eq!(out.len(), n, "n = {n}, step {k}");
            }
        }
        // Rows that do not sum to `n`: the degrade rule must hold, not panic.
        let mut st = NightArcState::default();
        let mut out = vec![Rgb(0, 0, 0); 60];
        for k in 0..3 {
            arc_step(&mut st, &mut out, k, &ROWS, &p, None, None);
        }
        assert_eq!(out.len(), 60);
    }

    #[test]
    fn arc_is_deterministic_per_seed() {
        let p = na_params(&[("night_pos", 0.6)]);
        let room = groove();
        let run = |seed: u64| {
            let (mut st, mut out) = (NightArcState::default(), vec![Rgb(0, 0, 0); N]);
            for k in 0..600 {
                let mut f = na_frame(k, &ROWS, None, Some(&room));
                f.seed = seed;
                BoothNightArc.step(&mut st, &f, &Params::new(&p), festival(), &mut out);
            }
            out
        };
        assert_eq!(run(7), run(7), "same seed must replay exactly");
    }

    #[test]
    fn registry_carries_the_night_arc() {
        let e = crate::rig::effects::find("booth_night_arc").expect("registered");
        assert!(matches!(e, EffectRef::Stateful(_)));
        assert_eq!(e.name(), "Booth Night Arc");
        assert_eq!(e.default_palette(), Some("booth_festival"));
        assert_eq!(e.params().len(), 7);
        // The `@` string's blank `c1`/`c2` (Variety, Dissolve) are arc-driven
        // and must not reappear as params.
        let keys: Vec<&str> = e.params().iter().map(|d| d.key).collect();
        assert!(!keys.contains(&"variety") && !keys.contains(&"dissolve_beats"));
    }

    // ------------------------------ p selection ---------------------------

    #[test]
    fn the_wall_clock_picks_p_and_standby_is_outside_the_window() {
        let p = na_params(&[]);
        let cases: [(Option<u32>, Option<f32>); 5] = [
            (wsod(20, 29, 59), None),
            (wsod(20, 30, 0), Some(0.0)),
            (wsod(0, 0, 0), Some(0.4375)), // 12600 s into a 28800 s window
            (wsod(4, 30, 0), Some(1.0)),
            (wsod(4, 30, 1), None), // NA-FR-ARC-2: past the end is standby
        ];
        for (sod, want) in cases {
            let (mut st, mut out) = (NightArcState::default(), vec![Rgb(0, 0, 0); 32]);
            arc_step(&mut st, &mut out, 0, &[], &p, sod, None);
            match (st.arc_position(), want) {
                (None, None) => {}
                (Some(g), Some(w)) => assert!((g - w).abs() < 1e-6, "sod {sod:?}: {g} != {w}"),
                (g, w) => panic!("sod {sod:?}: got {g:?}, want {w:?}"),
            }
        }
        // No clock at all is standby too (rmap has no free-run).
        let (mut st, mut out) = (NightArcState::default(), vec![Rgb(0, 0, 0); 32]);
        arc_step(&mut st, &mut out, 0, &[], &p, None, None);
        assert_eq!(st.arc_position(), None);
    }

    #[test]
    fn the_window_params_move_the_arc() {
        // A same-day afternoon window, 10:00 → 15:00.
        let p = na_params(&[("window_start_min", 600.0), ("window_end_min", 900.0)]);
        let (mut st, mut out) = (NightArcState::default(), vec![Rgb(0, 0, 0); 32]);
        arc_step(&mut st, &mut out, 0, &[], &p, wsod(12, 30, 0), None);
        let got = st.arc_position().expect("inside the window");
        assert!((got - 0.5).abs() < 1e-6, "12:30 of 10:00-15:00 is {got}");
        // …and 23:00 is now outside it.
        arc_step(&mut st, &mut out, 1, &[], &p, wsod(23, 0, 0), None);
        assert_eq!(st.arc_position(), None, "23:00 is outside a daytime window");
    }

    #[test]
    fn night_pos_scrubs_over_the_wall_clock() {
        let p = na_params(&[("night_pos", 0.5)]);
        let (mut st, mut out) = (NightArcState::default(), vec![Rgb(0, 0, 0); 32]);
        // A clock deep in standby: the scrub still wins.
        arc_step(&mut st, &mut out, 0, &[], &p, wsod(12, 0, 0), None);
        assert_eq!(st.arc_position(), Some(0.5));
    }

    #[test]
    fn standby_holds_the_ankunft_calm_and_is_not_black() {
        let p = na_params(&[]);
        let room = groove();
        let (mut st, mut out) = (NightArcState::default(), vec![Rgb(0, 0, 0); N]);
        // 2 s with no clock at all.
        for k in 0..120 {
            arc_step(&mut st, &mut out, k, &ROWS, &p, None, Some(&room));
        }
        assert_eq!(st.arc_position(), None, "standby");
        let (ring, _) = st.core().ring();
        assert!(
            ring.contains(&Child::Aurora),
            "the Ankunft cast leans on Aurora, got {ring:?}"
        );
        assert!(
            !ring.contains(&Child::Core),
            "Core has weight 0 at Ankunft, got {ring:?}"
        );
        assert!(
            out.iter().any(|c| c.0 > 0 || c.1 > 0 || c.2 > 0),
            "standby must be calm, never black"
        );
    }

    // -------------------------------- lanes -------------------------------

    #[test]
    fn the_lanes_override_the_operators_dials() {
        let map = na_params(&[]);
        let p = Params::new(&map);
        // Ankunft anchor: flat lane values, and the wander gate is shut.
        let at_start = director_inputs(ANCHOR_P[0], 12.0, &p);
        assert!((at_start.rotate_bars - DWELL_BARS[0]).abs() < 1e-6);
        assert!((at_start.variety - VARIETY[0]).abs() < 1e-6);
        assert!((at_start.dissolve_beats - DISSOLVE_B[0]).abs() < 1e-6);
        assert_eq!(at_start.quantum_ring, 32.0, "gear 1 before Weissglut");
        assert!(!at_start.phrase_lock, "phrase lock is OFF by default here");
        assert!(at_start.drops);

        // Weissglut: the gear changes and the quiet gate is pulled down.
        let peak = director_inputs(0.6, 12.0, &p);
        assert_eq!(peak.quantum_ring, 16.0, "NA-FR-VJ-3: 32 → 16 at p ≥ 0.44");
        let quiet_sense = PARAMS[2].default;
        let want = quiet_sense * (1.0 - 0.45 * night_depth(0.6));
        assert!(
            (peak.quiet_th - want).abs() < 1e-9,
            "quiet_th {} != {want}",
            peak.quiet_th
        );
        assert!(peak.quiet_th < quiet_sense, "the peak resists going quiet");
        // The plateau wander is live here and bounded by ±2 bars.
        assert!((peak.rotate_bars - dwell(0.6)).abs() <= WANDER_AMP + 1e-6);

        // The gear is a step, not a ramp.
        let below = director_inputs(GEAR_P - 1e-4, 0.0, &p);
        let above = director_inputs(GEAR_P, 0.0, &p);
        assert_eq!((below.quantum_ring, above.quantum_ring), (32.0, 16.0));

        // Phrase lock pins 32 everywhere.
        let locked_map = na_params(&[("phrase_lock", 1.0)]);
        let locked = Params::new(&locked_map);
        for pc in [0.0, 0.3, 0.44, 0.6, 1.0] {
            let i = director_inputs(pc, 0.0, &locked);
            assert!(i.phrase_lock);
            assert_eq!(i.quantum_ring, 32.0, "phrase lock at p = {pc}");
        }
    }

    // --------------------------- ring membership --------------------------

    /// Weight-0 children stay out of the cast for the whole movement.
    #[test]
    fn the_cast_respects_the_movements_weights() {
        let room = groove();
        for (night_pos, banned) in [
            (0.06f32, vec![Child::Core]),
            (0.6, vec![Child::Aurora, Child::Embers]),
        ] {
            let p = na_params(&[("night_pos", night_pos)]);
            let (mut st, mut out) = (NightArcState::default(), vec![Rgb(0, 0, 0); 32]);
            for k in 0..600 {
                arc_step(&mut st, &mut out, k, &[], &p, None, Some(&room));
                let (ring, _) = st.core().ring();
                for b in &banned {
                    assert!(
                        !ring.contains(b),
                        "p {night_pos}, frame {k}: {b:?} has weight 0 but is in {ring:?}"
                    );
                }
                assert!(
                    !banned.contains(&st.core().cur()),
                    "p {night_pos}, frame {k}: the arc is running an excluded child"
                );
            }
        }
    }

    /// A movement boundary re-arms the draw but never cuts mid-lap.
    #[test]
    fn a_movement_change_waits_for_the_lap_seam() {
        let room = groove();
        let before = na_params(&[("night_pos", GEAR_P - 0.01)]);
        let after = na_params(&[("night_pos", GEAR_P + 0.01)]);
        let (mut st, mut out) = (NightArcState::default(), vec![Rgb(0, 0, 0); 32]);
        for k in 0..240 {
            arc_step(&mut st, &mut out, k, &[], &before, None, Some(&room));
        }
        let (ring, pos) = st.core().ring();
        let (cur, pending) = (st.core().cur(), st.core().pending());
        assert_eq!(st.ring_movement, Some(2), "Bummelgroove");
        arc_step(&mut st, &mut out, 240, &[], &after, None, Some(&room));
        assert_eq!(st.ring_movement, Some(3), "crossed into Weissglut");
        assert_eq!(st.core().cur(), cur, "a movement change must not cut");
        assert_eq!(st.core().ring(), (ring, pos), "…nor swap the cast mid-lap");
        assert_eq!(st.core().pending(), pending);
        assert!(
            st.core().ring_queued(),
            "the new cast is queued for the seam"
        );
    }

    // ------------------------------- colour -------------------------------

    #[test]
    fn the_override_is_the_derived_night_palette() {
        let p = na_params(&[]);
        let (mut st, mut out) = (NightArcState::default(), vec![Rgb(0, 0, 0); 32]);
        // Standby derives at p = 0 — the Ankunft window *is* the calm look.
        arc_step(&mut st, &mut out, 0, &[], &p, None, None);
        let got = st
            .night_palette
            .as_ref()
            .expect("derived on the first frame");
        let want = night_palette(0.0, festival(), nightcool());
        assert_eq!(got.stops.len(), want.stops.len());
        for k in [0usize, 7, 21, 42, 63] {
            assert_eq!(got.stops[k], want.stops[k], "stop {k}");
        }
        // And at a scrubbed peak.
        let p = na_params(&[("night_pos", 0.6)]);
        let (mut st, mut out) = (NightArcState::default(), vec![Rgb(0, 0, 0); 32]);
        arc_step(&mut st, &mut out, 0, &[], &p, None, None);
        let got = st.night_palette.as_ref().expect("derived");
        let want = night_palette(0.6, festival(), nightcool());
        for k in [0usize, 7, 21, 42, 63] {
            assert_eq!(got.stops[k], want.stops[k], "peak, stop {k}");
        }
    }

    #[test]
    fn the_night_palette_is_derived_at_most_once_a_second() {
        let (mut st, mut out) = (NightArcState::default(), vec![Rgb(0, 0, 0); 32]);
        // A slow manual scrub: `p` moves every frame, 5 s of show time.
        for k in 0..300 {
            let p = na_params(&[("night_pos", 0.30 + k as f32 * 0.001)]);
            arc_step(&mut st, &mut out, k, &[], &p, None, None);
        }
        assert!(
            (5..=7).contains(&st.derivations),
            "5 s of scrub derived the palette {} times",
            st.derivations
        );
        // A still `p` derives once and then never again.
        let p = na_params(&[("night_pos", 0.30)]);
        let (mut st, mut out) = (NightArcState::default(), vec![Rgb(0, 0, 0); 32]);
        for k in 0..300 {
            arc_step(&mut st, &mut out, k, &[], &p, None, None);
        }
        assert_eq!(st.derivations, 1, "a still read-head derives once");
    }

    #[test]
    fn embers_still_renders_booth_heat_under_the_arc() {
        let p = na_params(&[]); // standby: 24-bar dwell, no rotation in 4 s
        let room = groove();
        let (mut st, mut out) = (NightArcState::default(), vec![Rgb(0, 0, 0); N]);
        // Frame 0 adopts the Ankunft cast (and with it `cur`), so the child
        // is forced afterwards; its state is still `Default` either way.
        arc_step(&mut st, &mut out, 0, &ROWS, &p, None, Some(&room));
        st.core.set_cur(Child::Embers);

        let preset = preset_params(Child::Embers);
        let heat_pal = palettes::find("booth_heat").expect("builtin");
        let (mut heat_state, mut heat) = (EmbersState::default(), vec![Rgb(0, 0, 0); N]);
        let (mut fest_state, mut fest) = (EmbersState::default(), vec![Rgb(0, 0, 0); N]);
        for k in 1..240 {
            let f = na_frame(k, &ROWS, None, Some(&room));
            arc_step(&mut st, &mut out, k, &ROWS, &p, None, Some(&room));
            Embers.step(
                &mut heat_state,
                &f,
                &Params::new(&preset),
                heat_pal,
                &mut heat,
            );
            Embers.step(
                &mut fest_state,
                &f,
                &Params::new(&preset),
                festival(),
                &mut fest,
            );
        }
        assert_eq!(
            st.core().cur(),
            Child::Embers,
            "the forced child still runs"
        );
        assert_eq!(st.core().mode(), Mode::Ring);
        assert_eq!(
            out, heat,
            "Embers under the arc must still render through booth_heat"
        );
        assert_ne!(heat, fest, "the palette must actually change the picture");
    }

    // ---------------------------- frozen clock ----------------------------

    #[test]
    fn a_paused_clock_freezes_the_arc() {
        let p = na_params(&[]);
        let room = groove();
        let (mut st, mut out) = (NightArcState::default(), vec![Rgb(0, 0, 0); N]);
        for k in 0..120 {
            arc_step(&mut st, &mut out, k, &ROWS, &p, wsod(23, 0, 0), Some(&room));
        }
        let t = 119.0 * DT;
        let held = EffectInput {
            t_secs: t,
            prev_t_secs: t,
            dt_secs: 0.0,
            bpm: BPM,
            rows: &ROWS,
            audio: Some(&room),
            wall_clock_sod: wsod(23, 0, 0),
            ..EffectInput::STILL
        };
        // The first paused frame establishes the held picture; the next
        // hundred must not move it.
        BoothNightArc.step(&mut st, &held, &Params::new(&p), festival(), &mut out);
        let before = out.clone();
        let (cur, mode, ring) = (st.core().cur(), st.core().mode(), st.core().ring());
        let (derivs, arc_p) = (st.derivations, st.arc_position());
        for _ in 0..100 {
            BoothNightArc.step(&mut st, &held, &Params::new(&p), festival(), &mut out);
        }
        assert_eq!(out, before, "a frozen clock must freeze the picture");
        assert_eq!((st.core().cur(), st.core().mode()), (cur, mode));
        assert_eq!(st.core().ring(), ring);
        assert_eq!(st.arc_position(), arc_p);
        assert_eq!(st.derivations, derivs, "a frozen clock re-derives nothing");
    }
}
