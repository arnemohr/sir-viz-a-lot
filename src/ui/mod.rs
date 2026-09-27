//! 007-T0.5 — the workspace shell: regions, registries, one selection.
//!
//! This module is the *frame*; the things you see in it are **sections** and
//! **overlays** that register themselves. The point of the split is the
//! extensibility contract in `specs/007-ui-overhaul.md` §10: a new capability
//! must be reachable without editing the shell.
//!
//! # How to add a surface (≤ 2 files, every time)
//!
//! | You want | File 1 (new) | File 2 (one line) |
//! |---|---|---|
//! | An inspector section | `ui/inspector/<name>.rs` — `impl InspectorSection` | `ui/inspector/registry.rs` |
//! | A browser section | `ui/browser/<name>.rs` — `impl BrowserSection` | `ui/browser/registry.rs` |
//! | A stage overlay | `ui/stage/<name>.rs` — `impl StageOverlay` | `ui/stage/mod.rs`'s `overlays()` |
//!
//! Nothing else moves. You do not touch `shell.rs`, `app.rs`, `UiState` or
//! `UiAction` unless your surface needs a genuinely new *session* capability —
//! and then the compiler tells you, because `UiAction`'s dispatch match in
//! `app.rs` is exhaustive.
//!
//! ```ignore
//! // ui/inspector/fixture.rs
//! pub struct FixtureSection;
//! impl InspectorSection for FixtureSection {
//!     fn id(&self) -> &'static str { "fixture" }
//!     fn title(&self) -> &str { "Fixture" }
//!     fn applies(&self, sel: &Selection, _p: &Project) -> bool {
//!         matches!(sel, Selection::Fixture(_))
//!     }
//!     fn show(&mut self, ui: &mut egui::Ui, cx: &mut SectionCx) { /* rows */ }
//! }
//! // ui/inspector/registry.rs — the one line
//! Box::new(super::fixture::FixtureSection),
//! ```
//!
//! # Regions (spec §3.2)
//!
//! ```text
//! ┌ TOP BAR ── topbar::show ──────────────────────────────────────────────┐
//! ├ BROWSER ─┬─ STAGE ───────────────────────────────┬─ INSPECTOR ────────┤
//! │ registry │  letterboxed output frame + overlays  │ registry, filtered │
//! │ 200–280  │  fit_rect(avail, output, zoom, pan)   │ by Selection       │
//! │          │                                       │ 340–440 / 36 rail  │
//! ├ BOTTOM ── cue strip · audio bands · perform bar ──────────────────────┤
//! ```
//!
//! The inspector is **always present** — collapsible to a 36 px rail, never
//! closable. 006 §B4's finding was that the primary work surface sat behind a
//! toggle; a panel you can hide is a panel you will lose.
//!
//! # State: what lives where
//!
//! * [`Selection`] — *what the operator is working on*. One value, read and
//!   written by all three regions. See `selection.rs`.
//! * [`UiState`] — *how the workspace is arranged*: workspace, panel widths,
//!   stage zoom/pan, which cue is armed. Session-only, never serialised,
//!   never undoable.
//! * `Project` — *the show*. Only ever changed through a `Mutation` pushed on
//!   `SectionCx::push_mutation`, so `⌘Z` works by construction.
//! * `EditingState` (app.rs) — GPU, windows, threads. The UI cannot touch it;
//!   it asks with a [`UiAction`].

pub mod action;
pub mod browser;
pub mod cues;
pub mod fx_picker;
pub mod inspector;
pub mod keymap;
pub mod pattern_picker;
pub mod perform;
pub mod performbar;
pub mod primitives;
pub mod selection;
pub mod shell;
pub mod stage;
pub mod topbar;

pub use action::UiAction;
pub use inspector::SectionCx;
pub use selection::Selection;

/// The two **spaces** of spec §3.1. Same window, different layout — not a
/// different app state and not a fullscreen toggle (that is `GoLive`).
///
/// `Build` is everything: browser, stage with editing overlays, inspector.
/// `Perform` swaps the layout for running the show — cue rows, a dominant GO,
/// Blackout / Freeze, meters, a live output thumbnail, and no editing
/// affordances at all (`ui::perform`, 007-T4.1). Reached three ways: the top
/// bar's `Perform ▶` button and the `L` key both go through `AppState::GoLive`
/// (fullscreen), while the top bar's `… ▾ → Perform (windowed)` entry sets
/// this directly for a no-fullscreen rehearsal.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Workspace {
    #[default]
    Build,
    /// Set by `app.rs` on a successful `EnterGoLive` transition
    /// (`ui::perform::workspace_after_golive`), and directly by the top
    /// bar's windowed-rehearse menu entry.
    Perform,
}

impl Workspace {
    #[allow(dead_code)] // no caller yet; kept for the next surface that needs a workspace label
    pub fn label(self) -> &'static str {
        match self {
            Workspace::Build => "Build",
            Workspace::Perform => "Perform",
        }
    }
}

/// Session-only UI arrangement state.
///
/// Everything here answers "how is the workspace laid out right now", never
/// "what is in the show". Nothing in this struct is serialised, snapshotted
/// into a cue, or pushed onto the undo stack — if a field would need to
/// survive a save, it belongs in `Project` behind a `Mutation` instead.
///
/// Consolidated in 007-T0.5 from the flags that had accumulated on
/// `ControlPanelState` (006 §B4: "a grab-bag of booleans next to three
/// pending-work queues and two caches").
pub struct UiState {
    /// Build ↔ Perform (spec §3.1).
    pub workspace: Workspace,

    // ── Panels ─────────────────────────────────────────────────────────
    /// Inspector collapsed to a 36 px rail. It is never *closed* — §3.2.
    pub inspector_collapsed: bool,
    /// Live browser width in points; clamped to 200–280 by the shell.
    pub browser_width: f32,
    /// Live inspector width in points; clamped to 340–440 by the shell.
    pub inspector_width: f32,

    // ── Stage ──────────────────────────────────────────────────────────
    /// Stage zoom factor. 1.0 = the output frame fits the viewport.
    pub zoom: f32,
    /// Stage pan offset in screen points, applied to the frame centre.
    pub pan: egui::Vec2,

    // ── Cues ───────────────────────────────────────────────────────────
    /// Which cue the inspector/detail panel is editing.
    pub selected_cue: Option<usize>,
    /// Which cue `Space` / GO will fire next (spec §3.2 perform bar, T1.6).
    /// A cue list without "what fires next" is a thumbnail gallery (006 §B6).
    pub next_cue: Option<usize>,

    // ── Misc surfaces ──────────────────────────────────────────────────
    /// In-app Glossary window visible. Becomes a `?` hover on section
    /// headers in T4.3; the window survives until then.
    pub glossary_open: bool,
    /// Audio-bands strip expanded (80 px) vs collapsed (36 px).
    #[cfg_attr(not(feature = "audio"), allow(dead_code))]
    pub audio_bands_expanded: bool,
    /// Look-chain A/B compare: bypass the whole per-layer chain.
    pub ab_compare: bool,
    /// Look-chain master-detail: which `(layer, node)` row is open.
    pub effect_detail_open: Option<(usize, usize)>,

    // ── Inspector (007-T1.3) ───────────────────────────────────────────
    /// Ids of inspector sections the operator has collapsed. Absent = open.
    /// A `HashSet` of the `&'static str` ids rather than a bool per section
    /// so adding a section needs no field here (spec §10: ≤ 2 files).
    pub collapsed_sections: std::collections::HashSet<&'static str>,
    /// What the inspector rendered last frame. When this differs from the
    /// live selection the panel scrolls back to the top, so a new object
    /// never opens mid-scroll on a section the operator did not ask for.
    pub last_inspector_selection: Selection,

    // ── Rig (007-T2.6) ─────────────────────────────────────────────────
    /// The fixture the operator asked to "Identify" (Universe inspector
    /// section), and when the flash started. Read by T2.4/T2.5 (rig
    /// runtime + stage overlay) via [`identify_active`] to paint that
    /// fixture white for [`IDENTIFY_DURATION`]; this module only owns the
    /// state, not the paint.
    pub identify: Option<(crate::rig::schema::RigFixtureId, std::time::Instant)>,
    /// Universes the operator has toggled to blackout from the Universe
    /// inspector section's "Blackout universe" button. T2.4's rig runtime
    /// reads this to zero a universe's frame before sending; purely
    /// session state, never serialised.
    pub universe_blackout: std::collections::HashSet<u16>,
    /// 007-T2.5 — "show rig pixels in Build" (View menu, spec §5.3: "the
    /// operator always sees where the LEDs are"). `true` by default so a
    /// project with a rig is legible without hunting for the toggle; the
    /// rig stage overlay paints fixtures dimmed 40% outside Rig mode / a
    /// fixture selection when this is set, and not at all when it isn't.
    /// The View-menu checkbox itself lands with the rest of that menu.
    pub show_rig_in_build: bool,

    // ── Stage nudge (007-T3.3) ─────────────────────────────────────────
    /// In-flight arrow-key nudge burst on the stage, for coalescing
    /// consecutive presses on the same warp corner / mask vertex into one
    /// undo step. See `ui::stage`'s `handle_corner_nudge`. `None` when no
    /// burst is pending.
    pub nudge_session: Option<crate::windows::scene_editor::NudgeSession>,

    // ── Mask graph (007-T3.2) ──────────────────────────────────────────
    /// Which `MaskGraph` node the Mask section's node list has selected —
    /// drives the feather slider / Invert / Delete row and which node's
    /// vertex handles the stage shows. Independent of `Selection`: a node
    /// row can be selected with no vertex picked (`Selection` stays
    /// `Selection::Layer`).
    pub selected_mask_node: Option<crate::project::schema::NodeId>,
    /// In-progress "draw a Subtract/Union polygon on the stage" session,
    /// started by the Mask section's `+ Subtract polygon` / `+ Union
    /// polygon` buttons. `None` when no draw is in flight; the stage's
    /// `mask_draw::MaskDrawOverlay` owns every click while it is `Some`.
    pub mask_draw: Option<crate::ui::stage::mask_draw::MaskDraw>,
}

impl Default for UiState {
    fn default() -> Self {
        Self {
            workspace: Workspace::default(),
            inspector_collapsed: false,
            browser_width: 240.0,
            inspector_width: 380.0,
            zoom: 1.0,
            pan: egui::Vec2::ZERO,
            selected_cue: None,
            next_cue: None,
            glossary_open: false,
            audio_bands_expanded: false,
            ab_compare: false,
            effect_detail_open: None,
            collapsed_sections: std::collections::HashSet::new(),
            last_inspector_selection: Selection::None,
            identify: None,
            universe_blackout: std::collections::HashSet::new(),
            show_rig_in_build: true,
            nudge_session: None,
            selected_mask_node: None,
            mask_draw: None,
        }
    }
}

impl UiState {
    /// Reset stage zoom + pan so the output frame fits the viewport (`⌘0`).
    pub fn fit_stage(&mut self) {
        self.zoom = 1.0;
        self.pan = egui::Vec2::ZERO;
    }

    /// Multiply the stage zoom, clamped to a range where the frame stays
    /// findable (`⌘=` / `⌘-`).
    pub fn zoom_stage(&mut self, factor: f32) {
        self.zoom = (self.zoom * factor).clamp(0.25, 8.0);
    }
}

/// How long an "Identify" flash stays active once armed.
#[allow(dead_code)] // read by the rig runtime / stage overlay (T2.4/T2.5)
pub const IDENTIFY_DURATION: std::time::Duration = std::time::Duration::from_secs(1);

/// The fixture currently mid-"Identify"-flash, if `state.identify` is set
/// and hasn't yet expired.
///
/// A pure function of `state` plus an explicit `now` (rather than reading
/// `Instant::now()` itself) so it's unit-testable without a wall-clock
/// dependency, and so the stage overlay (T2.5) and the rig runtime (T2.4)
/// agree on exactly the same instant within one frame.
#[allow(dead_code)] // read by the rig runtime / stage overlay (T2.4/T2.5)
pub fn identify_active(
    state: &UiState,
    now: std::time::Instant,
) -> Option<crate::rig::schema::RigFixtureId> {
    let (id, started) = state.identify?;
    (now.saturating_duration_since(started) < IDENTIFY_DURATION).then_some(id)
}

// ── Region size constraints (spec §3.2) ────────────────────────────────

pub const BROWSER_MIN_W: f32 = 200.0;
pub const BROWSER_MAX_W: f32 = 280.0;
pub const INSPECTOR_MIN_W: f32 = 340.0;
pub const INSPECTOR_MAX_W: f32 = 440.0;
/// Width of the collapsed inspector rail — wide enough for the expand
/// chevron and nothing else.
pub const INSPECTOR_RAIL_W: f32 = 36.0;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn default_ui_state_is_a_fitted_build_workspace() {
        let st = UiState::default();
        assert_eq!(st.workspace, Workspace::Build);
        assert!(
            !st.inspector_collapsed,
            "inspector is never closed by default"
        );
        assert_eq!(st.zoom, 1.0);
        assert_eq!(st.pan, egui::Vec2::ZERO);
        assert!(st.browser_width >= BROWSER_MIN_W && st.browser_width <= BROWSER_MAX_W);
        assert!(st.inspector_width >= INSPECTOR_MIN_W && st.inspector_width <= INSPECTOR_MAX_W);
    }

    #[test]
    fn zoom_is_clamped_and_fit_resets() {
        let mut st = UiState::default();
        for _ in 0..20 {
            st.zoom_stage(2.0);
        }
        assert_eq!(st.zoom, 8.0, "zoom clamps at 8×");
        for _ in 0..20 {
            st.zoom_stage(0.5);
        }
        assert_eq!(st.zoom, 0.25, "zoom clamps at 0.25×");
        st.pan = egui::vec2(120.0, -40.0);
        st.fit_stage();
        assert_eq!(st.zoom, 1.0);
        assert_eq!(st.pan, egui::Vec2::ZERO);
    }

    // ── identify_active (007-T2.6) ──────────────────────────────────────

    #[test]
    fn identify_active_none_by_default() {
        let st = UiState::default();
        assert_eq!(identify_active(&st, std::time::Instant::now()), None);
    }

    #[test]
    fn identify_active_true_immediately_after_arming() {
        let mut st = UiState::default();
        let id = crate::rig::schema::RigFixtureId(3);
        let now = std::time::Instant::now();
        st.identify = Some((id, now));
        assert_eq!(identify_active(&st, now), Some(id));
    }

    #[test]
    fn identify_active_expires_after_duration() {
        let mut st = UiState::default();
        let id = crate::rig::schema::RigFixtureId(3);
        let started = std::time::Instant::now();
        st.identify = Some((id, started));
        let later = started + IDENTIFY_DURATION + std::time::Duration::from_millis(1);
        assert_eq!(identify_active(&st, later), None);
    }

    #[test]
    fn identify_active_still_active_just_before_expiry() {
        let mut st = UiState::default();
        let id = crate::rig::schema::RigFixtureId(7);
        let started = std::time::Instant::now();
        st.identify = Some((id, started));
        let almost = started + IDENTIFY_DURATION - std::time::Duration::from_millis(1);
        assert_eq!(identify_active(&st, almost), Some(id));
    }
}
