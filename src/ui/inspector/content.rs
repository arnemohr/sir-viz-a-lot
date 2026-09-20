//! 007-T2.6 — **Content**: what a fixture's pixels show (spec §5.2).
//!
//! Solid colour, a CPU [`crate::rig::effects::StripEffect`] plus palette, or
//! the live GPU canvas tap (spec 008 — [`crate::rig::tap::CanvasTap`]).
//! Every edit replaces the whole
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
use crate::rig::tap::{CANVAS_SAMPLE_PARAMS, EdgeMode, PARAM_EDGE};
use crate::ui::primitives;
use crate::ui::{SectionCx, Selection};
use crate::windows::glossary::{self, GlossaryTerm};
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
            FixtureContent::CanvasSample { params } => canvas_rows(ui, cx, id, params),
        }

        ui.add_space(theme::SP_2);
        let live: Option<&[Rgb]> = if matches!(fixture.content, FixtureContent::CanvasSample { .. })
        {
            cx.inputs
                .rig_frame
                .as_ref()
                .and_then(|f| f.fixtures.iter().find(|fp| fp.id == id))
                .map(|fp| fp.colors.as_slice())
        } else {
            None
        };
        preview_strip(ui, &fixture.content, id.0, bpm, live);
    }
}

fn source_label(c: &FixtureContent) -> &'static str {
    match c {
        FixtureContent::Solid { .. } => "Solid",
        FixtureContent::Effect { .. } => "Effect",
        FixtureContent::CanvasSample { .. } => "Canvas sample",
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
                    let canvas_resp = glossary::glossary_hover(
                        ui.selectable_label(
                            matches!(current, FixtureContent::CanvasSample { .. }),
                            "Canvas sample",
                        ),
                        Some(GlossaryTerm::CanvasSample),
                    );
                    if canvas_resp.clicked() {
                        staged = Some(FixtureContent::CanvasSample {
                            params: HashMap::new(),
                        });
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
    if let Some(c) = primitives::color_row(ui, "Colour", rgb, None) {
        if let Some(m) = cx
            .project
            .set_fixture_content_mutation(id, FixtureContent::Solid { rgb: c })
        {
            cx.push_mutation(m);
        }
    }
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
                Some(d.default),
                None,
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

/// One-line hover copy for a non-`edge` `CANVAS_SAMPLE_PARAMS` key (spec
/// 008 "Params" table, condensed to operator-facing language).
fn canvas_param_hover(key: &str) -> &'static str {
    match key {
        "inset" => "Shift sample points toward the stage centre (frame fraction)",
        "offset_x" | "offset_y" | "scale" => {
            "Move/scale the sampled region independently of the fixture"
        }
        "spread" => "Box-average radius in tap texels",
        "saturation" => "Luma-preserving; >1 boosts",
        "gain" => "Linear brightness multiply, applied before gamma",
        "gamma" => "Per-fixture response curve",
        "smoothing" => "Temporal filter; 0 = instant",
        _ => "",
    }
}

/// `FixtureContent::CanvasSample` rows: Edge combo, the rest of
/// `CANVAS_SAMPLE_PARAMS` as sliders, a tap-live/waiting status line, and
/// the Resolume idiom hint (spec 008 §"Rig half" UI).
fn canvas_rows(ui: &mut Ui, cx: &mut SectionCx, id: RigFixtureId, params: &HashMap<String, f32>) {
    let current_edge = EdgeMode::from_param(
        params
            .get(PARAM_EDGE.key)
            .copied()
            .unwrap_or(PARAM_EDGE.default),
    );
    let edge_options: &[(EdgeMode, &str)] = &[
        (
            EdgeMode::Extend,
            "Extend \u{2014} clamp to the nearest edge pixel",
        ),
        (EdgeMode::Black, "Black \u{2014} strictly under the LED"),
    ];
    if let Some(new_edge) = primitives::combo_row(
        ui,
        &format!("rig_canvas_{}_edge", id.0),
        "Edge",
        current_edge,
        edge_options,
        None,
    ) {
        let mut next = params.clone();
        next.insert(PARAM_EDGE.key.to_string(), new_edge.as_param());
        let new = FixtureContent::CanvasSample { params: next };
        if let Some(m) = cx.project.set_fixture_content_mutation(id, new) {
            cx.push_mutation(m);
        }
        return; // One commit per frame — mirrors `effect_rows`.
    }

    for d in CANVAS_SAMPLE_PARAMS {
        if d.key == PARAM_EDGE.key {
            continue;
        }
        let cur = params.get(d.key).copied().unwrap_or(d.default);
        let row = ui.horizontal(|ui| {
            primitives::slider_row(
                ui,
                &format!("rig_canvas_{}_{}", id.0, d.key),
                d.label,
                cur,
                d.min..=d.max,
                d.unit,
                Some(d.default),
                None,
            )
        });
        row.response.on_hover_text(canvas_param_hover(d.key));
        let Some(new_v) = row.inner else {
            continue;
        };
        let mut next = params.clone();
        next.insert(d.key.to_string(), new_v);
        let new = FixtureContent::CanvasSample { params: next };
        if let Some(m) = cx.project.set_fixture_content_mutation(id, new) {
            cx.push_mutation(m);
        }
        // One commit per frame: the remaining descriptors would compare
        // against the now-stale `params` reference.
        break;
    }

    ui.add_space(theme::SP_1);
    // 008-T1.6 — read the tap from the producer side (`ControlPanelInputs`
    // carries the frame's `Arc<CanvasTap>`) rather than from
    // `RigFrame::tap_dims`: same object, but honest on a frame the rig
    // skipped. The clone lives less than a frame, so the readback ring still
    // recycles its buffer in place.
    match cx.inputs.canvas_tap.as_ref().map(|t| [t.width, t.height]) {
        Some([w, h]) => {
            primitives::chip(
                ui,
                &format!("tap live \u{00B7} {w}\u{00D7}{h}"),
                theme::LIVE,
            );
        }
        None => {
            ui.label(
                egui::RichText::new(
                    "Waiting for the first canvas frame \u{2014} showing the grey pulse.",
                )
                .small()
                .color(theme::TEXT_TERTIARY),
            );
        }
    }

    ui.label(
        egui::RichText::new("Mask the layer under the LEDs, not the fixture.")
            .small()
            .color(theme::TEXT_TERTIARY),
    );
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

/// Nearest-index resample of `colors` into `out` (`i * colors.len() /
/// out.len()`), pure and allocation-free — used to preview a
/// `CanvasSample` fixture's *actual* simulated colours instead of the
/// no-tap grey-pulse fallback (spec 008 "truthful preview").
fn preview_cells(colors: &[Rgb], out: &mut [Rgb]) {
    if colors.is_empty() || out.is_empty() {
        out.fill(Rgb::default());
        return;
    }
    let n = out.len();
    for (i, o) in out.iter_mut().enumerate() {
        *o = colors[i * colors.len() / n];
    }
}

/// 64 px \u{00D7} 12 px painter-drawn preview strip, re-rendered every
/// frame. `live` is `Some` only for `CanvasSample` fixtures with at least
/// one simulated pixel this frame (`cx.inputs.rig_frame`); when present it
/// wins over `render_content`'s grey-pulse fallback.
fn preview_strip(
    ui: &mut Ui,
    content: &FixtureContent,
    seed: u64,
    bpm_telemetry: f32,
    live: Option<&[Rgb]>,
) {
    ui.label(
        egui::RichText::new("Preview")
            .small()
            .color(theme::TEXT_TERTIARY),
    );
    let (rect, _resp) = ui.allocate_exact_size(egui::vec2(64.0, 12.0), egui::Sense::hover());

    let mut pixels: Vec<Rgb> = vec![Rgb::default(); 64];
    match live.filter(|c| !c.is_empty()) {
        Some(colors) => preview_cells(colors, &mut pixels),
        None => {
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
            effects::render_content(content, 64, &input, &mut pixels);
        }
    }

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

#[cfg(test)]
mod tests {
    use super::*;

    fn grey(v: u8) -> Rgb {
        Rgb(v, v, v)
    }

    #[test]
    fn preview_cells_first_and_last_map_to_ends() {
        let colors: Vec<Rgb> = (0..10).map(|i| grey(i * 25)).collect();
        let mut out = vec![Rgb::default(); 64];
        preview_cells(&colors, &mut out);
        assert_eq!(out[0], colors[0]);
        assert_eq!(out[63], colors[colors.len() - 1]);
    }

    #[test]
    fn preview_cells_monotonic() {
        // Nearest-index resample of a monotonically increasing source must
        // never step backwards, whatever the length ratio.
        let colors: Vec<Rgb> = (0..17).map(|i| Rgb(i * 15, 0, 0)).collect();
        let mut out = vec![Rgb::default(); 64];
        preview_cells(&colors, &mut out);
        for w in out.windows(2) {
            assert!(w[0].0 <= w[1].0, "not monotonic: {out:?}");
        }
    }

    #[test]
    fn preview_cells_empty_is_black() {
        let mut out = vec![Rgb(9, 9, 9); 64];
        preview_cells(&[], &mut out);
        assert!(out.iter().all(|c| *c == Rgb::default()));
    }

    #[test]
    fn preview_cells_length_preserved() {
        let colors: Vec<Rgb> = (0..5).map(|i| grey(i * 40)).collect();
        let mut out = vec![Rgb::default(); 64];
        preview_cells(&colors, &mut out);
        assert_eq!(out.len(), 64);
    }

    #[test]
    fn edge_combo_items_cover_both_modes() {
        // Mirrors `canvas_rows`' literal option list — both `EdgeMode`
        // variants must be present, each with a non-empty explanatory label.
        let options: &[(EdgeMode, &str)] = &[
            (
                EdgeMode::Extend,
                "Extend \u{2014} clamp to the nearest edge pixel",
            ),
            (EdgeMode::Black, "Black \u{2014} strictly under the LED"),
        ];
        assert_eq!(options.len(), 2);
        assert!(options.iter().any(|(m, _)| *m == EdgeMode::Extend));
        assert!(options.iter().any(|(m, _)| *m == EdgeMode::Black));
        for (_, label) in options {
            assert!(!label.is_empty());
        }
    }

    #[test]
    fn canvas_param_hover_texts_non_empty() {
        for d in CANVAS_SAMPLE_PARAMS {
            if d.key == PARAM_EDGE.key {
                continue;
            }
            assert!(
                !canvas_param_hover(d.key).is_empty(),
                "missing hover copy for {:?}",
                d.key
            );
        }
    }
}
