// egui 0.34 deprecated `SidePanel` / `TopBottomPanel` / `Panel::exact_width`
// in favour of `Panel::left/right/top/bottom` + `exact_size`. The migration
// is mechanical but ripples across every panel call site here; deferring it
// to its own commit so v0.4 work doesn't bundle UI-API churn.
#![allow(deprecated)]

//! egui control panel: effects per layer, layer order, warp corners, scenes, gamma.

use std::path::Path;

use egui::Ui;
use serde::Deserialize;

use crate::effects::EffectNode;
use crate::modulators::Modulator;
use crate::project::command::{ModulatorField, Mutation};
use crate::project::schema::Project;
use crate::windows::scene_editor::SceneEditorState;

// 007-T1.3 — `command_dragvalue_f32` went with the sections that used it.
// `ui::primitives::drag_row` is the replacement (same staged-commit contract,
// plus a label, a unit and double-click-to-reset).
// 007-T1.9 — `command_slider` / `command_checkbox` / `command_dragvalue_u32`
// and `modulator_slider` / `modulator_slider_params` are gone: every call
// site (look_chain.rs's effect-node params; the inspector sections migrated
// earlier in Wave 1) now goes through `ui::primitives::{slider_row,
// drag_row, modulator_row}`, which follow the same staged-commit contract
// plus a label column, a unit and double-click-to-reset. `modulator_for_source`
// and `bpm_divisor_combo` below are still shared — `primitives::modulator_row`
// calls them directly.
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
///
/// `pub(crate)` (not `pub(super)`) since 007-T1.9: `ui::primitives::modulator_row`
/// calls this directly for the Bpm variant's sub-param rows.
pub(crate) fn bpm_divisor_combo(ui: &mut Ui, id: &str, project_value: f32) -> Option<f32> {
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
    /// Last-known project path, kept so a future Save-as default can prefill
    /// it. 007-T1.3 removed the Project section's inline path field + status
    /// line — Save / Save as… are `UiAction`s now, and the result is a toast.
    pub project_save_path: String,
    /// Preset bundles loaded from `assets/presets/`; populated lazily on
    /// first show, refreshed via the "Reload" button (T-M7-08).
    pub presets: Vec<Preset>,
    /// `true` once a load has been attempted — keeps the empty case from
    /// re-scanning every frame.
    pub presets_loaded: bool,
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
    /// 003-T3.23: snapshot of the four output-state booleans the perform bar
    /// reads. Populated from `state.output.state` at the call site in
    /// `app.rs` so the UI never borrows `EditingState` directly.
    pub output_state_snapshot: crate::ui::performbar::OutputStateSnapshot,
    /// 003-T4.9: display name derived from `project_file_path` file stem, or
    /// `"Untitled show"` when no file path is set. Derived at the call site
    /// in `app.rs` so it doesn't need to be stored on `EditingState`.
    pub project_name: String,
    /// 007-T4.5b — the project file's parent directory, or `None` for a show
    /// that has never been saved. Every UI surface that has to turn a
    /// *stored* (project-relative) asset path into a filesystem path needs
    /// this, because `project::resolve_asset_path` resolves against the
    /// project dir, not the process CWD. Derived at the `app.rs` call site
    /// from `project_file_path`, like `project_name` above.
    pub project_dir: Option<std::path::PathBuf>,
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
    /// Live monitor UUIDs, index-aligned with `monitor_names` (`None` where
    /// the platform reports none). The Output inspector's display picker
    /// writes the picked UUID into `OutputTarget.uuid` so the binding
    /// survives a re-plug on a different port.
    pub monitor_uuids: Vec<Option<String>>,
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
    ///
    /// 007-T2.4: also `true` for rig traffic — the top-bar Art-Net chip
    /// (T1.1) and the perform-bar meter (T1.5) light up whether the packets
    /// came from the Phase-5 fixture-group path or the rig.
    #[cfg(feature = "lighting")]
    pub dmx_active: bool,
    /// P5.9.2 — Art-Net packets sent per second. 007-T2.4: the sum of the
    /// Phase-5 lighting thread's rate and the rig's per-universe senders.
    /// Displayed as "DMX: N pkt/s" next to the activity LED.
    #[cfg(feature = "lighting")]
    pub dmx_packet_rate: u64,
    /// 011-T1.10 — DJ Link snapshot for Show › DJ Link; `None` while off.
    #[cfg(feature = "djlink")]
    pub djlink: Option<crate::djlink::Summary>,
    /// 011-T1.9 — the pinned DJ Link interface (`None` = auto).
    #[cfg(feature = "djlink")]
    pub djlink_interface: Option<String>,
    /// 011-T2.7 — the fixed deck DJ Link follows (`None` = tempo master).
    #[cfg(feature = "djlink")]
    pub djlink_follow: Option<u8>,
    /// 011 Q9 — `(artnet_ms, video_ms)` latency offsets of the show clock.
    pub clock_offsets_ms: (i32, i32),
    /// 007-T2.4 — per-universe "last packet queued" timestamps for the rig's
    /// Art-Net senders. 007-T2.7 reads this for the per-universe DMX meter
    /// (`ui::performbar`), the Show \u{203A} Art-Net table's activity dots
    /// (`ui::inspector::show`), and the top-bar Art-Net chips
    /// (`ui::topbar`) via `crate::rig::net::activity_state`/`dmx_counts`;
    /// entries never expire, so compare against
    /// `crate::rig::runtime::ACTIVITY_WINDOW` when rendering.
    #[cfg(feature = "lighting")]
    pub dmx_universe_activity: std::collections::HashMap<u16, std::time::Instant>,
    /// 007-T2.4 — the frame the rig simulator produced this tick: every
    /// enabled fixture's pixel positions + colours, plus the packed DMX
    /// universes Art-Net was handed. `None` before the first tick (or with
    /// an empty rig). The stage overlay (007-T2.5) draws *this* — the
    /// simulator and the wire never diverge. Cheap to carry: cloning the
    /// `Arc` is a refcount bump, and dropping it at the end of the frame
    /// lets the runtime recycle the buffers in place.
    ///
    /// Consumed by 007-T2.5's rig stage overlay (`ui::stage::rig`).
    pub rig_frame: Option<std::sync::Arc<crate::rig::runtime::RigFrame>>,
    /// 008-T1.6 — the newest canvas tap (192×108 tone-mapped downsample of
    /// the shared canvas), for UI that wants to show what the rig sampled.
    /// `None` before the first rendered frame. Holding the `Arc` here does
    /// defeat the readback ring's in-place buffer reuse for one frame — that
    /// is deliberate and cheap: `ControlPanelInputs` is rebuilt every frame
    /// and dropped at the end of it, never stored, so the next `collect`
    /// finds a uniquely-owned `Arc` again.
    pub canvas_tap: Option<std::sync::Arc<crate::rig::tap::CanvasTap>>,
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
/// binding between "the control window renders" and "the workspace shell"
/// has exactly one place to change.
pub fn show(
    ui: &mut Ui,
    project: &mut Project,
    ui_state: &mut crate::ui::UiState,
    st: &mut ControlPanelState,
    scene: &mut SceneEditorState,
    inputs: &ControlPanelInputs,
) -> ControlPanelAction {
    // 007-T4.1 — `shell::show` itself dispatches on `ui_state.workspace`
    // (Build: browser/stage/inspector; Perform: `ui::perform`), so there is
    // nothing left to branch on here.
    crate::ui::shell::show(ui, project, ui_state, st, scene, inputs)
}

// ---------------------------------------------------------------------------
// P6.3.1-P6.3.4 — Cue detail panel
// ---------------------------------------------------------------------------

// 003-T3.6: show_mapping_tab deleted. Mapping content has fully migrated to
// Advanced > Selected layer > Mapping (T3.15). Zone templates + corner-pin
// direct manipulation are reachable via the canvas (T3.5). The
// checker-pattern 480×270 placeholder canvas is gone.

// 007-T1.3 — `effect_label` and `show_effect` went with the legacy
// `Effect chain` section they served. The Look chain (`windows::look_chain`)
// renders effect rows through its own master-detail surface, and the
// inspector's Bindings section carries the only other effect-name table.

/// 003-T1.21 — staged change emitted when a non-modulator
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
        // 011-T3.1 — default: full range while the master deck plays.
        BindingSource::DjLink => Modulator::DjLink {
            source: crate::modulators::djlink::DeckValue::Playing(
                crate::modulators::djlink::DeckSel::Master,
            ),
            scale: span,
            offset: *range.start(),
        },
    }
}

// 007-T1.9 — `modulator_slider` / `modulator_slider_params` moved to
// `ui::primitives::{modulator_row, modulator_row_params}`, which draw the
// same MIDI-learn context menu + armed pulse + `BindingPicker` switch, but
// as a `label · track · value+unit` row with a trailing binding chip
// (spec §8/§4) instead of a bare `ui.label` + inline combo. `look_chain.rs`
// calls `primitives::modulator_row` directly now.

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
