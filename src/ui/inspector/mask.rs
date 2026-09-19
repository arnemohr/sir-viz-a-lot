//! 007-T1.3 — **Mask**: the polygon that decides what of the layer survives.
//!
//! Spec §4 row 4. Pre-007 this content sat four disclosure levels deep
//! (`Controls → Selected layer → Advanced → Mapping`) and the `Edit mask`
//! button next to it logged a line and did nothing (006 §B4). Both are fixed
//! here: one card, and the button sets [`EditMode::Mask`].
//!
//! The clear-mask confirm carries the FX warning explicitly. An `FxLayer`
//! with an empty polygon renders *nothing* — the SDF the shader samples is the
//! mask — which is the exact surprise behind "I created an FX layer and
//! apparently it has some kind of mask" (006 §B0).

use egui::Ui;

use crate::project::schema::{LayerKind, Project, ZoneRole};
use crate::ui::primitives;
use crate::ui::{SectionCx, Selection};
use crate::windows::scene_editor::EditMode;
use crate::windows::theme;

use super::InspectorSection;

pub struct MaskSection;

impl InspectorSection for MaskSection {
    fn id(&self) -> &'static str {
        "mask"
    }
    fn title(&self) -> &str {
        "Mask"
    }
    fn glyph(&self) -> &'static str {
        "\u{2B21}" // ⬡
    }
    fn applies(&self, sel: &Selection, p: &Project) -> bool {
        match sel {
            Selection::Layer(i) | Selection::MaskVertex { layer: i, .. } => *i < p.layers.len(),
            _ => false,
        }
    }
    fn show(&mut self, ui: &mut Ui, cx: &mut SectionCx) {
        let Some(idx) = cx.selected_layer() else {
            return;
        };

        summary_row(ui, cx, idx);
        feather_row(ui, cx, idx);
        zone_role_row(ui, cx, idx);
        ui.add_space(theme::SP_1);
        template_row(ui, cx, idx);
        selected_vertex_rows(ui, cx);
        mask_graph_note(ui, cx, idx);
        ui.add_space(theme::SP_1);
        actions_row(ui, cx, idx);
    }
}

// ---------------------------------------------------------------------------
// Read-outs
// ---------------------------------------------------------------------------

/// Copy for the vertex-count row. A polygon under three vertices is not a
/// mask — saying so beats a bare count the operator has to interpret.
pub fn vertex_summary(count: usize) -> String {
    match count {
        0 => "none".to_string(),
        n if n < 3 => format!("{n} \u{00B7} needs \u{2265} 3"),
        n => format!("{n} \u{00B7} active"),
    }
}

fn summary_row(ui: &mut Ui, cx: &mut SectionCx, idx: usize) {
    let count = cx.project.layers[idx].warp.mask_polygon.len();
    ui.horizontal(|ui| {
        ui.set_min_height(theme::ROW_H);
        ui.label(egui::RichText::new("Vertices").color(theme::TEXT_SECONDARY));
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            let color = if count >= 3 {
                theme::MASK
            } else {
                theme::TEXT_TERTIARY
            };
            primitives::chip(ui, &vertex_summary(count), color);
        });
    });

    if count == 0 && matches!(cx.project.layers[idx].kind, LayerKind::FxLayer { .. }) {
        ui.label(
            egui::RichText::new(
                "This FX layer has no mask, so it renders nothing. Pick a template below.",
            )
            .small()
            .color(theme::WARNING),
        );
    }
}

fn feather_row(ui: &mut Ui, cx: &mut SectionCx, idx: usize) {
    let feather = cx.project.layers[idx].warp.mask_feather;
    if let Some(new) =
        primitives::slider_row(ui, "mask_feather", "Feather", feather, 0.0..=0.25, "", 0.02)
    {
        let m = cx.project.set_layer_mask_feather_mutation(idx, new);
        cx.push_mutation(m);
    }
}

fn zone_role_label(role: Option<ZoneRole>) -> &'static str {
    match role {
        None => "None",
        Some(ZoneRole::Window) => "Window",
        Some(ZoneRole::Portal) => "Portal",
        Some(ZoneRole::Void) => "Void",
        Some(ZoneRole::Spill) => "Spill",
        Some(ZoneRole::Edge) => "Edge",
        Some(ZoneRole::Highlight) => "Highlight",
        Some(ZoneRole::LightSource) => "Light source",
    }
}

fn zone_role_row(ui: &mut Ui, cx: &mut SectionCx, idx: usize) {
    let current = cx.project.layers[idx].warp.zone_role;
    let mut staged: Option<Option<ZoneRole>> = None;
    ui.horizontal(|ui| {
        ui.set_min_height(theme::ROW_H);
        ui.label(egui::RichText::new("Zone role").color(theme::TEXT_SECONDARY));
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            egui::ComboBox::from_id_salt(("rmap_zone_role", idx))
                .selected_text(zone_role_label(current))
                .show_ui(ui, |ui| {
                    for role in [
                        None,
                        Some(ZoneRole::Window),
                        Some(ZoneRole::Portal),
                        Some(ZoneRole::Void),
                        Some(ZoneRole::Spill),
                        Some(ZoneRole::Edge),
                        Some(ZoneRole::Highlight),
                        Some(ZoneRole::LightSource),
                    ] {
                        if ui
                            .selectable_label(current == role, zone_role_label(role))
                            .clicked()
                        {
                            staged = Some(role);
                        }
                    }
                });
        });
    });
    if let Some(new) = staged {
        if new != current {
            let m = cx.project.set_mask_zone_role_mutation(idx, new);
            cx.push_mutation(m);
        }
    }
}

// ---------------------------------------------------------------------------
// Templates
// ---------------------------------------------------------------------------

/// Short operator-facing label for a zone template id.
///
/// The ids are kebab-case slugs (`window-rectangle`, `arch-portal`, …) that
/// read as a stack trace in a button row. A glyph row would be tighter, but
/// egui's bundled font has no `▭` / `∩` / `●` at button size — a driven
/// capture showed four identical tofu boxes — so the labels are words.
pub fn template_label(id: &str) -> &'static str {
    match id {
        "window-rectangle" => "Window",
        "arch-portal" => "Arch",
        "circle-spotlight" => "Circle",
        "void-block" => "Void",
        _ => "Shape",
    }
}

fn template_row(ui: &mut Ui, cx: &mut SectionCx, idx: usize) {
    ui.horizontal(|ui| {
        ui.label(egui::RichText::new("Templates").color(theme::TEXT_SECONDARY));
        for (name, build) in crate::project::zone_templates::all_templates() {
            if ui
                .small_button(template_label(name))
                .on_hover_text(name)
                .clicked()
            {
                let m = cx.project.set_layer_mask_polygon_mutation(idx, build());
                cx.push_mutation(m);
            }
        }
    });
}

// ---------------------------------------------------------------------------
// Selected vertex
// ---------------------------------------------------------------------------

fn selected_vertex_rows(ui: &mut Ui, cx: &mut SectionCx) {
    let Selection::MaskVertex { layer, vertex } = cx.selection else {
        return;
    };
    let Some(pos) = cx
        .project
        .layers
        .get(layer)
        .and_then(|l| l.warp.mask_polygon.get(vertex))
        .copied()
    else {
        return;
    };
    ui.separator();
    ui.horizontal(|ui| {
        ui.set_min_height(theme::ROW_H);
        ui.label(egui::RichText::new(format!("Vertex {vertex}")).color(theme::MASK));
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            if ui
                .small_button("Delete")
                .on_hover_text("Remove this vertex from the polygon")
                .clicked()
            {
                let m = cx
                    .project
                    .set_remove_layer_mask_vertex_mutation(layer, vertex);
                cx.push_mutation(m);
                cx.select(Selection::Layer(layer));
            }
            ui.label(
                egui::RichText::new(format!("{:.4}, {:.4}", pos[0], pos[1]))
                    .monospace()
                    .color(theme::TEXT_PRIMARY),
            );
        });
    });
}

/// P7.4.1's composable mask graph supersedes the flat polygon when present.
/// The node list is 007-T3.2; until then say so, rather than silently editing
/// a polygon the renderer is ignoring.
fn mask_graph_note(ui: &mut Ui, cx: &mut SectionCx, idx: usize) {
    if cx.project.layers[idx].mask_graph.is_none() {
        return;
    }
    ui.label(
        egui::RichText::new(
            "This layer has a mask graph; its node list (Subtract / Union) lands in 007-T3.2.",
        )
        .small()
        .color(theme::TEXT_TERTIARY),
    );
}

// ---------------------------------------------------------------------------
// Actions
// ---------------------------------------------------------------------------

fn actions_row(ui: &mut Ui, cx: &mut SectionCx, idx: usize) {
    let confirm_id = ui.id().with("rmap_clear_mask_confirm");
    let confirming: bool = ui.memory(|m| m.data.get_temp(confirm_id).unwrap_or(false));
    let is_fx = matches!(cx.project.layers[idx].kind, LayerKind::FxLayer { .. });
    let has_mask = !cx.project.layers[idx].warp.mask_polygon.is_empty();

    ui.horizontal(|ui| {
        if ui
            .button("Edit mask (M)")
            .on_hover_text("Drag the vertices on the stage")
            .clicked()
        {
            cx.set_mode(EditMode::Mask);
        }
        if !confirming
            && ui
                .add_enabled(has_mask, egui::Button::new("Clear mask\u{2026}"))
                .clicked()
        {
            ui.memory_mut(|m| m.data.insert_temp(confirm_id, true));
        }
    });

    if !confirming {
        return;
    }
    let warning = if is_fx {
        "Clear the mask? An FX layer with no mask renders nothing."
    } else {
        "Clear the mask? The whole layer will show."
    };
    ui.label(egui::RichText::new(warning).small().color(if is_fx {
        theme::DESTRUCTIVE
    } else {
        theme::WARNING
    }));
    ui.horizontal(|ui| {
        if ui
            .button(egui::RichText::new("Clear").color(theme::DESTRUCTIVE))
            .clicked()
        {
            let m = cx.project.set_layer_mask_polygon_mutation(idx, Vec::new());
            cx.push_mutation(m);
            ui.memory_mut(|m| m.data.insert_temp(confirm_id, false));
        }
        if ui.button("Cancel").clicked() {
            ui.memory_mut(|m| m.data.insert_temp(confirm_id, false));
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn vertex_summary_names_the_three_vertex_floor() {
        assert_eq!(vertex_summary(0), "none");
        assert!(vertex_summary(2).contains("\u{2265} 3"));
        assert!(vertex_summary(4).contains("active"));
    }

    #[test]
    fn every_shipped_template_has_its_own_label() {
        let ids: Vec<&str> = crate::project::zone_templates::all_templates()
            .into_iter()
            .map(|(name, _)| name)
            .collect();
        let mut labels: Vec<&str> = ids.iter().map(|id| template_label(id)).collect();
        assert!(
            labels.iter().all(|l| *l != "Shape"),
            "a shipped template fell through to the fallback label: {ids:?}",
        );
        labels.sort_unstable();
        let before = labels.len();
        labels.dedup();
        assert_eq!(before, labels.len(), "two templates share a label");
    }
}
