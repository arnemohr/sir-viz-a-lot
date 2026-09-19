//! 007-T1.3 — **Look**: the per-layer effect chain.
//!
//! This section is deliberately thin. `windows::look_chain` is the
//! best-designed surface in the app (006 §B5) — master-detail rail, grouped
//! add-picker, capability hints, per-node bypass, A/B compare. Its only
//! problem was its container: a 380 pt floating window. Docked in a 340–440 pt
//! inspector it works unchanged, so this file wraps it and changes nothing
//! inside it.
//!
//! What T1.3 *does* change here:
//!
//! * the legacy **Effect chain** section is gone. Two effect surfaces coexisted
//!   (006 §B4) and an operator could not know which one to use;
//! * the duplicated `Preset: … Apply Reload` row — which rendered under *both*
//!   headings (006 §B0) — is replaced by one small `Presets…` menu. Applying a
//!   look and browsing the FX library are the same question asked twice, so
//!   they are now one button;
//! * selecting an `EffectNode` in the browser or on the stage opens that node's
//!   detail panel, instead of leaving the operator to find the row by eye.

use egui::Ui;

use crate::project::schema::Project;
use crate::ui::{SectionCx, Selection};
use crate::windows::theme;

use super::InspectorSection;

pub struct LookSection;

impl InspectorSection for LookSection {
    fn id(&self) -> &'static str {
        "look"
    }
    fn title(&self) -> &str {
        "Look"
    }
    fn glyph(&self) -> &'static str {
        "\u{25C8}" // ◈
    }
    fn applies(&self, sel: &Selection, p: &Project) -> bool {
        match sel {
            Selection::Layer(i) | Selection::EffectNode { layer: i, .. } => *i < p.layers.len(),
            _ => false,
        }
    }
    fn show(&mut self, ui: &mut Ui, cx: &mut SectionCx) {
        let Some(idx) = cx.selected_layer() else {
            return;
        };

        // Spec §3.3: the selection drives every region. Selecting a node is
        // how you open its detail — the rail must not keep its own pointer.
        if let Selection::EffectNode { layer, node } = cx.selection {
            if layer == idx && node < cx.project.layers[idx].effects.len() {
                cx.ui_state.effect_detail_open = Some((layer, node));
            }
        }

        presets_button(ui, cx, idx);

        // Disjoint borrows of `SectionCx`, one frame — see the borrowing
        // rules in the module docs.
        crate::windows::look_chain::show_look_chain_section(
            ui,
            cx.project,
            cx.panel,
            cx.ui_state,
            idx,
        );
    }
}

/// The single preset affordance. One button, one menu; the pre-007 combo +
/// `Apply` + `Reload` triple appeared twice on the same screen.
fn presets_button(ui: &mut Ui, cx: &mut SectionCx, idx: usize) {
    if !cx.panel.presets_loaded {
        cx.panel.presets = crate::windows::control_panel::load_presets_from_disk();
        cx.panel.presets_loaded = true;
    }

    ui.horizontal(|ui| {
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            ui.menu_button("Presets\u{2026}", |ui| {
                ui.label(
                    egui::RichText::new("Apply a saved look")
                        .small()
                        .color(theme::TEXT_TERTIARY),
                );
                if cx.panel.presets.is_empty() {
                    ui.label(
                        egui::RichText::new("None found in assets/presets/")
                            .small()
                            .color(theme::TEXT_TERTIARY),
                    );
                }
                let names: Vec<String> = cx.panel.presets.iter().map(|p| p.name.clone()).collect();
                for (i, name) in names.iter().enumerate() {
                    if ui.button(name).clicked() {
                        let new = cx.panel.presets[i].effects.clone();
                        let m = cx.project.set_layer_effects_mutation(idx, new);
                        cx.push_mutation(m);
                        ui.close();
                    }
                }
                ui.separator();
                if ui.button("Browse FX library\u{2026}").clicked() {
                    cx.panel.preset_browser.open_for_layer(idx);
                    ui.close();
                }
                if ui.button("Reload from disk").clicked() {
                    cx.panel.presets = crate::windows::control_panel::load_presets_from_disk();
                    ui.close();
                }
            });
        });
    });
}
