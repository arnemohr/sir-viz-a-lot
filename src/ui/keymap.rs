//! 007-T1.10 — one keyboard binding table for both windows.
//!
//! Before this task, keys were read in at least seven places (`app.rs`'s
//! output-window `KeyboardInput` arm, `controls/keyboard.rs`, `shell.rs`,
//! `stage/mod.rs`, `performbar.rs`, `stage/rig.rs`, `browser/layers.rs`),
//! each with its own idea of when a chord should fire. `specs/007-ui-overhaul.md`
//! §7 says "both windows, one table" — this module is that table, plus the
//! two things that make it trustworthy: a pure `resolve` a unit test can
//! drive without an event loop, and a `dispatch_egui` that consumes matched
//! keys *before* any widget renders this frame.
//!
//! # The focused-button bug (found by 007-T2.5, generalised by T3.2)
//!
//! egui 0.34 converts `Space`/`Enter` on a **focused** click widget into a
//! synthetic click (`context.rs` ~1404, `FAKE_PRIMARY_CLICKED`). A widget
//! keeps focus after being clicked, so: click the `Rig` mode pill, then
//! press `Space` to fire GO — egui also "clicks" the pill, flipping the mode
//! back. T3.2 hit the same thing with `Enter`: closing a mask polygon
//! (`Enter`) re-triggered the top bar's last-focused Undo button.
//!
//! The fix has two parts, and either alone is not enough:
//!
//! 1. **Consume matched keys before any widget sees them.** `dispatch_egui`
//!    runs at the very top of `shell::show`, before the top bar, the perform
//!    bar, or the stage render — so by the time a button's `interact()` asks
//!    "was Space/Enter pressed while I'm focused?", the event is already
//!    gone (`InputState::consume_key`).
//! 2. **Never leave a button focused after a click.** Belt-and-suspenders
//!    for any button a binding doesn't cover this frame (a mouse click
//!    outside any table dispatch, e.g. a context-menu item): `topbar.rs`'s
//!    mode pills / undo / redo and `performbar.rs`'s buttons call
//!    `response.surrender_focus()` right after `.clicked()`.
//!
//! See `resolve_never_fires_pill_action_for_space_with_focused_button` below
//! for the regression at the pure-function level, and this task's driven
//! capture for the end-to-end one.
//!
//! # Two windows, one decision function
//!
//! [`resolve`] takes a backend-agnostic [`KeyInput`] and a [`KeyCtx`]
//! snapshot and returns the [`KeyAction`] to perform, if any — no egui, no
//! winit, no side effects. Both windows build a `KeyInput` from whatever
//! they natively receive ([`KeyInput::from_egui`] / [`KeyInput::from_winit`])
//! and call `resolve`, so "does `B` blackout" has exactly one answer
//! regardless of which window has OS focus.
//!
//! # What did *not* get unified
//!
//! * **Cue navigation via arrows/Backspace** (`Command::CueArmNext` /
//!   `CueArmPrev` / `CueBackStep`, `controls/keyboard.rs`) is untouched:
//!   arrows/Backspace only resolve to [`KeyAction::Nudge`] /
//!   [`KeyAction::DeleteSelection`] here when [`nudgeable`] / [`deletable`]
//!   says there's a target; the output window still falls back to the old
//!   cue-nav commands when this table returns `None` for the same key.

use crate::ui::Workspace;
use crate::ui::selection::Selection;
use crate::windows::scene_editor::EditMode;

// ---------------------------------------------------------------------------
// Keys, backend-agnostic
// ---------------------------------------------------------------------------

/// Every physical key this app binds anywhere. Deliberately not a generic
/// `Char(char)` — an explicit, finite list is easier to audit against §7
/// than a wildcard, and keeps the egui/winit mapping tables total.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum LogicalKey {
    V,
    W,
    M,
    R,
    B,
    F,
    T,
    O,
    L,
    /// 009-T5.1 — pause / resume the show clock.
    P,
    Z,
    /// 1..=9 (the leading-edge cue-fire row). Never 0 — that's `Num0`.
    Digit(u8),
    Escape,
    Space,
    Enter,
    Backspace,
    Delete,
    ArrowLeft,
    ArrowRight,
    ArrowUp,
    ArrowDown,
    Equals,
    Minus,
    Period,
    Num0,
}

/// A resolved key press, independent of which window/backend produced it.
/// `cmd` is the cross-platform "command" modifier — Cmd on macOS, Ctrl
/// elsewhere (egui's `Modifiers::command` already draws this line; the
/// winit conversion mirrors it with `super_key() || control_key()`, same as
/// every pre-existing `⌘Z`-style check this task replaces).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct KeyInput {
    pub key: LogicalKey,
    pub shift: bool,
    pub cmd: bool,
}

impl KeyInput {
    /// Build a `KeyInput` from an egui key event. `None` for keys outside
    /// [`LogicalKey`]'s finite set (most of the keyboard — this app only
    /// binds a couple dozen keys).
    pub fn from_egui(key: egui::Key, modifiers: egui::Modifiers) -> Option<Self> {
        Some(KeyInput {
            key: egui_to_logical(key)?,
            shift: modifiers.shift,
            cmd: modifiers.command,
        })
    }

    /// Build a `KeyInput` from a winit physical key + modifiers snapshot.
    pub fn from_winit(
        key: winit::keyboard::PhysicalKey,
        modifiers: winit::keyboard::ModifiersState,
    ) -> Option<Self> {
        Some(KeyInput {
            key: winit_to_logical(key)?,
            shift: modifiers.shift_key(),
            cmd: modifiers.super_key() || modifiers.control_key(),
        })
    }
}

fn egui_to_logical(key: egui::Key) -> Option<LogicalKey> {
    use egui::Key as K;
    Some(match key {
        K::V => LogicalKey::V,
        K::W => LogicalKey::W,
        K::M => LogicalKey::M,
        K::R => LogicalKey::R,
        K::B => LogicalKey::B,
        K::F => LogicalKey::F,
        K::T => LogicalKey::T,
        K::O => LogicalKey::O,
        K::L => LogicalKey::L,
        K::P => LogicalKey::P,
        K::Z => LogicalKey::Z,
        K::Num1 => LogicalKey::Digit(1),
        K::Num2 => LogicalKey::Digit(2),
        K::Num3 => LogicalKey::Digit(3),
        K::Num4 => LogicalKey::Digit(4),
        K::Num5 => LogicalKey::Digit(5),
        K::Num6 => LogicalKey::Digit(6),
        K::Num7 => LogicalKey::Digit(7),
        K::Num8 => LogicalKey::Digit(8),
        K::Num9 => LogicalKey::Digit(9),
        K::Num0 => LogicalKey::Num0,
        K::Escape => LogicalKey::Escape,
        K::Space => LogicalKey::Space,
        K::Enter => LogicalKey::Enter,
        K::Backspace => LogicalKey::Backspace,
        K::Delete => LogicalKey::Delete,
        K::ArrowLeft => LogicalKey::ArrowLeft,
        K::ArrowRight => LogicalKey::ArrowRight,
        K::ArrowUp => LogicalKey::ArrowUp,
        K::ArrowDown => LogicalKey::ArrowDown,
        K::Equals | K::Plus => LogicalKey::Equals,
        K::Minus => LogicalKey::Minus,
        K::Period => LogicalKey::Period,
        _ => return None,
    })
}

/// Inverse of [`egui_to_logical`] — only exercised by the round-trip test
/// below; `dispatch_egui` consumes the exact `egui::Key` it read off the
/// event, so production code never needs to go the other direction.
#[cfg(test)]
fn logical_to_egui(key: LogicalKey) -> egui::Key {
    use egui::Key as K;
    match key {
        LogicalKey::V => K::V,
        LogicalKey::W => K::W,
        LogicalKey::M => K::M,
        LogicalKey::R => K::R,
        LogicalKey::B => K::B,
        LogicalKey::F => K::F,
        LogicalKey::T => K::T,
        LogicalKey::O => K::O,
        LogicalKey::L => K::L,
        LogicalKey::P => K::P,
        LogicalKey::Z => K::Z,
        LogicalKey::Digit(1) => K::Num1,
        LogicalKey::Digit(2) => K::Num2,
        LogicalKey::Digit(3) => K::Num3,
        LogicalKey::Digit(4) => K::Num4,
        LogicalKey::Digit(5) => K::Num5,
        LogicalKey::Digit(6) => K::Num6,
        LogicalKey::Digit(7) => K::Num7,
        LogicalKey::Digit(8) => K::Num8,
        LogicalKey::Digit(_) => K::Num9,
        LogicalKey::Num0 => K::Num0,
        LogicalKey::Escape => K::Escape,
        LogicalKey::Space => K::Space,
        LogicalKey::Enter => K::Enter,
        LogicalKey::Backspace => K::Backspace,
        LogicalKey::Delete => K::Delete,
        LogicalKey::ArrowLeft => K::ArrowLeft,
        LogicalKey::ArrowRight => K::ArrowRight,
        LogicalKey::ArrowUp => K::ArrowUp,
        LogicalKey::ArrowDown => K::ArrowDown,
        LogicalKey::Equals => K::Equals,
        LogicalKey::Minus => K::Minus,
        LogicalKey::Period => K::Period,
    }
}

fn winit_to_logical(key: winit::keyboard::PhysicalKey) -> Option<LogicalKey> {
    use winit::keyboard::{KeyCode as C, PhysicalKey};
    let PhysicalKey::Code(code) = key else {
        return None;
    };
    Some(match code {
        C::KeyV => LogicalKey::V,
        C::KeyW => LogicalKey::W,
        C::KeyM => LogicalKey::M,
        C::KeyR => LogicalKey::R,
        C::KeyB => LogicalKey::B,
        C::KeyF => LogicalKey::F,
        C::KeyT => LogicalKey::T,
        C::KeyO => LogicalKey::O,
        C::KeyL => LogicalKey::L,
        C::KeyP => LogicalKey::P,
        C::KeyZ => LogicalKey::Z,
        C::Digit1 => LogicalKey::Digit(1),
        C::Digit2 => LogicalKey::Digit(2),
        C::Digit3 => LogicalKey::Digit(3),
        C::Digit4 => LogicalKey::Digit(4),
        C::Digit5 => LogicalKey::Digit(5),
        C::Digit6 => LogicalKey::Digit(6),
        C::Digit7 => LogicalKey::Digit(7),
        C::Digit8 => LogicalKey::Digit(8),
        C::Digit9 => LogicalKey::Digit(9),
        C::Digit0 => LogicalKey::Num0,
        C::Escape => LogicalKey::Escape,
        C::Space => LogicalKey::Space,
        C::Enter | C::NumpadEnter => LogicalKey::Enter,
        C::Backspace => LogicalKey::Backspace,
        C::Delete => LogicalKey::Delete,
        C::ArrowLeft => LogicalKey::ArrowLeft,
        C::ArrowRight => LogicalKey::ArrowRight,
        C::ArrowUp => LogicalKey::ArrowUp,
        C::ArrowDown => LogicalKey::ArrowDown,
        C::Equal => LogicalKey::Equals,
        C::Minus => LogicalKey::Minus,
        C::Period => LogicalKey::Period,
        _ => return None,
    })
}

// ---------------------------------------------------------------------------
// The table
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Chord {
    pub key: LogicalKey,
    pub shift: bool,
    pub cmd: bool,
}

const fn plain(key: LogicalKey) -> Chord {
    Chord {
        key,
        shift: false,
        cmd: false,
    }
}
const fn cmd(key: LogicalKey) -> Chord {
    Chord {
        key,
        shift: false,
        cmd: true,
    }
}
const fn cmd_shift(key: LogicalKey) -> Chord {
    Chord {
        key,
        shift: true,
        cmd: true,
    }
}
const fn shift(key: LogicalKey) -> Chord {
    Chord {
        key,
        shift: true,
        cmd: false,
    }
}

/// Where a binding is live. `Both` covers the overwhelming majority — the
/// point of 007-T1.10 is that a show operator gets the same keyboard
/// whichever window has focus.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Scope {
    Build,
    /// No binding is Perform-exclusive today (everything that fires in
    /// Perform also fires in Build, so it's `Scope::Both`) — kept for the
    /// next binding that genuinely only makes sense in the Perform space,
    /// per the table's own extensibility contract (spec §10).
    #[allow(dead_code)]
    Perform,
    Both,
}

fn scope_matches(scope: Scope, workspace: Workspace) -> bool {
    match scope {
        Scope::Both => true,
        Scope::Build => workspace == Workspace::Build,
        Scope::Perform => workspace == Workspace::Perform,
    }
}

/// What the selection currently names — `Selection` itself carries payload
/// (layer index, vertex index, …) that a `const` table can't match on, so
/// `When::Selection` compares kinds only.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SelectionKind {
    None,
    Layer,
    WarpCorner,
    BezierHandle,
    MaskVertex,
    MaskGraphVertex,
    EffectNode,
    Cue,
    Output,
    Fixture,
    Universe,
}

impl From<Selection> for SelectionKind {
    fn from(s: Selection) -> Self {
        match s {
            Selection::None => SelectionKind::None,
            Selection::Layer(_) => SelectionKind::Layer,
            Selection::WarpCorner { .. } => SelectionKind::WarpCorner,
            Selection::BezierHandle { .. } => SelectionKind::BezierHandle,
            Selection::MaskVertex { .. } => SelectionKind::MaskVertex,
            Selection::MaskGraphVertex { .. } => SelectionKind::MaskGraphVertex,
            Selection::EffectNode { .. } => SelectionKind::EffectNode,
            Selection::Cue(_) => SelectionKind::Cue,
            Selection::Output(_) => SelectionKind::Output,
            Selection::Fixture(_) => SelectionKind::Fixture,
            Selection::Universe(_) => SelectionKind::Universe,
        }
    }
}

/// Gate on top of `scope`. `Always` is the only kind that fires while a text
/// field has focus (`KeyCtx::text_focus`) or mid mask-draw
/// (`KeyCtx::drawing`) — see [`resolve`]'s doc comment for the two
/// exceptions (`Escape`, `Enter` while drawing) that need those states
/// directly rather than being blocked by them.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum When {
    Always,
    NoTextFocus,
    Selection(SelectionKind),
    /// No binding needs a bare mode gate today — `Nudgeable`/`Deletable`
    /// cover the two cases (T3.4's layer-mode nudge, mode-independent
    /// fixture delete) that came up. Kept for the next binding that wants
    /// "only in Warp mode" or similar.
    #[allow(dead_code)]
    Mode(EditMode),
    Drawing,
    /// A warp corner / mask vertex / mask-graph vertex / fixture is
    /// selected, or a layer is selected in Layer mode (007-T3.4's
    /// whole-mesh nudge). See [`nudgeable`].
    Nudgeable,
    /// A layer / fixture / mask vertex / mask-graph vertex is selected.
    /// See [`deletable`].
    Deletable,
}

fn nudgeable(ctx: &KeyCtx) -> bool {
    matches!(
        ctx.selection_kind,
        SelectionKind::WarpCorner
            | SelectionKind::MaskVertex
            | SelectionKind::MaskGraphVertex
            | SelectionKind::Fixture
    ) || (ctx.selection_kind == SelectionKind::Layer && ctx.mode == EditMode::Layer)
}

fn deletable(ctx: &KeyCtx) -> bool {
    matches!(
        ctx.selection_kind,
        SelectionKind::Layer
            | SelectionKind::Fixture
            | SelectionKind::MaskVertex
            | SelectionKind::MaskGraphVertex
    )
}

fn when_matches(when: When, ctx: &KeyCtx) -> bool {
    match when {
        When::Always | When::NoTextFocus => true,
        When::Selection(kind) => ctx.selection_kind == kind,
        When::Mode(mode) => ctx.mode == mode,
        When::Drawing => ctx.drawing,
        When::Nudgeable => nudgeable(ctx),
        When::Deletable => deletable(ctx),
    }
}

/// Arrow-nudge direction. Kept separate from `LogicalKey::Arrow*` so
/// `KeyAction::Nudge` doesn't need to re-derive it downstream.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Dir {
    Left,
    Right,
    Up,
    Down,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum KeyAction {
    SetMode(EditMode),
    Escape,
    FireNextCue,
    /// 007-T4.5c — `⇧Space`. Was plain `Space` in the output window only
    /// (`controls/keyboard.rs`), where it doubled as "fire the armed cue";
    /// `Space` is GO on both windows now and tapping a tempo no longer
    /// changes what the projector shows.
    TapTempo,
    /// 009-T5.1 — `P`: pause / resume the show clock's musical time
    /// (patterns, strip effects, modulators, quantise). Video and crossfades
    /// keep running — `specs/009-clock-time-decision.md`.
    ToggleClockPause,
    /// 1-indexed, matching the digit the operator pressed (`1`..=`9`).
    FireCue(u8),
    Blackout,
    Freeze,
    TestPattern,
    ToggleLive,
    TogglePerformBuild,
    FitStage,
    ZoomIn,
    ZoomOut,
    /// `bool` is the "big step" modifier (Shift = 10 px / 5% instead of 1 px / 1%).
    Nudge(Dir, bool),
    DeleteSelection,
    ResetCorner,
    Undo,
    Redo,
    ToggleOverlay,
    /// Close the in-progress mask-draw polygon (`Enter`, 007-T3.2). Not in
    /// the task's original sketch — added because the same fake-click bug
    /// this task fixes for `Space`/mode-pills also hit `Enter`/Undo mid-draw
    /// (see this file's module doc).
    ConfirmDraw,
}

pub struct Binding {
    pub chord: Chord,
    pub action: KeyAction,
    pub scope: Scope,
    pub when: When,
    /// One-line prose for the generated doc table (`render_doc_table`,
    /// test-only — see this file's "Documentation generation" section).
    /// Not read by any runtime path, so it's dead code outside `cfg(test)`.
    #[allow(dead_code)]
    pub doc: &'static str,
}

/// The whole keyboard, spec `007-ui-overhaul.md` §7. Row order is match
/// priority (`resolve` returns the first hit) but no two rows here share a
/// `(chord, scope-overlap, when-overlap)`, so order shouldn't matter in
/// practice — kept in §7's reading order for the generated doc.
pub const BINDINGS: &[Binding] = &[
    Binding {
        chord: plain(LogicalKey::V),
        action: KeyAction::SetMode(EditMode::Layer),
        scope: Scope::Build,
        when: When::NoTextFocus,
        doc: "Layer mode",
    },
    Binding {
        chord: plain(LogicalKey::W),
        action: KeyAction::SetMode(EditMode::Warp),
        scope: Scope::Build,
        when: When::NoTextFocus,
        doc: "Warp mode",
    },
    Binding {
        chord: plain(LogicalKey::M),
        action: KeyAction::SetMode(EditMode::Mask),
        scope: Scope::Build,
        when: When::NoTextFocus,
        doc: "Mask mode",
    },
    Binding {
        chord: plain(LogicalKey::R),
        action: KeyAction::SetMode(EditMode::Rig),
        scope: Scope::Build,
        when: When::NoTextFocus,
        doc: "Rig mode",
    },
    Binding {
        chord: plain(LogicalKey::Escape),
        action: KeyAction::Escape,
        scope: Scope::Both,
        when: When::Always,
        doc: "Cancel draw \u{2192} cancel learn \u{2192} deselect \u{2192} Layer mode. Never quits.",
    },
    Binding {
        chord: plain(LogicalKey::Space),
        action: KeyAction::FireNextCue,
        scope: Scope::Both,
        when: When::NoTextFocus,
        doc: "GO \u{2014} fire the next cue",
    },
    Binding {
        chord: shift(LogicalKey::Space),
        action: KeyAction::TapTempo,
        scope: Scope::Both,
        when: When::NoTextFocus,
        doc: "Tap tempo",
    },
    Binding {
        chord: plain(LogicalKey::P),
        action: KeyAction::ToggleClockPause,
        scope: Scope::Both,
        when: When::NoTextFocus,
        doc: "Pause / resume the show clock (patterns, strip effects, modulators, quantise)",
    },
    Binding {
        chord: plain(LogicalKey::B),
        action: KeyAction::Blackout,
        scope: Scope::Both,
        when: When::NoTextFocus,
        doc: "Blackout",
    },
    Binding {
        chord: plain(LogicalKey::F),
        action: KeyAction::Freeze,
        scope: Scope::Both,
        when: When::NoTextFocus,
        doc: "Freeze",
    },
    Binding {
        chord: plain(LogicalKey::T),
        action: KeyAction::TestPattern,
        scope: Scope::Both,
        when: When::NoTextFocus,
        doc: "Cycle test pattern",
    },
    Binding {
        chord: plain(LogicalKey::O),
        action: KeyAction::ToggleOverlay,
        scope: Scope::Both,
        when: When::NoTextFocus,
        doc: "Toggle warp/mask handles on the projector",
    },
    Binding {
        chord: plain(LogicalKey::L),
        action: KeyAction::ToggleLive,
        scope: Scope::Both,
        when: When::NoTextFocus,
        doc: "Go live / stop (fullscreen on the projector)",
    },
    Binding {
        chord: cmd(LogicalKey::Period),
        action: KeyAction::TogglePerformBuild,
        scope: Scope::Both,
        when: When::NoTextFocus,
        doc: "Back to Build",
    },
    Binding {
        chord: cmd(LogicalKey::Num0),
        action: KeyAction::FitStage,
        scope: Scope::Build,
        when: When::NoTextFocus,
        doc: "Fit the output frame to the stage viewport",
    },
    Binding {
        chord: cmd(LogicalKey::Equals),
        action: KeyAction::ZoomIn,
        scope: Scope::Build,
        when: When::NoTextFocus,
        doc: "Zoom stage in",
    },
    Binding {
        chord: cmd(LogicalKey::Minus),
        action: KeyAction::ZoomOut,
        scope: Scope::Build,
        when: When::NoTextFocus,
        doc: "Zoom stage out",
    },
    Binding {
        chord: cmd(LogicalKey::Backspace),
        action: KeyAction::ResetCorner,
        scope: Scope::Build,
        when: When::Selection(SelectionKind::WarpCorner),
        doc: "Reset the selected warp corner to its identity position",
    },
    Binding {
        chord: cmd(LogicalKey::Z),
        action: KeyAction::Undo,
        scope: Scope::Both,
        when: When::NoTextFocus,
        doc: "Undo",
    },
    Binding {
        chord: cmd_shift(LogicalKey::Z),
        action: KeyAction::Redo,
        scope: Scope::Both,
        when: When::NoTextFocus,
        doc: "Redo",
    },
    Binding {
        chord: plain(LogicalKey::Digit(1)),
        action: KeyAction::FireCue(1),
        scope: Scope::Both,
        when: When::NoTextFocus,
        doc: "Fire cue 1",
    },
    Binding {
        chord: plain(LogicalKey::Digit(2)),
        action: KeyAction::FireCue(2),
        scope: Scope::Both,
        when: When::NoTextFocus,
        doc: "Fire cue 2",
    },
    Binding {
        chord: plain(LogicalKey::Digit(3)),
        action: KeyAction::FireCue(3),
        scope: Scope::Both,
        when: When::NoTextFocus,
        doc: "Fire cue 3",
    },
    Binding {
        chord: plain(LogicalKey::Digit(4)),
        action: KeyAction::FireCue(4),
        scope: Scope::Both,
        when: When::NoTextFocus,
        doc: "Fire cue 4",
    },
    Binding {
        chord: plain(LogicalKey::Digit(5)),
        action: KeyAction::FireCue(5),
        scope: Scope::Both,
        when: When::NoTextFocus,
        doc: "Fire cue 5",
    },
    Binding {
        chord: plain(LogicalKey::Digit(6)),
        action: KeyAction::FireCue(6),
        scope: Scope::Both,
        when: When::NoTextFocus,
        doc: "Fire cue 6",
    },
    Binding {
        chord: plain(LogicalKey::Digit(7)),
        action: KeyAction::FireCue(7),
        scope: Scope::Both,
        when: When::NoTextFocus,
        doc: "Fire cue 7",
    },
    Binding {
        chord: plain(LogicalKey::Digit(8)),
        action: KeyAction::FireCue(8),
        scope: Scope::Both,
        when: When::NoTextFocus,
        doc: "Fire cue 8",
    },
    Binding {
        chord: plain(LogicalKey::Digit(9)),
        action: KeyAction::FireCue(9),
        scope: Scope::Both,
        when: When::NoTextFocus,
        doc: "Fire cue 9",
    },
    Binding {
        chord: plain(LogicalKey::ArrowLeft),
        action: KeyAction::Nudge(Dir::Left, false),
        scope: Scope::Build,
        when: When::Nudgeable,
        doc: "Nudge selection left 1 px / 1%",
    },
    Binding {
        chord: shift(LogicalKey::ArrowLeft),
        action: KeyAction::Nudge(Dir::Left, true),
        scope: Scope::Build,
        when: When::Nudgeable,
        doc: "Nudge selection left 10 px / 5%",
    },
    Binding {
        chord: plain(LogicalKey::ArrowRight),
        action: KeyAction::Nudge(Dir::Right, false),
        scope: Scope::Build,
        when: When::Nudgeable,
        doc: "Nudge selection right 1 px / 1%",
    },
    Binding {
        chord: shift(LogicalKey::ArrowRight),
        action: KeyAction::Nudge(Dir::Right, true),
        scope: Scope::Build,
        when: When::Nudgeable,
        doc: "Nudge selection right 10 px / 5%",
    },
    Binding {
        chord: plain(LogicalKey::ArrowUp),
        action: KeyAction::Nudge(Dir::Up, false),
        scope: Scope::Build,
        when: When::Nudgeable,
        doc: "Nudge selection up 1 px / 1%",
    },
    Binding {
        chord: shift(LogicalKey::ArrowUp),
        action: KeyAction::Nudge(Dir::Up, true),
        scope: Scope::Build,
        when: When::Nudgeable,
        doc: "Nudge selection up 10 px / 5%",
    },
    Binding {
        chord: plain(LogicalKey::ArrowDown),
        action: KeyAction::Nudge(Dir::Down, false),
        scope: Scope::Build,
        when: When::Nudgeable,
        doc: "Nudge selection down 1 px / 1%",
    },
    Binding {
        chord: shift(LogicalKey::ArrowDown),
        action: KeyAction::Nudge(Dir::Down, true),
        scope: Scope::Build,
        when: When::Nudgeable,
        doc: "Nudge selection down 10 px / 5%",
    },
    Binding {
        chord: plain(LogicalKey::Delete),
        action: KeyAction::DeleteSelection,
        scope: Scope::Build,
        when: When::Deletable,
        doc: "Delete the selected layer / fixture / mask vertex (undoable)",
    },
    Binding {
        chord: plain(LogicalKey::Backspace),
        action: KeyAction::DeleteSelection,
        scope: Scope::Build,
        when: When::Deletable,
        doc: "Delete the selected layer / fixture / mask vertex (undoable)",
    },
    Binding {
        chord: plain(LogicalKey::Enter),
        action: KeyAction::ConfirmDraw,
        scope: Scope::Build,
        when: When::Drawing,
        doc: "Close the mask-draw polygon in progress",
    },
];

// ---------------------------------------------------------------------------
// Context + pure resolution
// ---------------------------------------------------------------------------

/// Everything `resolve` needs besides the key itself. A snapshot, not a
/// live borrow — both windows build one fresh each frame/event.
#[derive(Debug, Clone, Copy)]
pub struct KeyCtx {
    pub workspace: Workspace,
    pub mode: EditMode,
    pub selection_kind: SelectionKind,
    /// `true` when a text-input widget has keyboard focus
    /// (`egui::Context::wants_keyboard_input`). Only [`When::Always`]
    /// bindings fire while this is set, **except** `Escape`'s live dispatch
    /// (see [`dispatch_egui`]'s doc comment) — a focused text field (e.g. the
    /// browser's inline layer-rename box) owns `Escape` itself so it can
    /// cancel *without* also running the scene-editor ladder.
    pub text_focus: bool,
    /// A mask-draw polygon is in progress (`UiState.mask_draw.is_some()`).
    /// Suppresses every binding except `Escape` (cancel-draw, the ladder's
    /// first rung) and `Enter` (`ConfirmDraw`) — same "one gesture owns the
    /// stage" rule `mask_draw::MaskDrawOverlay::input` already applies to
    /// mouse gestures.
    pub drawing: bool,
    pub cues_len: usize,
}

/// Pure decision function: given one key event and the current context,
/// which [`KeyAction`] (if any) should fire? No egui, no winit, no mutation
/// — this is what the unit tests below exercise directly, and what both
/// [`dispatch_egui`] and the output window's winit path call.
pub fn resolve(input: KeyInput, ctx: &KeyCtx) -> Option<KeyAction> {
    BINDINGS.iter().find_map(|b| {
        if b.chord
            != (Chord {
                key: input.key,
                shift: input.shift,
                cmd: input.cmd,
            })
        {
            return None;
        }
        if !scope_matches(b.scope, ctx.workspace) {
            return None;
        }
        if ctx.text_focus && !matches!(b.when, When::Always) {
            return None;
        }
        if ctx.drawing && !matches!(b.when, When::Drawing | When::Always) {
            return None;
        }
        if !when_matches(b.when, ctx) {
            return None;
        }
        if let KeyAction::FireCue(n) = b.action {
            if ctx.cues_len == 0 || (n as usize) > ctx.cues_len {
                return None;
            }
        }
        Some(b.action)
    })
}

// ---------------------------------------------------------------------------
// egui dispatch — consumed before any widget renders this frame
// ---------------------------------------------------------------------------

/// Read this frame's key-down events off `ctx`, resolve each through the
/// same [`resolve`] every other backend uses, and consume the ones that
/// matched so no widget rendered later this frame can react to them (the
/// focused-button bug this module's doc comment describes).
///
/// **Call this once, at the very top of `shell::show`, before the top bar,
/// the perform bar, or the stage render.** Consumption only helps if it
/// happens before the widget that would otherwise steal the key.
///
/// `Escape` is deliberately exempted from consumption while
/// `ctx.text_focus` is true: `shell::apply_key_action` handles that case by
/// surrendering whatever widget currently holds focus (a generic blur, for
/// any text field) rather than running the scene-editor ladder (which would
/// also clear the selection/mode out from under an in-progress edit — see
/// that function's doc comment). A focused text widget with its *own* local
/// `Escape` handling (today: the browser's inline layer-rename box, which
/// also clears its own rename buffer) still gets to react to the same,
/// un-consumed key event — the two aren't mutually exclusive.
pub fn dispatch_egui(ctx: &egui::Context, kctx: &KeyCtx) -> Vec<KeyAction> {
    let mut actions = Vec::new();
    let mut to_consume: Vec<(egui::Modifiers, egui::Key)> = Vec::new();

    ctx.input(|i| {
        for ev in &i.events {
            let egui::Event::Key {
                key,
                pressed: true,
                modifiers,
                ..
            } = ev
            else {
                continue;
            };
            let Some(input) = KeyInput::from_egui(*key, *modifiers) else {
                continue;
            };
            let Some(action) = resolve(input, kctx) else {
                continue;
            };
            actions.push(action);
            if !(matches!(action, KeyAction::Escape) && kctx.text_focus) {
                to_consume.push((*modifiers, *key));
            }
        }
    });

    if !to_consume.is_empty() {
        ctx.input_mut(|i| {
            for (modifiers, key) in to_consume {
                i.consume_key(modifiers, key);
            }
        });
    }

    actions
}

/// Output-window convenience: build a `KeyInput` from winit's native types
/// and resolve it through the same table. No consumption step — there is no
/// egui widget tree fighting the output window for the event.
pub fn resolve_winit(
    key: winit::keyboard::PhysicalKey,
    modifiers: winit::keyboard::ModifiersState,
    ctx: &KeyCtx,
) -> Option<KeyAction> {
    resolve(KeyInput::from_winit(key, modifiers)?, ctx)
}

// ---------------------------------------------------------------------------
// Documentation generation (007-T1.10 item 4)
// ---------------------------------------------------------------------------

/// Render `chord` the way `specs/keyboard-accelerators.md` spells accelerators.
#[cfg(test)]
fn chord_label(chord: Chord) -> String {
    let key = match chord.key {
        LogicalKey::V => "V".to_string(),
        LogicalKey::W => "W".to_string(),
        LogicalKey::M => "M".to_string(),
        LogicalKey::R => "R".to_string(),
        LogicalKey::B => "B".to_string(),
        LogicalKey::F => "F".to_string(),
        LogicalKey::T => "T".to_string(),
        LogicalKey::O => "O".to_string(),
        LogicalKey::L => "L".to_string(),
        LogicalKey::P => "P".to_string(),
        LogicalKey::Z => "Z".to_string(),
        LogicalKey::Digit(n) => n.to_string(),
        LogicalKey::Escape => "Esc".to_string(),
        LogicalKey::Space => "Space".to_string(),
        LogicalKey::Enter => "Enter".to_string(),
        LogicalKey::Backspace => "\u{232B}".to_string(),
        LogicalKey::Delete => "Delete".to_string(),
        LogicalKey::ArrowLeft => "\u{2190}".to_string(),
        LogicalKey::ArrowRight => "\u{2192}".to_string(),
        LogicalKey::ArrowUp => "\u{2191}".to_string(),
        LogicalKey::ArrowDown => "\u{2193}".to_string(),
        LogicalKey::Equals => "=".to_string(),
        LogicalKey::Minus => "-".to_string(),
        LogicalKey::Period => ".".to_string(),
        LogicalKey::Num0 => "0".to_string(),
    };
    let mut out = String::new();
    if chord.cmd {
        out.push('\u{2318}');
    }
    if chord.shift {
        out.push('\u{21E7}');
    }
    out.push_str(&key);
    out
}

#[cfg(test)]
fn scope_label(scope: Scope) -> &'static str {
    match scope {
        Scope::Build => "Build",
        Scope::Perform => "Perform",
        Scope::Both => "Both",
    }
}

/// Render [`BINDINGS`] as the markdown table `keyboard_doc_matches_table`
/// asserts against and the `regenerate_keyboard_accelerators_doc` `#[ignore]`
/// helper writes to `specs/keyboard-accelerators.md`.
#[cfg(test)]
pub fn render_doc_table() -> String {
    let mut out = String::new();
    out.push_str("| Chord | Action | Scope | Effect |\n");
    out.push_str("|-------|--------|-------|--------|\n");
    for b in BINDINGS {
        out.push_str(&format!(
            "| `{}` | `{:?}` | {} | {} |\n",
            chord_label(b.chord),
            b.action,
            scope_label(b.scope),
            b.doc
        ));
    }
    out
}

/// Markers bracketing the generated block inside
/// `specs/keyboard-accelerators.md`, so `keyboard_doc_matches_table` can find
/// exactly the substring `regenerate_keyboard_accelerators_doc` last wrote,
/// without either test caring about the doc's surrounding prose.
#[cfg(test)]
const DOC_BEGIN_MARKER: &str =
    "<!-- BEGIN GENERATED: ui::keymap::BINDINGS (007-T1.10, do not hand-edit) -->";
#[cfg(test)]
const DOC_END_MARKER: &str = "<!-- END GENERATED: ui::keymap::BINDINGS -->";

#[cfg(test)]
fn wrapped_doc_table() -> String {
    format!(
        "{DOC_BEGIN_MARKER}\n\n{}\n{DOC_END_MARKER}",
        render_doc_table().trim_end()
    )
}

#[cfg(test)]
fn keyboard_accelerators_doc_path() -> std::path::PathBuf {
    std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("specs/keyboard-accelerators.md")
}

// ---------------------------------------------------------------------------
// Tests
// ---------------------------------------------------------------------------

#[cfg(test)]
mod tests {
    use super::*;

    fn ctx(workspace: Workspace) -> KeyCtx {
        KeyCtx {
            workspace,
            mode: EditMode::Layer,
            selection_kind: SelectionKind::None,
            text_focus: false,
            drawing: false,
            cues_len: 9,
        }
    }

    fn key(k: LogicalKey) -> KeyInput {
        KeyInput {
            key: k,
            shift: false,
            cmd: false,
        }
    }

    // ---- every binding fires in its scope/when --------------------------

    #[test]
    fn mode_pills_fire_in_build_not_perform() {
        for (k, mode) in [
            (LogicalKey::V, EditMode::Layer),
            (LogicalKey::W, EditMode::Warp),
            (LogicalKey::M, EditMode::Mask),
            (LogicalKey::R, EditMode::Rig),
        ] {
            assert_eq!(
                resolve(key(k), &ctx(Workspace::Build)),
                Some(KeyAction::SetMode(mode))
            );
            assert_eq!(resolve(key(k), &ctx(Workspace::Perform)), None);
        }
    }

    #[test]
    fn perform_scope_blocks_set_mode() {
        // Explicit regression for the task's own acceptance line: Perform
        // scope must block every Build-only binding, mode switches included.
        let c = ctx(Workspace::Perform);
        assert_eq!(resolve(key(LogicalKey::V), &c), None);
        assert_eq!(resolve(key(LogicalKey::W), &c), None);
        assert_eq!(resolve(key(LogicalKey::M), &c), None);
        assert_eq!(resolve(key(LogicalKey::R), &c), None);
    }

    #[test]
    fn escape_fires_in_both_scopes() {
        assert_eq!(
            resolve(key(LogicalKey::Escape), &ctx(Workspace::Build)),
            Some(KeyAction::Escape)
        );
        assert_eq!(
            resolve(key(LogicalKey::Escape), &ctx(Workspace::Perform)),
            Some(KeyAction::Escape)
        );
    }

    #[test]
    fn blackout_freeze_test_overlay_fire_in_both_scopes() {
        for (k, action) in [
            (LogicalKey::B, KeyAction::Blackout),
            (LogicalKey::F, KeyAction::Freeze),
            (LogicalKey::T, KeyAction::TestPattern),
            (LogicalKey::O, KeyAction::ToggleOverlay),
            (LogicalKey::L, KeyAction::ToggleLive),
            (LogicalKey::P, KeyAction::ToggleClockPause),
        ] {
            assert_eq!(resolve(key(k), &ctx(Workspace::Build)), Some(action));
            assert_eq!(resolve(key(k), &ctx(Workspace::Perform)), Some(action));
        }
    }

    #[test]
    fn cmd_period_toggles_perform_build_from_either_scope() {
        let chord = KeyInput {
            key: LogicalKey::Period,
            shift: false,
            cmd: true,
        };
        assert_eq!(
            resolve(chord, &ctx(Workspace::Build)),
            Some(KeyAction::TogglePerformBuild)
        );
        assert_eq!(
            resolve(chord, &ctx(Workspace::Perform)),
            Some(KeyAction::TogglePerformBuild)
        );
    }

    #[test]
    fn stage_view_chords_are_build_only() {
        let fit = KeyInput {
            key: LogicalKey::Num0,
            shift: false,
            cmd: true,
        };
        assert_eq!(
            resolve(fit, &ctx(Workspace::Build)),
            Some(KeyAction::FitStage)
        );
        assert_eq!(resolve(fit, &ctx(Workspace::Perform)), None);
    }

    #[test]
    fn reset_corner_requires_a_warp_corner_selection() {
        let chord = KeyInput {
            key: LogicalKey::Backspace,
            shift: false,
            cmd: true,
        };
        let mut c = ctx(Workspace::Build);
        assert_eq!(resolve(chord, &c), None);
        c.selection_kind = SelectionKind::WarpCorner;
        assert_eq!(resolve(chord, &c), Some(KeyAction::ResetCorner));
        // A layer selection doesn't have a corner to reset.
        c.selection_kind = SelectionKind::Layer;
        assert_eq!(resolve(chord, &c), None);
    }

    #[test]
    fn undo_redo_fire_from_either_scope() {
        let z = KeyInput {
            key: LogicalKey::Z,
            shift: false,
            cmd: true,
        };
        let shift_z = KeyInput {
            key: LogicalKey::Z,
            shift: true,
            cmd: true,
        };
        assert_eq!(resolve(z, &ctx(Workspace::Build)), Some(KeyAction::Undo));
        assert_eq!(resolve(z, &ctx(Workspace::Perform)), Some(KeyAction::Undo));
        assert_eq!(
            resolve(shift_z, &ctx(Workspace::Build)),
            Some(KeyAction::Redo)
        );
    }

    // ---- digits gated on cues_len -----------------------------------------

    #[test]
    fn digits_fire_only_within_cue_count() {
        let mut c = ctx(Workspace::Build);
        c.cues_len = 3;
        assert_eq!(
            resolve(key(LogicalKey::Digit(1)), &c),
            Some(KeyAction::FireCue(1))
        );
        assert_eq!(
            resolve(key(LogicalKey::Digit(3)), &c),
            Some(KeyAction::FireCue(3))
        );
        assert_eq!(resolve(key(LogicalKey::Digit(4)), &c), None);
    }

    #[test]
    fn digits_never_fire_with_no_cues() {
        let mut c = ctx(Workspace::Build);
        c.cues_len = 0;
        for n in 1..=9 {
            assert_eq!(resolve(key(LogicalKey::Digit(n)), &c), None);
        }
    }

    // ---- nothing but Escape fires under text focus -------------------------

    #[test]
    fn text_focus_blocks_everything_but_escape() {
        let mut c = ctx(Workspace::Build);
        c.text_focus = true;
        c.selection_kind = SelectionKind::Layer;
        assert_eq!(resolve(key(LogicalKey::V), &c), None);
        assert_eq!(resolve(key(LogicalKey::B), &c), None);
        assert_eq!(resolve(key(LogicalKey::Delete), &c), None);
        assert_eq!(resolve(key(LogicalKey::Space), &c), None);
        assert_eq!(
            resolve(key(LogicalKey::Escape), &c),
            Some(KeyAction::Escape)
        );
    }

    // ---- drawing suppresses everything but Escape / Enter ------------------

    #[test]
    fn drawing_blocks_everything_but_escape_and_enter() {
        let mut c = ctx(Workspace::Build);
        c.drawing = true;
        assert_eq!(resolve(key(LogicalKey::V), &c), None);
        assert_eq!(resolve(key(LogicalKey::B), &c), None);
        assert_eq!(
            resolve(key(LogicalKey::Escape), &c),
            Some(KeyAction::Escape)
        );
        assert_eq!(
            resolve(key(LogicalKey::Enter), &c),
            Some(KeyAction::ConfirmDraw)
        );
    }

    #[test]
    fn enter_only_confirms_draw_while_drawing() {
        let c = ctx(Workspace::Build);
        assert_eq!(resolve(key(LogicalKey::Enter), &c), None);
    }

    // ---- nudge / delete gating ----------------------------------------------

    #[test]
    fn arrows_nudge_only_with_a_nudgeable_selection() {
        let mut c = ctx(Workspace::Build);
        assert_eq!(resolve(key(LogicalKey::ArrowLeft), &c), None);
        c.selection_kind = SelectionKind::WarpCorner;
        assert_eq!(
            resolve(key(LogicalKey::ArrowLeft), &c),
            Some(KeyAction::Nudge(Dir::Left, false))
        );
        let big = KeyInput {
            key: LogicalKey::ArrowLeft,
            shift: true,
            cmd: false,
        };
        assert_eq!(resolve(big, &c), Some(KeyAction::Nudge(Dir::Left, true)));
    }

    #[test]
    fn layer_selection_nudges_only_in_layer_mode() {
        let mut c = ctx(Workspace::Build);
        c.selection_kind = SelectionKind::Layer;
        c.mode = EditMode::Layer;
        assert_eq!(
            resolve(key(LogicalKey::ArrowUp), &c),
            Some(KeyAction::Nudge(Dir::Up, false))
        );
        c.mode = EditMode::Warp;
        assert_eq!(resolve(key(LogicalKey::ArrowUp), &c), None);
    }

    #[test]
    fn delete_and_backspace_require_a_deletable_selection() {
        let mut c = ctx(Workspace::Build);
        assert_eq!(resolve(key(LogicalKey::Delete), &c), None);
        assert_eq!(resolve(key(LogicalKey::Backspace), &c), None);
        c.selection_kind = SelectionKind::Fixture;
        assert_eq!(
            resolve(key(LogicalKey::Delete), &c),
            Some(KeyAction::DeleteSelection)
        );
        assert_eq!(
            resolve(key(LogicalKey::Backspace), &c),
            Some(KeyAction::DeleteSelection)
        );
        // A warp corner isn't a deletable object.
        c.selection_kind = SelectionKind::WarpCorner;
        assert_eq!(resolve(key(LogicalKey::Delete), &c), None);
    }

    #[test]
    fn cmd_backspace_never_deletes_a_layer() {
        // Plain Backspace deletes; ⌘⌫ is reserved for ResetCorner (WarpCorner
        // only) — the two must never collide on the same selection.
        let mut c = ctx(Workspace::Build);
        c.selection_kind = SelectionKind::Layer;
        let cmd_bksp = KeyInput {
            key: LogicalKey::Backspace,
            shift: false,
            cmd: true,
        };
        assert_eq!(resolve(cmd_bksp, &c), None);
    }

    // ---- the focused-button regression (both Space and Enter) -------------

    /// The pure form of the bug this task fixes: a *pressed key* resolving
    /// to a real `KeyAction` never depends on whether some unrelated egui
    /// widget happens to be focused — `resolve` doesn't even take a
    /// "focused widget" parameter, so it structurally cannot fire a pill's
    /// click action. The egui-side half (consuming the key before the pill
    /// widget's `interact()` runs) is exercised by the driven capture in
    /// this task's report, not here — there is no headless egui frame in
    /// this crate's unit-test harness.
    #[test]
    fn resolve_never_fires_pill_action_for_space_with_focused_button() {
        let c = ctx(Workspace::Build);
        // Regardless of "some button is focused" (not a `KeyCtx` field at
        // all — the point is that it can't be, or a future caller could
        // wire a pill-click through here by accident), Space always
        // resolves to FireNextCue, never a `SetMode`.
        assert_eq!(
            resolve(key(LogicalKey::Space), &c),
            Some(KeyAction::FireNextCue)
        );
    }

    // 007-T4.5c — the Space split. `Space` is GO in *both* workspaces and
    // (via `resolve_winit`) in both windows; `⇧Space` is tap tempo and must
    // never also fire a cue, or every tapped beat is a cue fire.
    #[test]
    fn space_is_go_and_shift_space_is_tap_tempo_in_both_workspaces() {
        for ws in [Workspace::Build, Workspace::Perform] {
            let c = ctx(ws);
            assert_eq!(
                resolve(key(LogicalKey::Space), &c),
                Some(KeyAction::FireNextCue),
                "plain Space is GO in {ws:?}",
            );
            assert_eq!(
                resolve(
                    KeyInput {
                        key: LogicalKey::Space,
                        shift: true,
                        cmd: false,
                    },
                    &c
                ),
                Some(KeyAction::TapTempo),
                "⇧Space is tap tempo in {ws:?}",
            );
        }
    }

    #[test]
    fn resolve_never_fires_undo_for_enter_while_drawing() {
        // T3.2's variant of the same bug: Enter while a mask-draw session is
        // open must resolve to ConfirmDraw, never Undo (⌘Z is a different
        // chord entirely, but this pins the drawing-gate priority: Enter's
        // *only* live meaning while drawing is ConfirmDraw).
        let mut c = ctx(Workspace::Build);
        c.drawing = true;
        assert_eq!(
            resolve(key(LogicalKey::Enter), &c),
            Some(KeyAction::ConfirmDraw)
        );
    }

    // ---- winit <-> egui conversion -----------------------------------------

    #[test]
    fn winit_conversion_covers_letters_digits_arrows_modifiers() {
        use winit::keyboard::{KeyCode, ModifiersState, PhysicalKey};
        let mods = ModifiersState::SUPER;
        let input = KeyInput::from_winit(PhysicalKey::Code(KeyCode::KeyB), mods).unwrap();
        assert_eq!(input.key, LogicalKey::B);
        assert!(input.cmd);
        assert!(!input.shift);

        let digit =
            KeyInput::from_winit(PhysicalKey::Code(KeyCode::Digit7), ModifiersState::empty())
                .unwrap();
        assert_eq!(digit.key, LogicalKey::Digit(7));

        let arrow =
            KeyInput::from_winit(PhysicalKey::Code(KeyCode::ArrowUp), ModifiersState::SHIFT)
                .unwrap();
        assert_eq!(arrow.key, LogicalKey::ArrowUp);
        assert!(arrow.shift);

        // Ctrl is also "cmd" cross-platform (Linux/Windows convention).
        let ctrl_z =
            KeyInput::from_winit(PhysicalKey::Code(KeyCode::KeyZ), ModifiersState::CONTROL)
                .unwrap();
        assert!(ctrl_z.cmd);
    }

    #[test]
    fn egui_conversion_matches_winit_for_the_same_chord() {
        use winit::keyboard::{KeyCode, ModifiersState, PhysicalKey};
        let from_winit =
            KeyInput::from_winit(PhysicalKey::Code(KeyCode::KeyV), ModifiersState::empty())
                .unwrap();
        let from_egui = KeyInput::from_egui(egui::Key::V, egui::Modifiers::NONE).unwrap();
        assert_eq!(from_winit, from_egui);
    }

    #[test]
    fn unmapped_keys_convert_to_none() {
        use winit::keyboard::{KeyCode, ModifiersState, PhysicalKey};
        assert!(
            KeyInput::from_winit(PhysicalKey::Code(KeyCode::KeyQ), ModifiersState::empty())
                .is_none()
        );
        assert!(KeyInput::from_egui(egui::Key::Q, egui::Modifiers::NONE).is_none());
    }

    // ---- doc round-trip sanity (full round-trip test lives in the doc file's
    //      own test below via `keyboard_doc_matches_table`) -----------------

    #[test]
    fn render_doc_table_lists_every_binding_once() {
        let table = render_doc_table();
        for b in BINDINGS {
            let needle = format!("`{:?}`", b.action);
            assert!(
                table.contains(&needle),
                "doc table missing action {:?}",
                b.action
            );
        }
    }

    #[test]
    fn logical_to_egui_round_trips_through_egui_to_logical() {
        for &k in &[
            LogicalKey::V,
            LogicalKey::Escape,
            LogicalKey::Space,
            LogicalKey::Enter,
            LogicalKey::Delete,
            LogicalKey::Backspace,
            LogicalKey::ArrowLeft,
            LogicalKey::ArrowRight,
            LogicalKey::ArrowUp,
            LogicalKey::ArrowDown,
            LogicalKey::Equals,
            LogicalKey::Minus,
            LogicalKey::Period,
            LogicalKey::Num0,
            LogicalKey::Digit(1),
            LogicalKey::P,
        ] {
            let egui_key = logical_to_egui(k);
            assert_eq!(egui_to_logical(egui_key), Some(k));
        }
    }

    // ---- doc generation (007-T1.10 item 4) ---------------------------------

    /// The doc must contain *exactly* what `BINDINGS` renders to right now —
    /// this is what makes `specs/keyboard-accelerators.md` "generated from
    /// the table" rather than merely inspired by it. A binding added,
    /// removed or reworded without re-running
    /// `regenerate_keyboard_accelerators_doc` fails this test.
    #[test]
    fn keyboard_doc_matches_table() {
        let doc = std::fs::read_to_string(keyboard_accelerators_doc_path())
            .expect("specs/keyboard-accelerators.md should exist");
        let expected = wrapped_doc_table();
        assert!(
            doc.contains(&expected),
            "specs/keyboard-accelerators.md is stale — run\n\
             `cargo test --bin rmap ui::keymap::tests::regenerate_keyboard_accelerators_doc -- --ignored`\n\
             to regenerate it, then commit the result."
        );
    }

    /// Not run by default (`make ci` / `make test` skip `#[ignore]`d tests).
    /// Rewrites the generated block in `specs/keyboard-accelerators.md` in
    /// place, between `DOC_BEGIN_MARKER` and `DOC_END_MARKER`, leaving the
    /// surrounding prose untouched. Mirrors the T4.2 demo-resave pattern
    /// (an `#[ignore]` test as the regeneration entry point, run by hand
    /// after a binding table change).
    #[test]
    #[ignore]
    fn regenerate_keyboard_accelerators_doc() {
        let path = keyboard_accelerators_doc_path();
        let doc = std::fs::read_to_string(&path).expect("doc file should exist");
        let start = doc
            .find(DOC_BEGIN_MARKER)
            .expect("doc is missing DOC_BEGIN_MARKER — add it once by hand, this test only replaces what's between the markers");
        let end = doc
            .find(DOC_END_MARKER)
            .expect("doc is missing DOC_END_MARKER")
            + DOC_END_MARKER.len();
        let mut new_doc = String::with_capacity(doc.len());
        new_doc.push_str(&doc[..start]);
        new_doc.push_str(&wrapped_doc_table());
        new_doc.push_str(&doc[end..]);
        std::fs::write(&path, new_doc).expect("failed to write regenerated doc");
    }
}
