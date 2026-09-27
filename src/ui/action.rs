//! 007-T0.5 — [`UiAction`]: the one channel from UI code back into `app.rs`.
//!
//! The UI never owns the event loop, the GPU, the undo stack or the window
//! handles, so anything that needs those is *requested*, not done. Two channels
//! exist and they are not interchangeable:
//!
//! * **`Mutation`** (via `SectionCx::push_mutation`) — a reversible change to
//!   the project. Goes through `UndoStack`. Use it for everything that the
//!   operator would expect `⌘Z` to take back.
//! * **`UiAction`** (via `SectionCx::act`, or the return value of the shell) —
//!   a session-scoped request: save, go live, open a window, fire a cue, change
//!   workspace. Never undoable.
//!
//! Adding a variant means adding a dispatch arm in `app.rs`'s
//! `match panel_action` — the match is exhaustive, so the compiler will find it
//! for you.
//!
//! Renamed from `ControlPanelAction`; `crate::windows::control_panel` re-exports
//! the old name so the pre-007 call sites in `output_panel.rs` keep compiling
//! while Wave 1 migrates them (`topbar.rs` — formerly `toolbar.rs` — already
//! uses `UiAction` directly).

use crate::ui::Workspace;

pub enum UiAction {
    None,
    /// Reload GPU layer runtime from `project.layers` paths.
    // No UI surface emits this today (layer adds route through
    // `controls.rs` / `layer_strip`), but `app.rs` still dispatches it;
    // 007-T1.2's browser re-emits it on add/remove.
    #[allow(dead_code)]
    RebuildLayers,
    /// Operator clicked "recall" on a scene slot. App routes through the same
    /// scheduling logic as the keyboard hotkey so crossfade
    /// (`Project::crossfade_duration_s`) is honored from the UI too.
    // Superseded by `EmitCommand(Command::SceneRecall)`, which the cue
    // strip uses; kept because `app.rs` still dispatches the variant.
    #[allow(dead_code)]
    SceneRecall(usize),
    /// 003-T3.4: toolbar Undo button clicked. App drains through `undo_stack.undo`.
    RequestUndo,
    /// 003-T3.4: toolbar Redo button clicked. App drains through `undo_stack.redo`.
    RequestRedo,
    /// 003-T3.23: show-day strip button clicked. App routes through
    /// `apply_command` so telemetry sees one canonical event regardless
    /// of whether the action came from the keyboard or this button.
    EmitCommand(crate::controls::Command),
    /// 003-T4.8: "Save" clicked. App writes the project to the current
    /// `project_file_path`, or falls back to a Save-as picker if no path is
    /// known yet.
    // 007-T1.1 removed the bar's own Save button — Save / Save as… are
    // native File-menu items now (`src/macos/menu.rs`), which dispatch
    // through `MenuAction`, not `UiAction`. `app.rs` still carries this
    // dispatch arm; kept as dead code until something re-emits it (or the
    // native menu is rerouted through this variant instead of its own).
    #[allow(dead_code)]
    RequestSave,
    /// 003-T4.8: "Save as…" clicked. App opens the rfd Save dialog via
    /// `Command::OpenSaveAsPicker`.
    #[allow(dead_code)] // see `RequestSave`
    RequestSaveAs,
    /// 003-T4.17: toolbar "Go live" button clicked while in `Editing`.
    /// App transitions `Editing → GoLive` and calls `set_fullscreen(true)` on
    /// the outputs named by the target.
    RequestEnterGoLive(crate::controls::GoLiveTarget),
    /// 003-T4.17: toolbar "Stop" button clicked while in `GoLive`.
    RequestExitGoLive,
    /// 003-T4.16a: toolbar "Preview" button clicked while preview is closed.
    RequestOpenPreview,
    /// 003-T4.16a: toolbar "Close preview" button clicked while preview is open.
    RequestClosePreview,
    /// 004-V31.8.2: thumbnail in the control-window header was clicked while
    /// the preview window is already open. App brings it to front.
    // 007-T1.1's top bar has no projector thumbnail (spec §3.2's bar doesn't
    // draw one); `topbar::thumbnail_size` is kept for the Perform space's
    // live thumbnail (spec §3.1, T4.1), which will want this too.
    #[allow(dead_code)]
    FocusPreview,
    /// P4.4.1 — operator clicked "New scene from template" in the toolbar.
    RequestEnterSceneWizard,
    /// P6.6.2 — operator changed the global BPM-quantize override in the
    /// transport HUD. `None` = fall back to per-cue settings.
    // 007-T1.1's transport group only carries `Project::quantize_bars`
    // (spec §3.2's `Q:[Off 1 2 4 8]`), not this session-level override — the
    // old toolbar's separate Live/Armed/override HUD didn't survive the
    // rebuild. Kept as dead code; a future task can reintroduce it (perform
    // bar / cue detail) if the override is still wanted.
    #[allow(dead_code)]
    SetGlobalQuantize(Option<crate::project::schema::BpmQuantize>),

    // ── 007 additions ──────────────────────────────────────────────────
    // Declared now so the Wave-1 surfaces that emit them (top bar, perform
    // bar, stage) have a target; `app.rs` already carries a dispatch arm for
    // each. `allow(dead_code)` until the emitting widget lands.
    /// 007-T4.1 — swap the window between the Build and Perform layouts.
    #[allow(dead_code)] // emitted by the top bar's `Perform ▶` button (T1.1 / T4.1)
    SetWorkspace(Workspace),
    /// 007-T1.6 — fire `UiState.next_cue` and advance the pointer (`Space` / GO).
    // Emitted by the perform bar's GO button and its in-panel `Space` check
    // (T1.5); `app.rs`'s dispatch arm drains through `EditingState::fire_next_cue`
    // (T1.6's quantize-aware scheduling path).
    FireNextCue,
    /// 007-T1.6 — arm a cue as "next" without firing it.
    // Emitted by the perform bar's ◀ / ▶ transport (T1.5) and the browser
    // Cues section (T1.6).
    SetNextCue(Option<usize>),
    /// 007-T1.4 — reset stage zoom/pan so the output frame fits the viewport (`⌘0`).
    #[allow(dead_code)] // emitted by the stage keymap (T1.4 / T1.10)
    FitStage,
    /// 007-T1.4 — multiply stage zoom by this factor (`⌘=` / `⌘-`, scroll).
    #[allow(dead_code)] // emitted by the stage keymap (T1.4 / T1.10)
    ZoomStage(f32),
    /// Output inspector's display picker: move output window `output` onto
    /// live monitor `monitor` (an index into `available_monitors()`, the same
    /// numbering as `--list-monitors` and `OutputTarget.fallback_index`).
    /// The project-side re-bind is a separate
    /// `Mutation::SetOutputTargetMonitor` the section pushes alongside; this
    /// action only touches the window, which a section cannot reach.
    MoveOutputToMonitor {
        output: usize,
        monitor: usize,
    },
    /// 009-T3.6 — "New pattern file…": write a commented template into the
    /// patterns folder and open it in the default editor (`open`). Touches
    /// the filesystem and spawns a process, so it is not a section's job.
    NewPatternFile,
    /// 009-T3.6 — open an existing user pattern file in the default editor.
    OpenPatternFile(std::path::PathBuf),
}
