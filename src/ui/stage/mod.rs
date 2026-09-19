//! 007-T0.5 — the **stage**: the letterboxed output frame and its overlays.
//!
//! "The canvas is the stage" (006 §C1). The centre of the window is not a
//! generic drawing area — it *is* the projector frame, labelled with the
//! output it represents, tinted by the current edit mode, and carrying only
//! the geometry of whatever is selected.
//!
//! This module owns exactly two things:
//!
//! 1. [`fit_rect`] — where the output frame lands inside the available space,
//!    given the output aspect, the zoom and the pan. It is a pure function so
//!    the letterbox maths is unit-tested rather than eyeballed, and so any
//!    panel resize re-fits for free (006 §B3: the v3 canvas cropped instead of
//!    re-fitting when the Output panel opened).
//! 2. [`show_stage`] — allocate the frame, paint the scene texture into it,
//!    then run the registered [`StageOverlay`]s: paint pass, then input pass.
//!
//! Everything *drawn on top* of the frame is an overlay, registered in
//! [`overlays`]. Adding one (rig pixels, bezier handles, a draw-polygon
//! interaction) is a new file plus one line — the shell never learns about it.

pub mod mask_draw;
pub mod overlay;
pub mod rig;

use egui::{Pos2, Rect, Vec2};

pub use overlay::{StageCx, StageOverlay};

use crate::ui::SectionCx;
use crate::windows::scene_editor::{self, EditMode};
use crate::windows::theme;

/// The registered stage overlays, painted bottom-up and offered input
/// top-down (last registered gets first refusal, so a handle grab beats a
/// layer-body drag).
pub fn overlays() -> Vec<Box<dyn StageOverlay>> {
    vec![
        Box::new(overlay::LayerOutlines),
        Box::new(overlay::MaskOverlay),
        Box::new(overlay::WarpGrid),
        Box::new(overlay::SceneInput),
        // 007-T2.5 — registered last so it is offered input *first*: in Rig
        // mode a fixture hit-test must win over `SceneInput`'s layer-body
        // drag. Painted last too, so live pixels sit on top of the scene.
        Box::new(rig::RigOverlay),
        // 007-T3.2 — registered after everything else for the same reason
        // as `RigOverlay` above: overlays are offered input in *reverse*
        // registration order, so the last one registered gets first
        // refusal. While `UiState.mask_draw` is `Some`, this overlay must
        // own every click on the stage (adding a vertex, closing the
        // polygon) before `SceneInput`'s layer-body drag or the mask-vertex
        // drag beneath it ever sees it.
        Box::new(mask_draw::MaskDrawOverlay),
    ]
}

/// Where the output frame lands inside `avail`.
///
/// Letterboxes `output_size`'s aspect into `avail`, then applies `zoom` about
/// the centre and offsets by `pan`. At `zoom == 1.0, pan == 0` the frame is
/// the largest rect of the right aspect that fits, centred — which is what
/// `⌘0` (fit) restores.
///
/// A degenerate `output_size` (either axis zero, e.g. before the first surface
/// configure) falls back to 16∶9 rather than dividing by zero.
///
/// The returned rect may be *larger* than `avail` when zoomed in; the caller
/// clips. That is deliberate: zooming to inspect a warp corner on a 4K target
/// at 1280 pt of control window is the whole point (006 §B3).
pub fn fit_rect(avail: Rect, output_size: (u32, u32), zoom: f32, pan: Vec2) -> Rect {
    let (ow, oh) = output_size;
    let aspect = if ow > 0 && oh > 0 {
        ow as f32 / oh as f32
    } else {
        16.0 / 9.0
    };

    let aw = avail.width().max(1.0);
    let ah = avail.height().max(1.0);

    // Fit width first; if that overflows vertically, fit height instead.
    let mut w = aw;
    let mut h = w / aspect;
    if h > ah {
        h = ah;
        w = h * aspect;
    }

    let zoom = zoom.clamp(0.25, 8.0);
    Rect::from_center_size(avail.center() + pan, egui::vec2(w * zoom, h * zoom))
}

/// Stage frame tint per edit mode (spec §3.1: "tinted 1 px stage frame").
///
/// Follows the §8 meaning rules: accent = selection only (so the neutral
/// Layer state gets the mode-agnostic `BORDER`, not an accent tint), blue =
/// mesh, violet = mask, green = live pixels.
pub fn mode_tint(mode: EditMode) -> egui::Color32 {
    match mode {
        EditMode::Layer => theme::BORDER,
        EditMode::Warp => theme::MESH,
        EditMode::Mask => theme::MASK,
        EditMode::Rig => theme::LIVE,
        EditMode::Inspect => theme::TEXT_TERTIARY,
    }
}

/// Height reserved at the bottom of the stage for the persistent mode
/// banner (spec §3.2's layout: frame, then "banner: mode hint" underneath
/// it — not above, where the pre-007 hint lived per 006 §B3).
const BANNER_HEIGHT: f32 = 26.0;

/// Render the stage into the central panel.
///
/// `texture` is the live scene render target registered with egui; `None`
/// while the output surface and the texture registration race the first paint,
/// which is the "Connecting to projector…" state.
pub fn show_stage(ui: &mut egui::Ui, cx: &mut SectionCx, texture: Option<egui::TextureId>) {
    let Some(tex_id) = texture else {
        show_connecting(ui, cx);
        ui.add_space(theme::SP_1);
        paint_stage_banner(ui, cx);
        return;
    };

    // Reserve `BANNER_HEIGHT` at the bottom for the banner so the frame's
    // `fit_rect` sees the *true* remaining rect — this is the letterbox
    // re-fit itself: any panel resize/collapse changes `ui.available_size()`
    // and the very next frame's `fit_rect` call picks it up, so the output
    // frame is never cropped (006 §B3's v3 bug).
    let full = ui.available_size();
    let avail = egui::vec2(full.x, (full.y - BANNER_HEIGHT).max(0.0));
    let (resp, painter) = ui.allocate_painter(avail, egui::Sense::click_and_drag());
    let outer = resp.rect;

    // View-navigation chords: ⌘0 fit, ⌘=/⌘- zoom, ⌘+wheel zoom about the
    // cursor, space-drag / middle-drag pan. T1.10 centralises the whole
    // window's keymap into one table; this is the stage's slice of it,
    // kept local here because nothing else reads these chords yet.
    let panning = handle_stage_view_input(ui, cx, &resp, outer);

    let frame = fit_rect(
        outer,
        cx.inputs.output_size,
        cx.ui_state.zoom,
        cx.ui_state.pan,
    );

    // Mode-aware cursor, only while the pointer is over the stage so leaving
    // it restores the OS default. A live pan gesture overrides the mode
    // cursor with the standard "grabbing" affordance.
    if resp.hovered() {
        let icon = if panning {
            egui::CursorIcon::Grabbing
        } else {
            scene_editor::cursor_for_mode(cx.scene.mode)
        };
        ui.output_mut(|out| out.cursor_icon = icon);
    }

    // Mask-vertex insert / delete gestures. Kept ahead of the paint pass so a
    // double-click insert is visible in the same frame it happens.
    handle_mask_gestures(ui, cx, &resp, frame);

    // 007-T3.3 — right-click "Reset all corners" while in Warp mode, mirroring
    // the Geometry section's confirm-gated button (`geometry::push_reset_all_corners`)
    // via the same shared helper. No confirm dialog here: right-click → menu
    // item is itself a two-step, deliberate gesture (unlike a stray misclick
    // on an always-visible button), so the friction the inspector's confirm
    // adds would be redundant.
    if cx.scene.mode == EditMode::Warp {
        resp.context_menu(|ui| match cx.selection.layer_index() {
            Some(idx) => {
                if ui.button("Reset all corners").clicked() {
                    crate::ui::inspector::geometry::push_reset_all_corners(cx, idx);
                    ui.close();
                }
            }
            None => {
                ui.label("Select a layer first.");
            }
        });
    }

    painter.rect_filled(outer, egui::CornerRadius::ZERO, theme::BG_DEEP);
    painter.image(
        tex_id,
        frame,
        Rect::from_min_max(Pos2::new(0.0, 0.0), Pos2::new(1.0, 1.0)),
        egui::Color32::WHITE,
    );
    painter.rect_stroke(
        frame,
        egui::CornerRadius::ZERO,
        egui::Stroke::new(1.0, mode_tint(cx.scene.mode)),
        egui::StrokeKind::Outside,
    );
    paint_frame_label(&painter, frame, cx);

    // Empty-state / drag-hover drop target.
    let hovered_files = ui.ctx().input(|i| !i.raw.hovered_files.is_empty());
    if cx.project.layers.is_empty() || hovered_files {
        crate::windows::primitives::paint_drop_target(
            &painter,
            ui.ctx(),
            frame,
            "Drop a photo or SVG here to begin.",
        );
    }

    // Overlays: paint bottom-up, then offer input top-down.
    let mut overlays = overlays();
    {
        let identify = crate::ui::identify_active(cx.ui_state, std::time::Instant::now());
        let stage_cx = StageCx {
            project: cx.project,
            scene: cx.scene,
            selection: cx.selection,
            mode: cx.scene.mode,
            zoom: cx.ui_state.zoom,
            pan: cx.ui_state.pan,
            rig_frame: cx.inputs.rig_frame.clone(),
            identify,
            universe_blackout: &cx.ui_state.universe_blackout,
            show_rig_in_build: cx.ui_state.show_rig_in_build,
            mask_draw: cx.ui_state.mask_draw.as_ref(),
            selected_mask_node: cx.ui_state.selected_mask_node,
        };
        for ov in overlays.iter() {
            if ov.active(stage_cx.mode, &stage_cx.selection) {
                ov.paint(&painter, frame, &stage_cx);
            }
        }
    }
    // A pan gesture (space-drag / middle-drag) already consumed this
    // frame's drag above; offering it to the overlays too would let it fall
    // through to `SceneInput`'s layer-body drag (`response.dragged()` there
    // doesn't check which button/modifier started it).
    if !panning {
        for ov in overlays.iter_mut().rev() {
            if !ov.active(cx.scene.mode, &cx.selection) {
                continue;
            }
            if ov.input(&resp, frame, cx) {
                break;
            }
        }
    }

    // Esc on the stage drops the selection and any in-flight drag. The full
    // escalation ladder (learn → selection → mode) lives in
    // `scene_editor::escape_action` and is driven from `app.rs` (007-T0.2).
    if ui.input(|i| i.key_pressed(egui::Key::Escape)) {
        cx.scene.selected = crate::ui::Selection::None;
        cx.scene.drag = None;
        cx.selection = crate::ui::Selection::None;
    }

    ui.add_space(theme::SP_1);
    paint_stage_banner(ui, cx);
}

/// View-navigation chords for the stage (spec §3.2: "`⌘0` fit, `⌘=`/`⌘-`
/// zoom"; §B3: "no zoom / fit; dragging a mask vertex at 1280 px control-
/// window width on a 4K target is 3 output px per screen px").
///
/// `⌘0` / `⌘=` / `⌘-` are queued as [`UiAction`]s (drained by `app.rs`,
/// consistent with every other session-scoped request) since they're
/// discrete, one-shot changes. `⌘`+wheel zoom-about-cursor and the
/// space-drag / middle-drag pan write `cx.ui_state` directly instead: both
/// need this frame's pointer position to compute a *compensating* pan
/// alongside the zoom change, which doesn't fit `UiAction::ZoomStage`'s
/// single-factor shape, and queuing a continuous per-frame gesture through
/// the one-action-per-frame drain would fight anything else emitted the
/// same frame.
///
/// Returns `true` when a pan gesture (space-drag or middle-drag) consumed
/// this frame's drag, so the caller skips offering it to the scene-input
/// overlay — a middle-button or space-drag must never fall through to a
/// layer-transform drag, which doesn't check which button started it.
fn handle_stage_view_input(
    ui: &egui::Ui,
    cx: &mut SectionCx,
    resp: &egui::Response,
    outer: Rect,
) -> bool {
    let (mac_cmd, fit, zoom_in, zoom_out, space_down, scroll_y, cursor) = ui.input(|i| {
        (
            i.modifiers.mac_cmd,
            i.key_pressed(egui::Key::Num0),
            i.key_pressed(egui::Key::Equals) || i.key_pressed(egui::Key::Plus),
            i.key_pressed(egui::Key::Minus),
            i.key_down(egui::Key::Space),
            i.smooth_scroll_delta.y,
            i.pointer.hover_pos(),
        )
    });

    if mac_cmd && fit {
        cx.act(crate::ui::UiAction::FitStage);
    } else if mac_cmd && zoom_in {
        cx.act(crate::ui::UiAction::ZoomStage(1.25));
    } else if mac_cmd && zoom_out {
        cx.act(crate::ui::UiAction::ZoomStage(0.8));
    }

    // 007-T3.3 — `⌘⌫` resets the selected warp corner to its identity
    // position. Same math as the Geometry section's "Reset corner" button
    // (`geometry::corner_reset_target`, shared so the two gestures can
    // never disagree); gated on `mac_cmd` alongside the other stage chords
    // above rather than plain Backspace, which egui text fields already own.
    if mac_cmd && ui.input(|i| i.key_pressed(egui::Key::Backspace)) {
        if let crate::ui::Selection::WarpCorner {
            layer,
            corner: (r, c),
        } = cx.selection
        {
            if let Some(l) = cx.project.layers.get(layer) {
                let target = crate::ui::inspector::geometry::corner_reset_target(
                    l.warp.rows,
                    l.warp.cols,
                    r,
                    c,
                );
                let m = cx
                    .project
                    .set_layer_warp_corner_mutation(layer, r, c, target);
                cx.push_mutation(m);
            }
        }
    }

    // 007-T3.3 — arrow-key nudge for the selected warp corner / mask
    // vertex. T1.10 will centralise all keyboard handling into one table;
    // this is the interim per-object home the drag code above already
    // establishes the pattern for. The keyboard-focus gate lives *inside*
    // `handle_corner_nudge` (around the arrow-key read only) so a
    // coalescing burst still flushes on schedule even if focus moves to a
    // text field mid-pause.
    handle_corner_nudge(ui, cx);

    // ⌘+wheel zooms about the cursor: solve for the pan that keeps the
    // content point under the pointer fixed on screen as zoom changes.
    // `fit_rect` centres the frame at `outer.center() + pan`; scaling that
    // frame from `old_zoom` to `new_zoom` about its own centre moves the
    // point under the cursor unless the centre also shifts by
    // `(1 - new_zoom/old_zoom)` of the cursor's offset from `outer.center()`.
    if resp.hovered() && mac_cmd && scroll_y.abs() > 0.0 {
        if let Some(p) = cursor {
            let old_zoom = cx.ui_state.zoom;
            let factor = (1.0 + scroll_y * 0.002).clamp(0.5, 2.0);
            let new_zoom = (old_zoom * factor).clamp(0.25, 8.0);
            let k = new_zoom / old_zoom;
            cx.ui_state.pan = cx.ui_state.pan * k + (p - outer.center()) * (1.0 - k);
            cx.ui_state.zoom = new_zoom;
        }
    }

    // Space-drag or middle-drag pans, meaningful once zoomed in (spec §3.2).
    // Consumed unconditionally (regardless of zoom) so a middle-click never
    // falls through as a layer-body drag; the pan itself only applies once
    // `zoom > 1.0` — at fit, there's nothing off-screen to pan to.
    let panning_gesture = resp.dragged_by(egui::PointerButton::Middle)
        || (space_down && resp.dragged_by(egui::PointerButton::Primary));
    if panning_gesture {
        if cx.ui_state.zoom > 1.0 {
            cx.ui_state.pan += resp.drag_delta();
        }
        return true;
    }
    false
}

// ---------------------------------------------------------------------------
// 007-T3.3 — arrow-key nudge, with coalesced undo
// ---------------------------------------------------------------------------

/// Read the current normalized position of `selection`'s corner/vertex, if
/// it names one. `None` for every other `Selection` variant, or a stale
/// index (layer removed mid-burst).
fn nudge_value(
    project: &crate::project::schema::Project,
    selection: crate::ui::Selection,
) -> Option<[f32; 2]> {
    match selection {
        crate::ui::Selection::WarpCorner {
            layer,
            corner: (r, c),
        } => project.layers.get(layer)?.mesh_corner(r, c),
        crate::ui::Selection::MaskVertex { layer, vertex } => project
            .layers
            .get(layer)?
            .warp
            .mask_polygon
            .get(vertex)
            .copied(),
        crate::ui::Selection::MaskGraphVertex {
            layer,
            node,
            vertex,
        } => project
            .layers
            .get(layer)?
            .mask_graph
            .as_ref()?
            .points(node)?
            .get(vertex)
            .copied(),
        // 007-T2.5 — a selected fixture nudges its placement centre; see
        // `handle_corner_nudge`'s `Selection::Fixture` arm for the delta
        // (a stage-normalized fraction, not an output-px conversion).
        crate::ui::Selection::Fixture(id) => project.rig_fixture(id).map(|f| f.placement.pos),
        _ => None,
    }
}

/// Write `value` into `selection`'s corner/vertex, if it names one.
/// Warp corners are left unclamped (may sit outside `[0, 1]` intentionally,
/// same as the drag path in `scene_editor::handle_scene_input`); mask
/// vertices clamp to `[0, 1]`, matching that same drag path's
/// `DragKind::MaskVertex` arm.
fn set_nudge_value(
    project: &mut crate::project::schema::Project,
    selection: crate::ui::Selection,
    value: [f32; 2],
) {
    match selection {
        crate::ui::Selection::WarpCorner {
            layer,
            corner: (r, c),
        } => {
            // 007-T3.1 — writes both `warp.grid` and
            // `bezier_mesh.anchors`; before this the nudge moved the
            // handle but not the rendered image (`sync_from_layer`
            // prefers `bezier_mesh`).
            if let Some(layer) = project.layers.get_mut(layer) {
                layer.set_mesh_corner(r, c, value);
            }
        }
        crate::ui::Selection::MaskVertex { layer, vertex } => {
            if let Some(p) = project
                .layers
                .get_mut(layer)
                .and_then(|l| l.warp.mask_polygon.get_mut(vertex))
            {
                *p = [value[0].clamp(0.0, 1.0), value[1].clamp(0.0, 1.0)];
            }
        }
        crate::ui::Selection::MaskGraphVertex {
            layer,
            node,
            vertex,
        } => {
            if let Some(graph) = project
                .layers
                .get_mut(layer)
                .and_then(|l| l.mask_graph.as_mut())
            {
                if let Some(points) = graph.points(node) {
                    let mut points = points.to_vec();
                    if let Some(p) = points.get_mut(vertex) {
                        *p = [value[0].clamp(0.0, 1.0), value[1].clamp(0.0, 1.0)];
                        graph.set_polygon_points(node, points);
                    }
                }
            }
        }
        crate::ui::Selection::Fixture(id) => {
            if let Some(f) = project.rig_fixture_mut(id) {
                f.placement.pos = value;
            }
        }
        _ => {}
    }
}

/// Commit `cx.ui_state.nudge_session` (if any) as a single undoable
/// mutation covering the whole burst's cumulative delta, then clear it.
///
/// Mirrors `handle_scene_input`'s drag-stop pattern exactly: the live value
/// currently sits at the burst's `new` position (every intermediate nudge
/// wrote straight into `cx.project`, same as a live drag), so this reverts
/// it to `old` first, then calls the `Project::set_*_mutation` builder —
/// which reads the *current* project state as `old` — so the builder
/// captures the burst's true starting point rather than wherever the last
/// nudge left it. `app.rs`'s drain re-applies `new` this same frame.
fn finalize_nudge(cx: &mut SectionCx) {
    let Some(session) = cx.ui_state.nudge_session.take() else {
        return;
    };
    let Some(new) = nudge_value(cx.project, session.selection) else {
        return;
    };
    if (new[0] - session.old[0]).abs() < 1e-6 && (new[1] - session.old[1]).abs() < 1e-6 {
        return; // no-op burst (e.g. nudged back to the start) — nothing to undo
    }
    set_nudge_value(cx.project, session.selection, session.old);
    let m = match session.selection {
        crate::ui::Selection::WarpCorner {
            layer,
            corner: (r, c),
        } => cx.project.set_layer_warp_corner_mutation(layer, r, c, new),
        crate::ui::Selection::MaskVertex { layer, vertex } => cx
            .project
            .set_layer_mask_vertex_mutation(layer, vertex, new),
        crate::ui::Selection::MaskGraphVertex {
            layer,
            node,
            vertex,
        } => {
            // Whole-graph snapshot Reverse (rule 3). `set_nudge_value` above
            // already reverted the live graph back to `session.old`, so
            // `cx.project`'s current `mask_graph` is what
            // `set_layer_mask_graph_mutation` will capture as `old`; build
            // the burst's final (`new`) graph by re-applying `new` to a
            // clone of it, same "old on disk, new as the argument" shape
            // `set_layer_mask_vertex_mutation` uses for the legacy path.
            let Some(old_graph) = cx
                .project
                .layers
                .get(layer)
                .and_then(|l| l.mask_graph.clone())
            else {
                return;
            };
            let mut new_graph = old_graph.clone();
            if let Some(points) = new_graph.points(node) {
                let mut points = points.to_vec();
                if let Some(p) = points.get_mut(vertex) {
                    *p = new;
                }
                new_graph.set_polygon_points(node, points);
            }
            cx.project
                .set_layer_mask_graph_mutation(layer, Some(new_graph))
        }
        crate::ui::Selection::Fixture(id) => {
            // `set_nudge_value` above already reverted the live position to
            // `session.old`, so `rig_fixture(id)` now holds the pre-burst
            // placement — clone it and swap in the burst's final `new`
            // position, matching `SetFixturePlacement`'s whole-struct
            // Reverse (rule 1: variant/struct replacements snapshot the
            // full old value, not just the field that moved).
            let Some(old_placement) = cx.project.rig_fixture(id).map(|f| f.placement.clone())
            else {
                return;
            };
            let new_placement = crate::rig::schema::Placement {
                pos: new,
                ..old_placement
            };
            match cx.project.set_fixture_placement_mutation(id, new_placement) {
                Some(m) => m,
                None => return,
            }
        }
        _ => return,
    };
    cx.push_mutation(m);
}

/// 007-T3.3 — arrow keys nudge the selected warp corner / mask vertex by 1
/// output px (⇧ = 10 px), coalescing a burst of consecutive presses within
/// `NUDGE_COALESCE_MS` into one undo step.
///
/// Every nudge in a burst writes the live value directly into `cx.project`
/// (same "mutate live, push once at the end" pattern
/// `scene_editor::handle_scene_input`'s drag handling uses — see that
/// function's doc comment on `DragSession`) rather than pushing a
/// `Mutation` per keypress, which would need one `⌘Z` per press to undo.
/// `cx.ui_state.nudge_session` remembers which object is being nudged, the
/// value it had before the burst's first press, and when the last press
/// landed; [`finalize_nudge`] commits it once the burst ends (a different
/// selection, or the coalescing window elapsing).
fn handle_corner_nudge(ui: &egui::Ui, cx: &mut SectionCx) {
    use crate::windows::scene_editor::{nudge_delta, should_coalesce_nudge};

    // Flush a pending burst whose coalescing window has already elapsed,
    // even if nothing is pressed this frame — otherwise a burst that ends
    // because the operator simply stops pressing (the common case) would
    // sit uncommitted until *some* keypress nudges it out, which might be
    // the next unrelated press on a totally different corner.
    if let Some(session) = cx.ui_state.nudge_session.as_ref() {
        if !should_coalesce_nudge(session.last_nudge.elapsed()) {
            finalize_nudge(cx);
        }
    }

    // Text fields / DragValues own arrow keys for cursor movement and
    // increment/decrement; never steal them while one has focus.
    if ui.ctx().egui_wants_keyboard_input() {
        return;
    }

    let selection = cx.scene.selected;
    if !matches!(
        selection,
        crate::ui::Selection::WarpCorner { .. }
            | crate::ui::Selection::MaskVertex { .. }
            | crate::ui::Selection::MaskGraphVertex { .. }
            | crate::ui::Selection::Fixture(_)
    ) {
        return;
    }

    let (arrow, shift) = ui.input(|i| {
        let arrow = [
            egui::Key::ArrowLeft,
            egui::Key::ArrowRight,
            egui::Key::ArrowUp,
            egui::Key::ArrowDown,
        ]
        .into_iter()
        .find(|k| i.key_pressed(*k));
        (arrow, i.modifiers.shift)
    });
    let Some(key) = arrow else {
        return;
    };

    // A different object than the in-flight session: commit the old one
    // first — never silently merge two corners' deltas into one mutation.
    let same_target = cx
        .ui_state
        .nudge_session
        .as_ref()
        .is_some_and(|s| s.selection == selection);
    if !same_target {
        finalize_nudge(cx);
    }

    let Some(current) = nudge_value(cx.project, selection) else {
        return;
    };
    // 007-T2.5 — a fixture's placement is stage-normalised already (no
    // output-resolution conversion the way a warp corner needs); nudge it
    // by a flat 1% of the stage (5% with Shift) rather than `nudge_delta`'s
    // output-px math.
    let delta = if matches!(selection, crate::ui::Selection::Fixture(_)) {
        let step = if shift { 0.05 } else { 0.01 };
        match key {
            egui::Key::ArrowLeft => [-step, 0.0],
            egui::Key::ArrowRight => [step, 0.0],
            egui::Key::ArrowUp => [0.0, -step],
            egui::Key::ArrowDown => [0.0, step],
            _ => [0.0, 0.0],
        }
    } else {
        let output = cx
            .project
            .output_resolution
            .unwrap_or(cx.inputs.output_size);
        nudge_delta(key, shift, output)
    };
    let new = [current[0] + delta[0], current[1] + delta[1]];

    let old = match cx.ui_state.nudge_session.as_ref() {
        Some(session) => session.old,
        None => current,
    };
    cx.ui_state.nudge_session = Some(crate::windows::scene_editor::NudgeSession {
        selection,
        last_nudge: std::time::Instant::now(),
        old,
    });
    set_nudge_value(cx.project, selection, new);
}

/// A tab in the frame's top-left corner: `<output name> · W×H` — the answer
/// to "what is the projector showing?" that 006 §B3 found missing entirely.
/// No Hz — `ControlPanelInputs` doesn't carry a refresh rate today.
fn paint_frame_label(painter: &egui::Painter, frame: Rect, cx: &SectionCx) {
    let (w, h) = cx
        .project
        .output_resolution
        .unwrap_or(cx.inputs.output_size);
    if w == 0 || h == 0 {
        return;
    }
    let fallback = cx.project.primary_output_target().fallback_index;
    let name = cx
        .inputs
        .monitor_names
        .get(fallback)
        .cloned()
        .unwrap_or_else(|| "Output 0".to_string());
    let text = format!("{name} \u{00B7} {w}\u{00D7}{h}");
    let font = egui::FontId::proportional(11.0);
    let galley = painter.layout_no_wrap(text, font, theme::TEXT_PRIMARY);
    let pad = egui::vec2(theme::SP_2, theme::SP_1 * 0.5);
    let tab_rect =
        Rect::from_min_size(frame.left_top(), galley.size() + pad * 2.0).intersect(frame);
    painter.rect_filled(
        tab_rect,
        egui::CornerRadius {
            nw: 0,
            ne: 0,
            sw: 4,
            se: 4,
        },
        theme::BG_PANEL,
    );
    painter.galley(tab_rect.min + pad, galley, theme::TEXT_PRIMARY);
}

/// One persistent line under the frame (spec §3.2's "banner: mode hint"; 006
/// §B3: "Mode hints exist in code (`mode_banner_copy`) and are not surfaced
/// persistently"). Replaces the old `scene_editor::mode_banner` call that
/// used to render *above* the canvas — that call is removed from here so
/// the hint isn't drawn twice.
fn paint_stage_banner(ui: &mut egui::Ui, cx: &SectionCx) {
    // 007-T3.2 — a mask-draw session replaces the normal mode banner with
    // its own instructions; the mode text underneath is momentarily
    // irrelevant (the operator is mid-click-sequence, not looking at
    // `EditMode::Mask`'s usual hint).
    if let Some(draw) = &cx.ui_state.mask_draw {
        let verb = match draw.op {
            crate::ui::stage::mask_draw::MaskDrawOp::Subtract => "Subtract",
            crate::ui::stage::mask_draw::MaskDrawOp::Union => "Union",
        };
        ui.horizontal_wrapped(|ui| {
            ui.label(
                egui::RichText::new(format!(
                    "{verb} polygon \u{2014} Click to add vertices \u{00B7} double-click or Enter to close \u{00B7} Esc cancels"
                ))
                .small()
                .color(theme::MASK),
            );
        });
        return;
    }

    let has_selection = cx.scene.selected.is_some();
    let copy = scene_editor::mode_banner_copy(cx.scene.mode, has_selection);
    let hint = scene_editor::capability_hint(&scene_editor::HintContext {
        mode: cx.scene.mode,
        has_selection,
        in_wizard: false,
    });

    ui.horizontal_wrapped(|ui| {
        ui.label(
            egui::RichText::new(copy)
                .small()
                .color(theme::TEXT_SECONDARY),
        );
        if let Some(hint) = hint {
            ui.label(
                egui::RichText::new(format!("\u{2014} {hint}"))
                    .small()
                    .italics()
                    .color(theme::TEXT_SECONDARY.linear_multiply(0.7)),
            );
        }
        ui.add_space(theme::SP_3);
        crate::ui::primitives::kbd(ui, "\u{2318}0");
        ui.label(
            egui::RichText::new("fit")
                .small()
                .color(theme::TEXT_SECONDARY),
        );
        crate::ui::primitives::kbd(ui, "\u{2318}=/-");
        ui.label(
            egui::RichText::new("zoom")
                .small()
                .color(theme::TEXT_SECONDARY),
        );
    });
}

/// 003-T2.17 — "Connecting to projector…" with animated dots while the scene
/// texture is unregistered.
fn show_connecting(ui: &mut egui::Ui, cx: &SectionCx) {
    let dots = match cx.inputs.session_age.as_millis() / 400 % 4 {
        0 => "",
        1 => ".",
        2 => "..",
        _ => "...",
    };
    ui.label(format!("Connecting to projector{dots}"));
    ui.ctx().request_repaint();
}

/// T-M11-03 / T-M11-04 — double-click a mask edge to insert a vertex;
/// shift-click a vertex to delete it (refused below 4 vertices so the SDF
/// baker never sees a degenerate polygon).
fn handle_mask_gestures(ui: &egui::Ui, cx: &mut SectionCx, resp: &egui::Response, frame: Rect) {
    // A mask-draw session (007-T3.2) owns double-click itself (close the
    // polygon) via `mask_draw::MaskDrawOverlay`, offered input later this
    // same frame — never also run the insert/delete gestures below while
    // one is in flight, or a draw-closing double-click would insert a
    // legacy/graph vertex at the same time as committing the new polygon.
    if cx.ui_state.mask_draw.is_some() {
        return;
    }

    let Some(pos) = ui.input(|i| i.pointer.hover_pos()) else {
        return;
    };

    if resp.double_clicked() {
        if let Some((layer, node, after, point)) =
            scene_editor::hit_mask_edge(cx.project, pos, frame)
        {
            match node {
                Some(node_id) => {
                    if let Some(graph) = cx
                        .project
                        .layers
                        .get(layer)
                        .and_then(|l| l.mask_graph.clone())
                    {
                        let mut new_graph = graph.clone();
                        if let Some(points) = new_graph.points(node_id) {
                            let insert_at = (after + 1).min(points.len());
                            new_graph.insert_polygon_vertex(node_id, after, point);
                            let m = cx
                                .project
                                .set_layer_mask_graph_mutation(layer, Some(new_graph));
                            cx.push_mutation(m);
                            cx.ui_state.selected_mask_node = Some(node_id);
                            cx.select(crate::ui::Selection::MaskGraphVertex {
                                layer,
                                node: node_id,
                                vertex: insert_at,
                            });
                        }
                    }
                }
                None => {
                    if let Some(insert_at) = cx
                        .project
                        .layers
                        .get(layer)
                        .map(|l| (after + 1).min(l.warp.mask_polygon.len()))
                    {
                        cx.push_mutation(crate::project::command::Mutation::AddLayerMaskVertex {
                            layer_idx: layer,
                            position: insert_at,
                            point,
                        });
                        cx.select(crate::ui::Selection::MaskVertex {
                            layer,
                            vertex: insert_at,
                        });
                    }
                }
            }
        }
    }

    if resp.clicked() && ui.input(|i| i.modifiers.shift) {
        if let Some((layer, node, vertex)) = scene_editor::hit_mask_vertex(cx.project, pos, frame) {
            match node {
                Some(node_id) => {
                    if let Some(mut graph) = cx
                        .project
                        .layers
                        .get(layer)
                        .and_then(|l| l.mask_graph.clone())
                    {
                        if graph.remove_polygon_vertex(node_id, vertex) {
                            let m = cx.project.set_layer_mask_graph_mutation(layer, Some(graph));
                            cx.push_mutation(m);
                            cx.select(crate::ui::Selection::None);
                            cx.scene.drag = None;
                        }
                    }
                }
                None => {
                    let len = cx
                        .project
                        .layers
                        .get(layer)
                        .map(|l| l.warp.mask_polygon.len());
                    if len.is_some_and(|n| n > 3) {
                        cx.push_mutation(
                            crate::project::command::Mutation::RemoveLayerMaskVertex {
                                layer_idx: layer,
                                idx: vertex,
                            },
                        );
                        cx.select(crate::ui::Selection::None);
                        cx.scene.drag = None;
                    }
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn approx(a: f32, b: f32) {
        assert!((a - b).abs() < 1e-3, "{a} != {b}");
    }

    /// A 16∶9 output in a wide viewport letterboxes **top and bottom**:
    /// full width, height derived, vertically centred.
    #[test]
    fn fit_rect_letterboxes_a_wide_output_in_a_wide_viewport() {
        let avail = Rect::from_min_size(Pos2::ZERO, egui::vec2(1600.0, 1200.0));
        let r = fit_rect(avail, (1920, 1080), 1.0, Vec2::ZERO);
        approx(r.width(), 1600.0);
        approx(r.height(), 900.0);
        approx(r.center().x, 800.0);
        approx(r.center().y, 600.0);
        assert!(r.height() <= avail.height());
    }

    /// The same output in a *narrow, tall* viewport is still width-bound —
    /// fitting width first is correct whenever the frame is wider than the
    /// viewport's aspect.
    #[test]
    fn fit_rect_stays_width_bound_when_viewport_is_tall() {
        let avail = Rect::from_min_size(Pos2::ZERO, egui::vec2(400.0, 1000.0));
        let r = fit_rect(avail, (1920, 1080), 1.0, Vec2::ZERO);
        approx(r.width(), 400.0);
        approx(r.height(), 225.0);
        approx(r.center().y, 500.0);
    }

    /// A **portrait** output (a tall sculpture, a vertical LED panel) in a
    /// wide viewport pillarboxes: height-bound, full height, narrower width.
    #[test]
    fn fit_rect_pillarboxes_a_portrait_output() {
        let avail = Rect::from_min_size(Pos2::ZERO, egui::vec2(1600.0, 900.0));
        let r = fit_rect(avail, (1080, 1920), 1.0, Vec2::ZERO);
        approx(r.height(), 900.0);
        approx(r.width(), 900.0 * (1080.0 / 1920.0));
        approx(r.center().x, 800.0);
        assert!(r.width() < avail.width());
    }

    /// Zoom scales about the centre, so the frame stays where the operator
    /// was looking. At 2× the frame is deliberately allowed to exceed the
    /// viewport.
    #[test]
    fn fit_rect_zoom_scales_about_the_centre() {
        let avail = Rect::from_min_size(Pos2::ZERO, egui::vec2(1600.0, 1200.0));
        let one = fit_rect(avail, (1920, 1080), 1.0, Vec2::ZERO);
        let two = fit_rect(avail, (1920, 1080), 2.0, Vec2::ZERO);
        approx(two.width(), one.width() * 2.0);
        approx(two.height(), one.height() * 2.0);
        approx(two.center().x, one.center().x);
        approx(two.center().y, one.center().y);
        assert!(two.width() > avail.width(), "zoomed frame may overflow");
    }

    #[test]
    fn fit_rect_pan_offsets_the_centre() {
        let avail = Rect::from_min_size(Pos2::ZERO, egui::vec2(1600.0, 1200.0));
        let r = fit_rect(avail, (1920, 1080), 1.0, egui::vec2(50.0, -20.0));
        approx(r.center().x, 850.0);
        approx(r.center().y, 580.0);
    }

    /// A zero output size (pre-first-configure) must not divide by zero; it
    /// falls back to 16∶9.
    #[test]
    fn fit_rect_falls_back_to_16_9_on_a_degenerate_output() {
        let avail = Rect::from_min_size(Pos2::ZERO, egui::vec2(1600.0, 1200.0));
        let r = fit_rect(avail, (0, 0), 1.0, Vec2::ZERO);
        approx(r.width() / r.height(), 16.0 / 9.0);
    }

    /// 007-T1.4 — zoom and pan compose: a zoomed-in frame still centres on
    /// `avail.center() + pan`, not on `avail.center()` alone. This is the
    /// case `⌘`+wheel zoom-about-cursor depends on — it writes both fields
    /// in the same frame and expects them to combine, not for one to reset
    /// the other.
    #[test]
    fn fit_rect_composes_zoom_and_pan() {
        let avail = Rect::from_min_size(Pos2::ZERO, egui::vec2(1600.0, 1200.0));
        let r = fit_rect(avail, (1920, 1080), 2.0, egui::vec2(100.0, 40.0));
        let base = fit_rect(avail, (1920, 1080), 1.0, Vec2::ZERO);
        approx(r.width(), base.width() * 2.0);
        approx(r.height(), base.height() * 2.0);
        approx(r.center().x, avail.center().x + 100.0);
        approx(r.center().y, avail.center().y + 40.0);
    }

    /// `fit_rect` clamps `zoom` itself (not just `UiState::zoom_stage`,
    /// which already clamps before the call) — a caller that hands it a raw,
    /// unclamped value (a runaway wheel-zoom computation, a malformed
    /// session restore) still gets a sane frame instead of an inverted or
    /// enormous one.
    #[test]
    fn fit_rect_clamps_zoom_to_the_findable_range() {
        let avail = Rect::from_min_size(Pos2::ZERO, egui::vec2(1600.0, 1200.0));
        let too_big = fit_rect(avail, (1920, 1080), 999.0, Vec2::ZERO);
        let at_max = fit_rect(avail, (1920, 1080), 8.0, Vec2::ZERO);
        approx(too_big.width(), at_max.width());

        let too_small = fit_rect(avail, (1920, 1080), 0.001, Vec2::ZERO);
        let at_min = fit_rect(avail, (1920, 1080), 0.25, Vec2::ZERO);
        approx(too_small.width(), at_min.width());
    }
}
