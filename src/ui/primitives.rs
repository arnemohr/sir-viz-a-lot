//! 007-T0.5 — the widget vocabulary every `src/ui/` surface is built from.
//!
//! Spec §8: one visual system. A section is a **card**; a control is a **row**
//! (`label · track · value+unit`, 26 px, hover background); a piece of metadata
//! is a **chip**; a shortcut is a **kbd**. If a new surface needs something
//! that is not here, add it here rather than hand-rolling it locally — the
//! reason the v3 panels drifted (006 §B4, §B12) is that every section invented
//! its own row.
//!
//! **Value-commit contract.** [`slider_row`] and [`drag_row`] follow the staged
//! pattern from `control_panel::command_slider`: while the operator drags, only
//! a per-widget staged copy in egui memory moves; the project field is
//! untouched and the helper returns `None`. On release (or a text-edit /
//! scroll commit) they return `Some(new)` exactly once, and the caller turns
//! that into a `Mutation`. This is what keeps one drag from pushing 60 undo
//! entries a second.

use egui::Ui;

use crate::project::schema::{LayerConfig, LayerKind};
use crate::ui::Selection;
use crate::windows::theme;

// ---------------------------------------------------------------------------
// Containers
// ---------------------------------------------------------------------------

/// One **section card**: an accent-titled collapsing header on a `BG_DEEP`
/// frame inset into the `BG_PANEL` side panel.
///
/// `id` is a stable salt — keep it fixed across renames so the operator's
/// open/closed state survives a label change (the v3 panels lost theirs every
/// time a heading was reworded).
pub fn section_card<R>(
    ui: &mut Ui,
    id: &str,
    title: &str,
    default_open: bool,
    add: impl FnOnce(&mut Ui) -> R,
) -> Option<R> {
    let mut out = None;
    theme::section_frame().show(ui, |ui| {
        let header = egui::RichText::new(title).color(theme::ACCENT).strong();
        egui::CollapsingHeader::new(header)
            .id_salt(id)
            .default_open(default_open)
            .show(ui, |ui| {
                out = Some(add(ui));
            });
    });
    ui.add_space(theme::SP_2);
    out
}

/// One control **row**: fixed [`theme::ROW_H`] height with a hover background,
/// laid out left-to-right. Everything inside gets the same baseline, so a
/// column of rows reads as a table rather than a stack of widgets.
#[allow(dead_code)] // adopted across the inspector sections in 007-T1.9
pub fn row<R>(ui: &mut Ui, add: impl FnOnce(&mut Ui) -> R) -> R {
    let bg = ui.painter().add(egui::Shape::Noop);
    let inner = ui
        .horizontal(|ui| {
            ui.set_min_height(theme::ROW_H);
            add(ui)
        })
        .inner;
    // Paint the hover background *behind* the row's contents by patching the
    // placeholder shape reserved above.
    let rect = ui.min_rect();
    if ui.rect_contains_pointer(rect) {
        ui.painter().set(
            bg,
            egui::Shape::rect_filled(rect, egui::CornerRadius::same(3), theme::BG_RAISED),
        );
    }
    inner
}

// ---------------------------------------------------------------------------
// Value rows
// ---------------------------------------------------------------------------

/// `label · track · value+unit` slider row (spec §8).
///
/// * the value on the right is a scrubbable [`egui::DragValue`], not static text;
/// * **double-click anywhere on the row resets to `reset_to`**;
/// * emits on release, per the value-commit contract in the module docs.
#[allow(dead_code)] // adopted across the inspector sections in 007-T1.9
#[allow(clippy::too_many_arguments)]
pub fn slider_row(
    ui: &mut Ui,
    id: &str,
    label: &str,
    value: f32,
    range: std::ops::RangeInclusive<f32>,
    unit: &str,
    reset_to: f32,
) -> Option<f32> {
    let staged_id = ui.id().with("rmap_slider_row").with(id);
    let staged: Option<f32> = ui.memory(|m| m.data.get_temp::<f32>(staged_id));
    let mut shown = staged.unwrap_or(value);

    let mut committed: Option<f32> = None;
    let mut dragging = false;

    ui.horizontal(|ui| {
        ui.set_min_height(theme::ROW_H);
        ui.label(egui::RichText::new(label).color(theme::TEXT_SECONDARY));

        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            let val = ui.add(
                egui::DragValue::new(&mut shown)
                    .range(range.clone())
                    .suffix(unit)
                    .speed((range.end() - range.start()) / 400.0),
            );
            let track = ui.add(
                egui::Slider::new(&mut shown, range.clone())
                    .show_value(false)
                    .text(""),
            );

            if track.double_clicked() || val.double_clicked() {
                ui.memory_mut(|m| m.data.remove::<f32>(staged_id));
                committed = ((reset_to - value).abs() > 1e-6).then_some(reset_to);
                return;
            }
            if track.dragged() || val.dragged() {
                dragging = true;
                return;
            }
            if track.drag_stopped() || val.drag_stopped() || track.changed() || val.changed() {
                ui.memory_mut(|m| m.data.remove::<f32>(staged_id));
                committed = ((shown - value).abs() > 1e-6).then_some(shown);
            }
        });
    });

    if dragging {
        ui.memory_mut(|m| m.data.insert_temp(staged_id, shown));
        return None;
    }
    committed
}

/// Numeric-only sibling of [`slider_row`] for values with no meaningful track
/// (positions, channel numbers, counts). Same commit + reset contract.
#[allow(dead_code)] // adopted across the inspector sections in 007-T1.9
#[allow(clippy::too_many_arguments)]
pub fn drag_row(
    ui: &mut Ui,
    id: &str,
    label: &str,
    value: f32,
    range: std::ops::RangeInclusive<f32>,
    unit: &str,
    reset_to: f32,
) -> Option<f32> {
    let staged_id = ui.id().with("rmap_drag_row").with(id);
    let staged: Option<f32> = ui.memory(|m| m.data.get_temp::<f32>(staged_id));
    let mut shown = staged.unwrap_or(value);
    let mut committed: Option<f32> = None;
    let mut dragging = false;

    ui.horizontal(|ui| {
        ui.set_min_height(theme::ROW_H);
        ui.label(egui::RichText::new(label).color(theme::TEXT_SECONDARY));
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            let resp = ui.add(
                egui::DragValue::new(&mut shown)
                    .range(range.clone())
                    .suffix(unit)
                    .speed((range.end() - range.start()) / 400.0),
            );
            if resp.double_clicked() {
                ui.memory_mut(|m| m.data.remove::<f32>(staged_id));
                committed = ((reset_to - value).abs() > 1e-6).then_some(reset_to);
            } else if resp.dragged() {
                dragging = true;
            } else if resp.drag_stopped() || resp.changed() {
                ui.memory_mut(|m| m.data.remove::<f32>(staged_id));
                committed = ((shown - value).abs() > 1e-6).then_some(shown);
            }
        });
    });

    if dragging {
        ui.memory_mut(|m| m.data.insert_temp(staged_id, shown));
        return None;
    }
    committed
}

// ---------------------------------------------------------------------------
// Inline metadata
// ---------------------------------------------------------------------------

/// A small tinted pill of metadata — `Mask · 5`, `U1 ch 301`, `1920×1080`.
/// Carries state, never affordance: chips are not buttons.
pub fn chip(ui: &mut Ui, text: &str, color: egui::Color32) -> egui::Response {
    egui::Frame::new()
        .fill(color.linear_multiply(0.18))
        .inner_margin(egui::Margin::symmetric(6, 1))
        .corner_radius(egui::CornerRadius::same(7))
        .show(ui, |ui| {
            ui.label(egui::RichText::new(text).small().color(color));
        })
        .response
}

/// A keycap hint — `kbd(ui, "V")`. Same weight as a chip but neutral, so a
/// shortcut never competes with state.
#[allow(dead_code)] // surfaced by the mode pills (T1.1) and the perform bar (T1.5)
pub fn kbd(ui: &mut Ui, key: &str) -> egui::Response {
    egui::Frame::new()
        .fill(theme::BG_RAISED)
        .stroke(egui::Stroke::new(1.0, theme::BORDER))
        .inner_margin(egui::Margin::symmetric(5, 0))
        .corner_radius(egui::CornerRadius::same(3))
        .show(ui, |ui| {
            ui.label(
                egui::RichText::new(key)
                    .small()
                    .monospace()
                    .color(theme::TEXT_SECONDARY),
            );
        })
        .response
}

// ---------------------------------------------------------------------------
// Glyphs
// ---------------------------------------------------------------------------
//
// System-font glyphs only — spec §8 rules out an icon font. Each one is
// chosen to be legible at 13 pt in the browser rows and the inspector header.

/// Glyph for a layer kind. The operator's first question about a browser row
/// is "what *is* this?" (006 §B2). Shared by every section that lists layers
/// (`ui/browser/layers.rs`, 007-T1.2) so the mapping lives in exactly one
/// place.
pub fn kind_glyph(kind: &LayerKind) -> &'static str {
    match kind {
        LayerKind::Image { .. } => "\u{25A3}",   // ▣ framed square
        LayerKind::Video { .. } => "\u{25B6}",   // ▶
        LayerKind::Svg { .. } => "\u{2726}",     // ✦
        LayerKind::FxLayer { .. } => "\u{25C8}", // ◈
        LayerKind::Ndi { .. } => "\u{25CE}",     // ◎
    }
}

/// Convenience wrapper over [`kind_glyph`] for callers that already have a
/// [`LayerConfig`] in hand.
#[allow(dead_code)] // no caller needs the LayerConfig-based form yet; kept for parity with kind_glyph
pub fn layer_glyph(layer: &LayerConfig) -> &'static str {
    kind_glyph(&layer.kind)
}

/// Glyph for whatever the inspector header is describing.
pub fn selection_glyph(sel: Selection) -> &'static str {
    match sel {
        Selection::None => "\u{2637}",                   // ☷ the show itself
        Selection::Layer(_) => "\u{25A3}",               // ▣
        Selection::WarpCorner { .. } => "\u{2723}",      // ✣
        Selection::BezierHandle { .. } => "\u{223F}",    // ∿
        Selection::MaskVertex { .. } => "\u{2B21}",      // ⬡
        Selection::MaskGraphVertex { .. } => "\u{2B21}", // ⬡
        Selection::EffectNode { .. } => "\u{25C8}",      // ◈
        Selection::Cue(_) => "\u{25B8}",                 // ▸
        Selection::Output(_) => "\u{25A7}",              // ▧
        Selection::Fixture(_) => "\u{25A4}",             // ▤
        Selection::Universe(_) => "\u{2261}",            // ≡
    }
}
