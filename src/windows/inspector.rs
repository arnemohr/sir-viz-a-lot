//! 003-T3.3 + 007-T0.5 — sub-object read-outs for the selected warp corner
//! or mask vertex.
//!
//! Pre-007 this was a floating "Selection details" `egui::Window` that popped
//! over the canvas the moment you clicked a vertex. It is now a *body*,
//! mounted by `ui::inspector::legacy::LegacySelectionDetails` at the top of
//! the docked inspector — same content, no window, no canvas jump. 007-T1.3
//! folds it into the real `geometry.rs` / `mask.rs` sections and deletes this
//! file.
//!
//! - `WarpCorner` — read-only coords + **Reset this corner**.
//! - `MaskVertex` — read-only coords (editing is a canvas drag).
//!
//! Every other `Selection` variant renders nothing: the caller filters, and a
//! catch-all early return keeps a future re-routing from duplicating controls
//! that live in a different section.

use egui::Ui;

use crate::project::schema::Project;
use crate::ui::Selection;
use crate::windows::control_panel::ControlPanelState;

/// Render the sub-object read-out for `selection`.
pub fn show(ui: &mut Ui, project: &mut Project, st: &mut ControlPanelState, selection: Selection) {
    match selection {
        Selection::WarpCorner {
            layer,
            corner: (r, c),
        } => show_warp_corner(ui, project, st, layer, r, c),
        Selection::MaskVertex { layer, vertex } => show_mask_vertex(ui, project, layer, vertex),
        _ => {}
    }
}

// ---------------------------------------------------------------------------
// Layer selection — handled in `windows::controls` since P1.UX. See the
// `Selection::Layer(_)` early-return in `show` above and the
// `show_transform_section` / `show_placement_section` helpers in
// `controls.rs`. The pre-P1.UX `show_layer` body lived here.
// ---------------------------------------------------------------------------

// ---------------------------------------------------------------------------
// WarpCorner selection
// ---------------------------------------------------------------------------

fn show_warp_corner(
    ui: &mut Ui,
    project: &mut Project,
    st: &mut ControlPanelState,
    layer_idx: usize,
    r: usize,
    c: usize,
) {
    ui.strong(format!("Layer {layer_idx}, corner ({r}, {c})"));
    ui.separator();

    let Some(layer) = project.layers.get(layer_idx) else {
        return;
    };
    let Some(row) = layer.warp.grid.get(r) else {
        return;
    };
    let Some(pos) = row.get(c) else {
        return;
    };
    let (x, y) = (pos[0], pos[1]);

    ui.label(format!("x: {x:.4}"));
    ui.label(format!("y: {y:.4}"));

    ui.add_space(4.0);

    if ui.button("Reset this corner").clicked() {
        let rows = layer.warp.rows;
        let cols = layer.warp.cols;
        let u = if cols == 0 {
            0.0
        } else {
            c as f32 / cols as f32
        };
        let v = if rows == 0 {
            0.0
        } else {
            r as f32 / rows as f32
        };
        let identity_position = [u, v];
        let m = project.set_layer_warp_corner_mutation(layer_idx, r, c, identity_position);
        st.pending_mutations.push(m);
    }
}

// ---------------------------------------------------------------------------
// MaskVertex selection
// ---------------------------------------------------------------------------

fn show_mask_vertex(ui: &mut Ui, project: &Project, layer_idx: usize, idx: usize) {
    ui.strong(format!("Layer {layer_idx}, mask vertex {idx}"));
    ui.separator();

    let Some(layer) = project.layers.get(layer_idx) else {
        return;
    };
    let Some(pos) = layer.warp.mask_polygon.get(idx) else {
        return;
    };
    let (x, y) = (pos[0], pos[1]);

    ui.label(format!("x: {x:.4}"));
    ui.label(format!("y: {y:.4}"));
    ui.label("(drag the vertex in the canvas to edit)");
}

// ---------------------------------------------------------------------------
// Tests
// ---------------------------------------------------------------------------

#[cfg(test)]
mod tests {
    use super::*;

    /// The `Selection::Layer(0)` variant is the one read in `show_layer`.
    /// This test confirms the dispatch shape compiles and the variant
    /// carries the expected index.
    #[test]
    fn selection_layer_variant_round_trips() {
        let sel = Selection::Layer(0);
        assert!(matches!(sel, Selection::Layer(0)));
        match sel {
            Selection::Layer(idx) => assert_eq!(idx, 0),
            _ => panic!("expected Selection::Layer"),
        }
    }

    /// The `Selection::WarpCorner` variant carries the expected layer + (r, c).
    #[test]
    fn selection_warp_corner_variant() {
        let sel = Selection::WarpCorner {
            layer: 2,
            corner: (1, 0),
        };
        match sel {
            Selection::WarpCorner {
                layer,
                corner: (r, c),
            } => {
                assert_eq!(layer, 2);
                assert_eq!(r, 1);
                assert_eq!(c, 0);
            }
            _ => panic!("expected Selection::WarpCorner"),
        }
    }

    /// `Selection::MaskVertex` round-trips.
    #[test]
    fn selection_mask_vertex_variant() {
        let sel = Selection::MaskVertex {
            layer: 1,
            vertex: 3,
        };
        match sel {
            Selection::MaskVertex { layer, vertex } => {
                assert_eq!(layer, 1);
                assert_eq!(vertex, 3);
            }
            _ => panic!("expected Selection::MaskVertex"),
        }
    }

    /// Reset-corner identity formula: for a 1×1 grid (rows=cols=1),
    /// corner (0,0) → [0.0, 0.0], corner (0,1) → [1.0, 0.0], etc.
    #[test]
    fn warp_corner_identity_formula() {
        let rows = 1u32;
        let cols = 1u32;
        let cases = [
            (0usize, 0usize, [0.0f32, 0.0f32]),
            (0, 1, [1.0, 0.0]),
            (1, 0, [0.0, 1.0]),
            (1, 1, [1.0, 1.0]),
        ];
        for (r, c, expected) in cases {
            let u = if cols == 0 {
                0.0
            } else {
                c as f32 / cols as f32
            };
            let v = if rows == 0 {
                0.0
            } else {
                r as f32 / rows as f32
            };
            let pos = [u, v];
            assert_eq!(
                pos, expected,
                "identity mismatch at ({r},{c}): got {pos:?}, expected {expected:?}"
            );
        }
    }
}
