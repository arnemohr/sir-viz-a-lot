//! 007-T1.3 — **Show**: what the inspector says when nothing is selected.
//!
//! Spec §4 row 11. Pre-007 these five groups sat *above* the per-layer
//! controls in the floating Controls window, so an operator scrolled past
//! global settings to reach the thing they had just clicked (006 §B4). Making
//! them the empty-selection state inverts that: global settings are what you
//! see when you are not working on anything, and never otherwise.
//!
//! Five groups, in the order an operator needs them: **Master** trims,
//! **Outputs** (each row selects that output), **Art-Net**, **Project**,
//! **Diagnostics**.

use egui::Ui;

use crate::project::schema::Project;
use crate::ui::primitives;
use crate::ui::{SectionCx, Selection};
use crate::windows::theme;

use super::InspectorSection;

pub struct ShowSection;

impl InspectorSection for ShowSection {
    fn id(&self) -> &'static str {
        "show"
    }
    fn title(&self) -> &str {
        "Show"
    }
    fn glyph(&self) -> &'static str {
        "\u{2637}" // ☷
    }
    fn applies(&self, sel: &Selection, _p: &Project) -> bool {
        sel.is_none()
    }
    fn show(&mut self, ui: &mut Ui, cx: &mut SectionCx) {
        master_rows(ui, cx);
        ui.add_space(theme::SP_2);
        ui.separator();
        outputs_rows(ui, cx);
        ui.add_space(theme::SP_2);
        ui.separator();
        artnet_rows(ui, cx);
        ui.add_space(theme::SP_2);
        ui.separator();
        project_rows(ui, cx);
        ui.add_space(theme::SP_2);
        ui.separator();
        diagnostics_rows(ui, cx);
    }
}

// ---------------------------------------------------------------------------
// Master
// ---------------------------------------------------------------------------

fn master_rows(ui: &mut Ui, cx: &mut SectionCx) {
    group_label(ui, "Master");
    if let Some(v) = primitives::slider_row(
        ui,
        "show_gamma",
        "Gamma",
        cx.project.gamma,
        0.2..=4.0,
        "",
        1.0,
    ) {
        let m = cx.project.set_gamma_mutation(v);
        cx.push_mutation(m);
    }
    if let Some(v) = primitives::slider_row(
        ui,
        "show_brightness",
        "Brightness",
        cx.project.brightness,
        -1.0..=1.0,
        "",
        0.0,
    ) {
        let m = cx.project.set_brightness_mutation(v);
        cx.push_mutation(m);
    }
    if let Some(v) = primitives::slider_row(
        ui,
        "show_contrast",
        "Contrast",
        cx.project.contrast,
        0.0..=4.0,
        "",
        1.0,
    ) {
        let m = cx.project.set_contrast_mutation(v);
        cx.push_mutation(m);
    }
}

// ---------------------------------------------------------------------------
// Outputs
// ---------------------------------------------------------------------------

fn outputs_rows(ui: &mut Ui, cx: &mut SectionCx) {
    group_label(ui, "Outputs");
    let rows: Vec<(usize, String, bool)> = cx
        .project
        .output_targets
        .iter()
        .enumerate()
        .map(|(i, t)| {
            let name = cx
                .inputs
                .monitor_names
                .get(t.fallback_index)
                .cloned()
                .unwrap_or_else(|| format!("Display {}", t.fallback_index));
            let trimmed = t.gamma_override.is_some()
                || t.brightness_override.is_some()
                || t.contrast_override.is_some()
                || t.rgb_matrix != crate::project::schema::rgb_matrix_identity();
            (i, name, trimmed)
        })
        .collect();

    for (i, name, trimmed) in rows {
        let mut clicked = false;
        ui.horizontal(|ui| {
            ui.set_min_height(theme::ROW_H);
            if ui
                .selectable_label(false, format!("{i} \u{00B7} {name}"))
                .on_hover_text("Open this output's trims, RGB matrix and edge blend")
                .clicked()
            {
                clicked = true;
            }
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if trimmed {
                    primitives::chip(ui, "trimmed", theme::ACCENT_DIM);
                }
            });
        });
        if clicked {
            cx.select(Selection::Output(i));
        }
    }
}

// ---------------------------------------------------------------------------
// Art-Net
// ---------------------------------------------------------------------------

/// One line per configured universe. Per-universe destinations are authored
/// in 007-T2.7; this is the read-out that tells an operator at a glance
/// whether anything will leave the machine.
fn artnet_rows(ui: &mut Ui, cx: &mut SectionCx) {
    group_label(ui, "Art-Net");

    #[cfg(feature = "lighting")]
    let fallback = cx.project.artnet_dest.clone();
    #[cfg(not(feature = "lighting"))]
    let fallback: Option<String> = None;

    if cx.project.rig.universes.is_empty() {
        ui.label(
            egui::RichText::new(
                "No universes yet \u{2014} add one with the rig (007-T2.6) to drive LEDs.",
            )
            .small()
            .color(theme::TEXT_TERTIARY),
        );
    }
    for u in &cx.project.rig.universes {
        let dest = u
            .artnet_dest
            .clone()
            .or_else(|| fallback.clone())
            .unwrap_or_else(|| "\u{2014}".to_string());
        let label = if u.label.is_empty() {
            format!("U{}", u.id)
        } else {
            format!("U{} \u{00B7} {}", u.id, u.label)
        };
        ui.horizontal(|ui| {
            ui.set_min_height(theme::ROW_H);
            ui.label(egui::RichText::new(label).color(theme::TEXT_SECONDARY));
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                ui.label(
                    egui::RichText::new(format!("{dest}  @{} Hz", u.rate_hz))
                        .monospace()
                        .small()
                        .color(theme::TEXT_PRIMARY),
                );
            });
        });
    }
    if let Some(dest) = fallback {
        ui.label(
            egui::RichText::new(format!("Project fallback destination: {dest}"))
                .small()
                .color(theme::TEXT_TERTIARY),
        );
    }
}

// ---------------------------------------------------------------------------
// Project
// ---------------------------------------------------------------------------

fn project_rows(ui: &mut Ui, cx: &mut SectionCx) {
    group_label(ui, "Project");

    ui.horizontal(|ui| {
        ui.set_min_height(theme::ROW_H);
        ui.label(egui::RichText::new("File").color(theme::TEXT_SECONDARY));
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            let (text, color) = if cx.inputs.dirty {
                (
                    format!("\u{2022} {}", cx.inputs.project_name),
                    theme::WARNING,
                )
            } else {
                (cx.inputs.project_name.clone(), theme::TEXT_PRIMARY)
            };
            ui.label(egui::RichText::new(text).color(color))
                .on_hover_text(if cx.inputs.dirty {
                    "Unsaved changes"
                } else {
                    "Saved"
                });
        });
    });

    ui.horizontal(|ui| {
        if ui.button("Save").clicked() {
            cx.act(crate::ui::UiAction::RequestSave);
        }
        if ui.button("Save as\u{2026}").clicked() {
            cx.act(crate::ui::UiAction::RequestSaveAs);
        }
    });

    let windowed = cx.project.output_windowed;
    let mut edit = windowed;
    if ui
        .checkbox(&mut edit, "Windowed output")
        .on_hover_text("Opens a 1280\u{00D7}720 window instead of fullscreen. Restart to apply.")
        .changed()
    {
        let m = cx.project.set_output_windowed_mutation(edit);
        cx.push_mutation(m);
    }

    if let Some(v) = primitives::slider_row(
        ui,
        "show_crossfade",
        "Cue crossfade",
        cx.project.crossfade_duration_s,
        0.0..=5.0,
        " s",
        0.0,
    ) {
        let m = cx.project.set_crossfade_duration_s_mutation(v);
        cx.push_mutation(m);
    }
    ui.label(
        egui::RichText::new(
            "0 = snap. Crossfade only fires when both cues share the same layer \
             topology; structural changes snap regardless.",
        )
        .small()
        .color(theme::TEXT_TERTIARY),
    );
}

// ---------------------------------------------------------------------------
// Diagnostics
// ---------------------------------------------------------------------------

fn diagnostics_rows(ui: &mut Ui, cx: &mut SectionCx) {
    group_label(ui, "Diagnostics");

    // egui's smoothed frame time is the control window's own cadence, which
    // is what an operator is looking at; the projector runs the same loop.
    let dt = ui.ctx().input(|i| i.stable_dt).max(1e-6);
    ui.horizontal(|ui| {
        ui.set_min_height(theme::ROW_H);
        ui.label(egui::RichText::new("Frame rate").color(theme::TEXT_SECONDARY));
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            let fps = 1.0 / dt;
            let color = if fps >= 50.0 {
                theme::SUCCESS
            } else {
                theme::WARNING
            };
            ui.label(
                egui::RichText::new(format!("{fps:.0} fps"))
                    .monospace()
                    .color(color),
            );
        });
    });

    let audio_dropped = crate::modulators::audio::dropped_count();
    let total_dropped = audio_dropped.saturating_add(cx.inputs.texture_upload_dropped);
    ui.horizontal(|ui| {
        ui.set_min_height(theme::ROW_H);
        ui.label(egui::RichText::new("Dropped frames").color(theme::TEXT_SECONDARY));
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            let color = if total_dropped == 0 {
                theme::TEXT_TERTIARY
            } else {
                theme::WARNING
            };
            ui.label(
                egui::RichText::new(format!("{total_dropped}"))
                    .monospace()
                    .color(color),
            )
            .on_hover_text(format!(
                "audio: {audio_dropped} \u{00B7} texture-upload: {}",
                cx.inputs.texture_upload_dropped
            ));
        });
    });

    // Non-zero means the renderer panicked mid-frame and the show survived it
    // (`show_day::panic_restore`). Silence here is the healthy state, so the
    // badge only appears when there is something to say.
    let restored = crate::show_day::panic_restore::panic_restored_count();
    if restored > 0 {
        ui.horizontal(|ui| {
            ui.set_min_height(theme::ROW_H);
            ui.label(egui::RichText::new("Panic-restored").color(theme::TEXT_SECONDARY));
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                primitives::chip(ui, &format!("{restored} frames"), theme::DESTRUCTIVE);
            });
        });
    }

    #[cfg(feature = "lighting")]
    {
        ui.horizontal(|ui| {
            ui.set_min_height(theme::ROW_H);
            ui.label(egui::RichText::new("DMX").color(theme::TEXT_SECONDARY));
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                let color = if cx.inputs.dmx_active {
                    theme::LIVE
                } else {
                    theme::TEXT_TERTIARY
                };
                ui.label(
                    egui::RichText::new(format!("\u{25CF} {} pkt/s", cx.inputs.dmx_packet_rate))
                        .monospace()
                        .color(color),
                );
            });
        });
    }
}

/// Sub-heading inside the Show card. Not a nested `section_card` — cards
/// inside cards is the "disclosure as layout" pattern 006 §B4 flagged.
fn group_label(ui: &mut Ui, text: &str) {
    ui.label(
        egui::RichText::new(text)
            .small()
            .strong()
            .color(theme::TEXT_SECONDARY),
    );
}
