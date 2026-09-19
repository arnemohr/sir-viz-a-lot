//! 007-T1.6 — pure cue-state logic: idle/next/live discriminant, the
//! next-cue pointer advance, and digit-key → cue-index mapping.
//!
//! Deliberately free of `egui` and `EditingState` so it is unit-testable
//! without a GPU adapter or window (`src/project/CLAUDE.md`'s guidance for
//! anything that touches scene recall: verify the pure logic in isolation,
//! then wire it once).
//!
//! # Where the truth lives
//!
//! * **Live** — `EditingState.transport.current_cue`
//!   (`src/transport/mod.rs`). Not duplicated here; `app.rs` mirrors it into
//!   `TransportState::fire_cue` whenever a cue fires through *any* source
//!   (keyboard/MIDI/OSC number keys, the cue strip, the browser, `FireNextCue`),
//!   so `ControlPanelInputs.transport.current_cue` is always the answer to
//!   "what's live", regardless of trigger.
//! * **Next** — `UiState.next_cue`. Session-only, armed by clicking a cue
//!   tile/row (`SetNextCue`) or advanced automatically by [`advance_next`]
//!   once its cue fires.
//!
//! [`cue_state`] combines the two into the one discriminant every cue-facing
//! widget (browser row, cue strip tile) paints from.

/// Idle / Next / Live discriminant for one cue row or tile (spec §3.2:
/// "hover-revealed state icons... ● live / ▶ next for cues").
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CueState {
    /// Neither armed nor live.
    Idle,
    /// Armed to fire next (`Space` / GO / Perform-bar GO).
    Next,
    /// Currently live on the projector.
    Live,
}

/// Compute the display state for cue `i`.
///
/// `live` takes priority over `next`: a cue that is currently live has
/// already fired, so showing it as "next" too would contradict what GO is
/// about to do.
pub fn cue_state(i: usize, next: Option<usize>, live: Option<usize>) -> CueState {
    if live == Some(i) {
        CueState::Live
    } else if next == Some(i) {
        CueState::Next
    } else {
        CueState::Idle
    }
}

/// Advance the next-cue pointer after the cue named by `next` (or, failing
/// that, `live`) has just fired. Clamped to `len`; `None` once the cuelist
/// is exhausted or empty.
///
/// Callers that fire `UiState.next_cue` directly (the browser Cues section,
/// the cue strip, `FireNextCue`) pass the fired index as `next`. Callers
/// that fire by some other means but still want the pointer to advance
/// (e.g. `Command::SceneRecall`, which bypasses `UiState.next_cue` entirely)
/// pass the fired index as `live` instead — `next` and `live` are
/// equivalent inputs here, both meaning "this is the cue that just went
/// live"; `next` simply wins when a caller has both.
pub fn advance_next(next: Option<usize>, live: Option<usize>, len: usize) -> Option<usize> {
    let fired = next.or(live)?;
    let candidate = fired + 1;
    (candidate < len).then_some(candidate)
}

/// Map a `1`–`9` key digit to a zero-based cue index. `None` when the digit
/// is out of `1..=9` or the cuelist doesn't have that many cues (spec §7:
/// "`1–9` fire cue n").
pub fn fire_index_for_key(digit: u8, len: usize) -> Option<usize> {
    if !(1..=9).contains(&digit) {
        return None;
    }
    let idx = (digit - 1) as usize;
    (idx < len).then_some(idx)
}

#[cfg(test)]
mod tests {
    use super::*;

    // ── cue_state ────────────────────────────────────────────────────────

    #[test]
    fn cue_state_matrix() {
        // (i, next, live) -> expected
        let cases: &[(usize, Option<usize>, Option<usize>, CueState)] = &[
            (0, None, None, CueState::Idle),
            (0, Some(0), None, CueState::Next),
            (0, None, Some(0), CueState::Live),
            // live wins when both name the same cue.
            (0, Some(0), Some(0), CueState::Live),
            // a cue that is neither next nor live is idle even when other
            // cues in the list are.
            (2, Some(0), Some(1), CueState::Idle),
            // live and next can point at different cues at once.
            (1, Some(1), Some(0), CueState::Next),
        ];
        for &(i, next, live, expected) in cases {
            assert_eq!(
                cue_state(i, next, live),
                expected,
                "cue_state({i}, {next:?}, {live:?})"
            );
        }
    }

    // ── advance_next ─────────────────────────────────────────────────────

    #[test]
    fn advance_next_steps_forward() {
        assert_eq!(advance_next(Some(0), None, 3), Some(1));
        assert_eq!(advance_next(Some(1), None, 3), Some(2));
    }

    #[test]
    fn advance_next_none_at_end() {
        assert_eq!(advance_next(Some(2), None, 3), None);
    }

    #[test]
    fn advance_next_none_on_empty_list() {
        assert_eq!(advance_next(Some(0), None, 0), None);
        assert_eq!(advance_next(None, None, 0), None);
    }

    #[test]
    fn advance_next_none_when_both_inputs_none() {
        assert_eq!(advance_next(None, None, 5), None);
    }

    #[test]
    fn advance_next_falls_back_to_live_when_next_is_none() {
        assert_eq!(advance_next(None, Some(0), 3), Some(1));
    }

    #[test]
    fn advance_next_prefers_next_over_live() {
        // A caller that (unusually) supplies both: `next` wins.
        assert_eq!(advance_next(Some(0), Some(5), 3), Some(1));
    }

    // ── fire_index_for_key ───────────────────────────────────────────────

    #[test]
    fn fire_index_for_key_maps_1_to_9() {
        for digit in 1u8..=9 {
            assert_eq!(fire_index_for_key(digit, 9), Some((digit - 1) as usize));
        }
    }

    #[test]
    fn fire_index_for_key_out_of_digit_range() {
        assert_eq!(fire_index_for_key(0, 9), None);
        assert_eq!(fire_index_for_key(10, 20), None);
    }

    #[test]
    fn fire_index_for_key_beyond_cue_list_length() {
        // Cue 5 (digit '5') doesn't exist in a 3-cue list.
        assert_eq!(fire_index_for_key(5, 3), None);
    }

    #[test]
    fn fire_index_for_key_empty_list() {
        for digit in 1u8..=9 {
            assert_eq!(fire_index_for_key(digit, 0), None);
        }
    }
}
