// egui 0.34 deprecated `SidePanel` / `TopBottomPanel` / `Panel::exact_width`
// in favour of `Panel::left/right/top/bottom` + `exact_size`. The migration is
// mechanical but touches every panel call site in the app; it stays deferred to
// its own commit (same `allow` as `windows/control_panel.rs`) so the 007 shell
// work doesn't bundle unrelated UI-API churn.
#![allow(deprecated)]

//! 007-T0.5 — the workspace **shell**: five regions, no content.
//!
//! This file decides *where* things go and nothing about *what* they are. All
//! the content comes from the three registries (`browser`, `inspector`,
//! `stage::overlays`) plus the strips that still live in `windows/`. If you
//! find yourself adding a widget here, it almost certainly wants to be a
//! section instead — see `crate::ui`'s module docs.
//!
//! ## Panel declaration order is load-bearing
//!
//! egui claims panel edges in declaration order, outermost first. The order
//! below produces the spec §3.2 layout:
//!
//! 1. top bar — full width, above everything;
//! 2. bottom strips (perform bar, audio bands, cue strip, cue detail) — full
//!    width, so the perform bar spans under the browser and inspector too;
//! 3. browser (left) and inspector (right) — between the bars;
//! 4. stage — whatever is left.
//!
//! Reordering 2 and 3 would tuck the perform bar under the stage only, which
//! is not what a show operator reaches for in the dark.
//!
//! ## What 007-T0.5 deleted here
//!
//! * the floating **Controls** `egui::Window` and its `controls_open` toggle —
//!   the inspector *is* that window, docked and always present (006 §B4);
//! * the floating **Selection details** window — now the inspector's first
//!   section;
//! * the **Output** right `SidePanel` and its toolbar toggle — output content
//!   appears in the inspector when an output is selected;
//! * the bottom **`Selected: …`** band with its duplicate translate sliders —
//!   the third transform surface (006 §B0).
//!
//! The Glossary window and the preset-browser modal survive unchanged
//! (007-T4.3 folds the glossary into `?` hovers).

use egui::Ui;

use crate::project::schema::Project;
use crate::ui::{
    BROWSER_MAX_W, BROWSER_MIN_W, INSPECTOR_MAX_W, INSPECTOR_MIN_W, INSPECTOR_RAIL_W, SectionCx,
    UiAction, UiState, browser, inspector, stage,
};
use crate::windows::control_panel::{ControlPanelInputs, ControlPanelState};
use crate::windows::scene_editor::SceneEditorState;
use crate::windows::theme;

/// Render the Build workspace. Returns the single [`UiAction`] `app.rs` should
/// act on this frame (first one wins; the rest are logged and dropped —
/// `app.rs` drains one action per frame today).
pub fn show(
    ui: &mut Ui,
    project: &mut Project,
    ui_state: &mut UiState,
    panel: &mut ControlPanelState,
    scene: &mut SceneEditorState,
    inputs: &ControlPanelInputs,
) -> UiAction {
    let mut actions: Vec<UiAction> = Vec::new();

    // ── Modals (drawn on the context, claim no layout) ─────────────────
    // P2.8.1 — preset library browser. Take/put-back splits the borrow:
    // `PresetBrowserWindow::show` also needs `&mut ControlPanelState`.
    {
        let ctx = ui.ctx().clone();
        let mut browser_modal = std::mem::take(&mut panel.preset_browser);
        browser_modal.show(&ctx, project, panel);
        panel.preset_browser = browser_modal;
    }

    // ── 1. Top bar ─────────────────────────────────────────────────────
    egui::TopBottomPanel::top("rmap_top_bar")
        .resizable(false)
        .show_inside(ui, |ui| {
            if let Some(a) = crate::ui::topbar::show(ui, project, panel, ui_state, scene, inputs) {
                actions.push(a);
            }
        });

    // ── 2. Bottom strips ───────────────────────────────────────────────
    show_bottom_strips(ui, project, ui_state, panel, scene, inputs, &mut actions);

    // ── 3. Browser + inspector + 4. stage, or the Perform space ─────────
    // Scoped so `SectionCx`'s borrows end before the glossary window and the
    // action drain below. Perform (007-T4.1) has no browser, inspector or
    // stage — `ui::perform` replaces all three with cue rows + the output
    // feed; the top bar above and the perform bar below are unaffected by
    // this match (spec §3.1: "same window, layout swap").
    match ui_state.workspace {
        crate::ui::Workspace::Build => {
            let selection = scene.selected;
            let mut cx = SectionCx {
                project,
                ui_state,
                selection,
                inputs,
                actions: &mut actions,
                panel,
                scene,
            };

            let browser_w = cx
                .ui_state
                .browser_width
                .clamp(BROWSER_MIN_W, BROWSER_MAX_W);
            let resp = egui::SidePanel::left("rmap_browser")
                .resizable(true)
                .default_width(browser_w)
                .width_range(BROWSER_MIN_W..=BROWSER_MAX_W)
                .show_inside(ui, |ui| {
                    browser::show_browser(ui, &mut cx);
                });
            cx.ui_state.browser_width = resp.response.rect.width();

            show_inspector_panel(ui, &mut cx);

            let texture = inputs.scene_texture;
            egui::CentralPanel::default()
                .frame(egui::Frame::new().fill(theme::BG_DEEP))
                .show_inside(ui, |ui| {
                    stage::show_stage(ui, &mut cx, texture);
                });
        }
        crate::ui::Workspace::Perform => {
            egui::CentralPanel::default()
                .frame(egui::Frame::new().fill(theme::BG_DEEP))
                .show_inside(ui, |ui| {
                    if let Some(a) = crate::ui::perform::show(ui, project, ui_state, inputs) {
                        actions.push(a);
                    }
                });
        }
    }

    // ── Glossary (floating; 007-T4.3 turns it into `?` hovers) ─────────
    crate::windows::control_panel::show_glossary_window(ui.ctx(), &mut ui_state.glossary_open);

    // 007-T1.6 — `1`–`9` fire cue n directly from the control window (spec
    // §7), mirroring the output window's number-key handler
    // (`controls/keyboard.rs`). Gated on `egui_wants_keyboard_input` so
    // typing a digit into a rename box or a DragValue never fires a cue.
    // T1.10 centralises every binding into one `keymap.rs` table consumed
    // by both windows; this is the interim home.
    if !ui.ctx().egui_wants_keyboard_input() {
        const DIGIT_KEYS: [(egui::Key, u8); 9] = [
            (egui::Key::Num1, 1),
            (egui::Key::Num2, 2),
            (egui::Key::Num3, 3),
            (egui::Key::Num4, 4),
            (egui::Key::Num5, 5),
            (egui::Key::Num6, 6),
            (egui::Key::Num7, 7),
            (egui::Key::Num8, 8),
            (egui::Key::Num9, 9),
        ];
        let len = project.cues.len();
        for (key, digit) in DIGIT_KEYS {
            if ui.input(|i| i.key_pressed(key)) {
                if let Some(idx) = crate::ui::cues::fire_index_for_key(digit, len) {
                    actions.push(UiAction::EmitCommand(
                        crate::controls::Command::SceneRecall(idx),
                    ));
                }
            }
        }
    }

    first_action(actions)
}

/// The right-hand inspector: a resizable panel, or a 36 px rail when
/// collapsed. **Always present** — spec §3.2 has no "close" for it.
fn show_inspector_panel(ui: &mut Ui, cx: &mut SectionCx) {
    if cx.ui_state.inspector_collapsed {
        egui::SidePanel::right("rmap_inspector")
            .resizable(false)
            .exact_width(INSPECTOR_RAIL_W)
            .show_inside(ui, |ui| inspector::show_rail(ui, cx));
        return;
    }

    let want = cx
        .ui_state
        .inspector_width
        .clamp(INSPECTOR_MIN_W, INSPECTOR_MAX_W);
    let resp = egui::SidePanel::right("rmap_inspector")
        .resizable(true)
        .default_width(want)
        .width_range(INSPECTOR_MIN_W..=INSPECTOR_MAX_W)
        .show_inside(ui, |ui| {
            ui.horizontal(|ui| {
                if ui
                    .small_button("\u{25B6}")
                    .on_hover_text("Collapse inspector to a rail")
                    .clicked()
                {
                    cx.ui_state.inspector_collapsed = true;
                }
            });
            inspector::show_inspector(ui, cx);
        });
    cx.ui_state.inspector_width = resp.response.rect.width();
}

/// Perform bar, audio bands, cue strip. 007-T1.5 replaced the show-day strip
/// with the perform bar (`ui::performbar`); 007-T1.3 already moved cue
/// detail into the inspector's `cue.rs`, so the bottom edge is three strips,
/// not four.
fn show_bottom_strips(
    ui: &mut Ui,
    project: &mut Project,
    ui_state: &mut UiState,
    panel: &mut ControlPanelState,
    scene: &mut SceneEditorState,
    inputs: &ControlPanelInputs,
    actions: &mut Vec<UiAction>,
) {
    egui::TopBottomPanel::bottom("rmap_perform_bar")
        .resizable(false)
        .exact_height(crate::ui::performbar::BAR_HEIGHT)
        .show_inside(ui, |ui| {
            if let Some(action) = crate::ui::performbar::show(ui, project, ui_state, inputs) {
                actions.push(action);
            }
        });

    // 004-V31.9.2 / P6.10.2 — audio bands, only when a provider is installed
    // so no vertical space is wasted when audio is inactive.
    #[cfg(feature = "audio")]
    if crate::modulators::audio::is_audio_active() {
        let panel_h: f32 = if ui_state.audio_bands_expanded {
            80.0
        } else {
            36.0
        };
        egui::TopBottomPanel::bottom("rmap_audio_bands_strip")
            .resizable(false)
            .exact_size(panel_h)
            .show_inside(ui, |ui| {
                ui.horizontal(|ui| {
                    let chevron = if ui_state.audio_bands_expanded {
                        "\u{25BE}"
                    } else {
                        "\u{25B8}"
                    };
                    if ui
                        .small_button(chevron)
                        .on_hover_text(if ui_state.audio_bands_expanded {
                            "Collapse audio bands"
                        } else {
                            "Expand audio bands"
                        })
                        .clicked()
                    {
                        ui_state.audio_bands_expanded = !ui_state.audio_bands_expanded;
                    }
                    if ui_state.audio_bands_expanded {
                        if let Some(band_idx) = crate::windows::audio_bands_strip::show(ui) {
                            tracing::info!(
                                target: "rmap::ux",
                                event = "audio_band_drag_started",
                                band = band_idx,
                            );
                        }
                    } else {
                        ui.label(
                            egui::RichText::new("Audio \u{266B}")
                                .small()
                                .color(theme::TEXT_SECONDARY),
                        );
                    }
                });
            });
    }

    egui::TopBottomPanel::bottom("rmap_cue_strip")
        .resizable(false)
        .exact_size(crate::windows::cue_strip::STRIP_HEIGHT)
        .show_inside(ui, |ui| {
            // 007-T1.6 — `live` truth is `transport.current_cue`, not
            // duplicated on `UiState` (`crate::ui::cues` module docs).
            let live_cue = inputs.transport.as_ref().and_then(|t| t.current_cue);
            if let Some(event) = crate::windows::cue_strip::show(
                ui,
                project,
                &mut panel.thumbnail_cache,
                inputs.crossfade_progress,
                inputs.pending_cue,
                ui_state.next_cue,
                live_cue,
            ) {
                use crate::windows::cue_strip::CueStripEvent;
                // 007-T1.3 — a cue is an object like any other: interacting
                // with its tile selects it and the inspector shows its
                // detail. The 240 pt bottom `rmap_cue_detail_panel` that used
                // to appear here (and eat that much stage height) is gone.
                match event {
                    // Click arms the tile as next without firing it (spec
                    // §5: "click arms, GO fires").
                    CueStripEvent::Arm(idx) => {
                        ui_state.next_cue = Some(idx);
                        ui_state.selected_cue = Some(idx);
                        if idx < project.cues.len() {
                            scene.selected = crate::ui::Selection::Cue(idx);
                        }
                    }
                    // Double-click fires immediately, same path as a `1`–`9`
                    // key or a browser-row double-click.
                    CueStripEvent::Fire(idx) => {
                        ui_state.selected_cue = Some(idx);
                        if idx < project.cues.len() {
                            scene.selected = crate::ui::Selection::Cue(idx);
                        }
                        actions.push(UiAction::EmitCommand(
                            crate::controls::Command::SceneRecall(idx),
                        ));
                    }
                    CueStripEvent::Save => {
                        actions.push(UiAction::EmitCommand(crate::controls::Command::SceneSave));
                    }
                }
            }
        });
}

/// `app.rs` dispatches one action per frame. Take the first and log the rest
/// rather than silently dropping them — a surface that emits two actions in a
/// frame is a bug we want to see in the log, not a mystery.
fn first_action(actions: Vec<UiAction>) -> UiAction {
    let mut iter = actions.into_iter().filter(|a| !matches!(a, UiAction::None));
    let first = iter.next().unwrap_or(UiAction::None);
    let extra = iter.count();
    if extra > 0 {
        tracing::debug!(dropped = extra, "more than one UiAction in a frame");
    }
    first
}
