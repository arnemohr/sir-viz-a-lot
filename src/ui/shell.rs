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
use crate::ui::keymap::{self, Dir, KeyAction, KeyCtx, SelectionKind};
use crate::ui::{
    BROWSER_MAX_W, BROWSER_MIN_W, INSPECTOR_MAX_W, INSPECTOR_MIN_W, INSPECTOR_RAIL_W, SectionCx,
    Selection, UiAction, UiState, Workspace, browser, inspector, stage,
};
use crate::windows::control_panel::{ControlPanelInputs, ControlPanelState};
use crate::windows::scene_editor::{EditMode, SceneEditorState};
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

    // ── 0. Keyboard: one table, consumed before any widget sees it ──────
    // 007-T1.10 — `ui::keymap::dispatch_egui` must run before the top bar
    // (mode pills, Undo/Redo), the perform bar (Blackout/Freeze/Test/GO) or
    // the stage render, or a previously-focused button can convert the
    // `Space`/`Enter` this frame carries into a synthetic click of itself
    // before the intended binding ever sees it — see that module's doc
    // comment for the bug (found by T2.5, generalised by T3.2) and why
    // ordering, not just consumption, is the fix.
    //
    // Builds a throwaway `SectionCx` from this function's own parameters —
    // valid here because every field it borrows (`project`, `ui_state`,
    // `panel`, `scene`, `actions`) is a plain `&mut` argument, not yet
    // reborrowed by anything else this frame. The borrow ends with this
    // block, well before the real `cx` further down needs the same fields.
    let text_focus = ui.ctx().egui_wants_keyboard_input();
    {
        let key_ctx = KeyCtx {
            workspace: ui_state.workspace,
            mode: scene.mode,
            selection_kind: SelectionKind::from(scene.selected),
            text_focus,
            drawing: ui_state.mask_draw.is_some(),
            cues_len: project.cues.len(),
        };
        let key_actions = keymap::dispatch_egui(ui.ctx(), &key_ctx);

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
        let mut arrow: Option<(Dir, bool)> = None;
        for action in key_actions {
            if let KeyAction::Nudge(dir, big) = action {
                // Extracted rather than applied inline: `handle_corner_nudge`
                // must run exactly once per frame regardless of whether an
                // arrow fired (it also flushes a coalescing burst whose
                // window elapsed on an otherwise idle frame — see its own
                // doc comment), so the call below is unconditional.
                arrow = Some((dir, big));
            } else {
                apply_key_action(action, &mut cx, ui.ctx(), text_focus);
            }
        }
        // Build-only: the Perform space has no stage, no warp corners, no
        // fixtures to nudge. `key_ctx.workspace` already kept `arrow` `None`
        // there (`Nudge`'s scope is `Scope::Build`), but the flush must still
        // be skipped outright in Perform since `cx.scene`/`cx.project` are
        // still valid, just meaningless for this — cheaper to just gate here.
        if key_ctx.workspace == Workspace::Build {
            stage::handle_corner_nudge(&mut cx, arrow);
        }
    }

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

/// 007-T1.10 — apply one [`KeyAction`] resolved by `keymap::dispatch_egui`.
/// This is the control window's half of "one table, two windows"; the
/// output window applies the same actions against `EditingState` directly
/// in `app.rs` (no `SectionCx` exists there).
///
/// `text_focus` is passed in rather than re-read from `cx` — `SectionCx` has
/// no such field, and re-querying `egui::Context` here would be redundant
/// with the snapshot `show` already took to build this frame's `KeyCtx`.
/// `ctx` is `egui`'s own `Context` (not part of `SectionCx`), needed only for
/// `Escape`'s text-focus blur below.
fn apply_key_action(action: KeyAction, cx: &mut SectionCx, ctx: &egui::Context, text_focus: bool) {
    use crate::controls::Command;

    match action {
        KeyAction::SetMode(mode) => {
            if cx.scene.mode != mode {
                cx.scene.selected = crate::ui::topbar::selection_for_mode(cx.scene.selected, mode);
                cx.scene.previous_mode = Some(cx.scene.mode);
                cx.scene.mode = mode;
                cx.selection = cx.scene.selected;
            }
        }
        KeyAction::Escape => {
            // `keymap::dispatch_egui` leaves `Escape` unconsumed while a text
            // field has focus, precisely so this arm can be the "first rung
            // is blur the field" the spec asks for, generically, for *any*
            // text widget — not just the one that happens to have its own
            // local Escape handling today (the browser's inline layer-rename
            // box, which additionally clears its own rename buffer via its
            // own `ui.input` read; that keeps working unchanged, since we
            // never consumed the key). Running the *ladder* here too would
            // also clear the scene selection/mode out from under an
            // in-progress edit, which no text widget expects — so it's
            // gated off, same as before.
            if text_focus {
                if let Some(id) = ctx.memory(|m| m.focused()) {
                    ctx.memory_mut(|m| m.surrender_focus(id));
                }
                return;
            }
            use crate::windows::scene_editor::{EscapeAction, escape_action};
            let ladder = escape_action(
                cx.ui_state.mask_draw.is_some(),
                crate::controls::midi_learn::is_active(),
                cx.scene.selected.is_some(),
                cx.scene.mode,
            );
            match ladder {
                EscapeAction::CancelDraw => cx.ui_state.mask_draw = None,
                EscapeAction::CancelLearn => crate::controls::midi_learn::cancel(),
                EscapeAction::ClearSelection => {
                    cx.scene.selected = Selection::None;
                    cx.scene.drag = None;
                    cx.selection = Selection::None;
                }
                EscapeAction::LeaveMode => cx.scene.mode = EditMode::Layer,
                EscapeAction::Nothing => {}
            }
        }
        KeyAction::FireNextCue => cx.act(UiAction::FireNextCue),
        // 007-T4.5c — `⇧Space`. Same command the top bar's `Tap` button emits.
        KeyAction::TapTempo => cx.act(UiAction::EmitCommand(Command::TapTempo(
            crate::clock::TapSource::Keyboard,
        ))),
        KeyAction::ToggleClockPause => cx.act(UiAction::EmitCommand(Command::ToggleClockPause)),
        KeyAction::FireCue(n) => {
            if let Some(idx) = crate::ui::cues::fire_index_for_key(n, cx.project.cues.len()) {
                cx.act(UiAction::EmitCommand(Command::SceneRecall(idx)));
            }
        }
        KeyAction::Blackout => cx.act(UiAction::EmitCommand(Command::Blackout)),
        KeyAction::Freeze => cx.act(UiAction::EmitCommand(Command::Freeze)),
        KeyAction::TestPattern => cx.act(UiAction::EmitCommand(Command::CycleTestPattern)),
        KeyAction::ToggleOverlay => cx.act(UiAction::EmitCommand(Command::ToggleEditorOverlay)),
        KeyAction::ToggleLive => {
            cx.act(if cx.inputs.is_go_live {
                UiAction::RequestExitGoLive
            } else {
                UiAction::RequestEnterGoLive(crate::controls::GoLiveTarget::Both)
            });
        }
        KeyAction::TogglePerformBuild => {
            if cx.inputs.is_go_live {
                cx.act(UiAction::RequestExitGoLive);
            } else if cx.ui_state.workspace == Workspace::Perform {
                cx.ui_state.workspace = Workspace::Build;
            }
        }
        KeyAction::FitStage => cx.act(UiAction::FitStage),
        KeyAction::ZoomIn => cx.act(UiAction::ZoomStage(1.25)),
        KeyAction::ZoomOut => cx.act(UiAction::ZoomStage(0.8)),
        KeyAction::ResetCorner => apply_reset_corner(cx),
        KeyAction::Nudge(dir, big) => stage::handle_corner_nudge(cx, Some((dir, big))),
        KeyAction::DeleteSelection => apply_delete_selection(cx),
        KeyAction::Undo => cx.act(UiAction::RequestUndo),
        KeyAction::Redo => cx.act(UiAction::RequestRedo),
        KeyAction::ConfirmDraw => {
            stage::mask_draw::confirm_draw(cx);
        }
    }
}

/// `⌘⌫` — reset the selected warp corner to its identity position. Moved
/// here from `stage::handle_stage_view_input` (007-T1.10): same math as the
/// Geometry section's "Reset corner" button
/// (`inspector::geometry::corner_reset_target`), unchanged.
fn apply_reset_corner(cx: &mut SectionCx) {
    let Selection::WarpCorner {
        layer,
        corner: (r, c),
    } = cx.selection
    else {
        return;
    };
    let Some(l) = cx.project.layers.get(layer) else {
        return;
    };
    let target =
        crate::ui::inspector::geometry::corner_reset_target(l.warp.rows, l.warp.cols, r, c);
    let m = cx
        .project
        .set_layer_warp_corner_mutation(layer, r, c, target);
    cx.push_mutation(m);
}

/// `Delete` / `⌫` — remove the selected layer / fixture / mask vertex
/// (undoable). Generalises the fixture-only fast path that used to live in
/// `stage::rig::RigOverlay::input` (007-T2.5) and the layer-only `⌘⌫` that
/// used to live in `app.rs`'s post-render egui read (004-P2-followup) into
/// one selection-kind-driven handler, per `KeyAction::DeleteSelection`'s
/// gate (`keymap::deletable`): only these four selection kinds ever reach
/// here.
fn apply_delete_selection(cx: &mut SectionCx) {
    use crate::project::command::Mutation;

    match cx.selection {
        Selection::Layer(idx) => {
            if idx < cx.project.layers.len() {
                cx.push_mutation(Mutation::RemoveLayer { idx });
                cx.select(Selection::None);
            }
        }
        Selection::Fixture(id) => {
            let m = cx.project.remove_rig_fixture_mutation(id);
            cx.push_mutation(m);
            cx.select(Selection::None);
        }
        Selection::MaskVertex { layer, vertex } => {
            let len = cx
                .project
                .layers
                .get(layer)
                .map(|l| l.warp.mask_polygon.len());
            // Never remove below a triangle — same floor the mouse-driven
            // shift-click removal in `stage::mod` enforces.
            if len.is_some_and(|n| n > 3) {
                cx.push_mutation(Mutation::RemoveLayerMaskVertex {
                    layer_idx: layer,
                    idx: vertex,
                });
                cx.select(Selection::None);
            }
        }
        Selection::MaskGraphVertex {
            layer,
            node,
            vertex,
        } => {
            if let Some(mut graph) = cx
                .project
                .layers
                .get(layer)
                .and_then(|l| l.mask_graph.clone())
            {
                if graph.remove_polygon_vertex(node, vertex) {
                    let m = cx.project.set_layer_mask_graph_mutation(layer, Some(graph));
                    cx.push_mutation(m);
                    cx.select(Selection::None);
                }
            }
        }
        _ => {}
    }
}
