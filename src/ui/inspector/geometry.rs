//! 007-T1.3 — **Geometry**: where the layer lands on the wall.
//!
//! Spec §4 row 3. One section for the three surfaces that used to answer this
//! question in three places (006 §B0): the `Transform` sub-section, the
//! `Advanced → Placement` read-out with its two stub buttons, and
//! `Advanced → Mapping`'s rows × cols. The floating "Selection details"
//! window's corner read-out folds in here too.
//!
//! Corner positions are stored normalised (0–1 of the output frame). Operators
//! aim projectors in pixels, so every corner is shown as **px · %** — the
//! conversion is [`corner_readout`], kept pure so it is unit-testable without
//! a GPU or an egui context.
//!
//! 007-T3.4 — `LayerConfig.transform` is render-inert (see its doc comment
//! in `schema.rs`); placement is the mesh. The old Transform sub-section
//! (Position X/Y, Scale X/Y, Rotate — writing `Effect::Transform` via
//! `mutate_transform_effect`) is gone; [`placement_rows`] shows the same
//! shape of control (position / size / rotation) but derives every value
//! from `MeshSnapshot::bounds` and writes back through
//! `MeshSnapshot::translated` / `scaled_about` / `rotated_about`, exactly
//! like a Layer-mode stage drag does.

use egui::Ui;

use crate::project::command::MeshSnapshot;
use crate::project::schema::Project;
use crate::ui::primitives;
use crate::ui::{SectionCx, Selection};
use crate::windows::scene_editor::EditMode;
use crate::windows::theme;

use super::InspectorSection;

pub struct GeometrySection;

impl InspectorSection for GeometrySection {
    fn id(&self) -> &'static str {
        "geometry"
    }
    fn title(&self) -> &str {
        "Geometry"
    }
    fn glyph(&self) -> &'static str {
        "\u{2723}" // ✣
    }
    fn applies(&self, sel: &Selection, p: &Project) -> bool {
        match sel {
            Selection::Layer(i)
            | Selection::WarpCorner { layer: i, .. }
            | Selection::BezierHandle { layer: i, .. } => *i < p.layers.len(),
            _ => false,
        }
    }
    fn show(&mut self, ui: &mut Ui, cx: &mut SectionCx) {
        let Some(idx) = cx.selected_layer() else {
            return;
        };

        placement_rows(ui, cx, idx);
        ui.add_space(theme::SP_2);
        ui.separator();
        warp_kind_row(ui, cx, idx);
        corner_readout_rows(ui, cx, idx);
        grid_rows(ui, cx, idx);
        ui.add_space(theme::SP_1);
        actions_row(ui, cx, idx);
    }
}

// ---------------------------------------------------------------------------
// Placement — derived from the mesh (007-T3.4)
// ---------------------------------------------------------------------------

/// Placement read-outs derived from the mesh: centre, size, and rotation
/// via `MeshSnapshot::bounds`. `LayerConfig.transform` is render-inert
/// (see its doc comment in `schema.rs`) — placement is `warp` /
/// `bezier_mesh`, so these rows read and write the mesh directly, not
/// `Effect::Transform` (a separate, still render-active per-layer content
/// pan/zoom/rotate effect — untouched by this section).
///
/// Each row is an editable `drag_row` in output pixels (operators aim
/// projectors in pixels, same convention as [`corner_readout`]); a small
/// `%`-of-frame line sits under the Centre and Size pairs. Committing any
/// row composes translate → scale-about-new-centre → rotate-about-new-
/// centre against the pre-edit snapshot — the same order a Layer-mode
/// stage drag applies — and pushes one `TransformLayerMesh` mutation.
fn placement_rows(ui: &mut Ui, cx: &mut SectionCx, idx: usize) {
    let output = output_size(cx);
    let out_w = output.0.max(1) as f32;
    let out_h = output.1.max(1) as f32;

    let snapshot = MeshSnapshot::from_layer(&cx.project.layers[idx]);
    let (centre, size, rotation_deg) = snapshot.bounds();

    let cx_px = primitives::drag_row(
        ui,
        "geo_centre_x",
        "Centre X",
        centre[0] * out_w,
        (-2.0 * out_w)..=(2.0 * out_w),
        " px",
        out_w * 0.5,
    );
    let cy_px = primitives::drag_row(
        ui,
        "geo_centre_y",
        "Centre Y",
        centre[1] * out_h,
        (-2.0 * out_h)..=(2.0 * out_h),
        " px",
        out_h * 0.5,
    );
    pct_readout_line(ui, centre);

    let w_px = primitives::drag_row(
        ui,
        "geo_width",
        "Width",
        size[0] * out_w,
        1.0..=(4.0 * out_w),
        " px",
        out_w * 0.5,
    );
    let h_px = primitives::drag_row(
        ui,
        "geo_height",
        "Height",
        size[1] * out_h,
        1.0..=(4.0 * out_h),
        " px",
        out_h * 0.5,
    );
    pct_readout_line(ui, size);

    let rot = primitives::drag_row(
        ui,
        "geo_rotation",
        "Rotation",
        rotation_deg,
        -360.0..=360.0,
        "\u{00B0}",
        0.0,
    );

    if [cx_px, cy_px, w_px, h_px, rot].iter().all(|v| v.is_none()) {
        return;
    }

    let final_centre = [
        cx_px.map(|v| v / out_w).unwrap_or(centre[0]),
        cy_px.map(|v| v / out_h).unwrap_or(centre[1]),
    ];
    let final_size = [
        w_px.map(|v| v / out_w).unwrap_or(size[0]),
        h_px.map(|v| v / out_h).unwrap_or(size[1]),
    ];
    let final_rotation_deg = rot.unwrap_or(rotation_deg);

    // Same composition order a Layer-mode drag applies: translate to the
    // (possibly edited) centre, scale about that centre to the (possibly
    // edited) size — independently per axis, unlike the drag's uniform
    // ⇧-scale — then rotate about the same centre to the edited angle.
    let translated = snapshot.translated(final_centre[0] - centre[0], final_centre[1] - centre[1]);
    let scale_factor = [
        if size[0].abs() > 1e-6 {
            final_size[0] / size[0]
        } else {
            1.0
        },
        if size[1].abs() > 1e-6 {
            final_size[1] / size[1]
        } else {
            1.0
        },
    ];
    let scaled = translated.scaled_about(final_centre, scale_factor);
    let rotated = scaled.rotated_about(
        final_centre,
        (final_rotation_deg - rotation_deg).to_radians(),
    );

    let m = cx.project.transform_layer_mesh_mutation(idx, rotated);
    cx.push_mutation(m);
}

/// One small `≈ x %, y %` line under a Centre or Size row pair.
fn pct_readout_line(ui: &mut Ui, normalized: [f32; 2]) {
    ui.label(
        egui::RichText::new(format!(
            "\u{2248} {:.1} %, {:.1} % of frame",
            normalized[0] * 100.0,
            normalized[1] * 100.0
        ))
        .small()
        .color(theme::TEXT_TERTIARY),
    );
}

// ---------------------------------------------------------------------------
// Warp kind + corner read-outs
// ---------------------------------------------------------------------------

fn warp_kind_row(ui: &mut Ui, cx: &mut SectionCx, idx: usize) {
    let has_bezier = cx.project.layers[idx].bezier_mesh.is_some();
    ui.horizontal(|ui| {
        ui.set_min_height(theme::ROW_H);
        ui.label(egui::RichText::new("Warp").color(theme::TEXT_SECONDARY));
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            // The toggle is declared now and disabled: spec §6 makes
            // corner-pin ↔ bezier a Geometry-section switch, but the stage
            // handles for it land in 007-T3.1. A disabled control that names
            // its task beats an absent one — the operator can see the road.
            ui.add_enabled(false, egui::Button::new("Bezier"))
                .on_disabled_hover_text(
                    "Bezier warp editing lands in 007-T3.1. The mesh is already \
                     in the schema and the renderer honours it.",
                );
            primitives::chip(ui, "Corner-pin", theme::MESH);
        });
    });
    if has_bezier {
        ui.label(
            egui::RichText::new("This layer carries a bezier mesh; handles arrive with T3.1.")
                .small()
                .color(theme::TEXT_TERTIARY),
        );
    }
}

/// Convert a normalised warp-grid position to the two units an operator
/// actually reads: pixels on the output, and percent of the output extent.
///
/// Pure — no egui, no project. `output` of `(0, 0)` yields `0.0` pixels
/// rather than NaN, so a pre-bring-up frame renders `0 px · 50 %` instead of
/// `NaN px`.
pub fn corner_readout(norm: [f32; 2], output: (u32, u32)) -> ([f32; 2], [f32; 2]) {
    let px = [norm[0] * output.0 as f32, norm[1] * output.1 as f32];
    let pct = [norm[0] * 100.0, norm[1] * 100.0];
    (px, pct)
}

/// The four outer vertices of the warp grid, in reading order.
/// `rows`/`cols` count *cells*, so the grid is `(rows + 1) × (cols + 1)`
/// vertices and the far corner is `[rows][cols]`.
fn outer_corners(rows: usize, cols: usize) -> [(&'static str, usize, usize); 4] {
    [
        ("TL", 0, 0),
        ("TR", 0, cols),
        ("BL", rows, 0),
        ("BR", rows, cols),
    ]
}

fn corner_readout_rows(ui: &mut Ui, cx: &mut SectionCx, idx: usize) {
    let output = output_size(cx);
    let warp = &cx.project.layers[idx].warp;
    let rows = warp.rows as usize;
    let cols = warp.cols as usize;
    let selected_corner = match cx.selection {
        Selection::WarpCorner { corner, .. } => Some(corner),
        _ => None,
    };

    for (name, r, c) in outer_corners(rows, cols) {
        let Some(pos) = warp.grid.get(r).and_then(|row| row.get(c)).copied() else {
            continue;
        };
        let (px, pct) = corner_readout(pos, output);
        let is_selected = selected_corner == Some((r, c));
        ui.horizontal(|ui| {
            ui.set_min_height(theme::ROW_H);
            let label_color = if is_selected {
                theme::ACCENT
            } else {
                theme::TEXT_SECONDARY
            };
            ui.label(egui::RichText::new(name).color(label_color));
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                ui.label(
                    egui::RichText::new(format!(
                        "{:.0}, {:.0} px \u{00B7} {:.1}, {:.1} %",
                        px[0], px[1], pct[0], pct[1]
                    ))
                    .monospace()
                    .color(theme::TEXT_PRIMARY),
                );
            });
        });
    }
}

/// Output framebuffer size for the px read-out: the project's authored
/// resolution when it has one, else the live frame size `app.rs` reports.
fn output_size(cx: &SectionCx) -> (u32, u32) {
    cx.project
        .output_resolution
        .unwrap_or(cx.inputs.output_size)
}

// ---------------------------------------------------------------------------
// Grid detail
// ---------------------------------------------------------------------------

fn grid_rows(ui: &mut Ui, cx: &mut SectionCx, idx: usize) {
    let warp = &cx.project.layers[idx].warp;
    let cur_rows = warp.rows.max(1);
    let cur_cols = warp.cols.max(1);

    let new_rows = primitives::drag_row(
        ui,
        "geo_rows",
        "Grid rows",
        cur_rows as f32,
        1.0..=8.0,
        "",
        1.0,
    );
    let new_cols = primitives::drag_row(
        ui,
        "geo_cols",
        "Grid cols",
        cur_cols as f32,
        1.0..=8.0,
        "",
        1.0,
    );
    if new_rows.is_none() && new_cols.is_none() {
        return;
    }
    let r = new_rows
        .map(|v| v.round().max(1.0) as u32)
        .unwrap_or(cur_rows);
    let c = new_cols
        .map(|v| v.round().max(1.0) as u32)
        .unwrap_or(cur_cols);
    if r != cur_rows || c != cur_cols {
        let m = cx.project.set_layer_warp_dimensions_mutation(idx, r, c);
        cx.push_mutation(m);
    }
}

// ---------------------------------------------------------------------------
// Reset + edit-mode actions
// ---------------------------------------------------------------------------

/// Every grid vertex's identity position, as `(r, c, [u, v])`.
///
/// Pure and total: this is what "Reset all corners" means, independent of the
/// current grid, so the mutation set it produces can be asserted in a test
/// without building a `Project`.
pub fn reset_all_corner_targets(rows: u32, cols: u32) -> Vec<(usize, usize, [f32; 2])> {
    let rows = rows.max(1) as usize;
    let cols = cols.max(1) as usize;
    let mut out = Vec::with_capacity((rows + 1) * (cols + 1));
    for r in 0..=rows {
        for c in 0..=cols {
            out.push((r, c, [c as f32 / cols as f32, r as f32 / rows as f32]));
        }
    }
    out
}

/// 007-T3.3 — single-corner reset target: the corner's position in the
/// identity grid, `[c/cols, r/rows]`. Extracted from the "Reset corner"
/// button so the stage's `⌘⌫` shortcut (`ui/stage/mod.rs`) can reuse the
/// exact same math without depending on the button's egui-widget wiring.
pub fn corner_reset_target(rows: u32, cols: u32, r: usize, c: usize) -> [f32; 2] {
    let (rows, cols) = (rows.max(1) as f32, cols.max(1) as f32);
    [c as f32 / cols, r as f32 / rows]
}

/// 007-T3.3 — push one `SetLayerWarpCorner` mutation per grid vertex,
/// resetting the whole mesh to identity. Shared by the "Reset all
/// corners…" confirm button below and the stage's Warp-mode right-click
/// "Reset all corners" menu item, so the two gestures can never drift apart.
pub fn push_reset_all_corners(cx: &mut SectionCx, idx: usize) {
    let Some(warp) = cx.project.layers.get(idx).map(|l| l.warp.clone()) else {
        return;
    };
    for (r, c, target) in reset_all_corner_targets(warp.rows, warp.cols) {
        let in_range = warp.grid.get(r).is_some_and(|row| c < row.len());
        if !in_range {
            continue;
        }
        let m = cx.project.set_layer_warp_corner_mutation(idx, r, c, target);
        cx.push_mutation(m);
    }
}

fn actions_row(ui: &mut Ui, cx: &mut SectionCx, idx: usize) {
    let confirm_id = ui.id().with("rmap_reset_all_corners_confirm");
    let confirming: bool = ui.memory(|m| m.data.get_temp(confirm_id).unwrap_or(false));

    ui.horizontal(|ui| {
        if ui
            .button("Edit warp (W)")
            .on_hover_text("Drag the corners on the stage")
            .clicked()
        {
            cx.set_mode(EditMode::Warp);
        }
        if let Selection::WarpCorner {
            layer,
            corner: (r, c),
        } = cx.selection
        {
            let resp = ui
                .button("Reset corner")
                .on_hover_text("Keyboard: \u{2318}\u{232B}");
            if resp.clicked() {
                let warp = &cx.project.layers[layer].warp;
                let target = corner_reset_target(warp.rows, warp.cols, r, c);
                let m = cx
                    .project
                    .set_layer_warp_corner_mutation(layer, r, c, target);
                cx.push_mutation(m);
            }
        }
    });

    if confirming {
        ui.horizontal(|ui| {
            ui.label(
                egui::RichText::new("Reset every corner to the identity grid?")
                    .small()
                    .color(theme::WARNING),
            );
            if ui
                .button(egui::RichText::new("Reset").color(theme::DESTRUCTIVE))
                .clicked()
            {
                push_reset_all_corners(cx, idx);
                ui.memory_mut(|m| m.data.insert_temp(confirm_id, false));
            }
            if ui.button("Cancel").clicked() {
                ui.memory_mut(|m| m.data.insert_temp(confirm_id, false));
            }
        });
    } else if ui.button("Reset all corners\u{2026}").clicked() {
        ui.memory_mut(|m| m.data.insert_temp(confirm_id, true));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn corner_readout_converts_to_px_and_percent() {
        let (px, pct) = corner_readout([0.25, 0.5], (1920, 1080));
        assert_eq!(px, [480.0, 540.0]);
        assert_eq!(pct, [25.0, 50.0]);
    }

    #[test]
    fn corner_readout_survives_a_zero_output() {
        // Pre-bring-up frames report (0, 0). The read-out must render, not NaN.
        let (px, pct) = corner_readout([0.5, 0.5], (0, 0));
        assert_eq!(px, [0.0, 0.0]);
        assert_eq!(pct, [50.0, 50.0]);
        assert!(px.iter().all(|v| v.is_finite()));
    }

    #[test]
    fn reset_targets_cover_every_vertex_of_the_mesh() {
        // rows/cols count cells, so a 2×3 mesh has 3×4 = 12 vertices.
        let targets = reset_all_corner_targets(2, 3);
        assert_eq!(targets.len(), 12);
        assert_eq!(targets.first().unwrap().2, [0.0, 0.0], "TL is the origin");
        assert_eq!(
            targets.last().unwrap().2,
            [1.0, 1.0],
            "BR is the far corner"
        );
        // Interior vertices are evenly spaced in both axes.
        let mid = targets.iter().find(|(r, c, _)| *r == 1 && *c == 2).unwrap();
        assert!((mid.2[0] - 2.0 / 3.0).abs() < 1e-6);
        assert!((mid.2[1] - 0.5).abs() < 1e-6);
    }

    #[test]
    fn reset_targets_clamp_a_degenerate_mesh() {
        // rows = 0 would divide by zero; the helper clamps to one cell.
        let targets = reset_all_corner_targets(0, 0);
        assert_eq!(targets.len(), 4);
        assert!(
            targets
                .iter()
                .all(|(_, _, p)| p.iter().all(|v| v.is_finite()))
        );
    }

    // ── 007-T3.3: corner_reset_target ─────────────────────────────────────

    #[test]
    fn corner_reset_target_is_the_identity_grid_position() {
        assert_eq!(corner_reset_target(2, 3, 0, 0), [0.0, 0.0]);
        assert_eq!(corner_reset_target(2, 3, 2, 3), [1.0, 1.0]);
        assert_eq!(corner_reset_target(2, 3, 1, 2), [2.0 / 3.0, 0.5]);
    }

    #[test]
    fn corner_reset_target_clamps_a_degenerate_mesh() {
        let t = corner_reset_target(0, 0, 0, 0);
        assert!(t.iter().all(|v| v.is_finite()));
    }

    #[test]
    fn outer_corners_are_the_four_extremes() {
        assert_eq!(
            outer_corners(2, 3),
            [("TL", 0, 0), ("TR", 0, 3), ("BL", 2, 0), ("BR", 2, 3)]
        );
    }
}
