//! 007-T1.7 — the "New FX layer" picker modal.
//!
//! Spec `007-ui-overhaul.md` §3.2 ("Browser `+`") and 006 §B0 ("`+ Add FX
//! layer`: one click, no dialog … canvas stays black … selection stays on
//! the previous layer") both land on the same rule: **create only after
//! choice**. Before this task, the browser's `+ Add layer ▾ → FX preset…`
//! item built a fixed Ripple-Wash layer the instant it was clicked — no
//! dialog, no way to pick a different preset up front. This module is the
//! dialog: a centred modal listing every registered FX preset
//! (`render::fx_presets::fx_registry`) with its one-line description, a
//! search field, and explicit `Create` / `Cancel` buttons. Nothing is
//! created — no `Mutation`, no selection change — until the operator
//! confirms.
//!
//! # State
//!
//! Per `src/ui/CLAUDE.md` ("sections are zero-sized; per-widget state
//! belongs in egui memory"), this isn't a struct: [`open`] and [`show`] are
//! plain functions and [`PickerState`] round-trips through `ui.memory()`
//! keyed on a fixed [`Id`], the same pattern `browser::layers` already uses
//! for inline rename.
//!
//! # Rendering nothing without a mask or a zone tag
//!
//! Every registered preset except the two "identity" proof-of-contract ones
//! reads the layer's mask-polygon SDF (`fx_presets::fx_uses_mask`) —
//! `schema::layer_from_fx_preset` already seeds a default rectangle so that
//! part renders unconditionally. Three presets go further and gate on a
//! *zone role* tag (`fx_presets::fx_requires_zone`): their shaders
//! (`fx_zone_*.wgsl`) draw transparent black unless `warp.zone_role` matches
//! the role they're built for. `layer_from_fx_preset` deliberately leaves
//! `zone_role = None` (the project-audit `MissingZoneTag` finding depends on
//! being able to construct that state — see
//! `audit::tests::audit_missing_zone_tag_emits_finding`), so this picker is
//! the one place that stamps the default role
//! (`fx_presets::fx_default_zone_role`) onto a *freshly created* layer, and
//! tells the operator it did so.

use egui::{Id, Key, Ui};

use crate::project::schema::{self, LayerConfig};
use crate::render::fx_presets::{self, FxFamily, FxPresetEntry};
use crate::ui::browser::layers::unique_fx_layer_id;
use crate::ui::{SectionCx, Selection};
use crate::windows::preset_browser::default_params;
use crate::windows::theme;
use crate::windows::toast::Toast;

/// Swatch size (006 §B0 asked for a 64×36 thumbnail-sized block).
const SWATCH_W: f32 = 64.0;
const SWATCH_H: f32 = 36.0;

#[derive(Clone, Default)]
struct PickerState {
    open: bool,
    query: String,
    /// Index into the *filtered* list from the last frame. Clamped back into
    /// range whenever the filter changes and shrinks past it.
    highlighted: usize,
}

fn state_id() -> Id {
    Id::new("rmap_fx_picker_state")
}

fn get_state(ui: &Ui) -> PickerState {
    ui.memory(|m| m.data.get_temp(state_id()))
        .unwrap_or_default()
}

fn set_state(ui: &Ui, state: PickerState) {
    ui.memory_mut(|m| m.data.insert_temp(state_id(), state));
}

/// Open the picker. Call from the `+ Add layer ▾ → FX preset…` menu item —
/// this alone does not create anything.
pub fn open(ui: &Ui) {
    set_state(
        ui,
        PickerState {
            open: true,
            query: String::new(),
            highlighted: 0,
        },
    );
}

/// Case-insensitive substring match against a preset's label, description
/// and stable id. Pure so it's directly unit-testable without an egui `Ui`.
pub fn filter<'a>(query: &str, presets: &'a [FxPresetEntry]) -> Vec<&'a FxPresetEntry> {
    let q = query.trim().to_lowercase();
    if q.is_empty() {
        return presets.iter().collect();
    }
    presets
        .iter()
        .filter(|p| {
            p.label.to_lowercase().contains(&q)
                || p.description.to_lowercase().contains(&q)
                || p.preset_id.to_lowercase().contains(&q)
        })
        .collect()
}

/// The layer index a freshly appended layer gets, expressed as a
/// [`Selection`]. `browser::layers::add_layer` relies on the same identity
/// (a new layer's index is `project.layers.len()` *before* the queued
/// `AddLayer` mutation is drained, since it always appends) — pulled out
/// here as a named, unit-tested invariant rather than an inlined
/// `Selection::Layer(position)` at each of the two call sites that need it.
pub fn selection_after_add(len_before: usize) -> Selection {
    Selection::Layer(len_before)
}

/// Neutral, family-tinted swatch standing in for a preset thumbnail — the
/// preset browser has none to reuse (006 §B0's "reuse any thumbnail the
/// preset browser already has, else a group-tinted glyph"). Shading, not
/// hue, does the tinting: spec §8 reserves colour hues for selection/
/// destructive/live/mask/mesh meaning, so families are distinguished by how
/// light the neutral panel tone is, not by a new colour.
///
/// Plain ASCII, not a symbol glyph: egui 0.34 ships its default fonts
/// without a custom symbol face installed (`theme::install` sets up
/// colours/spacing, not fonts), and several geometric/dingbat codepoints
/// that look fine in a source-code comment silently fall back to a "tofu"
/// missing-glyph box at render time (driven-capture caught this — see
/// `specs/screenshots/2026-09-19-v4-add-fx-picker.jpg`). Letters have no
/// such risk.
fn family_glyph(family: FxFamily) -> (&'static str, f32) {
    match family {
        FxFamily::Fragment => ("FX", 1.4),
        FxFamily::ComputeParticle => ("PT", 1.7),
        FxFamily::ComputeFluid => ("FL", 2.0),
        FxFamily::SourceModifier => ("SM", 1.55),
    }
}

fn swatch(ui: &mut Ui, family: FxFamily) {
    let (glyph, shade) = family_glyph(family);
    let (rect, _resp) =
        ui.allocate_exact_size(egui::vec2(SWATCH_W, SWATCH_H), egui::Sense::hover());
    let painter = ui.painter_at(rect);
    // `BG_RAISED` (not `BG_PANEL`) as the base: the modal's own backdrop is
    // already close to `BG_PANEL`'s tone, so a `BG_PANEL`-derived fill nearly
    // vanished against it — only the glyph text was visible, reading as a
    // stray checkbox rather than a swatch. An explicit border makes the
    // block's bounds legible even at `shade` values close to 1.0.
    painter.rect_filled(
        rect,
        egui::CornerRadius::same(3),
        theme::BG_RAISED.linear_multiply(shade),
    );
    painter.rect_stroke(
        rect,
        egui::CornerRadius::same(3),
        egui::Stroke::new(1.0, theme::BORDER),
        egui::StrokeKind::Inside,
    );
    painter.text(
        rect.center(),
        egui::Align2::CENTER_CENTER,
        glyph,
        egui::FontId::proportional(13.0),
        theme::TEXT_SECONDARY,
    );
}

/// One row in the picker's preset list. Returns `(clicked, double_clicked)`.
fn tile(ui: &mut Ui, preset: &FxPresetEntry, highlighted: bool) -> (bool, bool) {
    let frame = egui::Frame::default()
        .inner_margin(egui::Margin::same(theme::SP_1 as i8))
        .corner_radius(3.0)
        .fill(if highlighted {
            theme::BG_RAISED
        } else {
            egui::Color32::TRANSPARENT
        })
        .stroke(if highlighted {
            egui::Stroke::new(1.0, theme::ACCENT)
        } else {
            egui::Stroke::NONE
        });

    let mut clicked = false;
    let mut double_clicked = false;
    frame.show(ui, |ui| {
        ui.horizontal(|ui| {
            swatch(ui, preset.family);
            ui.vertical(|ui| {
                ui.label(
                    egui::RichText::new(preset.label)
                        .strong()
                        .color(theme::TEXT_PRIMARY),
                );
                ui.label(
                    egui::RichText::new(preset.description)
                        .small()
                        .color(theme::TEXT_SECONDARY),
                );
            });
        });
        let row_resp = ui.interact(
            ui.min_rect(),
            ui.id().with(("fx_picker_tile", preset.preset_id)),
            egui::Sense::click(),
        );
        clicked = row_resp.clicked();
        double_clicked = row_resp.double_clicked();
    });
    (clicked, double_clicked)
}

/// Render the modal if open. Cheap no-op when closed. Call once per frame —
/// `browser::layers::add_layer_menu` does this right after the `+ Add
/// layer` menu itself, so it's available whether the browser has zero
/// layers (empty state) or many.
pub fn show(ui: &mut Ui, cx: &mut SectionCx) {
    let mut state = get_state(ui);
    if !state.open {
        return;
    }

    let registry = fx_presets::fx_registry();
    let mut do_create = false;
    let mut do_cancel = false;

    let modal_response = egui::Modal::new(Id::new("rmap_fx_picker_modal")).show(ui.ctx(), |ui| {
        ui.set_min_width(480.0);
        ui.set_max_width(560.0);
        ui.heading("New FX layer");
        ui.add_space(theme::SP_2);

        ui.add(
            egui::TextEdit::singleline(&mut state.query)
                .hint_text("Search presets\u{2026}")
                .desired_width(f32::INFINITY),
        );
        ui.add_space(theme::SP_2);

        let matches = filter(&state.query, registry);
        if matches.is_empty() {
            state.highlighted = 0;
        } else if state.highlighted >= matches.len() {
            state.highlighted = matches.len() - 1;
        }

        egui::ScrollArea::vertical()
            .max_height(360.0)
            .show(ui, |ui| {
                if matches.is_empty() {
                    ui.weak("No presets match.");
                    return;
                }
                for (i, preset) in matches.iter().enumerate() {
                    let (clicked, double_clicked) = tile(ui, preset, i == state.highlighted);
                    if clicked {
                        state.highlighted = i;
                    }
                    if double_clicked {
                        state.highlighted = i;
                        do_create = true;
                    }
                    ui.add_space(2.0);
                }
            });

        ui.add_space(theme::SP_2);
        ui.separator();
        ui.horizontal(|ui| {
            if ui.button("Cancel").clicked() {
                do_cancel = true;
            }
            let can_create = !matches.is_empty();
            if ui
                .add_enabled(can_create, egui::Button::new("Create"))
                .clicked()
            {
                do_create = true;
            }
        });

        if !matches.is_empty() && ui.input(|i| i.key_pressed(Key::Enter)) {
            do_create = true;
        }
    });

    // Covers Escape (only when this is the topmost modal and no popup is
    // open) and a click on the backdrop outside the dialog.
    if modal_response.should_close() {
        do_cancel = true;
    }

    if do_create {
        let matches = filter(&state.query, registry);
        if let Some(preset) = matches.get(state.highlighted).copied() {
            create_fx_layer(cx, preset);
        }
        state.open = false;
    } else if do_cancel {
        state.open = false;
    }

    set_state(ui, state);
}

/// Build the chosen preset's default layer, stamp a default zone role onto
/// it when the preset would otherwise render transparent black, push the
/// `AddLayer` mutation, select the new layer, and toast what happened.
fn create_fx_layer(cx: &mut SectionCx, preset: &FxPresetEntry) {
    let id = unique_fx_layer_id(cx);
    let params = default_params(preset.preset_id);
    let seed = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_nanos() as u64)
        .unwrap_or(0);
    let mut layer: LayerConfig = schema::layer_from_fx_preset(id, preset.preset_id, params, seed);

    let default_zone_role = fx_presets::fx_default_zone_role(preset.preset_id);
    if let Some(role) = default_zone_role {
        // `layer_from_fx_preset` leaves `zone_role = None` on purpose (the
        // project-audit `MissingZoneTag` finding depends on being able to
        // construct that state); only this interactive create path
        // auto-assigns it, so the layer is visible the moment it lands
        // instead of rendering the shader's transparent-black fallback.
        layer.warp.zone_role = Some(role);
    }

    let position = cx.project.layers.len();
    let mutation = cx.project.set_add_layer_mutation(layer, position);
    cx.push_mutation(mutation);
    cx.select(selection_after_add(position));

    // One-shot toast (006 §B0 / spec §5.3's "new fixtures spawn selected"
    // principle for layers): tell the operator why a black canvas isn't a
    // bug, without leaving them to find `M` on their own.
    if fx_presets::fx_uses_mask(preset.preset_id) {
        let mut message =
            "FX layer added \u{2014} its mask (M) shapes where it renders".to_string();
        if let Some(role) = default_zone_role {
            message.push_str(&format!(
                "; zone role set to {role:?} so it renders immediately"
            ));
        }
        cx.toast(Toast::info(message));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample_registry() -> Vec<FxPresetEntry> {
        fx_presets::fx_registry().to_vec()
    }

    #[test]
    fn filter_empty_query_returns_everything() {
        let presets = sample_registry();
        assert_eq!(filter("", &presets).len(), presets.len());
        assert_eq!(filter("   ", &presets).len(), presets.len());
    }

    #[test]
    fn filter_matches_label_case_insensitively() {
        let presets = sample_registry();
        let hits = filter("RIPPLE", &presets);
        assert!(!hits.is_empty());
        assert!(hits.iter().all(|p| {
            let q = "ripple";
            p.label.to_lowercase().contains(q)
                || p.description.to_lowercase().contains(q)
                || p.preset_id.to_lowercase().contains(q)
        }));
    }

    #[test]
    fn filter_matches_description_text() {
        let presets = sample_registry();
        // Every zone-consuming preset's description mentions "zone role".
        let hits = filter("zone role", &presets);
        assert_eq!(hits.len(), 3, "expected the 3 zone-consuming presets");
    }

    #[test]
    fn filter_no_match_returns_empty() {
        let presets = sample_registry();
        assert!(filter("nonexistent_preset_xyz", &presets).is_empty());
    }

    #[test]
    fn filter_matches_preset_id() {
        let presets = sample_registry();
        let hits = filter(fx_presets::RIPPLE_WASH_PRESET_ID, &presets);
        assert!(
            hits.iter()
                .any(|p| p.preset_id == fx_presets::RIPPLE_WASH_PRESET_ID)
        );
    }

    #[test]
    fn selection_after_add_targets_the_appended_index() {
        assert_eq!(selection_after_add(0), Selection::Layer(0));
        assert_eq!(selection_after_add(4), Selection::Layer(4));
    }
}
