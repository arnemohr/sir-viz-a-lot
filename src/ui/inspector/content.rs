//! 007-T2.6 — **Content**: what a fixture's pixels show (spec §5.2).
//!
//! Solid colour, a CPU [`crate::rig::effects::StripEffect`] plus palette, or
//! a pending GPU canvas tap. Every edit replaces the whole
//! `FixtureContent` enum via `SetFixtureContent` (whole-enum Reverse, rule 1
//! in `src/project/CLAUDE.md`) — there is no narrower setter, because the
//! enum's variants don't share fields.
//!
//! The live preview strip re-renders every frame with
//! [`crate::rig::effects::render_content`] and requests a repaint so it
//! actually animates rather than only updating on input — this section is
//! the one place in the inspector that keeps the UI redrawing on its own.

use std::collections::HashMap;

use egui::Ui;

use crate::project::schema::Project;
use crate::rig::color::Rgb;
use crate::rig::effects::{self, EffectInput, Palette};
use crate::rig::schema::{FixtureContent, RigFixtureId};
use crate::ui::primitives;
use crate::ui::{SectionCx, Selection};
use crate::windows::theme;

use super::InspectorSection;

pub struct ContentSection;

impl InspectorSection for ContentSection {
    fn id(&self) -> &'static str {
        "content"
    }
    fn title(&self) -> &str {
        "Content"
    }
    fn glyph(&self) -> &'static str {
        "\u{25C6}" // ◆
    }
    fn applies(&self, sel: &Selection, p: &Project) -> bool {
        matches!(sel, Selection::Fixture(id) if p.rig.fixtures.iter().any(|f| f.id == *id))
    }
    fn show(&mut self, ui: &mut Ui, cx: &mut SectionCx) {
        let Selection::Fixture(id) = cx.selection else {
            return;
        };
        let Some(fixture) = cx.project.rig_fixture(id).cloned() else {
            return;
        };
        let bpm = cx.inputs.bpm_telemetry.current_bpm;

        source_combo(ui, cx, id, &fixture.content);
        ui.add_space(theme::SP_2);

        match &fixture.content {
            FixtureContent::Solid { rgb } => solid_rows(ui, cx, id, *rgb),
            FixtureContent::Effect {
                effect_id,
                params,
                palette,
            } => effect_rows(ui, cx, id, effect_id, params, palette),
            FixtureContent::CanvasSample => {
                ui.label(
                    egui::RichText::new(
                        "Pending GPU tap \u{2014} samples the composited canvas at this \
                         fixture's placement once the render tap lands. Renders a slow \
                         grey pulse in the meantime.",
                    )
                    .small()
                    .color(theme::TEXT_TERTIARY),
                );
            }
        }

        ui.add_space(theme::SP_2);
        preview_strip(ui, &fixture.content, id.0, bpm);
    }
}

fn source_label(c: &FixtureContent) -> &'static str {
    match c {
        FixtureContent::Solid { .. } => "Solid",
        FixtureContent::Effect { .. } => "Effect",
        FixtureContent::CanvasSample => "Canvas sample",
    }
}

fn source_combo(ui: &mut Ui, cx: &mut SectionCx, id: RigFixtureId, current: &FixtureContent) {
    let mut staged: Option<FixtureContent> = None;
    ui.horizontal(|ui| {
        ui.set_min_height(theme::ROW_H);
        ui.label(egui::RichText::new("Source").color(theme::TEXT_SECONDARY));
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            egui::ComboBox::from_id_salt(("rig_content_source", id.0))
                .selected_text(source_label(current))
                .show_ui(ui, |ui| {
                    if ui
                        .selectable_label(matches!(current, FixtureContent::Solid { .. }), "Solid")
                        .clicked()
                    {
                        staged = Some(FixtureContent::Solid {
                            rgb: [255, 255, 255],
                        });
                    }
                    if ui
                        .selectable_label(
                            matches!(current, FixtureContent::Effect { .. }),
                            "Effect",
                        )
                        .clicked()
                    {
                        staged = Some(FixtureContent::default());
                    }
                    let canvas_resp = ui
                        .selectable_label(
                            matches!(current, FixtureContent::CanvasSample),
                            "Canvas sample",
                        )
                        .on_hover_text("pending GPU tap");
                    if canvas_resp.clicked() {
                        staged = Some(FixtureContent::CanvasSample);
                    }
                });
        });
    });
    if let Some(new) = staged {
        if source_label(&new) != source_label(current) {
            if let Some(m) = cx.project.set_fixture_content_mutation(id, new) {
                cx.push_mutation(m);
            }
        }
    }
}

fn solid_rows(ui: &mut Ui, cx: &mut SectionCx, id: RigFixtureId, rgb: [u8; 3]) {
    ui.horizontal(|ui| {
        ui.set_min_height(theme::ROW_H);
        ui.label(egui::RichText::new("Colour").color(theme::TEXT_SECONDARY));
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            let mut c = rgb;
            if egui::color_picker::color_edit_button_srgb(ui, &mut c).changed() && c != rgb {
                if let Some(m) = cx
                    .project
                    .set_fixture_content_mutation(id, FixtureContent::Solid { rgb: c })
                {
                    cx.push_mutation(m);
                }
            }
        });
    });
}

fn effect_rows(
    ui: &mut Ui,
    cx: &mut SectionCx,
    id: RigFixtureId,
    effect_id: &str,
    params: &HashMap<String, f32>,
    palette_id: &str,
) {
    let mut staged_effect: Option<String> = None;
    ui.horizontal(|ui| {
        ui.set_min_height(theme::ROW_H);
        ui.label(egui::RichText::new("Effect").color(theme::TEXT_SECONDARY));
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            let current_name = effects::find(effect_id)
                .map(|e| e.name())
                .unwrap_or(effect_id);
            egui::ComboBox::from_id_salt(("rig_content_effect", id.0))
                .selected_text(current_name)
                .show_ui(ui, |ui| {
                    for e in effects::registry() {
                        let resp = ui
                            .selectable_label(e.id() == effect_id, e.name())
                            .on_hover_text(e.description());
                        if resp.clicked() {
                            staged_effect = Some(e.id().to_string());
                        }
                    }
                });
        });
    });
    if let Some(new_id) = staged_effect {
        if new_id != effect_id {
            let new = FixtureContent::Effect {
                effect_id: new_id,
                params: HashMap::new(),
                palette: palette_id.to_string(),
            };
            if let Some(m) = cx.project.set_fixture_content_mutation(id, new) {
                cx.push_mutation(m);
            }
            return; // `params`/`palette` above belong to the old effect this frame.
        }
    }

    if let Some(descriptors) = effects::find(effect_id).map(|e| e.params()) {
        for d in descriptors {
            let cur = params.get(d.key).copied().unwrap_or(d.default);
            let Some(new_v) = primitives::slider_row(
                ui,
                &format!("rig_fx_{}_{}", id.0, d.key),
                d.label,
                cur,
                d.min..=d.max,
                d.unit,
                d.default,
            ) else {
                continue;
            };
            let mut next = params.clone();
            next.insert(d.key.to_string(), new_v);
            let new = FixtureContent::Effect {
                effect_id: effect_id.to_string(),
                params: next,
                palette: palette_id.to_string(),
            };
            if let Some(m) = cx.project.set_fixture_content_mutation(id, new) {
                cx.push_mutation(m);
            }
            // One commit per frame: the remaining descriptors would compare
            // against the now-stale `params` reference.
            break;
        }
    }

    ui.horizontal(|ui| {
        ui.set_min_height(theme::ROW_H);
        ui.label(egui::RichText::new("Palette").color(theme::TEXT_SECONDARY));
    });
    let mut staged_palette: Option<String> = None;
    egui::ComboBox::from_id_salt(("rig_content_palette", id.0))
        .selected_text(
            effects::palettes::find(palette_id)
                .map(|p| p.name.as_str())
                .unwrap_or(palette_id),
        )
        .show_ui(ui, |ui| {
            for pal in effects::palettes::builtin() {
                ui.horizontal(|ui| {
                    let resp = ui.selectable_label(pal.id == palette_id, pal.name.as_str());
                    palette_swatch(ui, pal);
                    if resp.clicked() {
                        staged_palette = Some(pal.id.clone());
                    }
                });
            }
        });
    if let Some(new_pal) = staged_palette {
        if new_pal != palette_id {
            let new = FixtureContent::Effect {
                effect_id: effect_id.to_string(),
                params: params.clone(),
                palette: new_pal,
            };
            if let Some(m) = cx.project.set_fixture_content_mutation(id, new) {
                cx.push_mutation(m);
            }
        }
    }
}

/// A 1-row swatch strip for a palette combo entry: `n` samples of
/// [`Palette::sample`] across `0..1`, painter-drawn (spec: no textures).
fn palette_swatch(ui: &mut Ui, pal: &Palette) {
    const N: usize = 10;
    let (rect, _resp) = ui.allocate_exact_size(egui::vec2(48.0, 10.0), egui::Sense::hover());
    let painter = ui.painter();
    for i in 0..N {
        let t0 = i as f32 / N as f32;
        let t1 = (i + 1) as f32 / N as f32;
        let color = pal.sample(t0);
        let x0 = rect.left() + rect.width() * t0;
        let x1 = rect.left() + rect.width() * t1;
        painter.rect_filled(
            egui::Rect::from_min_max(egui::pos2(x0, rect.top()), egui::pos2(x1, rect.bottom())),
            0.0,
            egui::Color32::from_rgb(color.0, color.1, color.2),
        );
    }
}

/// 64 px \u{00D7} 12 px painter-drawn preview strip, re-rendered every frame.
fn preview_strip(ui: &mut Ui, content: &FixtureContent, seed: u64, bpm_telemetry: f32) {
    ui.label(
        egui::RichText::new("Preview")
            .small()
            .color(theme::TEXT_TERTIARY),
    );
    let (rect, _resp) = ui.allocate_exact_size(egui::vec2(64.0, 12.0), egui::Sense::hover());

    let t_secs = ui.input(|i| i.time) as f32;
    let bpm = if bpm_telemetry > 0.0 {
        bpm_telemetry
    } else {
        120.0
    };
    let beats = t_secs * bpm / 60.0;
    let input = EffectInput {
        t_secs,
        beat_phase: beats.rem_euclid(1.0),
        bar_phase: (beats / 4.0).rem_euclid(1.0),
        bpm,
        audio: None,
        seed,
    };

    let mut pixels: Vec<Rgb> = Vec::new();
    effects::render_content(content, 64, &input, &mut pixels);

    let painter = ui.painter();
    let n = pixels.len().max(1);
    let px_w = rect.width() / n as f32;
    for (i, c) in pixels.iter().enumerate() {
        let x0 = rect.left() + px_w * i as f32;
        let x1 = x0 + px_w;
        painter.rect_filled(
            egui::Rect::from_min_max(egui::pos2(x0, rect.top()), egui::pos2(x1, rect.bottom())),
            0.0,
            egui::Color32::from_rgb(c.0, c.1, c.2),
        );
    }

    // Keeps the strip animating: without this, egui only repaints on input,
    // and a fixture's Effect/CanvasSample content would look frozen.
    ui.ctx().request_repaint();
}
