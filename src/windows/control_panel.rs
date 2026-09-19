// egui 0.34 deprecated `SidePanel` / `TopBottomPanel` / `Panel::exact_width`
// in favour of `Panel::left/right/top/bottom` + `exact_size`. The migration
// is mechanical but ripples across every panel call site here; deferring it
// to its own commit so v0.4 work doesn't bundle UI-API churn.
#![allow(deprecated)]

//! egui control panel: effects per layer, layer order, warp corners, scenes, gamma.

use std::path::Path;

use egui::Ui;
use serde::Deserialize;

use crate::effects::{Effect, EffectNode};
use crate::modulators::Modulator;
use crate::project::command::{ModulatorField, Mutation};
use crate::project::schema::Project;
use crate::windows::anim;
use crate::windows::scene_editor::{self, SceneEditorState};
use crate::windows::theme;

/// 003-T1.18 — live-preview slider that emits a `Mutation` on
/// drag-stop instead of binding directly to a project field.
///
/// The slider operates on a per-widget staged copy of the value,
/// kept in egui's transient memory keyed by `id`. While the user
/// drags, only the staged copy moves; the project field stays at
/// `project_value`. On `drag_stopped()` (or a text-edit / scroll
/// commit), the helper returns `Some(new)` if the value changed —
/// the caller builds the corresponding `Mutation` and pushes it
/// through `UndoStack::push`. Returns `None` while still
/// interacting or when nothing changed.
///
/// `id` must be unique per slider on screen; pass a literal like
/// `"gamma"`. Egui derives the actual widget id from the parent
/// `Ui` plus this string.
pub(super) fn command_slider(
    ui: &mut Ui,
    id: &str,
    label: &str,
    project_value: f32,
    range: std::ops::RangeInclusive<f32>,
) -> Option<f32> {
    let staged_id = ui.id().with("rmap_command_slider").with(id);
    let staged: Option<f32> = ui.memory(|m| m.data.get_temp::<f32>(staged_id));
    let mut shown = staged.unwrap_or(project_value);
    let resp = ui.add(egui::Slider::new(&mut shown, range).text(label));

    if resp.drag_stopped() {
        ui.memory_mut(|m| m.data.remove::<f32>(staged_id));
        return ((shown - project_value).abs() > 1e-6).then_some(shown);
    }
    if resp.dragged() {
        ui.memory_mut(|m| m.data.insert_temp(staged_id, shown));
        return None;
    }
    if resp.changed() && (shown - project_value).abs() > 1e-6 {
        // Text-edit / scroll-wheel path: no drag start/stop, fire once.
        ui.memory_mut(|m| m.data.remove::<f32>(staged_id));
        return Some(shown);
    }
    None
}

/// 003-T1.18 — checkbox companion to [`command_slider`]. Boolean
/// toggles have no drag, so the helper just emits on `changed()`.
pub(super) fn command_checkbox(ui: &mut Ui, label: &str, project_value: bool) -> Option<bool> {
    let mut shown = project_value;
    let resp = ui.checkbox(&mut shown, label);
    if resp.changed() && shown != project_value {
        Some(shown)
    } else {
        None
    }
}

/// 003-T1.18 — `DragValue<u32>` companion. Same staging idea as
/// [`command_slider`]: the project value stays put while the user
/// drags, and we emit on commit. Returns `Some(new)` once the
/// edit finalises, `None` while interacting.
pub(super) fn command_dragvalue_u32(
    ui: &mut Ui,
    id: &str,
    project_value: u32,
    range: std::ops::RangeInclusive<u32>,
    prefix: &str,
) -> Option<u32> {
    let staged_id = ui.id().with("rmap_command_dragvalue_u32").with(id);
    let staged: Option<u32> = ui.memory(|m| m.data.get_temp::<u32>(staged_id));
    let mut shown = staged.unwrap_or(project_value);
    let resp = ui.add(egui::DragValue::new(&mut shown).range(range).prefix(prefix));

    if resp.drag_stopped() {
        ui.memory_mut(|m| m.data.remove::<u32>(staged_id));
        return (shown != project_value).then_some(shown);
    }
    if resp.dragged() {
        ui.memory_mut(|m| m.data.insert_temp(staged_id, shown));
        return None;
    }
    if resp.changed() && shown != project_value {
        ui.memory_mut(|m| m.data.remove::<u32>(staged_id));
        return Some(shown);
    }
    None
}

/// 003-T3.3 — `DragValue<f32>` companion. Same staged-memory pattern as
/// [`command_dragvalue_u32`] but for floating-point values. Returns
/// `Some(new)` once the edit finalises (tolerance 1e-6), `None` while
/// interacting or when the value did not change.
pub(super) fn command_dragvalue_f32(
    ui: &mut egui::Ui,
    id: &str,
    project_value: f32,
    range: std::ops::RangeInclusive<f32>,
    suffix: &str,
) -> Option<f32> {
    let staged_id = ui.id().with("rmap_command_dragvalue_f32").with(id);
    let staged: Option<f32> = ui.memory(|m| m.data.get_temp::<f32>(staged_id));
    let mut shown = staged.unwrap_or(project_value);
    let resp = ui.add(
        egui::DragValue::new(&mut shown)
            .range(range)
            .suffix(suffix)
            .speed(0.005),
    );

    if resp.drag_stopped() {
        ui.memory_mut(|m| m.data.remove::<f32>(staged_id));
        return ((shown - project_value).abs() > 1e-6).then_some(shown);
    }
    if resp.dragged() {
        ui.memory_mut(|m| m.data.insert_temp(staged_id, shown));
        return None;
    }
    if resp.changed() && (shown - project_value).abs() > 1e-6 {
        ui.memory_mut(|m| m.data.remove::<f32>(staged_id));
        return Some(shown);
    }
    None
}

/// Operator-facing presets for `Modulator::Bpm.divisor`. The underlying
/// field is `f32` (the period multiplier — see `Modulator::value`); we
/// expose a small enumerated set instead of a free-form text edit so
/// operators don't need to know that `divisor=0.5` means "double-time".
/// Stored as `(divisor, label)`; the label is what the operator sees in
/// the combo. Order is fastest → slowest to match how operators think
/// about beat subdivisions.
const BPM_DIVISOR_PRESETS: &[(f32, &str)] = &[
    (0.5, "1/2 (double-time)"),
    (1.0, "1 (every beat)"),
    (2.0, "2 (half-time)"),
    (4.0, "4 (quarter-time)"),
];

/// Pick the closest preset for an arbitrary stored `divisor`. Projects
/// authored by hand may carry off-preset values (e.g. `1.5`); we snap
/// the combo's selected-text display to the nearest known preset rather
/// than reject the value.
fn bpm_divisor_preset_label(divisor: f32) -> &'static str {
    BPM_DIVISOR_PRESETS
        .iter()
        .min_by(|a, b| {
            (a.0 - divisor)
                .abs()
                .partial_cmp(&(b.0 - divisor).abs())
                .unwrap_or(std::cmp::Ordering::Equal)
        })
        .map(|(_, label)| *label)
        .unwrap_or("1 (every beat)")
}

/// 003-T1.18 / PCleanup.bpm — command-style combo for `Modulator::Bpm.divisor`.
/// Returns `Some(new_divisor)` when the operator picks a different preset.
pub(super) fn bpm_divisor_combo(ui: &mut Ui, id: &str, project_value: f32) -> Option<f32> {
    let mut picked: Option<f32> = None;
    egui::ComboBox::from_id_salt(ui.id().with("rmap_bpm_divisor").with(id))
        .selected_text(bpm_divisor_preset_label(project_value))
        .show_ui(ui, |ui| {
            for &(div, label) in BPM_DIVISOR_PRESETS {
                let is_current = (div - project_value).abs() < 1e-6;
                if ui.selectable_label(is_current, label).clicked() && !is_current {
                    picked = Some(div);
                }
            }
        });
    ui.label("rate");
    picked
}

/// One named effect-chain bundle authored as JSON in `assets/presets/`.
///
/// Loaded once at startup via [`load_presets_from_disk`] and surfaced in
/// the Effects tab as an "Apply preset" combobox; the operator picks one
/// and the selected layer's `effects` are replaced wholesale (T-M7-08).
#[derive(Debug, Clone, Deserialize)]
pub struct Preset {
    pub name: String,
    pub effects: Vec<EffectNode>, // 004-T1.16
}

/// Discover presets by scanning `assets/presets/*.json` relative to the
/// current working directory. Robust to a missing directory and to
/// individual malformed files (logs a warning, skips). Sorted by name so
/// the dropdown ordering is stable across runs.
///
/// Path resolution is intentionally simple: `cargo run` from the repo
/// root finds the bundled presets, and a packaged macOS bundle ships
/// the `assets/` directory next to the binary. Operators can drop their
/// own JSON files into the directory; reload with the "Reload" button.
pub fn load_presets_from_disk() -> Vec<Preset> {
    let dir = Path::new("assets/presets");
    if !dir.exists() {
        return Vec::new();
    }
    let mut out = Vec::new();
    match std::fs::read_dir(dir) {
        Ok(entries) => {
            for entry in entries.flatten() {
                let path = entry.path();
                if path.extension().and_then(|e| e.to_str()) != Some("json") {
                    continue;
                }
                match std::fs::read_to_string(&path) {
                    Ok(text) => match serde_json::from_str::<Preset>(&text) {
                        Ok(p) => out.push(p),
                        Err(err) => tracing::warn!(
                            path = %path.display(),
                            ?err,
                            "preset parse failed; skipping",
                        ),
                    },
                    Err(err) => tracing::warn!(
                        path = %path.display(),
                        ?err,
                        "preset read failed; skipping",
                    ),
                }
            }
        }
        Err(err) => tracing::warn!(?err, "preset dir scan failed"),
    }
    out.sort_by(|a, b| a.name.cmp(&b.name));
    out
}

#[derive(Default)]
pub struct ControlPanelState {
    pub selected_layer: usize,
    /// 003-T1.18 — `Mutation`s emitted by `command_*` helpers during
    /// the current `show()` call. The app drains this after the
    /// frame and routes each entry through `EditingState.undo_stack`
    /// so every always-visible binding becomes Cmd-Z reversible.
    /// v2 builds carry no undo machinery; the field is gated.
    pub pending_mutations: Vec<Mutation>,
    /// P2.5.6 — `Toast`s to push into `EditingState.toast_queue` after
    /// the control panel frame. Drained by `app.rs` alongside
    /// `pending_mutations`.
    pub pending_toasts: Vec<crate::windows::toast::Toast>,
    /// P0.4.3 — `VideoControl` messages to dispatch to worker threads
    /// during this frame. Each entry is `(layer_idx, message)`. The app
    /// drains this alongside `pending_mutations` and routes each message
    /// to `state.layers[layer_idx].video_control` via `try_send`.
    pub pending_video_controls: Vec<(usize, crate::video_layer::VideoControl)>,
    /// Target path for **Save** in the Project file panel (`*.rmap.json`).
    pub project_save_path: String,
    pub project_save_message: String,
    /// Cached preset bundles loaded from `assets/presets/`. Populated lazily
    /// on first show; refreshed via the "Reload" button (T-M7-08).
    pub presets: Vec<Preset>,
    /// `true` once we've tried to load presets — keeps the empty case from
    /// re-scanning every frame.
    pub presets_loaded: bool,
    /// Selected preset index in the Effects-tab dropdown; reset on layer change.
    pub preset_picker_index: usize,
    /// 003-T3.1 + P1.UX: when true, the **Controls** window (renamed
    /// from "Advanced") opens as a floating egui window alongside the
    /// canvas. Toggled by the toolbar button.
    pub controls_open: bool,
    /// 003-T4.2 — per-session cache of egui `TextureHandle`s for scene
    /// thumbnails, keyed by a hash of the thumbnail pixel bytes. Rebuilt
    /// automatically when a scene is saved with a new thumbnail; stale
    /// entries (from deleted scenes) are evicted lazily across frames since
    /// the set is small (≤ 9 tiles in practice).
    pub thumbnail_cache: crate::windows::cue_strip::ThumbnailCache,
    /// 003-T5.12 — whether the in-app Glossary window is visible. Toggled
    /// by the "Glossary" button in the toolbar right section. The window
    /// renders all [`GlossaryTerm`] entries in a scrollable popup so the
    /// operator can scan the full vocabulary without hovering over each label.
    pub glossary_open: bool,
    /// P0.7.5 — whether the Output panel is rendered as a peer right-side
    /// `SidePanel` (alongside Advanced, not inside it). Toggled by the
    /// "Output" button in the toolbar; visible only when
    /// `output_targets.len() >= 1`. The minimum-viable "Output mode pill":
    /// the full Warp/Mask/Content cluster + canvas mode-tint border that
    /// the spec describes is M3 follow-on work that hasn't landed yet, so
    /// for v0.4 we ship a plain toolbar toggle that reaches the same
    /// `OutputPanel` content. Advanced's embedded OutputPanel header
    /// (P0.8.1) co-exists with this — the two paths reach identical UI.
    pub output_panel_open: bool,
    /// P2.8.1 — floating preset library browser modal.
    pub preset_browser: crate::windows::preset_browser::PresetBrowserWindow,
    /// P6.3.1 — which cue tile is selected for detail editing.
    /// `None` when no cue has been clicked this session. Clicking a tile
    /// (via `SceneRecall`) also sets this index so the detail panel
    /// becomes visible immediately.
    pub selected_cue: Option<usize>,
    /// P6.10.2 — whether the audio bands strip is expanded (80 px) or
    /// collapsed (36 px icon bar). Toggled by the chevron button. Session-only.
    pub audio_bands_expanded: bool,
    /// T1.9 — when true, the per-layer effect chain is skipped entirely
    /// (all nodes bypass). Session-only; not in project snapshot, not undoable.
    /// T1.29 adds the UI toggle; for now this defaults false and the render
    /// path reads it so the wiring is complete.
    pub ab_compare: bool,
    /// Master-detail selection: which effect row is currently open in the
    /// detail panel. `(layer_idx, effect_idx)`. Session-only, not undoable,
    /// not persisted — same lifecycle as `ab_compare`.
    pub effect_detail_open: Option<(usize, usize)>,
}

pub enum ControlPanelAction {
    None,
    /// Reload GPU layer runtime from `project.layers` paths.
    // No UI surface emits this today (layer adds route through
    // `advanced.rs` / `layer_strip`), but `app.rs` still dispatches it;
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
    /// 003-T4.8: toolbar "Save" button clicked. App writes the project to
    /// the current `project_file_path`, or falls back to a Save-as picker
    /// if no path is known yet.
    RequestSave,
    /// 003-T4.8: toolbar "Save as…" button clicked. App opens the rfd Save
    /// dialog via `Command::OpenSaveAsPicker`.
    RequestSaveAs,
    /// 003-T4.17: toolbar "Go live" button clicked while in `Editing`.
    /// App transitions `Editing → GoLive` and calls `set_fullscreen(true)` on
    /// the outputs named by the target. With a single output the toolbar
    /// always sends `Both` (its only output goes fullscreen); with two
    /// outputs the toolbar's split button picks either `Both` or `LeadOnly`.
    RequestEnterGoLive(crate::controls::GoLiveTarget),
    /// 003-T4.17: toolbar "Stop" button clicked while in `GoLive`.
    /// App transitions `GoLive → Editing` and calls `set_fullscreen(false)`.
    RequestExitGoLive,
    /// 003-T4.16a: toolbar "Preview" button clicked while preview is closed.
    /// App opens a `PreviewWindow` on the primary display.
    RequestOpenPreview,
    /// 003-T4.16a: toolbar "Close preview" button clicked while preview is open.
    /// App drops `EditingState::preview_window`.
    RequestClosePreview,
    /// 004-V31.8.2: thumbnail in the control-window header was clicked while
    /// the preview window is already open. App brings the preview window to
    /// front via `Window::focus_window()`.
    FocusPreview,
    /// P4.4.1 — operator clicked "New scene from template" in the toolbar.
    /// App transitions `Editing → SceneWizard` via `enter_scene_wizard`.
    RequestEnterSceneWizard,
    /// P6.6.2 — operator changed the global BPM-quantize override in the
    /// transport HUD. App writes directly to `EditingState.transport`.
    /// `None` = fall back to per-cue settings; `Some(q)` = override all cues.
    SetGlobalQuantize(Option<crate::project::schema::BpmQuantize>),
}

/// Per-frame inputs from the App into the control panel render. Bundled so the
/// signature doesn't grow every time we add another piece of state the panel
/// needs to read.
pub struct ControlPanelInputs {
    /// Live scene preview registered with egui as a native texture (T-M9-01).
    /// `None` when registration failed or the preview isn't available yet.
    pub scene_texture: Option<egui::TextureId>,
    /// Output framebuffer dimensions, used to compute the preview's aspect
    /// (T-M9-02). `(0, 0)` is treated as 16:9 fallback.
    pub output_size: (u32, u32),
    /// 003-T2.17: time elapsed since the editor began constructing, used
    /// by `show_scene_tab` to animate the "Connecting to projector…"
    /// dot pattern while `scene_texture` is `None`.
    pub session_age: std::time::Duration,
    /// 003-T3.4: `true` when `undo_stack` has entries — disables the Undo
    /// toolbar button when the stack is empty so the operator gets immediate
    /// visual feedback.
    pub can_undo: bool,
    /// 003-T3.4: `true` when `undo_stack` has redo entries — disables the
    /// Redo toolbar button when nothing has been undone yet.
    pub can_redo: bool,
    /// 003-T3.23: snapshot of the four output-state booleans the show-day
    /// strip reads. Populated from `state.output.state` at the call site in
    /// `app.rs` so the UI never borrows `EditingState` directly.
    pub output_state_snapshot: crate::windows::show_day_strip::OutputStateSnapshot,
    /// 003-T4.9: display name derived from `project_file_path` file stem, or
    /// `"Untitled show"` when no file path is set. Derived at the call site
    /// in `app.rs` so it doesn't need to be stored on `EditingState`.
    pub project_name: String,
    /// 003-T4.9: `true` when the project has unsaved mutations. The toolbar
    /// shows a "• " prefix on the project name when this is set (T4.10).
    pub dirty: bool,
    /// 003-T4.4 — active crossfade indicator for the cue strip.
    /// `Some((target_scene_idx, progress_0_to_1))` while a crossfade is
    /// in flight; `None` when no fade is active.
    pub crossfade_progress: Option<(usize, f32)>,
    /// 003-T4.17 — `true` when the app is in `AppState::GoLive`. The toolbar
    /// uses this to show "Stop" instead of "Go live" on the same button slot.
    pub is_go_live: bool,
    /// Number of output windows (1 = single projector; 2 = Lead + Follow).
    /// The toolbar uses this to decide whether to render the Go-live split
    /// button: a single output always goes live, two outputs offer
    /// `Both` / `Lead only`.
    pub output_count: usize,
    /// 003-T4.16a — `true` when `EditingState::preview_window` is `Some`.
    /// The toolbar uses this to toggle the Preview button label.
    pub has_preview: bool,
    /// 003-T4.11 — human-readable monitor names from
    /// `crate::monitors::list()` (macOS: `NSScreen::localizedName`; other
    /// platforms: winit's `MonitorHandle::name()` or a numeric fallback).
    /// Index `i` corresponds to `event_loop.available_monitors().nth(i)`.
    /// Used by the Advanced > Project section to show e.g.
    /// `"Output: BenQ TH685"` instead of the bare index.
    pub monitor_names: Vec<String>,
    /// V31.7.2 — live BPM telemetry from the clock: current BPM, last tap
    /// source, and last tap timestamp. Used by the toolbar BPM HUD badge.
    pub bpm_telemetry: crate::clock::BpmTelemetry,
    /// V31.7.3 — index of the cue currently armed-and-waiting for a
    /// quantize boundary, if any. `None` when no cue is pending or when
    /// quantize is off. The cue strip renders the pending tile with the
    /// same "armed" (accent-border) visual used for a crossfade target so
    /// the operator can see the pending-fire at a glance.
    pub pending_cue: Option<usize>,
    /// P1.6.1 — texture-upload queue's running drop count. Snapshotted
    /// at the call site from `state.texture_upload_queue.dropped_count()`
    /// so the diagnostics widget can aggregate it with the audio
    /// counter without holding a reference into `EditingState`. Closes
    /// P0.3.2's deferred wiring (the video worker is now a real producer).
    pub texture_upload_dropped: u64,
    /// P5.9.1 — `true` when the DMX lighting thread sent packets within the
    /// last ~2 s. Drives the DMX activity LED in the diagnostics strip.
    #[cfg(feature = "lighting")]
    pub dmx_active: bool,
    /// P5.9.2 — Art-Net packets sent per second by the lighting thread.
    /// Displayed as "DMX: N pkt/s" next to the activity LED.
    #[cfg(feature = "lighting")]
    pub dmx_packet_rate: u64,
    /// P6.4.1 — snapshot of the transport state for three-state tile rendering.
    /// `None` when transport is not yet initialised or in a non-Editing state.
    pub transport: Option<crate::transport::TransportState>,
}

/// Render the control panel. Mutates `project` in place.
pub fn show(
    ui: &mut Ui,
    project: &mut Project,
    st: &mut ControlPanelState,
    scene: &mut SceneEditorState,
    inputs: &ControlPanelInputs,
) -> ControlPanelAction {
    let mut action = ControlPanelAction::None;

    // 003-T3.1: Advanced side panel — collapsible right-edge container
    // for the legacy tab content during the canvas-merge transition.
    // Closed by default; T3.4's Advanced button + T3.11+ content
    // reorganisation populate the proper UI. For now, stack the
    // Effects/Layers/Mapping/Scenes editors so an operator can still
    // reach those controls while the proper inspector (T3.3) and
    // Advanced disclosure (T3.11) are in flight.

    // 003-T3.3 + P1.UX: selection-driven inspector. The Layer-selection
    // controls moved into the Controls window's "Selected layer"
    // section; this surface stays around for **edit-mode selections**
    // (warp corners + mask vertices), where the affordances are a
    // small read-out + a Reset button.
    //
    // P1.UX (second pass): re-mounted as a small floating
    // `egui::Window` instead of a right-edge `SidePanel`. When the
    // operator clicked a mask vertex the old SidePanel would appear
    // and squeeze the canvas left by 280 px on the next frame —
    // visually the image *jumped* during selection. A floating window
    // sits over the canvas without consuming layout width, so the
    // canvas stays still.
    {
        let inspector_visible = matches!(
            scene.selected,
            Some(crate::windows::scene_editor::Selection::WarpCorner { .. })
                | Some(crate::windows::scene_editor::Selection::MaskVertex { .. })
                | Some(crate::windows::scene_editor::Selection::SourceRect { .. })
        );
        if inspector_visible {
            let ctx = ui.ctx().clone();
            egui::Window::new(
                egui::RichText::new("Selection details").color(crate::windows::theme::ACCENT),
            )
            .id(egui::Id::new("rmap_inspector_window"))
            .resizable(true)
            .default_width(260.0)
            .default_height(160.0)
            .show(&ctx, |ui| {
                crate::windows::inspector::show(ui, project, st, scene);
            });
        }
    }

    // 003-T3.11 + P1.UX: structured **Controls** window (was the
    // "Advanced" SidePanel pre-P1.UX). Now floats over the canvas as
    // an egui Window (glossary-style) so it doesn't steal a fixed
    // right column from the scene preview when the operator wants
    // more canvas room. Toggled by the toolbar button.
    //
    // Why a Window instead of a SidePanel:
    //  • The panel grew to contain Master + Display output + every
    //    per-layer control + Project + OSC bindings + Diagnostics,
    //    so it's now the operator's primary work surface — not an
    //    occasional "advanced" disclosure.
    //  • Floating + resizable lets the operator size it to their
    //    workflow (tall + narrow for quick tweaks; short + wide for
    //    side-by-side with the canvas).
    //  • Window's built-in close button + drag-to-move match what
    //    the glossary already does, so the two floating surfaces
    //    feel consistent.
    if st.controls_open {
        let ctx = ui.ctx().clone();
        let mut still_open = true;
        egui::Window::new(egui::RichText::new("Controls").color(crate::windows::theme::ACCENT))
            .id(egui::Id::new("rmap_controls_window"))
            .open(&mut still_open)
            .resizable(true)
            .default_width(380.0)
            .default_height(640.0)
            .show(&ctx, |ui| {
                // Esc closes the window.
                if ui.input(|i| i.key_pressed(egui::Key::Escape)) {
                    st.controls_open = false;
                    return;
                }
                let act = crate::windows::controls::show(
                    ui,
                    project,
                    st,
                    scene,
                    &inputs.monitor_names,
                    inputs.texture_upload_dropped,
                    #[cfg(feature = "lighting")]
                    inputs.dmx_active,
                    #[cfg(feature = "lighting")]
                    inputs.dmx_packet_rate,
                );
                match act {
                    ControlPanelAction::None => {}
                    _ => action = act,
                }
            });
        // Window's close button writes `still_open = false`; mirror
        // that back into operator state. (We can't pass
        // `&mut st.controls_open` directly because the closure also
        // mutably borrows `st` via the inner `crate::windows::controls::show`
        // call.)
        if !still_open {
            st.controls_open = false;
        }
    }

    // P2.8.1 — Preset library browser modal. Rendered every frame (the
    // modal itself gates on `st.preset_browser.open`). The browser
    // pushes mutations / toasts into `st` via the shared state.
    {
        let ctx = ui.ctx().clone();
        // Split the borrow: extract what we need from st.preset_browser
        // before calling show, which mutably borrows st.
        // We use a temporary pattern: move preset_browser out, call show,
        // then put it back. This avoids a double-borrow.
        let mut browser = std::mem::take(&mut st.preset_browser);
        browser.show(&ctx, project, st);
        st.preset_browser = browser;
    }

    // P0.7.5 — Output panel as a peer right-side SidePanel. Opens when
    // the toolbar's "Output" toggle sets `st.output_panel_open`. Animated
    // width mirrors the Advanced panel so the open/close feel matches.
    // Mutual exclusion with Advanced's per-output sections is enforced
    // inside `advanced::show` (it checks `st.output_panel_open` and
    // skips the duplicate surfaces) — keeps egui Grid IDs unique.
    {
        const OUTPUT_PANEL_MAX_WIDTH: f32 = 360.0;
        let out_anim_id = ui.id().with("output_panel_open");
        let out_t =
            anim::animate_bool_to(ui, out_anim_id, st.output_panel_open, anim::TRANSITION_MS);
        let out_width = out_t * OUTPUT_PANEL_MAX_WIDTH;

        if out_width >= 1.0 {
            egui::SidePanel::right("rmap_output_panel")
                .resizable(false)
                .exact_width(out_width)
                .show_inside(ui, |ui| {
                    if ui.input(|i| i.key_pressed(egui::Key::Escape)) {
                        st.output_panel_open = false;
                        return;
                    }
                    ui.heading("Output");
                    ui.separator();
                    let act =
                        crate::windows::output_panel::show(ui, project, st, &inputs.monitor_names);
                    if !matches!(act, ControlPanelAction::None) {
                        action = act;
                    }
                });
        }
    }

    // 003-T3.2: layer thumbnail strip on the left edge. Rendered BEFORE
    // the CentralPanel so egui's panel layout claims the left edge first.
    egui::SidePanel::left("rmap_layer_strip")
        .resizable(false)
        // Width sized so the row's interior fits cleanly:
        //   136 px panel - ~10 px scrollbar - 6 px thumb-left inset
        //   - 64 px thumb - 4 px gap - 6 px controls-right inset
        //   ≈ 46 px for the controls column. The 6 px right inset
        //   gives the selection ring's 3 px Inside stroke clear space
        //   so the M / ▼ buttons stop overlapping it. Earlier bumps
        //   (88 → 108 → 120) under-corrected because they kept the
        //   original 2 px right inset which the stroke ate.
        .exact_width(136.0)
        .frame(
            egui::Frame::new()
                .fill(ui.style().visuals.panel_fill)
                .inner_margin(0.0)
                .outer_margin(0.0),
        )
        .show_inside(ui, |ui| {
            crate::windows::layer_strip::show(ui, project, st, scene);
        });

    // 003-T3.23–T3.25: show-day strip at the bottom of the canvas.
    // Claimed before the CentralPanel so the panel layout reserves
    // the bottom edge. Visible in both Editing and GoLive — both
    // AppState arms hit this code path (see app.rs:3593).
    //
    // NOTE: egui claims bottom panels from outermost (first declared) to
    // innermost (last declared). show_day_strip is declared FIRST so it
    // occupies the outermost bottom edge. cue_strip is declared SECOND so
    // it sits directly above show_day_strip, i.e. between it and the canvas.
    egui::TopBottomPanel::bottom("rmap_show_day_strip")
        .resizable(false)
        .show_inside(ui, |ui| {
            if let Some(cmd) =
                crate::windows::show_day_strip::show(ui, &inputs.output_state_snapshot)
            {
                action = ControlPanelAction::EmitCommand(cmd);
            }
        });

    // 004-V31.9.2: audio bands strip — 8 vertical FFT-magnitude bars visible
    // only when an audio source is active.  Declared after show_day_strip
    // (so it sits above show-day) and before cue_strip (so cue strip sits
    // above it), per roadmap.md §8 ideal layout.
    //
    // The TopBottomPanel is only claimed when is_audio_active() is true so
    // no vertical space is wasted when audio is inactive (choice A per spec).
    // P6.10.2 — collapsed (36px) or expanded (80px) audio bands strip.
    // The strip is visible when the audio feature is active and a provider
    // is installed. A chevron button toggles collapse/expand.
    #[cfg(feature = "audio")]
    if crate::modulators::audio::is_audio_active() {
        let panel_h: f32 = if st.audio_bands_expanded { 80.0 } else { 36.0 };
        egui::TopBottomPanel::bottom("rmap_audio_bands_strip")
            .resizable(false)
            .exact_size(panel_h)
            .show_inside(ui, |ui| {
                ui.horizontal(|ui| {
                    // Chevron toggle button.
                    let chevron = if st.audio_bands_expanded {
                        "▾"
                    } else {
                        "▸"
                    };
                    if ui
                        .small_button(chevron)
                        .on_hover_text(if st.audio_bands_expanded {
                            "Collapse audio bands"
                        } else {
                            "Expand audio bands"
                        })
                        .clicked()
                    {
                        st.audio_bands_expanded = !st.audio_bands_expanded;
                    }
                    if st.audio_bands_expanded {
                        if let Some(band_idx) = crate::windows::audio_bands_strip::show(ui) {
                            tracing::info!(
                                target: "rmap::ux",
                                event = "audio_band_drag_started",
                                band = band_idx,
                            );
                        }
                    } else {
                        // Collapsed: show just the "Audio" label.
                        ui.label(
                            egui::RichText::new("Audio ♫")
                                .small()
                                .color(crate::windows::theme::TEXT_SECONDARY),
                        );
                    }
                });
            });
    }

    // 003-T4.2–T4.5: cue strip — horizontal row of scene tiles above the
    // show-day strip. Declared after show_day_strip so egui places it
    // between show_day_strip and the canvas (inner panel).
    egui::TopBottomPanel::bottom("rmap_cue_strip")
        .resizable(false)
        .exact_size(crate::windows::cue_strip::STRIP_HEIGHT)
        .show_inside(ui, |ui| {
            if let Some(cmd) = crate::windows::cue_strip::show(
                ui,
                project,
                &mut st.thumbnail_cache,
                inputs.crossfade_progress,
                // V31.7.3: pending-quantize cue index for armed-tile visual.
                inputs.pending_cue,
                // P6.4.1: transport state for 3-state tile rendering.
                inputs.transport.as_ref(),
            ) {
                // P6.3.1 — clicking a cue tile also selects it for the
                // detail panel. The detail panel appears above the cue strip.
                if let crate::controls::Command::SceneRecall(idx) = cmd {
                    st.selected_cue = Some(idx);
                }
                action = ControlPanelAction::EmitCommand(cmd);
            }
        });

    // P6.3.1-P6.3.4 — Cue detail panel: timing spinners, fire mode, BPM quantize,
    // timecode trigger. Shown above the cue strip when a cue is selected.
    //
    // Sized for 8 rows of grid content (header + In/Hold/Out timing,
    // fire mode, BPM quantize, timecode trigger) plus the close-button
    // header. 110 px (the original value) cut everything below the Hold
    // time row off. Wrapped in `ScrollArea::vertical` as a belt-and-
    // braces so a tighter window that can't afford ~230 px still keeps
    // every field reachable.
    if let Some(cue_idx) = st.selected_cue {
        if let Some(cue) = project.cues.get(cue_idx).cloned() {
            let panel_height = 240.0_f32;
            egui::TopBottomPanel::bottom("rmap_cue_detail_panel")
                .resizable(true)
                .default_height(panel_height)
                .min_height(96.0)
                .show_inside(ui, |ui| {
                    egui::ScrollArea::vertical()
                        .auto_shrink([false, false])
                        .show(ui, |ui| {
                            show_cue_detail_panel(ui, project, st, cue_idx, &cue);
                        });
                });
        }
    }

    egui::CentralPanel::default().show_inside(ui, |ui| {
        // 003-T3.1: the canvas is always the central surface.
        // T3.4 will replace this hard-coded scene render with toolbar +
        // mode-aware drawing.
        {
            // 003-T3.4: real toolbar replacing the T3.1 temporary checkbox.
            if let Some(req) = crate::windows::toolbar::show(ui, project, st, scene, inputs) {
                action = req;
            }
            show_scene_tab(ui, project, st, scene, inputs);
        }
    });

    // 003-T5.12 — in-app Glossary window. Rendered here (using the egui
    // context, not `ui`) so it floats over the panel layout. Toggled by
    // the "Glossary" button added to the toolbar's right section.
    show_glossary_window(ui.ctx(), &mut st.glossary_open);

    action
}

// ---------------------------------------------------------------------------
// P6.3.1-P6.3.4 — Cue detail panel
// ---------------------------------------------------------------------------

/// P6.3.1-P6.3.4 — Cue detail panel: timing spinners (in-time, hold, out-time),
/// fire mode picker (Follow / GoOnTrigger), BPM-quantize selector, and
/// optional timecode trigger field.
///
/// Called when a cue tile is selected. Dispatches `SetCueTiming` mutations
/// through `st.pending_mutations` on drag-release (same pattern as
/// `command_dragvalue_f32` — no undo-stack flood during drag).
fn show_cue_detail_panel(
    ui: &mut egui::Ui,
    project: &Project,
    st: &mut ControlPanelState,
    cue_idx: usize,
    cue: &crate::project::schema::Cue,
) {
    use crate::project::command::CueTimingSnapshot;
    use crate::project::schema::{BpmQuantize, CueFireMode, TimecodePosition};
    use crate::windows::glossary::GlossaryTerm;

    ui.add_space(4.0);
    ui.horizontal(|ui| {
        ui.strong(format!("Cue {} — {}", cue_idx + 1, cue.name));
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            if ui.small_button("✕").clicked() {
                st.selected_cue = None;
            }
        });
    });
    ui.separator();

    egui::Grid::new(("rmap_cue_detail_grid", cue_idx))
        .num_columns(2)
        .spacing([8.0, 4.0])
        .show(ui, |ui| {
            // --- P6.3.1: In-time spinner ---
            crate::windows::glossary::glossary_label(ui, GlossaryTerm::InTime);
            if let Some(new_in_time) = command_dragvalue_f32(
                ui,
                &format!("cue_in_time_{cue_idx}"),
                cue.in_time_s,
                0.0..=60.0,
                " s",
            ) {
                let old = CueTimingSnapshot::from_cue(cue);
                let mut new_snap = old.clone();
                new_snap.in_time_s = new_in_time;
                st.pending_mutations
                    .push(project.set_cue_timing_mutation(cue_idx, new_snap));
            }
            ui.end_row();

            // --- P6.3.1: Hold-time spinner ---
            crate::windows::glossary::glossary_label(ui, GlossaryTerm::HoldTime);
            ui.horizontal(|ui| {
                // Checkbox for "∞" (indefinite hold = None).
                let mut infinite = cue.hold_time_s.is_none();
                if ui.checkbox(&mut infinite, "∞").changed() {
                    let old = CueTimingSnapshot::from_cue(cue);
                    let mut new_snap = old.clone();
                    new_snap.hold_time_s = if infinite { None } else { Some(0.0) };
                    st.pending_mutations
                        .push(project.set_cue_timing_mutation(cue_idx, new_snap));
                }
                if !infinite {
                    let hold_s = cue.hold_time_s.unwrap_or(0.0);
                    if let Some(new_hold) = command_dragvalue_f32(
                        ui,
                        &format!("cue_hold_{cue_idx}"),
                        hold_s,
                        0.0..=300.0,
                        " s",
                    ) {
                        let old = CueTimingSnapshot::from_cue(cue);
                        let mut new_snap = old.clone();
                        new_snap.hold_time_s = Some(new_hold);
                        st.pending_mutations
                            .push(project.set_cue_timing_mutation(cue_idx, new_snap));
                    }
                }
            });
            ui.end_row();

            // --- P6.3.1: Out-time spinner ---
            crate::windows::glossary::glossary_label(ui, GlossaryTerm::OutTime);
            if let Some(new_out_time) = command_dragvalue_f32(
                ui,
                &format!("cue_out_time_{cue_idx}"),
                cue.out_time_s,
                0.0..=60.0,
                " s",
            ) {
                let old = CueTimingSnapshot::from_cue(cue);
                let mut new_snap = old.clone();
                new_snap.out_time_s = new_out_time;
                st.pending_mutations
                    .push(project.set_cue_timing_mutation(cue_idx, new_snap));
            }
            ui.end_row();

            // --- P6.3.2: Fire mode picker ---
            crate::windows::glossary::glossary_label(ui, GlossaryTerm::FollowMode);
            ui.horizontal(|ui| {
                let mut fire_mode = cue.fire_mode;
                let changed = ui
                    .radio_value(&mut fire_mode, CueFireMode::GoOnTrigger, "Go-on-trigger")
                    .changed()
                    || ui
                        .radio_value(&mut fire_mode, CueFireMode::Follow, "Follow")
                        .changed();
                if changed {
                    let old = CueTimingSnapshot::from_cue(cue);
                    let mut new_snap = old.clone();
                    new_snap.fire_mode = fire_mode;
                    st.pending_mutations
                        .push(project.set_cue_timing_mutation(cue_idx, new_snap));
                }
            });
            ui.end_row();

            // --- P6.3.3: BPM quantize selector ---
            crate::windows::glossary::glossary_label(ui, GlossaryTerm::BpmQuantize);
            ui.horizontal(|ui| {
                let current_bars = match cue.bpm_quantize {
                    BpmQuantize::Off => 0u8,
                    BpmQuantize::Bars(n) => n,
                };
                let options: &[(u8, &str)] = &[
                    (0, "Off"),
                    (1, "1 bar"),
                    (2, "2 bars"),
                    (4, "4 bars"),
                    (8, "8 bars"),
                ];
                let mut selected = current_bars;
                let mut changed = false;
                for &(bars, label) in options {
                    changed |= ui.radio_value(&mut selected, bars, label).changed();
                }
                if changed {
                    let old = CueTimingSnapshot::from_cue(cue);
                    let mut new_snap = old.clone();
                    new_snap.bpm_quantize = if selected == 0 {
                        BpmQuantize::Off
                    } else {
                        BpmQuantize::Bars(selected)
                    };
                    st.pending_mutations
                        .push(project.set_cue_timing_mutation(cue_idx, new_snap));
                }
            });
            ui.end_row();

            // --- P6.3.4: Timecode trigger field ---
            crate::windows::glossary::glossary_label(ui, GlossaryTerm::TimecodePosition);
            ui.horizontal(|ui| {
                let mut enabled = cue.timecode_trigger.is_some();
                let pos = cue.timecode_trigger.unwrap_or(TimecodePosition {
                    hh: 0,
                    mm: 0,
                    ss: 0,
                    ff: 0,
                });
                if ui.checkbox(&mut enabled, "").changed() {
                    let old = CueTimingSnapshot::from_cue(cue);
                    let mut new_snap = old.clone();
                    new_snap.timecode_trigger = if enabled { Some(pos) } else { None };
                    st.pending_mutations
                        .push(project.set_cue_timing_mutation(cue_idx, new_snap));
                }
                ui.add_enabled_ui(enabled, |ui| {
                    // HH:MM:SS:FF spinners.
                    let mut hh = pos.hh;
                    let mut mm = pos.mm;
                    let mut ss = pos.ss;
                    let mut ff = pos.ff;
                    let hh_resp = ui.add(egui::DragValue::new(&mut hh).range(0..=23u8).suffix("h"));
                    let mm_resp = ui.add(egui::DragValue::new(&mut mm).range(0..=59u8).suffix("m"));
                    let ss_resp = ui.add(egui::DragValue::new(&mut ss).range(0..=59u8).suffix("s"));
                    let ff_resp = ui.add(egui::DragValue::new(&mut ff).range(0..=29u8).suffix("f"));
                    let any_stopped = hh_resp.drag_stopped()
                        || mm_resp.drag_stopped()
                        || ss_resp.drag_stopped()
                        || ff_resp.drag_stopped();
                    if any_stopped && enabled {
                        let new_pos = TimecodePosition { hh, mm, ss, ff };
                        let old = CueTimingSnapshot::from_cue(cue);
                        let mut new_snap = old.clone();
                        new_snap.timecode_trigger = Some(new_pos);
                        st.pending_mutations
                            .push(project.set_cue_timing_mutation(cue_idx, new_snap));
                    }
                });
            });
            ui.end_row();
        });
}

/// Show the live scene preview + handle direct-manipulation input
/// (T-M9-02 + T-M10-03). The preview is `warp_rt` registered as an egui
/// native texture; click-and-drag inside it selects + moves layers.
fn show_scene_tab(
    ui: &mut Ui,
    project: &mut Project,
    st: &mut ControlPanelState,
    scene: &mut SceneEditorState,
    inputs: &ControlPanelInputs,
) {
    // 003-T3.8 — per-mode instruction banner.
    scene_editor::mode_banner(ui, scene);
    // P1.UX: the "selected: layer N (id)" label was a second
    // conditional row above the canvas; appearing on selection
    // pushed the canvas down a line → operator reported a visible
    // canvas jump on every layer click. The layer is already
    // surfaced redundantly through:
    //   • the left rail (selected row gets the accent ring)
    //   • the colored layer outline on the canvas
    //   • the bold layer-id at the top of the Controls window's
    //     "Selected layer" section
    // — so removing this above-canvas row is a clean loss-of-noise.
    ui.add_space(4.0);
    let Some(tex_id) = inputs.scene_texture else {
        // 003-T2.17 — friendly transition copy with animated dots while
        // the output surface and scene-texture registration race the
        // first paint. The egui repaint cadence drives the dot count
        // off `session_age`, so the copy reads as breathing rather
        // than spinning. The 5 s escalation toast lives in app.rs
        // where the toast queue is owned (see `connecting_toast_emitted`).
        {
            let dots = match inputs.session_age.as_millis() / 400 % 4 {
                0 => "",
                1 => ".",
                2 => "..",
                _ => "...",
            };
            ui.label(format!("Connecting to projector{dots}"));
            ui.ctx().request_repaint();
        }
        return;
    };
    let (out_w, out_h) = inputs.output_size;
    let aspect = if out_w > 0 && out_h > 0 {
        out_w as f32 / out_h as f32
    } else {
        16.0 / 9.0
    };

    let avail = ui.available_size();
    let mut w = avail.x.max(160.0);
    let mut h = w / aspect;
    if h > avail.y.max(120.0) {
        h = avail.y.max(120.0);
        w = h * aspect;
    }
    // Sense click + drag + click for double-click detection.
    let (resp, painter) = ui.allocate_painter(
        egui::vec2(avail.x, h.max(120.0)),
        egui::Sense::click_and_drag(),
    );
    let outer = resp.rect;
    let inner = egui::Rect::from_center_size(outer.center(), egui::vec2(w, h));

    // 003-T3.9 — mode-aware cursor: only set while the pointer is inside
    // the scene preview rect so leaving the canvas restores the OS default.
    if resp.hovered() {
        ui.output_mut(|out| out.cursor_icon = scene_editor::cursor_for_mode(scene.mode));
    }

    // T-M11-03: double-click on a mask edge inserts a new vertex at the
    // click point, between the two endpoints. T-M11-04: shift-click on a
    // mask vertex deletes it (refused below 4 vertices to keep the SDF
    // baker happy — `<3` collapses the mask to "no mask").
    let pointer_now = ui.input(|i| i.pointer.hover_pos());
    if let Some(pos) = pointer_now {
        if resp.double_clicked() {
            if let Some((w_idx, after, point)) = scene_editor::hit_mask_edge(project, pos, inner) {
                let insert_at = project
                    .layers
                    .get(w_idx)
                    .map(|l| (after + 1).min(l.warp.mask_polygon.len()));
                if let Some(insert_at) = insert_at {
                    {
                        st.pending_mutations.push(
                            crate::project::command::Mutation::AddLayerMaskVertex {
                                layer_idx: w_idx,
                                position: insert_at,
                                point,
                            },
                        );
                        scene.selected = Some(scene_editor::Selection::MaskVertex {
                            warp: w_idx,
                            idx: insert_at,
                        });
                    }
                }
            }
        }
        if resp.clicked() && ui.input(|i| i.modifiers.shift) {
            if let Some((w_idx, v_idx)) = scene_editor::hit_mask_vertex(project, pos, inner) {
                let len = project.layers.get(w_idx).map(|l| l.warp.mask_polygon.len());
                if let Some(len) = len {
                    if len > 3 {
                        // ≥3 guard preserved on both code paths.
                        {
                            st.pending_mutations.push(
                                crate::project::command::Mutation::RemoveLayerMaskVertex {
                                    layer_idx: w_idx,
                                    idx: v_idx,
                                },
                            );
                            scene.selected = None;
                            scene.drag = None;
                        }
                    }
                }
            }
        }
    }
    painter.rect_filled(outer, egui::CornerRadius::ZERO, theme::BG_BACKGROUND);
    painter.image(
        tex_id,
        inner,
        egui::Rect::from_min_max(egui::pos2(0.0, 0.0), egui::pos2(1.0, 1.0)),
        egui::Color32::WHITE,
    );
    painter.rect_stroke(
        inner,
        egui::CornerRadius::ZERO,
        egui::Stroke::new(1.0, theme::BG_PANEL.linear_multiply(3.5)),
        egui::StrokeKind::Outside,
    );

    // 003-T2.16 + T2.12 — empty-state and active-drag hints. When the
    // project carries no layers the scene texture renders solid black,
    // so we overlay a pulsing dashed drop zone with the "drop a photo
    // or SVG" copy. When the OS reports a file dragged over the rmap
    // window (`hovered_files` non-empty) we paint the same overlay
    // even if layers are present — that way the operator gets visual
    // confirmation that the canvas is the drop target before they
    // release.
    //
    // The hint dismisses naturally the moment a layer is added or the
    // drag ends: the next frame finds the predicate false and skips
    // the overlay.
    {
        let hovered_files = ui.ctx().input(|i| !i.raw.hovered_files.is_empty());
        if project.layers.is_empty() || hovered_files {
            crate::windows::primitives::paint_drop_target(
                &painter,
                ui.ctx(),
                inner,
                "Drop a photo or SVG here to begin.",
            );
        }
    }

    // Per-layer colored outlines for every enabled layer (selected gets a
    // thicker stroke, same color). Painted before mask overlays so the
    // mask handles sit on top.
    scene_editor::paint_layer_outlines(project, scene, &painter, inner);
    scene_editor::paint_mask_overlays(project, scene, &painter, inner);
    // 003-T3.5 — paint the selected layer's warp grid only when the
    // operator is in Warp mode. Other layers' grids stay hidden so the
    // canvas tracks the operator's per-layer focus.
    if scene.mode == scene_editor::EditMode::Warp {
        let warp_layer = match scene.selected {
            Some(scene_editor::Selection::Layer(idx)) => Some(idx),
            Some(scene_editor::Selection::WarpCorner { warp, .. }) => Some(warp),
            _ => None,
        };
        if let Some(idx) = warp_layer {
            scene_editor::paint_warp_grid_overlay(project, idx, scene, &painter, inner);
        }
        // 003-T3.10 — show a faint magnetic-zone indicator while a
        // corner is being dragged near a framebuffer edge.
        scene_editor::paint_warp_snap_indicator(project, scene, &painter, inner);
    }

    // Route click + drag through the scene editor. Pointer pos is in
    // egui screen space; the editor converts to inner-rect-relative
    // normalized coords before mutating the project.
    let (pointer, modifiers, esc) = ui.input(|i| {
        (
            i.pointer.hover_pos(),
            i.modifiers,
            i.key_pressed(egui::Key::Escape),
        )
    });
    let emitted =
        scene_editor::handle_scene_input(&resp, project, scene, inner, pointer, modifiers);
    if let Some(m) = emitted {
        st.pending_mutations.push(m);
    }
    if esc {
        scene.selected = None;
        scene.drag = None;
    }

    // Sidebar properties for the selected layer (T-M10-05). Lives below the
    // preview canvas so it doesn't compete for horizontal space when the
    // window is narrow.
    if let Some(scene_editor::Selection::Layer(idx)) = scene.selected {
        if let Some(layer) = project.layers.get_mut(idx) {
            ui.add_space(6.0);
            let header = format!("Selected: {}", layer.id);
            egui::CollapsingHeader::new(header)
                .default_open(true)
                .show(ui, |ui| {
                    ui.label(
                        "Drag in the preview to move; Shift-drag to scale; Alt-drag to rotate; Esc to deselect.",
                    );
                    let (mut t, mut s, mut r) = scene_editor::effective_static_transform(layer);
                    let mut changed = false;
                    changed |= ui
                        .add(egui::Slider::new(&mut t[0], -1.0..=1.0).text("translate x"))
                        .changed();
                    changed |= ui
                        .add(egui::Slider::new(&mut t[1], -1.0..=1.0).text("translate y"))
                        .changed();
                    changed |= ui
                        .add(egui::Slider::new(&mut s[0], 0.05..=4.0).text("scale x"))
                        .changed();
                    changed |= ui
                        .add(egui::Slider::new(&mut s[1], 0.05..=4.0).text("scale y"))
                        .changed();
                    changed |= ui
                        .add(egui::Slider::new(&mut r, -180.0..=180.0).text("rotate (deg)"))
                        .changed();
                    if changed {
                        scene_editor::mutate_transform_effect(
                            layer,
                            |trans, rot, sx, sy| {
                                *trans = t;
                                *sx = Modulator::Static(s[0]);
                                *sy = Modulator::Static(s[1]);
                                *rot = Modulator::Static(r);
                            },
                        );
                    }
                    ui.add(
                        egui::Slider::new(&mut layer.opacity, 0.0..=1.0).text("opacity"),
                    );
                });
        }
    }
}

// 003-T3.6: show_mapping_tab deleted. Mapping content has fully migrated to
// Advanced > Selected layer > Mapping (T3.15). Zone templates + corner-pin
// direct manipulation are reachable via the canvas (T3.5). The
// checker-pattern 480×270 placeholder canvas is gone.

pub(super) fn effect_label(e: &Effect) -> &'static str {
    match e {
        Effect::Color { .. } => "Color",
        Effect::Tint { .. } => "Tint",
        Effect::Blur { .. } => "Blur",
        Effect::Transform { .. } => "Transform",
        Effect::External { .. } => "External",
        // PCleanup.1.3 — per-layer treatment dispatch.
        Effect::Treatment { .. } => "Treatment",
        // PCleanup.1.4 — feedback / trails.
        Effect::Feedback { .. } => "Feedback",
        // 005-T2.2 — light trail comet.
        Effect::LightTrail { .. } => "Light trail",
    }
}

/// 003-T1.21 — staged change emitted from `show_effect` when a non-modulator
/// slider commits. The caller composes this with the pre-edit effects snapshot
/// to build a `Mutation::SetLayerEffects`.
///
/// `Copy` was dropped in 003-T1.22 when `ModulatorSwitch` was added (Modulator
/// is not Copy). Existing move semantics are unaffected — push/destructure uses moves.
#[derive(Debug, Clone)]
pub(crate) enum EffectChange {
    /// `Effect::Transform.translate[0]` set to `new`.
    TransformTranslateX(f32),
    /// `Effect::Transform.translate[1]` set to `new`.
    TransformTranslateY(f32),
    /// 003-T1.22 — picker chose a different `Modulator` variant.
    /// 003-T1.23 — also emitted when a parameter slider (period_s, amp,
    /// phase, offset, band, …) commits a value within the current variant.
    /// In both cases, carries the complete new `Modulator` to install; the
    /// caller reads `old` from the project at emit time and pushes a
    /// `Mutation::SetModulator`.
    ModulatorSwitch {
        effect_idx: usize,
        field: ModulatorField,
        new: crate::modulators::Modulator,
    },
}

pub(super) fn show_effect(
    ui: &mut Ui,
    idx: usize,
    effect: &mut Effect,
    inside_advanced: bool,
    // P0.2.5: layer index, needed to construct `LearnTarget` for the
    // MIDI-learn context menu inside `modulator_slider`.
    layer_idx: usize,
) -> Option<EffectChange> {
    #[allow(unused_mut)]
    let mut change: Option<EffectChange> = None;
    match effect {
        Effect::Color {
            hue,
            saturation,
            brightness,
            contrast,
        } => {
            change = change.or(modulator_slider(
                ui,
                (idx, "hue"),
                "hue (deg)",
                hue,
                -180.0..=180.0,
                ModulatorField::ColorHue,
                idx,
                layer_idx,
            ));
            change = change.or(modulator_slider(
                ui,
                (idx, "sat"),
                "saturation",
                saturation,
                0.0..=2.0,
                ModulatorField::ColorSaturation,
                idx,
                layer_idx,
            ));
            change = change.or(modulator_slider(
                ui,
                (idx, "bri"),
                "brightness",
                brightness,
                -1.0..=1.0,
                ModulatorField::ColorBrightness,
                idx,
                layer_idx,
            ));
            change = change.or(modulator_slider(
                ui,
                (idx, "con"),
                "contrast",
                contrast,
                0.0..=2.0,
                ModulatorField::ColorContrast,
                idx,
                layer_idx,
            ));
        }
        Effect::Tint { .. } => {
            ui.label("(Tint not yet implemented; see Effect::Tint stub)");
        }
        Effect::Blur { radius_px } => {
            change = change.or(modulator_slider(
                ui,
                (idx, "blur"),
                "radius (px)",
                radius_px,
                0.0..=32.0,
                ModulatorField::BlurRadius,
                idx,
                layer_idx,
            ));
        }
        Effect::Transform {
            translate,
            rotate_deg,
            scale_x,
            scale_y,
        } => {
            if let Some(new) = command_slider(
                ui,
                &format!("effect_{idx}_tx"),
                "tx",
                translate[0],
                -1.0..=1.0,
            ) {
                change = Some(EffectChange::TransformTranslateX(new));
            }
            if let Some(new) = command_slider(
                ui,
                &format!("effect_{idx}_ty"),
                "ty",
                translate[1],
                -1.0..=1.0,
            ) {
                change = change.or(Some(EffectChange::TransformTranslateY(new)));
            }
            change = change.or(modulator_slider(
                ui,
                (idx, "rot"),
                "rotate (deg)",
                rotate_deg,
                -180.0..=180.0,
                ModulatorField::TransformRotateDeg,
                idx,
                layer_idx,
            ));
            change = change.or(modulator_slider(
                ui,
                (idx, "scx"),
                "scale x",
                scale_x,
                0.1..=3.0,
                ModulatorField::TransformScaleX,
                idx,
                layer_idx,
            ));
            change = change.or(modulator_slider(
                ui,
                (idx, "scy"),
                "scale y",
                scale_y,
                0.1..=3.0,
                ModulatorField::TransformScaleY,
                idx,
                layer_idx,
            ));
        }
        Effect::External { id, params } => {
            // P2.7.3: when no external passes are registered (id is empty —
            // freshly added via the menu) show the operator-facing placeholder.
            // For projects already carrying a configured External effect (non-
            // empty id) fall through to the id/JSON display so the operator can
            // see what is wired. A future refactor that threads ExternalRegistry
            // into this call site can gate on `registry.is_empty()` instead of
            // `id.is_empty()` for a finer-grained "no matching pass" note.
            if id.is_empty() {
                ui.label(
                    "No external passes registered \u{2014} connect a plugin to populate this entry.",
                );
            } else {
                // T3.17: raw JSON only inside Advanced. `show_effect` is
                // only called from `advanced::show_effect_chain`, so
                // `inside_advanced` is always true today. The flag guards a
                // future surface that might call `show_effect` outside Advanced.
                ui.label(format!("id: {id}"));
                if inside_advanced {
                    ui.label("params (JSON, edited via project file):");
                    ui.label(
                        serde_json::to_string_pretty(params)
                            .unwrap_or_else(|_| "<unprintable>".into()),
                    );
                } else {
                    ui.label("This effect is configured in the project file.");
                }
            }
        }
        Effect::Feedback { decay, offset } => {
            // PCleanup.1.4 — feedback / trails. `decay` is the
            // Modulator-driven mix factor; `offset` is a static UV-space
            // [f32; 2]. Modulator slider for decay; plain DragValue for
            // each offset axis.
            {
                change = change.or(modulator_slider(
                    ui,
                    (idx, "decay"),
                    "decay (0=no trail, 1=hold)",
                    decay,
                    0.0..=1.0,
                    ModulatorField::FeedbackDecay,
                    idx,
                    layer_idx,
                ));
            }
            ui.horizontal(|row| {
                row.label("offset");
                row.add(
                    egui::DragValue::new(&mut offset[0])
                        .speed(0.001)
                        .range(-1.0..=1.0)
                        .prefix("x: "),
                );
                row.add(
                    egui::DragValue::new(&mut offset[1])
                        .speed(0.001)
                        .range(-1.0..=1.0)
                        .prefix("y: "),
                );
            });
        }
        // 005-T2.2 — placeholder; full widget set lands in T4.1.
        Effect::LightTrail { .. } => {
            ui.label("Light trail (params UI: T4.1)");
        }
        Effect::Treatment { id, params, .. } => {
            // PCleanup.1.3 — per-layer treatment dispatch. Inline editor
            // is read-only in this first cut; PCleanup.1.3.2 will add the
            // treatment-picker dropdown + per-param sliders sourced from
            // `treatments::param_descriptors(id)`. Until that lands, the
            // operator authors the effect by JSON-editing the project
            // file (same workflow as `Effect::External`).
            if id.is_empty() {
                ui.label(
                    "Treatment id not set \u{2014} pick a preset from \
                     `treatments::registry()` in the project file.",
                );
            } else {
                ui.label(format!("id: {id}"));
                if inside_advanced {
                    if params.is_empty() {
                        ui.label("params: (defaults from descriptor)");
                    } else {
                        ui.label("params (key \u{2192} value):");
                        // Stable display order (sort by key) so the operator
                        // sees a consistent UI between frames.
                        let mut keys: Vec<&String> = params.keys().collect();
                        keys.sort();
                        for k in keys {
                            if let Some(v) = params.get(k) {
                                ui.label(format!("  {k} = {v}"));
                            }
                        }
                    }
                } else {
                    ui.label(
                        "This treatment is configured in the project file \
                         (slider UI coming in PCleanup.1.3.2).",
                    );
                }
            }
        }
    }
    change
}

/// Construct a fresh `Modulator` payload for a newly-picked
/// [`BindingSource`], using `range`-aware defaults so the new
/// modulator's amplitude / offset don't snap the parameter to an
/// out-of-range value.
///
/// P0.2.3b/c migration recipe — every existing inline modulator
/// picker switches to this helper. Defaults match the hand-rolled
/// values for Static / Sine; the new variants (Triangle / Noise /
/// Bpm / Audio / OscBound / MidiBound) follow the same `span * 0.5`
/// amp + midpoint-offset pattern.
pub(crate) fn modulator_for_source(
    source: crate::windows::components::binding_picker::BindingSource,
    range: &std::ops::RangeInclusive<f32>,
) -> Modulator {
    use crate::windows::components::binding_picker::BindingSource;
    let span = range.end() - range.start();
    let mid = (range.start() + range.end()) * 0.5;
    match source {
        BindingSource::Fixed => Modulator::Static(*range.start()),
        BindingSource::Sine => Modulator::Sine {
            period_s: 1.0,
            amp: span * 0.5,
            phase: 0.0,
            offset: mid,
        },
        BindingSource::Triangle => Modulator::Triangle {
            period_s: 1.0,
            amp: span * 0.5,
            offset: mid,
        },
        BindingSource::Noise => Modulator::Noise {
            period_s: 1.0,
            amp: span * 0.5,
            offset: mid,
        },
        BindingSource::Bpm => Modulator::Bpm {
            divisor: 1.0,
            amp: span * 0.5,
            offset: mid,
        },
        BindingSource::Audio => Modulator::Audio {
            band: 0,
            smoothing: 0.0,
            amp: span,
            offset: *range.start(),
        },
        BindingSource::Osc => Modulator::OscBound {
            addr: "/rmap/param".to_string(),
            scale: span,
            offset: *range.start(),
        },
        BindingSource::Midi => Modulator::MidiBound {
            cc: 21,
            channel: 0,
            scale: span,
            offset: *range.start(),
        },
    }
}

/// Inner body of `modulator_slider`. Returns
/// `Some(EffectChange::ModulatorSwitch { .. })` on a variant switch.
// P0.2.5 added `layer_idx` for the MIDI-learn context menu; clippy counts 8.
#[allow(clippy::too_many_arguments)]
pub(crate) fn modulator_slider(
    ui: &mut Ui,
    salt: (usize, &'static str),
    label: &str,
    m: &mut Modulator,
    range: std::ops::RangeInclusive<f32>,
    field: ModulatorField,
    effect_idx: usize,
    layer_idx: usize,
) -> Option<EffectChange> {
    use crate::windows::components::binding_picker::{BindingSource, binding_picker};

    let mut change: Option<EffectChange> = None;

    // P0.2.5: build the learn target for this row; used for the context menu
    // and the armed-state pulse.
    let learn_target = crate::controls::midi_learn::LearnTarget {
        layer_idx,
        effect_idx,
        field,
    };

    ui.horizontal(|ui| {
        // P0.2.5: label response carries the right-click context menu for
        // "Learn next MIDI CC". The menu arms the global learn state; any
        // subsequent CC in the MIDI callback fires `MidiLearnCapture`.
        let label_resp = ui.label(label);
        label_resp.context_menu(|ui| {
            if ui.button("Learn next MIDI CC").clicked() {
                // Pre-compute the range-derived scale/offset so the captured
                // `MidiBound` sweeps the full parameter range — same shape
                // `modulator_for_source(BindingSource::Midi, &range)` produces.
                let scale = range.end() - range.start();
                let offset = *range.start();
                crate::controls::midi_learn::arm(learn_target, scale, offset);
                ui.close_menu();
            }
        });

        // P0.2.5: pulsing accent dot while this row is the armed learn target.
        // We modulate alpha via a sine of the current egui time, giving a smooth
        // 2 Hz pulse with no external animation state. `request_repaint_after`
        // drives continuous redraws at ~50 ms intervals while armed.
        if crate::controls::midi_learn::is_armed_for(learn_target) {
            ui.ctx()
                .request_repaint_after(std::time::Duration::from_millis(50));
            let t = ui.input(|i| i.time);
            let alpha = ((t * std::f64::consts::TAU).sin() * 0.5 + 0.5) as f32;
            let warm =
                egui::Color32::from_rgba_unmultiplied(0xd0, 0xa0, 0x40, (alpha * 255.0) as u8);
            ui.colored_label(warm, "●");
        }

        // P0.2.3b/c — replace the bespoke ComboBox + Static/Sine arms
        // with the shared `BindingPicker`. Operators can now switch
        // to any of the 8 sources (was: only Static / Sine were
        // selectable, even though every variant resolved at runtime).
        let current = BindingSource::from_modulator(m);
        if let Some(new_source) = binding_picker(ui, salt, current) {
            change = Some(EffectChange::ModulatorSwitch {
                effect_idx,
                field,
                new: modulator_for_source(new_source, &range),
            });
        }
    });
    // 003-T1.23: if the picker emitted a variant switch this frame, still
    // render the parameter widgets for the *current* modulator so the UI
    // doesn't go blank, but suppress any param emission (picker wins).
    // If no picker change, wire param commits to EffectChange::ModulatorSwitch.
    if change.is_none() {
        if let Some(new) = modulator_slider_params(ui, salt, m, range.clone()) {
            change = Some(EffectChange::ModulatorSwitch {
                effect_idx,
                field,
                new,
            });
        }
    } else {
        let _ = modulator_slider_params(ui, salt, m, range);
    }
    change
}

/// Parameter sliders for the currently-active `Modulator` variant.
///
/// Reads `m` read-only, uses the `command_slider` /
/// `command_dragvalue_u32` helpers, and returns `Some(new_modulator)`
/// when a slider commits a value.  The caller (`modulator_slider`) wraps
/// that into `EffectChange::ModulatorSwitch`.
///
/// `salt` is forwarded to the widget id so that each parameter slider has
/// a globally-unique id even when the same variant appears on multiple
/// effects or layers.
fn modulator_slider_params(
    ui: &mut Ui,
    salt: (usize, &'static str),
    m: &mut Modulator,
    range: std::ops::RangeInclusive<f32>,
) -> Option<Modulator> {
    let mut new_modulator: Option<Modulator> = None;
    match m {
        Modulator::Static(v) => {
            let id = format!("mod_{}_{}_static", salt.0, salt.1);
            if let Some(new) = command_slider(ui, &id, "value", *v, range.clone()) {
                new_modulator = Some(Modulator::Static(new));
            }
        }
        Modulator::Sine {
            period_s,
            amp,
            phase,
            offset,
        } => {
            let span = range.end() - range.start();
            let cur_period_s = *period_s;
            let cur_amp = *amp;
            let cur_phase = *phase;
            let cur_offset = *offset;
            let id_period = format!("mod_{}_{}_period", salt.0, salt.1);
            let id_amp = format!("mod_{}_{}_amp", salt.0, salt.1);
            let id_phase = format!("mod_{}_{}_phase", salt.0, salt.1);
            let id_offset = format!("mod_{}_{}_offset", salt.0, salt.1);
            if let Some(new) =
                command_slider(ui, &id_period, "period (s)", cur_period_s, 0.05..=10.0)
            {
                new_modulator = Some(Modulator::Sine {
                    period_s: new,
                    amp: cur_amp,
                    phase: cur_phase,
                    offset: cur_offset,
                });
            }
            if let Some(new) = command_slider(ui, &id_amp, "amp", cur_amp, 0.0..=span) {
                new_modulator = new_modulator.or(Some(Modulator::Sine {
                    period_s: cur_period_s,
                    amp: new,
                    phase: cur_phase,
                    offset: cur_offset,
                }));
            }
            if let Some(new) = command_slider(
                ui,
                &id_phase,
                "phase",
                cur_phase,
                0.0..=std::f32::consts::TAU,
            ) {
                new_modulator = new_modulator.or(Some(Modulator::Sine {
                    period_s: cur_period_s,
                    amp: cur_amp,
                    phase: new,
                    offset: cur_offset,
                }));
            }
            if let Some(new) = command_slider(ui, &id_offset, "offset", cur_offset, range.clone()) {
                new_modulator = new_modulator.or(Some(Modulator::Sine {
                    period_s: cur_period_s,
                    amp: cur_amp,
                    phase: cur_phase,
                    offset: new,
                }));
            }
        }
        Modulator::Bpm {
            divisor,
            amp,
            offset,
        } => {
            let span = range.end() - range.start();
            let cur_divisor = *divisor;
            let cur_amp = *amp;
            let cur_offset = *offset;
            let id_div = format!("mod_{}_{}_divisor", salt.0, salt.1);
            let id_amp = format!("mod_{}_{}_amp", salt.0, salt.1);
            let id_offset = format!("mod_{}_{}_offset", salt.0, salt.1);
            if let Some(new) = bpm_divisor_combo(ui, &id_div, cur_divisor) {
                new_modulator = Some(Modulator::Bpm {
                    divisor: new,
                    amp: cur_amp,
                    offset: cur_offset,
                });
            }
            if let Some(new) = command_slider(ui, &id_amp, "amp", cur_amp, 0.0..=span) {
                new_modulator = new_modulator.or(Some(Modulator::Bpm {
                    divisor: cur_divisor,
                    amp: new,
                    offset: cur_offset,
                }));
            }
            if let Some(new) = command_slider(ui, &id_offset, "offset", cur_offset, range.clone()) {
                new_modulator = new_modulator.or(Some(Modulator::Bpm {
                    divisor: cur_divisor,
                    amp: cur_amp,
                    offset: new,
                }));
            }
        }
        Modulator::Triangle { .. } | Modulator::Noise { .. } => {
            ui.label("(this modulator variant has no UI in v1)");
        }
        Modulator::OscBound { addr, .. } => {
            // P0.2.1 — minimal placeholder UI. The full BindingPicker
            // surface (text edit for address, scale / offset sliders,
            // live value pill) lands in P0.2.3a. For now show the bound
            // address read-only so projects load without crashing.
            ui.label(format!("OSC: {addr}"));
        }
        Modulator::MidiBound { cc, channel, .. } => {
            // P0.2.2 — minimal placeholder UI. Full picker + learn
            // workflow lands in P0.2.3a / P0.2.5.
            ui.label(format!("MIDI CC {cc} / Ch {}", *channel + 1));
        }
        Modulator::Audio {
            band,
            smoothing,
            amp,
            offset,
        } => {
            let span = range.end() - range.start();
            let cur_band = *band;
            let cur_smoothing = *smoothing;
            let cur_amp = *amp;
            let cur_offset = *offset;
            let id_band = format!("mod_{}_{}_band", salt.0, salt.1);
            let id_amp = format!("mod_{}_{}_amp", salt.0, salt.1);
            let id_offset = format!("mod_{}_{}_offset", salt.0, salt.1);
            if let Some(new) =
                command_dragvalue_u32(ui, &id_band, cur_band as u32, 0u32..=7u32, "band ")
            {
                let band_u8 = new.min(u8::MAX as u32) as u8;
                new_modulator = Some(Modulator::Audio {
                    band: band_u8,
                    smoothing: cur_smoothing,
                    amp: cur_amp,
                    offset: cur_offset,
                });
            }
            if let Some(new) = command_slider(ui, &id_amp, "amp", cur_amp, 0.0..=span) {
                new_modulator = new_modulator.or(Some(Modulator::Audio {
                    band: cur_band,
                    smoothing: cur_smoothing,
                    amp: new,
                    offset: cur_offset,
                }));
            }
            if let Some(new) = command_slider(ui, &id_offset, "offset", cur_offset, range.clone()) {
                new_modulator = new_modulator.or(Some(Modulator::Audio {
                    band: cur_band,
                    smoothing: cur_smoothing,
                    amp: cur_amp,
                    offset: new,
                }));
            }
            ui.label("(audio: requires --features audio at build; reads live FFT bands)");
        }
    }
    ui.add_space(2.0);
    new_modulator
}

// ---------------------------------------------------------------------------
// 003-T5.12 — in-app Glossary window
// ---------------------------------------------------------------------------

/// Render a floating egui `Window` listing every [`GlossaryTerm`] with its
/// headline and body text. Toggled by `open`; the window's own close button
/// also clears the flag so the operator has two ways to dismiss it.
fn show_glossary_window(ctx: &egui::Context, open: &mut bool) {
    use crate::windows::glossary::{all_terms, entry};

    egui::Window::new("Glossary")
        .open(open)
        .resizable(true)
        .default_width(420.0)
        .default_height(500.0)
        .show(ctx, |ui| {
            ui.label(
                "Every term used in rmap, with a short explanation. \
                 Hover the ? next to a label in the Advanced panel for context-sensitive help.",
            );
            ui.separator();
            egui::ScrollArea::vertical().show(ui, |ui| {
                for &term in all_terms() {
                    let e = entry(term);
                    ui.strong(e.headline);
                    ui.label(e.body);
                    ui.add_space(8.0);
                }
            });
        });
}

// ---------------------------------------------------------------------------
// 003-T5.12 — help URL
// ---------------------------------------------------------------------------

/// The canonical URL for rmap's built-in help. Opens in the default browser
/// via `open_help_url()`. Kept as a constant so both the "?" button and any
/// future deep-link code share a single definition.
///
/// No repository URL is set in `Cargo.toml`; this placeholder points to the
/// docs.rs page. Update when the canonical public URL is established.
///
/// TODO: replace with the GitHub README URL when the repository is public.
pub const HELP_URL: &str = "https://docs.rs/rmap";

/// Open `HELP_URL` in the user's default browser (macOS `open` command).
/// Returns `Ok(())` immediately — the browser opens asynchronously. Logs a
/// warning (does not panic) if the `open` subprocess cannot be spawned.
pub fn open_help_url() {
    match std::process::Command::new("open").arg(HELP_URL).spawn() {
        Ok(_) => {
            tracing::info!(url = HELP_URL, "opened help URL in browser");
        }
        Err(e) => {
            tracing::warn!(?e, url = HELP_URL, "failed to spawn 'open' for help URL");
        }
    }
}

// ---------------------------------------------------------------------------
// 003-T5.12 unit tests
// ---------------------------------------------------------------------------
#[cfg(test)]
mod help_tests {
    use super::HELP_URL;
    use crate::windows::glossary::{all_terms, entry};

    /// T5.12 — the help URL is non-empty and starts with https://.
    #[test]
    fn help_url_is_non_empty_https() {
        assert!(!HELP_URL.is_empty(), "HELP_URL must not be empty");
        assert!(
            HELP_URL.starts_with("https://"),
            "HELP_URL should be an HTTPS URL, got: {HELP_URL:?}"
        );
    }

    /// T5.12 — the Glossary window can iterate every GlossaryTerm and produce
    /// a non-empty headline + body (same check as T3.22 but verifies the
    /// `all_terms()` path that the window iterates, not just the entry()
    /// exhaustive match).
    #[test]
    fn glossary_window_assembles_every_term() {
        for &term in all_terms() {
            let e = entry(term);
            assert!(
                !e.headline.is_empty(),
                "glossary window: headline empty for {term:?}"
            );
            assert!(
                !e.body.is_empty(),
                "glossary window: body empty for {term:?}"
            );
        }
    }
}

#[cfg(test)]
mod bpm_divisor_tests {
    use super::{BPM_DIVISOR_PRESETS, bpm_divisor_preset_label};

    /// Operator presets cover the spec'd values: 1/2, 1, 2, 4.
    #[test]
    fn presets_match_spec() {
        let values: Vec<f32> = BPM_DIVISOR_PRESETS.iter().map(|(d, _)| *d).collect();
        assert_eq!(values, vec![0.5, 1.0, 2.0, 4.0]);
    }

    /// Exact preset value resolves to its own label.
    #[test]
    fn exact_preset_labels() {
        for &(div, label) in BPM_DIVISOR_PRESETS {
            assert_eq!(bpm_divisor_preset_label(div), label);
        }
    }

    /// Off-preset stored values (e.g. hand-edited JSON) snap to the
    /// closest preset's label rather than producing an empty selected_text.
    #[test]
    fn off_preset_snaps_to_nearest() {
        assert_eq!(bpm_divisor_preset_label(0.6), "1/2 (double-time)");
        assert_eq!(bpm_divisor_preset_label(1.4), "1 (every beat)");
        assert_eq!(bpm_divisor_preset_label(3.0), "2 (half-time)");
        assert_eq!(bpm_divisor_preset_label(8.0), "4 (quarter-time)");
    }
}

/// 004-T1.16 — Preset.effects migrated from Vec<Effect> to Vec<EffectNode>.
/// Verifies each bundled preset JSON parses correctly and every node is enabled.
#[cfg(test)]
mod preset_t1_16_tests {
    use super::Preset;

    #[test]
    fn presets_round_trip_after_t1_16_migration() {
        for name in ["architectural_wash", "candle_flicker", "soft_pulse"] {
            let path = std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR"))
                .join("assets/presets")
                .join(format!("{name}.json"));
            let text =
                std::fs::read_to_string(&path).unwrap_or_else(|e| panic!("read {name}: {e}"));
            let preset: Preset =
                serde_json::from_str(&text).unwrap_or_else(|e| panic!("parse {name}: {e}"));
            assert_eq!(
                preset.effects.len(),
                3,
                "{name} should have 3 effects after T1.16 migration"
            );
            for (i, node) in preset.effects.iter().enumerate() {
                assert!(
                    node.enabled,
                    "{name} effects[{i}].enabled must be true by default"
                );
            }
        }
    }
}
