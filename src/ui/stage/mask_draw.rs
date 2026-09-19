//! 007-T3.2 — draw-on-stage interaction for adding a Subtract/Union polygon
//! node to a layer's `MaskGraph`.
//!
//! Started from the Mask section's `+ Subtract polygon` / `+ Union polygon`
//! buttons (`UiState.mask_draw = Some(MaskDraw::start(layer, op))`). While a
//! session is live this overlay owns every click on the stage: it appends a
//! normalised, snapped vertex per plain click, shows a rubber-band edge to
//! the cursor, and commits the polygon into the layer's `MaskGraph` on
//! double-click / Enter (≥ 3 points). Esc cancels — but *not* here: Esc is
//! the global escalation ladder in `scene_editor::escape_action`, driven
//! from `app.rs`, with cancel-draw as its first rung (ahead of MIDI-learn
//! cancel). This module only clears `UiState.mask_draw`; it never reads
//! Escape itself, so there is exactly one place that ladder is decided.
//!
//! [`MaskDraw`] itself is pure and framework-free (`start` / `push` /
//! `can_close`) so the click-accumulation state machine is unit-testable
//! without an egui context; [`MaskDrawOverlay`] is the thin egui/`StageCx`
//! wrapper around it.

use egui::{Painter, Pos2, Rect, Response};

use crate::project::schema::MaskGraph;
use crate::ui::stage::overlay::{StageCx, StageOverlay};
use crate::ui::{SectionCx, Selection};
use crate::windows::scene_editor::EditMode;
use crate::windows::theme;

/// Which operator the finished polygon is added as.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MaskDrawOp {
    Subtract,
    Union,
}

/// In-progress draw-a-polygon session. Lives on `UiState.mask_draw`;
/// `None` means no draw is in flight.
#[derive(Debug, Clone)]
pub struct MaskDraw {
    pub layer: usize,
    pub op: MaskDrawOp,
    /// Normalised `[0, 1]` vertices accumulated so far, in click order.
    pub points: Vec<[f32; 2]>,
}

/// Normalised-space snap radius for "click near an existing vertex of this
/// draw snaps onto it" (spec: "snap to existing vertices within 8 px").
/// Converted from the 8 px spec value against the shorter side of the
/// preview rect, same convention `handle_scene_input`'s warp-corner snap
/// uses for `WARP_LIVE_SNAP_PX`.
const VERTEX_SNAP_PX: f32 = 8.0;

impl MaskDraw {
    /// Start an empty session for `layer`.
    pub fn start(layer: usize, op: MaskDrawOp) -> Self {
        MaskDraw {
            layer,
            op,
            points: Vec::new(),
        }
    }

    /// Append `point` (already normalised `[0, 1]`), snapping to an
    /// existing vertex of *this* draw within `snap_norm` (a normalised
    /// distance — see [`VERTEX_SNAP_PX`] converted by the caller).
    pub fn push(&mut self, point: [f32; 2], snap_norm: f32) {
        let snapped = self
            .points
            .iter()
            .copied()
            .find(|p| {
                let dx = p[0] - point[0];
                let dy = p[1] - point[1];
                (dx * dx + dy * dy).sqrt() <= snap_norm
            })
            .unwrap_or(point);
        self.points.push(snapped);
    }

    /// `true` once there are enough vertices to close into a valid polygon
    /// (the same 3-vertex floor the legacy mask polygon enforces).
    pub fn can_close(&self) -> bool {
        self.points.len() >= 3
    }
}

/// Convert the spec's 8 px snap radius into normalised space, using the
/// shorter side of `frame` — mirrors `handle_scene_input`'s
/// `WARP_LIVE_SNAP_PX` conversion so a mask-draw snap feels the same as a
/// warp-corner snap.
fn snap_radius_norm(frame: Rect) -> f32 {
    VERTEX_SNAP_PX / frame.width().min(frame.height()).max(1.0)
}

fn to_screen(frame: Rect, n: [f32; 2]) -> Pos2 {
    egui::pos2(
        frame.left() + n[0] * frame.width(),
        frame.top() + n[1] * frame.height(),
    )
}

fn to_norm(frame: Rect, s: Pos2) -> [f32; 2] {
    [
        (s.x - frame.left()) / frame.width().max(1.0),
        (s.y - frame.top()) / frame.height().max(1.0),
    ]
}

/// Commit `draw`'s points into `layer`'s `MaskGraph`, migrating a legacy
/// `warp.mask_polygon` lazily on this — its very first — second-polygon add
/// (spec bullet 1). Returns the new polygon's `NodeId`, or `None` if the
/// layer index is stale.
fn commit(cx: &mut SectionCx, draw: &MaskDraw) -> Option<crate::project::schema::NodeId> {
    let layer = cx.project.layers.get(draw.layer)?;
    let mut graph = layer.mask_graph.clone().unwrap_or_else(|| {
        MaskGraph::from_legacy(layer.warp.mask_polygon.clone(), layer.warp.mask_feather)
    });
    // A freshly drawn polygon starts with the same default feather the
    // legacy path seeds a new mask with (`WarpMesh::default`'s 0.02).
    let feather = 0.02;
    let new_id = match draw.op {
        MaskDrawOp::Subtract => graph.add_subtract_polygon(draw.points.clone(), feather),
        MaskDrawOp::Union => graph.add_union_polygon(draw.points.clone(), feather),
    };
    let m = cx
        .project
        .set_layer_mask_graph_mutation(draw.layer, Some(graph));
    cx.push_mutation(m);
    Some(new_id)
}

/// Close the in-progress draw, if any and if it has enough vertices
/// (`MaskDraw::can_close`) — shared by the overlay's own double-click
/// handling below and `ui::keymap`'s `Enter` (`KeyAction::ConfirmDraw`).
///
/// 007-T1.10: `Enter` used to be read directly in [`MaskDrawOverlay::input`]
/// (`resp.ctx.input(|i| i.key_pressed(egui::Key::Enter))`), which is the same
/// class of bug T2.5 found with `Space` and a focused mode pill — a
/// previously-focused button (e.g. the top bar's Undo) converts that same
/// `Enter` into a synthetic click before this overlay ever gets a look at
/// it, since the top bar renders earlier in the frame. `keymap::dispatch_egui`
/// now consumes `Enter` for `KeyAction::ConfirmDraw` at the very top of
/// `shell::show`, ahead of every widget, and calls this function directly;
/// the double-click path below is unaffected (a mouse gesture, not a key).
pub(crate) fn confirm_draw(cx: &mut SectionCx) -> bool {
    let can_close = cx
        .ui_state
        .mask_draw
        .as_ref()
        .is_some_and(MaskDraw::can_close);
    if !can_close {
        return false;
    }
    let Some(draw) = cx.ui_state.mask_draw.take() else {
        return false;
    };
    if let Some(new_id) = commit(cx, &draw) {
        cx.ui_state.selected_mask_node = Some(new_id);
        cx.select(Selection::Layer(draw.layer));
        true
    } else {
        false
    }
}

/// The draw-on-stage overlay. Always "active" (like `MaskOverlay` /
/// `SceneInput`) so it is offered a chance to look at `UiState.mask_draw`
/// regardless of mode; it paints and consumes input only while a session is
/// actually in flight.
pub struct MaskDrawOverlay;

impl StageOverlay for MaskDrawOverlay {
    fn id(&self) -> &'static str {
        "mask_draw"
    }

    fn active(&self, _mode: EditMode, _sel: &Selection) -> bool {
        true
    }

    fn paint(&self, painter: &Painter, frame: Rect, cx: &StageCx) {
        let Some(draw) = cx.mask_draw else {
            return;
        };
        let color = match draw.op {
            MaskDrawOp::Subtract => theme::MASK,
            MaskDrawOp::Union => theme::ACCENT,
        };
        let stroke = egui::Stroke::new(1.5, color);
        let screen_points: Vec<Pos2> = draw.points.iter().map(|p| to_screen(frame, *p)).collect();
        for pair in screen_points.windows(2) {
            painter.line_segment([pair[0], pair[1]], stroke);
        }
        for p in &screen_points {
            painter.circle_filled(*p, 4.0, color);
        }
        // Rubber-band edge from the last committed vertex to the live cursor.
        if let (Some(&last), Some(cursor)) = (
            screen_points.last(),
            painter.ctx().input(|i| i.pointer.hover_pos()),
        ) {
            painter.line_segment(
                [last, cursor],
                egui::Stroke::new(1.0, color.linear_multiply(0.6)),
            );
        }
        // Closing hint: draw the would-be closing edge once ≥ 3 points, so
        // the operator can see the shape before committing.
        if draw.points.len() >= 3 {
            painter.line_segment(
                [screen_points[screen_points.len() - 1], screen_points[0]],
                egui::Stroke::new(1.0, color.linear_multiply(0.4)),
            );
        }
    }

    fn input(&mut self, resp: &Response, frame: Rect, cx: &mut SectionCx) -> bool {
        if cx.ui_state.mask_draw.is_none() {
            return false;
        }

        // `Enter` closes via `confirm_draw` from `ui::keymap`'s top-of-frame
        // dispatch now (see that function's doc comment) — this overlay's
        // own `input()` only needs to handle the mouse gesture.
        let double_clicked = resp.double_clicked();
        let plain_click = resp.clicked() && !double_clicked;

        if double_clicked {
            confirm_draw(cx);
            return true;
        }

        if plain_click {
            if let Some(pos) = resp.ctx.input(|i| i.pointer.interact_pos()) {
                if frame.contains(pos) {
                    let point = to_norm(frame, pos);
                    let snap = snap_radius_norm(frame);
                    if let Some(draw) = cx.ui_state.mask_draw.as_mut() {
                        draw.push(point, snap);
                    }
                }
            }
            return true;
        }

        // Swallow every other gesture on the stage while drawing (drags,
        // other clicks) so nothing underneath (layer body drag, warp
        // corners) reacts mid-draw.
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn push_appends_points_in_click_order() {
        let mut draw = MaskDraw::start(0, MaskDrawOp::Subtract);
        draw.push([0.1, 0.1], 0.0);
        draw.push([0.5, 0.1], 0.0);
        draw.push([0.5, 0.5], 0.0);
        assert_eq!(draw.points, vec![[0.1, 0.1], [0.5, 0.1], [0.5, 0.5]]);
    }

    #[test]
    fn push_snaps_onto_an_existing_vertex_within_radius() {
        let mut draw = MaskDraw::start(0, MaskDrawOp::Union);
        draw.push([0.20, 0.20], 0.02);
        // A click 0.01 away (within the 0.02 snap radius) snaps exactly
        // onto the first vertex instead of adding a near-duplicate.
        draw.push([0.205, 0.205], 0.02);
        assert_eq!(draw.points.len(), 2);
        assert_eq!(draw.points[1], [0.20, 0.20]);
    }

    #[test]
    fn push_does_not_snap_outside_radius() {
        let mut draw = MaskDraw::start(0, MaskDrawOp::Subtract);
        draw.push([0.20, 0.20], 0.02);
        draw.push([0.40, 0.40], 0.02);
        assert_eq!(draw.points[1], [0.40, 0.40]);
    }

    #[test]
    fn can_close_requires_at_least_three_points() {
        let mut draw = MaskDraw::start(0, MaskDrawOp::Subtract);
        assert!(!draw.can_close());
        draw.push([0.0, 0.0], 0.0);
        draw.push([1.0, 0.0], 0.0);
        assert!(!draw.can_close());
        draw.push([0.5, 1.0], 0.0);
        assert!(draw.can_close());
    }

    #[test]
    fn snap_radius_norm_scales_with_the_shorter_frame_side() {
        let wide = Rect::from_min_size(Pos2::ZERO, egui::vec2(2000.0, 1000.0));
        let tall = Rect::from_min_size(Pos2::ZERO, egui::vec2(1000.0, 2000.0));
        // Both have a 1000px short side, so the normalised radius agrees.
        assert!((snap_radius_norm(wide) - snap_radius_norm(tall)).abs() < 1e-6);
        let small = Rect::from_min_size(Pos2::ZERO, egui::vec2(100.0, 100.0));
        assert!(snap_radius_norm(small) > snap_radius_norm(wide));
    }
}
