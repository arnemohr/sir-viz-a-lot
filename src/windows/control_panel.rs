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
use crate::windows::scene_editor::SceneEditorState;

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

/// 007-T0.5 — what is left of the pre-007 control-panel grab-bag: the
/// **pending-work queues** `app.rs` drains after the frame, and the
/// **session caches** that are expensive to rebuild.
///
/// Everything that was a UI *flag* (`controls_open`, `output_panel_open`,
/// `glossary_open`, `selected_cue`, `audio_bands_expanded`, `ab_compare`,
/// `effect_detail_open`) moved to [`crate::ui::UiState`]; `selected_layer`
/// is gone entirely — it derives from
/// [`crate::ui::Selection::layer_index`]. Two of the flags
/// (`controls_open`, `output_panel_open`) did not move at all: the floating
/// Controls window and the Output side panel they gated no longer exist.
///
/// Wave 1 empties the rest of this struct as the real sections take over.
#[derive(Default)]
pub struct ControlPanelState {
    /// 003-T1.18 — `Mutation`s emitted during the current frame. `app.rs`
    /// drains this afterwards and routes each entry through
    /// `EditingState.undo_stack`, so every UI binding is `⌘Z`-reversible.
    pub pending_mutations: Vec<Mutation>,
    /// P2.5.6 — `Toast`s to push into `EditingState.toast_queue` after the
    /// frame. Drained alongside `pending_mutations`.
    pub pending_toasts: Vec<crate::windows::toast::Toast>,
    /// P0.4.3 — `(layer_idx, message)` video-worker control messages to
    /// dispatch this frame. Drained alongside `pending_mutations`.
    pub pending_video_controls: Vec<(usize, crate::video_layer::VideoControl)>,
    /// Target path for **Save** in the Project section (`*.rmap.json`).
    pub project_save_path: String,
    pub project_save_message: String,
    /// Preset bundles loaded from `assets/presets/`; populated lazily on
    /// first show, refreshed via the "Reload" button (T-M7-08).
    pub presets: Vec<Preset>,
    /// `true` once a load has been attempted — keeps the empty case from
    /// re-scanning every frame.
    pub presets_loaded: bool,
    /// Selected preset index in the FX preset dropdown; reset on layer change.
    pub preset_picker_index: usize,
    /// 003-T4.2 — per-session egui `TextureHandle` cache for cue thumbnails,
    /// keyed by a hash of the thumbnail bytes.
    pub thumbnail_cache: crate::windows::cue_strip::ThumbnailCache,
    /// P2.8.1 — floating preset library browser modal.
    pub preset_browser: crate::windows::preset_browser::PresetBrowserWindow,
}

// 007-T0.5 — the action enum moved to `crate::ui::action::UiAction`. This
// alias keeps the pre-007 call sites (`toolbar.rs`, `output_panel.rs`)
// compiling while Wave 1 renames them.
pub use crate::ui::UiAction as ControlPanelAction;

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

/// 007-T0.5 — thin entry point. The control window's per-frame body is the
/// workspace shell in [`crate::ui::shell`]; everything this function used to
/// inline (the floating Controls window, the Selection-details window, the
/// Output side panel, the layer strip, the canvas and its `Selected:` band)
/// now lives behind one of the three registries.
///
/// Kept as a function rather than inlined at the `app.rs` call site so the
/// binding between "the control window renders" and "the Build workspace" has
/// exactly one place to change when 007-T4.1 adds the Perform layout.
pub fn show(
    ui: &mut Ui,
    project: &mut Project,
    ui_state: &mut crate::ui::UiState,
    st: &mut ControlPanelState,
    scene: &mut SceneEditorState,
    inputs: &ControlPanelInputs,
) -> ControlPanelAction {
    match ui_state.workspace {
        // 007-T4.1 fills in the Perform layout; until then both spaces render
        // Build, so the enum can be threaded through without a dead branch.
        crate::ui::Workspace::Build | crate::ui::Workspace::Perform => {
            crate::ui::shell::show(ui, project, ui_state, st, scene, inputs)
        }
    }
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
pub(crate) fn show_cue_detail_panel(
    ui: &mut egui::Ui,
    project: &Project,
    st: &mut ControlPanelState,
    ui_state: &mut crate::ui::UiState,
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
                ui_state.selected_cue = None;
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
pub(crate) fn show_glossary_window(ctx: &egui::Context, open: &mut bool) {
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
