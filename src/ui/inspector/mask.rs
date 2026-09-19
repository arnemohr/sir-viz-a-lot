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
            Selection::Layer(i)
            | Selection::MaskVertex { layer: i, .. }
            | Selection::MaskGraphVertex { layer: i, .. } => *i < p.layers.len(),
            _ => false,
        }
    }
    fn show(&mut self, ui: &mut Ui, cx: &mut SectionCx) {
        let Some(idx) = cx.selected_layer() else {
            return;
        };

        // 007-T3.2 — a `MaskGraph` supersedes the legacy flat polygon
        // (`schema.rs`'s `LayerConfig.mask_graph` doc comment). Once a
        // layer has one, the node list is the mask-editing surface; the
        // legacy vertex-count / feather / template rows below only ever
        // apply to `warp.mask_polygon`, which the graph has taken over.
        if cx.project.layers[idx].mask_graph.is_some() {
            zone_role_row(ui, cx, idx);
            ui.add_space(theme::SP_1);
            graph::node_list(ui, cx, idx);
            ui.add_space(theme::SP_1);
            graph::add_buttons_row(ui, cx, idx);
            graph::selected_graph_vertex_rows(ui, cx);
            ui.add_space(theme::SP_1);
            graph::actions_row(ui, cx, idx);
            return;
        }

        summary_row(ui, cx, idx);
        feather_row(ui, cx, idx);
        zone_role_row(ui, cx, idx);
        ui.add_space(theme::SP_1);
        template_row(ui, cx, idx);
        selected_vertex_rows(ui, cx);
        ui.add_space(theme::SP_1);
        // 007-T3.2 — `+ Subtract polygon` / `+ Union polygon` / key buttons
        // are visible here too: they are what *creates* the graph (lazy
        // migration on this, the first, add — spec bullet 1). Gating them
        // behind `mask_graph.is_some()` would make the graph editor
        // unreachable from a fresh layer.
        graph::add_buttons_row(ui, cx, idx);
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
    if let Some(new) = primitives::slider_row(
        ui,
        "mask_feather",
        "Feather",
        feather,
        0.0..=0.25,
        "",
        Some(0.02),
        Some(crate::windows::glossary::GlossaryTerm::MaskFeather),
    ) {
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

// ---------------------------------------------------------------------------
// 007-T3.2 — MaskGraph node list
// ---------------------------------------------------------------------------

/// The node-list UI for layers whose mask has grown past a single polygon
/// (`LayerConfig.mask_graph.is_some()`). Kept in its own `mod` rather than
/// inline in this file's top-level functions purely to keep the legacy
/// (`warp.mask_polygon`) and graph code paths visually separate — they never
/// run in the same frame (`MaskSection::show` branches on which one applies).
mod graph {
    use crate::project::mask_graph::MaskGraphRowKind;
    use crate::project::schema::NodeId;
    use crate::ui::stage::mask_draw::{MaskDraw, MaskDrawOp};
    use crate::ui::{SectionCx, Selection};
    use crate::windows::theme;
    use egui::Ui;

    /// Team's own driven-capture experience elsewhere in this file
    /// (`template_label`'s doc comment: "egui's bundled font has no ▭ / ∩ /
    /// ● at button size") is why these are words, not the spec's example
    /// glyphs (`▭ ⊖ ⊕ ⌐ ☼ ◈`) — none of which this codebase has verified
    /// render cleanly, unlike `⬡`/`◈`/`▸`/`≡`, which are already shipped
    /// elsewhere in the inspector.
    fn row_label(kind: MaskGraphRowKind) -> &'static str {
        match kind {
            MaskGraphRowKind::Base => "Base",
            MaskGraphRowKind::Subtract => "Subtract",
            MaskGraphRowKind::Union => "Union",
            MaskGraphRowKind::Inverse => "Invert",
            MaskGraphRowKind::LumaKey => "Luma key",
            MaskGraphRowKind::ChromaKey => "Chroma key",
        }
    }

    /// One row per `MaskGraph` node (`display_rows`' root-to-leaf order),
    /// each selectable, with a per-row feather slider (polygon rows only)
    /// and a `Delete` button.
    pub fn node_list(ui: &mut Ui, cx: &mut SectionCx, idx: usize) {
        let Some(graph) = cx.project.layers[idx].mask_graph.clone() else {
            return;
        };
        let rows = graph.display_rows();
        let selected = cx.ui_state.selected_mask_node;
        let no_rows = rows.is_empty();

        for row in rows {
            ui.horizontal(|ui| {
                ui.set_min_height(theme::ROW_H);
                let is_selected = selected == Some(row.id);
                let label = match row.polygon {
                    Some((_, count, _)) => {
                        format!("{} \u{00B7} {count} vertices", row_label(row.kind))
                    }
                    None => row_label(row.kind).to_string(),
                };
                let color = if is_selected {
                    theme::ACCENT
                } else {
                    theme::MASK
                };
                if ui
                    .selectable_label(is_selected, egui::RichText::new(label).color(color))
                    .clicked()
                {
                    cx.ui_state.selected_mask_node = if is_selected { None } else { Some(row.id) };
                }
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    if ui
                        .small_button("Delete")
                        .on_hover_text("Remove this node from the mask graph")
                        .clicked()
                    {
                        let mut new_graph = graph.clone();
                        new_graph.remove_node(row.id);
                        let m = cx
                            .project
                            .set_layer_mask_graph_mutation(idx, Some(new_graph));
                        cx.push_mutation(m);
                        if cx.ui_state.selected_mask_node == Some(row.id) {
                            cx.ui_state.selected_mask_node = None;
                        }
                    }
                });
            });

            if selected != Some(row.id) {
                continue;
            }

            match row.polygon {
                Some((poly_id, _, feather)) => {
                    if let Some(new) = crate::ui::primitives::slider_row(
                        ui,
                        &format!("mask_graph_feather_{poly_id}"),
                        "Feather",
                        feather,
                        0.0..=0.25,
                        "",
                        Some(0.02),
                        None,
                    ) {
                        let mut new_graph = graph.clone();
                        new_graph.set_feather(poly_id, new);
                        let m = cx
                            .project
                            .set_layer_mask_graph_mutation(idx, Some(new_graph));
                        cx.push_mutation(m);
                    }
                }
                None => {
                    if row.kind == MaskGraphRowKind::LumaKey {
                        key_rows_luma(ui, cx, idx, &graph, row.id);
                    } else if row.kind == MaskGraphRowKind::ChromaKey {
                        key_rows_chroma(ui, cx, idx, &graph, row.id);
                    }
                }
            }
        }

        if no_rows {
            ui.label(
                egui::RichText::new("No mask nodes.")
                    .small()
                    .color(theme::TEXT_TERTIARY),
            );
        }
    }

    fn key_rows_luma(
        ui: &mut Ui,
        cx: &mut SectionCx,
        idx: usize,
        graph: &crate::project::schema::MaskGraph,
        id: NodeId,
    ) {
        let Some((threshold, softness)) = graph.luma_key(id) else {
            return;
        };
        if let Some(new) = crate::ui::primitives::slider_row(
            ui,
            &format!("mask_graph_luma_threshold_{id}"),
            "Threshold",
            threshold,
            0.0..=1.0,
            "",
            Some(0.5),
            None,
        ) {
            let mut new_graph = graph.clone();
            new_graph.set_luma_key(id, new, softness);
            let m = cx
                .project
                .set_layer_mask_graph_mutation(idx, Some(new_graph));
            cx.push_mutation(m);
        }
        if let Some(new) = crate::ui::primitives::slider_row(
            ui,
            &format!("mask_graph_luma_softness_{id}"),
            "Softness",
            softness,
            0.0..=1.0,
            "",
            Some(0.1),
            None,
        ) {
            let mut new_graph = graph.clone();
            new_graph.set_luma_key(id, threshold, new);
            let m = cx
                .project
                .set_layer_mask_graph_mutation(idx, Some(new_graph));
            cx.push_mutation(m);
        }
    }

    fn key_rows_chroma(
        ui: &mut Ui,
        cx: &mut SectionCx,
        idx: usize,
        graph: &crate::project::schema::MaskGraph,
        id: NodeId,
    ) {
        let Some((hue, range, sat, softness)) = graph.chroma_key(id) else {
            return;
        };
        if let Some(new) = crate::ui::primitives::slider_row(
            ui,
            &format!("mask_graph_chroma_hue_{id}"),
            "Hue",
            hue,
            0.0..=360.0,
            "\u{00B0}",
            Some(120.0),
            None,
        ) {
            let mut new_graph = graph.clone();
            new_graph.set_chroma_key(id, new, range, sat, softness);
            let m = cx
                .project
                .set_layer_mask_graph_mutation(idx, Some(new_graph));
            cx.push_mutation(m);
        }
        if let Some(new) = crate::ui::primitives::slider_row(
            ui,
            &format!("mask_graph_chroma_range_{id}"),
            "Hue range",
            range,
            0.0..=180.0,
            "\u{00B0}",
            Some(30.0),
            None,
        ) {
            let mut new_graph = graph.clone();
            new_graph.set_chroma_key(id, hue, new, sat, softness);
            let m = cx
                .project
                .set_layer_mask_graph_mutation(idx, Some(new_graph));
            cx.push_mutation(m);
        }
        if let Some(new) = crate::ui::primitives::slider_row(
            ui,
            &format!("mask_graph_chroma_sat_{id}"),
            "Saturation",
            sat,
            0.0..=1.0,
            "",
            Some(0.3),
            None,
        ) {
            let mut new_graph = graph.clone();
            new_graph.set_chroma_key(id, hue, range, new, softness);
            let m = cx
                .project
                .set_layer_mask_graph_mutation(idx, Some(new_graph));
            cx.push_mutation(m);
        }
        if let Some(new) = crate::ui::primitives::slider_row(
            ui,
            &format!("mask_graph_chroma_softness_{id}"),
            "Softness",
            softness,
            0.0..=1.0,
            "",
            Some(0.1),
            None,
        ) {
            let mut new_graph = graph.clone();
            new_graph.set_chroma_key(id, hue, range, sat, new);
            let m = cx
                .project
                .set_layer_mask_graph_mutation(idx, Some(new_graph));
            cx.push_mutation(m);
        }
    }

    /// `+ Subtract polygon` / `+ Union polygon` (start a stage draw
    /// session) and `+ Luma key…` / `+ Chroma key…` (added immediately with
    /// default parameters — nothing to draw on the stage for a key node).
    pub fn add_buttons_row(ui: &mut Ui, cx: &mut SectionCx, idx: usize) {
        ui.horizontal_wrapped(|ui| {
            if ui
                .small_button("+ Subtract polygon")
                .on_hover_text("Click points on the stage, double-click or Enter to close")
                .clicked()
            {
                cx.ui_state.mask_draw = Some(MaskDraw::start(idx, MaskDrawOp::Subtract));
            }
            if ui
                .small_button("+ Union polygon")
                .on_hover_text("Click points on the stage, double-click or Enter to close")
                .clicked()
            {
                cx.ui_state.mask_draw = Some(MaskDraw::start(idx, MaskDrawOp::Union));
            }
            if ui.small_button("+ Luma key\u{2026}").clicked() {
                if let Some(mut graph) = graph_or_migrate(cx, idx) {
                    let new_id = graph.add_luma_key(0.5, 0.1);
                    let m = cx.project.set_layer_mask_graph_mutation(idx, Some(graph));
                    cx.push_mutation(m);
                    cx.ui_state.selected_mask_node = Some(new_id);
                }
            }
            if ui.small_button("+ Chroma key\u{2026}").clicked() {
                if let Some(mut graph) = graph_or_migrate(cx, idx) {
                    let new_id = graph.add_chroma_key(120.0, 30.0, 0.3, 0.1);
                    let m = cx.project.set_layer_mask_graph_mutation(idx, Some(graph));
                    cx.push_mutation(m);
                    cx.ui_state.selected_mask_node = Some(new_id);
                }
            }
        });
    }

    /// The layer's `mask_graph`, or a lazily-migrated one built from its
    /// legacy `warp.mask_polygon` + `mask_feather` (spec bullet 1's "first
    /// time the operator adds a second polygon" — the Luma/Chroma key
    /// buttons are the immediate-add equivalent of a drawn polygon, so they
    /// trigger the same migration). `None` only if `idx` is stale.
    fn graph_or_migrate(cx: &SectionCx, idx: usize) -> Option<crate::project::schema::MaskGraph> {
        let layer = cx.project.layers.get(idx)?;
        Some(layer.mask_graph.clone().unwrap_or_else(|| {
            crate::project::schema::MaskGraph::from_legacy(
                layer.warp.mask_polygon.clone(),
                layer.warp.mask_feather,
            )
        }))
    }

    /// Selected-vertex readout for `Selection::MaskGraphVertex` — mirrors
    /// this file's legacy `selected_vertex_rows`, one layer down (inside a
    /// graph polygon rather than `warp.mask_polygon`).
    pub fn selected_graph_vertex_rows(ui: &mut Ui, cx: &mut SectionCx) {
        let Selection::MaskGraphVertex {
            layer,
            node,
            vertex,
        } = cx.selection
        else {
            return;
        };
        let Some(pos) = cx
            .project
            .layers
            .get(layer)
            .and_then(|l| l.mask_graph.as_ref())
            .and_then(|g| g.points(node))
            .and_then(|pts| pts.get(vertex))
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
                    if let Some(mut graph) = cx.project.layers[layer].mask_graph.clone() {
                        if graph.remove_polygon_vertex(node, vertex) {
                            let m = cx.project.set_layer_mask_graph_mutation(layer, Some(graph));
                            cx.push_mutation(m);
                            cx.select(Selection::Layer(layer));
                        }
                    }
                }
                ui.label(
                    egui::RichText::new(format!("{:.4}, {:.4}", pos[0], pos[1]))
                        .monospace()
                        .color(theme::TEXT_PRIMARY),
                );
            });
        });
    }

    /// `Invert` (wraps the whole graph — `MaskGraph::invert_root` has no
    /// per-node inverse) and `Edit mask (M)`.
    pub fn actions_row(ui: &mut Ui, cx: &mut SectionCx, idx: usize) {
        ui.horizontal(|ui| {
            if ui
                .button("Edit mask (M)")
                .on_hover_text("Drag vertices on the stage")
                .clicked()
            {
                cx.set_mode(crate::windows::scene_editor::EditMode::Mask);
            }
            if ui
                .button("Invert")
                .on_hover_text("Invert the whole mask (inside \u{2194} outside)")
                .clicked()
            {
                if let Some(mut graph) = cx.project.layers[idx].mask_graph.clone() {
                    graph.invert_root();
                    let m = cx.project.set_layer_mask_graph_mutation(idx, Some(graph));
                    cx.push_mutation(m);
                }
            }
        });
    }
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
