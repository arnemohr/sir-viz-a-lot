//! `KeyboardSource` — buffers winit keyboard events and translates them
//! into [`Command`]s on `poll()`. T-M4-09.
//!
//! Wired by App::window_event: each `WindowEvent::KeyboardInput` pressed
//! event is forwarded to `push_winit_key(physical_key)` **when
//! `ui::keymap::resolve_winit` didn't already claim the key** (see
//! `app.rs`'s `apply_output_window_key_action` and `ui::keymap`'s module
//! doc). The buffered events drain on the next `InputState::poll()`.
//!
//! Mapping:
//!   ArrowRight  -> CueArmNext
//!   ArrowLeft   -> CueArmPrev
//!   Backspace   -> CueBackStep
//!
//! 007-T1.10 removed `B`/`F`/`1`..`9` from this list: `Blackout`/`Freeze`/
//! cue-fire-by-digit are unified into `ui::keymap`'s table now (`B`/`F` ->
//! `KeyAction::Blackout`/`Freeze`; digits -> `KeyAction::FireCue`, gated on
//! the live cue count rather than this module's old fixed `SceneRecall(0..8)`
//! regardless of how many cues exist).
//!
//! 007-T4.5c removed `Space`. It used to mean `TapTempo`, which doubled as
//! "fire `transport.armed_cue`" inside `apply_command` — a second cue
//! pointer competing with `UiState.next_cue`. `Space` is `FireNextCue` on
//! both windows now (`ui::keymap`), tap tempo is `⇧Space`, and there is one
//! pointer (`EditingState::set_next_cue`).
//!
//! What's left is what `ui::keymap` deliberately does not claim for the
//! output window: arrows / `Backspace` keep meaning cue-navigation here
//! rather than nudge/delete, since this window has no stage handles to
//! nudge/delete blind.
//!
//! T-cycle test-pattern (M2) also moved to `ui::keymap` (`KeyAction::TestPattern`).

use std::collections::VecDeque;

use winit::keyboard::{KeyCode, PhysicalKey};

use crate::controls::{Command, Source};

#[derive(Default)]
pub struct KeyboardSource {
    pending: VecDeque<Command>,
}

impl KeyboardSource {
    pub fn new() -> Self {
        Self::default()
    }

    /// Forward a pressed-key event from the winit event loop. Repeated
    /// presses (held key) are accepted — the `InputState::poll()`
    /// consumer can dedupe if it wants.
    pub fn push_winit_key(&mut self, physical_key: PhysicalKey) {
        let event = match physical_key {
            // P6.4.2 — cue navigation. `Space` is not here any more
            // (007-T4.5c): `ui::keymap` claims it as `FireNextCue` for both
            // windows, so it never reaches this source.
            PhysicalKey::Code(KeyCode::ArrowRight) => Some(Command::CueArmNext),
            PhysicalKey::Code(KeyCode::ArrowLeft) => Some(Command::CueArmPrev),
            PhysicalKey::Code(KeyCode::Backspace) => Some(Command::CueBackStep),
            _ => None,
        };
        if let Some(e) = event {
            self.pending.push_back(e);
        }
    }
}

impl Source for KeyboardSource {
    fn poll(&mut self) -> Vec<Command> {
        self.pending.drain(..).collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    // 007-T4.5c — `Space` used to emit `TapTempo` here (which `apply_command`
    // turned into a cue fire when `transport.armed_cue` was set). It is
    // `ui::keymap`'s `FireNextCue` now, on both windows; tap tempo is
    // `⇧Space`. If this ever emits again, `Space` fires two cues.
    #[test]
    fn space_is_not_this_source_s_key_any_more() {
        let mut src = KeyboardSource::new();
        src.push_winit_key(PhysicalKey::Code(KeyCode::Space));
        assert!(src.poll().is_empty());
    }

    #[test]
    fn arrows_and_backspace_emit_cue_nav() {
        let mut src = KeyboardSource::new();
        src.push_winit_key(PhysicalKey::Code(KeyCode::ArrowRight));
        src.push_winit_key(PhysicalKey::Code(KeyCode::ArrowLeft));
        src.push_winit_key(PhysicalKey::Code(KeyCode::Backspace));
        let events = src.poll();
        assert_eq!(events.len(), 3);
        assert!(matches!(events[0], Command::CueArmNext));
        assert!(matches!(events[1], Command::CueArmPrev));
        assert!(matches!(events[2], Command::CueBackStep));
    }

    #[test]
    fn unmapped_keys_ignored() {
        let mut src = KeyboardSource::new();
        // 007-T1.10 — B/F/T/digits are `ui::keymap`'s job now
        // (`apply_output_window_key_action`); this source never sees them
        // reach `push_winit_key` in practice (the caller only forwards a
        // key here when `resolve_winit` didn't already claim it), but the
        // mapping itself no longer knows about them either, belt-and-
        // suspenders.
        src.push_winit_key(PhysicalKey::Code(KeyCode::KeyB));
        src.push_winit_key(PhysicalKey::Code(KeyCode::KeyF));
        src.push_winit_key(PhysicalKey::Code(KeyCode::KeyT));
        src.push_winit_key(PhysicalKey::Code(KeyCode::Digit1));
        src.push_winit_key(PhysicalKey::Code(KeyCode::Space));
        src.push_winit_key(PhysicalKey::Code(KeyCode::Escape));
        src.push_winit_key(PhysicalKey::Code(KeyCode::KeyA));
        assert!(src.poll().is_empty());
    }
}
