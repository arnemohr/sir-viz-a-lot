//! Loop-safe time. `t_secs` stays the endless input; [`phase`] derives a
//! `0..1` loop position from it so a pattern can be *phase-periodic*
//! (seam-testable) while drift terms keep reading `t_secs` directly.
//!
//! 010-T0.1 adds the **edge helpers** a stateful [`crate::rig::effects::
//! StepEffect`] detects musical boundaries with: [`beats`] / [`prev_beats`]
//! bracket the frame on the beat grid, [`crossed`] and [`crossings`] report
//! the grid lines inside `(prev, now]`, and [`is_downbeat`] is 4/4. They are
//! the *only* sanctioned way to spawn on a beat or a bar: an effect must
//! never compare `beat_phase` against a remembered value, because a stalled
//! frame can skip a whole beat and a re-anchored clock can move time
//! backwards. A spawner acts **once per frame** even when `crossings` > 1.

use crate::rig::effects::EffectInput;

/// How a pattern's loop is clocked.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Sync {
    /// Free-running: `speed` loops per second.
    Free,
    /// Locked to the show clock: one loop per `n` bars (4/4).
    Bars(u32),
}

impl Sync {
    /// Decode the `0..4` float param: `0` free, `1..4` → 1 / 2 / 4 / 8 bars.
    pub fn from_param(v: f32) -> Self {
        match v.round() as i32 {
            i32::MIN..=0 => Sync::Free,
            1 => Sync::Bars(1),
            2 => Sync::Bars(2),
            3 => Sync::Bars(4),
            _ => Sync::Bars(8),
        }
    }
}

/// Continuous bar count since the clock's anchor (4/4, matching
/// `app.rs`'s `bar_phase` and `clock::bar_index`).
#[inline]
pub fn bar_index(input: &EffectInput) -> f32 {
    (beats_f64(input) / 4.0) as f32
}

/// Loop position in `[0, 1)`. `Free` ignores BPM; `Bars` ignores `speed`.
/// At `speed 1.0` the free phase is exactly `0.0` at every whole second —
/// the property the seam tests rely on.
#[inline]
pub fn phase(input: &EffectInput, speed_cps: f32, sync: Sync) -> f32 {
    match sync {
        Sync::Free => (input.t_secs * speed_cps).rem_euclid(1.0),
        Sync::Bars(n) => (bar_index(input) / n.max(1) as f32).rem_euclid(1.0),
    }
}

// ---------------------------------------------------------------------------
// Edge helpers (010-T0.1)
// ---------------------------------------------------------------------------

/// Continuous beat count since the clock's anchor, at this frame's time.
/// `bar_index` is this divided by 4.
///
/// 011-T0.5 — read from [`EffectInput::beats`] (the clock's stored beat
/// accumulator). Only when it is not supplied (`NaN`: tests, stills) does
/// this fall back to `t_secs × bpm / 60` — the one sanctioned place that
/// formula may appear outside `clock.rs` (the phase-site guard allow-lists
/// it).
#[inline]
pub fn beats_f64(input: &EffectInput) -> f64 {
    if input.beats.is_finite() {
        input.beats
    } else {
        // Computed in f32 exactly as before 011, so stills and goldens that
        // do not supply a beat count stay bit-identical.
        (input.t_secs * input.bpm.max(1.0) / 60.0) as f64
    }
}

/// [`beats_f64`] as `f32`, the precision effects compute in.
#[inline]
pub fn beats(input: &EffectInput) -> f32 {
    beats_f64(input) as f32
}

/// Continuous beat count at the *previous* step's time. Equal to [`beats`]
/// on a fixture's first frame (the runtime seeds `prev_beats = beats`),
/// which is what makes every edge helper silent on frame one. Read from
/// the stored [`EffectInput::prev_beats`]; the `NaN` fallback derives it
/// from `prev_t_secs` like [`beats_f64`].
#[inline]
pub fn prev_beats(input: &EffectInput) -> f32 {
    if input.prev_beats.is_finite() {
        input.prev_beats as f32
    } else {
        input.prev_t_secs * input.bpm.max(1.0) / 60.0
    }
}

/// Largest integer `k` with `k * every <= v`, computed so float error never
/// puts the line on the wrong side of `v`.
#[inline]
fn grid_index_at_or_below(v: f32, every: f32) -> f32 {
    let mut k = (v / every).floor();
    if k * every > v {
        k -= 1.0;
    } else if (k + 1.0) * every <= v {
        k += 1.0;
    }
    k
}

/// The **newest** grid line `k * every_beats` strictly inside
/// `(prev_beats, beats]`, in beats — i.e. "a boundary happened this frame,
/// and it was this one".
///
/// `None` when no line was crossed, when `every_beats <= 0`, or when the
/// frame did not advance (`prev >= now`: the first frame, a paused show
/// clock, or a tap that re-anchored time backwards). Landing exactly on a
/// line counts it once, on the frame that reaches it. After a stall that
/// spanned several lines this still returns one value — the newest — so a
/// spawner reading it acts once; [`crossings`] says how many were missed.
#[inline]
pub fn crossed(input: &EffectInput, every_beats: f32) -> Option<f32> {
    if every_beats <= 0.0 || !every_beats.is_finite() {
        return None;
    }
    let (now, prev) = (beats(input), prev_beats(input));
    if !now.is_finite() || !prev.is_finite() || prev >= now {
        return None;
    }
    let line = grid_index_at_or_below(now, every_beats) * every_beats;
    (line > prev).then_some(line)
}

/// How many grid lines `k * every_beats` fall inside `(prev_beats, beats]`.
///
/// Normally 0 or 1; more than 1 means the frame stalled (an occluded output
/// window, a `dt` clamp) or the tempo is very high. Spawners act once per
/// frame regardless — this is for effects that want to *account* for the
/// missed lines (advance a counter, decay an envelope), not fire N times.
/// Saturates rather than wrapping; 0 for `every_beats <= 0` or a
/// non-advancing frame.
#[inline]
pub fn crossings(input: &EffectInput, every_beats: f32) -> u32 {
    if every_beats <= 0.0 || !every_beats.is_finite() {
        return 0;
    }
    let (now, prev) = (beats(input), prev_beats(input));
    if !now.is_finite() || !prev.is_finite() || prev >= now {
        return 0;
    }
    let hi = grid_index_at_or_below(now, every_beats);
    let lo = grid_index_at_or_below(prev, every_beats);
    // `as u32` saturates at both ends and maps NaN to 0.
    (hi - lo) as u32
}

/// Is this beat the downbeat of its bar? 4/4, matching `clock::bar_index`
/// and `EffectInput::bar_phase`. Negative indices fold correctly
/// (`rem_euclid`), so a beat before the anchor is not silently a downbeat.
#[inline]
pub fn is_downbeat(beat_idx: i64) -> bool {
    beat_idx.rem_euclid(4) == 0
}

#[cfg(test)]
mod tests {
    use super::*;

    fn at(t: f32, bpm: f32) -> EffectInput<'static> {
        EffectInput {
            t_secs: t,
            bpm,
            ..EffectInput::STILL
        }
    }

    #[test]
    fn free_phase_is_exactly_zero_at_whole_seconds() {
        for t in [0.0, 1.0, 2.0] {
            assert_eq!(phase(&at(t, 120.0), 1.0, Sync::Free), 0.0);
        }
        assert!((phase(&at(0.25, 120.0), 1.0, Sync::Free) - 0.25).abs() < 1e-6);
    }

    #[test]
    fn bar_locked_phase_ignores_speed() {
        // 120 BPM → one 4/4 bar = 2 s.
        let i = at(1.0, 120.0);
        assert_eq!(phase(&i, 0.1, Sync::Bars(1)), phase(&i, 3.0, Sync::Bars(1)));
        assert!((phase(&i, 0.0, Sync::Bars(1)) - 0.5).abs() < 1e-6);
        assert!((phase(&i, 0.0, Sync::Bars(2)) - 0.25).abs() < 1e-6);
    }

    #[test]
    fn sync_param_decoding() {
        assert_eq!(Sync::from_param(0.0), Sync::Free);
        assert_eq!(Sync::from_param(1.0), Sync::Bars(1));
        assert_eq!(Sync::from_param(3.0), Sync::Bars(4));
        assert_eq!(Sync::from_param(4.0), Sync::Bars(8));
    }

    // -- 010-T0.1 edge helpers ---------------------------------------------
    // 120 BPM throughout: one beat = 0.5 s, so `beats == t_secs * 2`.

    fn span(prev_t: f32, t: f32) -> EffectInput<'static> {
        EffectInput {
            t_secs: t,
            prev_t_secs: prev_t,
            dt_secs: t - prev_t,
            bpm: 120.0,
            ..EffectInput::STILL
        }
    }

    #[test]
    fn beats_brackets_the_frame() {
        let i = span(1.0, 1.5);
        assert!((prev_beats(&i) - 2.0).abs() < 1e-6);
        assert!((beats(&i) - 3.0).abs() < 1e-6);
    }

    /// The first frame of a fixture has `prev_t_secs == t_secs`, so nothing
    /// fires however far into the show it starts (WLED's `haveEdge` guard).
    #[test]
    fn first_frame_crosses_nothing() {
        for t in [0.0, 0.5, 7.25, 120.0] {
            let i = span(t, t);
            assert_eq!(crossed(&i, 1.0), None, "t = {t}");
            assert_eq!(crossings(&i, 1.0), 0, "t = {t}");
        }
        // A paused or backwards-re-anchored clock is the same case.
        let back = span(2.0, 1.5);
        assert_eq!(crossed(&back, 1.0), None);
        assert_eq!(crossings(&back, 1.0), 0);
    }

    /// Landing exactly on a grid line fires on the frame that reaches it,
    /// and only that frame.
    #[test]
    fn exact_landing_counts_once() {
        // 0.75 s -> 1.0 s is beats 1.5 -> 2.0: beat 2 lands on the last
        // sample of this frame.
        let on = span(0.75, 1.0);
        assert_eq!(crossed(&on, 1.0), Some(2.0));
        assert_eq!(crossings(&on, 1.0), 1);
        // The next frame starts *on* beat 2 and must not fire it again.
        let after = span(1.0, 1.25);
        assert_eq!(crossed(&after, 1.0), None);
        assert_eq!(crossings(&after, 1.0), 0);
    }

    #[test]
    fn no_crossing_inside_one_beat() {
        let i = span(1.05, 1.2);
        assert_eq!(crossed(&i, 1.0), None);
        assert_eq!(crossings(&i, 1.0), 0);
    }

    /// A stall spanning three lines counts three, but `crossed` reports the
    /// newest one — a spawner acts once per frame.
    #[test]
    fn stall_counts_every_line_but_crossed_is_the_newest() {
        // 0.6 s -> 2.1 s is beats 1.2 -> 4.2: lines 2, 3 and 4.
        let i = span(0.6, 2.1);
        assert_eq!(crossings(&i, 1.0), 3);
        assert_eq!(crossed(&i, 1.0), Some(4.0));
        // On a 4-beat (bar) grid the same stall crosses exactly line 4.
        assert_eq!(crossings(&i, 4.0), 1);
        assert_eq!(crossed(&i, 4.0), Some(4.0));
        // On an 8-beat grid, nothing.
        assert_eq!(crossings(&i, 8.0), 0);
        assert_eq!(crossed(&i, 8.0), None);
    }

    #[test]
    fn fractional_grids_do_not_drift() {
        // Eighths at 120 BPM: a line every 0.25 s.
        let mut fired = 0;
        for k in 0..64 {
            let (prev, t) = (k as f32 * 0.05, (k + 1) as f32 * 0.05);
            let i = span(prev, t);
            fired += crossings(&i, 0.5);
            assert!(crossings(&i, 0.5) <= 1);
        }
        // 3.2 s of eighths = 12 lines strictly after beat 0.
        assert_eq!(fired, 12);
    }

    #[test]
    fn non_positive_grid_never_fires() {
        let i = span(0.0, 4.0);
        for every in [0.0, -1.0, -0.5, f32::NAN] {
            assert_eq!(crossed(&i, every), None, "every = {every}");
            assert_eq!(crossings(&i, every), 0, "every = {every}");
        }
    }

    #[test]
    fn downbeats_are_every_fourth_beat() {
        assert!(is_downbeat(0));
        assert!(is_downbeat(4));
        assert!(is_downbeat(-4));
        assert!(!is_downbeat(1));
        assert!(!is_downbeat(3));
        assert!(!is_downbeat(-1));
    }
}
