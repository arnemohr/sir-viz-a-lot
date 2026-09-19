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

pub mod overlay;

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
/// Follows the §8 meaning rules: blue = mesh, violet = mask, green = live
/// pixels. Layer mode gets the dim accent — the neutral "you are arranging
/// things" state.
pub fn mode_tint(mode: EditMode) -> egui::Color32 {
    match mode {
        EditMode::Layer => theme::ACCENT_DIM,
        EditMode::Warp => theme::MESH,
        EditMode::Mask => theme::MASK,
        EditMode::Rig => theme::LIVE,
        EditMode::Inspect => theme::TEXT_TERTIARY,
    }
}

/// Render the stage into the central panel.
///
/// `texture` is the live scene render target registered with egui; `None`
/// while the output surface and the texture registration race the first paint,
/// which is the "Connecting to projector…" state.
pub fn show_stage(ui: &mut egui::Ui, cx: &mut SectionCx, texture: Option<egui::TextureId>) {
    // Persistent mode banner (spec §3.2). Pre-007 this existed in code but
    // only rendered above the canvas inside the scene tab (006 §B3).
    scene_editor::mode_banner(ui, cx.scene);
    ui.add_space(theme::SP_1);

    let Some(tex_id) = texture else {
        show_connecting(ui, cx);
        return;
    };

    let avail = ui.available_size();
    let (resp, painter) = ui.allocate_painter(avail, egui::Sense::click_and_drag());
    let outer = resp.rect;
    let frame = fit_rect(
        outer,
        cx.inputs.output_size,
        cx.ui_state.zoom,
        cx.ui_state.pan,
    );

    // Mode-aware cursor, only while the pointer is over the stage so leaving
    // it restores the OS default.
    if resp.hovered() {
        let icon = scene_editor::cursor_for_mode(cx.scene.mode);
        ui.output_mut(|out| out.cursor_icon = icon);
    }

    // Mask-vertex insert / delete gestures. Kept ahead of the paint pass so a
    // double-click insert is visible in the same frame it happens.
    handle_mask_gestures(ui, cx, &resp, frame);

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
        let stage_cx = StageCx {
            project: cx.project,
            scene: cx.scene,
            selection: cx.selection,
            mode: cx.scene.mode,
            zoom: cx.ui_state.zoom,
            pan: cx.ui_state.pan,
        };
        for ov in overlays.iter() {
            if ov.active(stage_cx.mode, &stage_cx.selection) {
                ov.paint(&painter, frame, &stage_cx);
            }
        }
    }
    for ov in overlays.iter_mut().rev() {
        if !ov.active(cx.scene.mode, &cx.selection) {
            continue;
        }
        if ov.input(&resp, frame, cx) {
            break;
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
}

/// `name · W×H`, bottom-left inside the frame — the answer to "what is the
/// projector showing?" that 006 §B3 found missing entirely.
fn paint_frame_label(painter: &egui::Painter, frame: Rect, cx: &SectionCx) {
    let (w, h) = cx.inputs.output_size;
    if w == 0 || h == 0 {
        return;
    }
    let name = cx
        .inputs
        .monitor_names
        .first()
        .cloned()
        .unwrap_or_else(|| "Output".to_string());
    painter.text(
        frame.left_bottom() + egui::vec2(theme::SP_2, -theme::SP_1),
        egui::Align2::LEFT_BOTTOM,
        format!("{name} · {w}×{h}"),
        egui::FontId::proportional(11.0),
        theme::TEXT_TERTIARY,
    );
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
    let Some(pos) = ui.input(|i| i.pointer.hover_pos()) else {
        return;
    };

    if resp.double_clicked() {
        if let Some((layer, after, point)) = scene_editor::hit_mask_edge(cx.project, pos, frame) {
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

    if resp.clicked() && ui.input(|i| i.modifiers.shift) {
        if let Some((layer, vertex)) = scene_editor::hit_mask_vertex(cx.project, pos, frame) {
            let len = cx
                .project
                .layers
                .get(layer)
                .map(|l| l.warp.mask_polygon.len());
            if len.is_some_and(|n| n > 3) {
                cx.push_mutation(crate::project::command::Mutation::RemoveLayerMaskVertex {
                    layer_idx: layer,
                    idx: vertex,
                });
                cx.select(crate::ui::Selection::None);
                cx.scene.drag = None;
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
}
