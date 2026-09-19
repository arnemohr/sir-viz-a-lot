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
//!   Space       -> TapTempo (dual role: also CueGo when a cue is armed — apply_command)
//!   ArrowRight  -> CueArmNext
//!   ArrowLeft   -> CueArmPrev
//!   Backspace   -> CueBackStep
//!
//! 007-T1.10 removed `B`/`F`/`1`..`9` from this list: `Blackout`/`Freeze`/
//! cue-fire-by-digit are unified into `ui::keymap`'s table now (`B`/`F` ->
//! `KeyAction::Blackout`/`Freeze`; digits -> `KeyAction::FireCue`, gated on
//! the live cue count rather than this module's old fixed `SceneRecall(0..8)`
//! regardless of how many cues exist). What's left here is exactly the set
//! `ui::keymap` deliberately does not claim for the output window: `Space`
//! keeps its older TapTempo/CueGo dual role (a second, still-live
//! cue-pointer system — see `ui::keymap`'s module doc), and arrows /
//! `Backspace` keep meaning cue-navigation here rather than nudge/delete,
//! since this window has no stage handles to nudge/delete blind.
//!
//! T-cycle test-pattern (M2) also moved to `ui::keymap` (`KeyAction::TestPattern`).

use std::collections::VecDeque;

use winit::keyboard::{KeyCode, PhysicalKey};

use crate::clock::TapSource;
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
            // Space → TapTempo (always); CueGo is dispatched from apply_command
            // when a cue is armed (Space has dual role: tap tempo + cue go).
            PhysicalKey::Code(KeyCode::Space) => Some(Command::TapTempo(TapSource::Keyboard)),
            // P6.4.2 — cue navigation.
            // CueGo: dispatched from the TapTempo handler in apply_command
            // when a cue is armed (dual role). Dedicated CueGo variant emitted
            // here is an alternative; the apply_command arm for TapTempo already
            // checks transport.armed_cue and converts to CueGo when armed.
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

    #[test]
    fn space_emits_tap() {
        let mut src = KeyboardSource::new();
        src.push_winit_key(PhysicalKey::Code(KeyCode::Space));
        let events = src.poll();
        assert_eq!(events.len(), 1);
        assert!(matches!(events[0], Command::TapTempo(TapSource::Keyboard)));
        // Second poll empty.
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
        src.push_winit_key(PhysicalKey::Code(KeyCode::Escape));
        src.push_winit_key(PhysicalKey::Code(KeyCode::KeyA));
        assert!(src.poll().is_empty());
    }
}
