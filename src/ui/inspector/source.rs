//! 007-T1.3 — **Source**: what this layer *is*, before anything is done to it.
//!
//! Spec §4 row 1. The order is the order an operator answers questions in:
//! identity (kind + file) → fit (how the raster lands in the quad) →
//! blend / opacity (how it sits on the stack) → kind-specific controls
//! (FX preset params, video transport).
//!
//! Replaces the pre-007 `controls.rs` sub-sections `FX params`,
//! `Source fit`, `Video` and `Blend mode`, which were four sibling
//! `CollapsingHeader`s among ten (006 §B4: "disclosure as layout").

use egui::Ui;

use crate::project::command::{Mutation, SetLayerKind};
use crate::project::schema::{BlendMode, FitMode, LayerKind, LoopMode, Project};
use crate::ui::primitives;
use crate::ui::{SectionCx, Selection};
use crate::windows::theme;

use super::InspectorSection;

pub struct SourceSection;

impl InspectorSection for SourceSection {
    fn id(&self) -> &'static str {
        "source"
    }
    fn title(&self) -> &str {
        "Source"
    }
    fn glyph(&self) -> &'static str {
        "\u{25A3}" // ▣
    }
    fn applies(&self, sel: &Selection, p: &Project) -> bool {
        matches!(sel, Selection::Layer(i) if *i < p.layers.len())
    }
    fn show(&mut self, ui: &mut Ui, cx: &mut SectionCx) {
        let Some(idx) = cx.selected_layer() else {
            return;
        };

        identity_rows(ui, cx, idx);
        ui.add_space(theme::SP_2);

        if fit_applies(&cx.project.layers[idx].kind) {
            fit_rows(ui, cx, idx);
            ui.add_space(theme::SP_2);
        }

        blend_and_opacity_rows(ui, cx, idx);

        // ── kind-specific ──────────────────────────────────────────────
        match &cx.project.layers[idx].kind {
            LayerKind::FxLayer { .. } => {
                ui.add_space(theme::SP_2);
                ui.separator();
                fx_param_rows(ui, cx, idx);
            }
            LayerKind::Video { .. } => {
                ui.add_space(theme::SP_2);
                ui.separator();
                video_rows(ui, cx, idx);
            }
            _ => {}
        }
    }
}

// ---------------------------------------------------------------------------
// Identity — kind, file, reveal / replace
// ---------------------------------------------------------------------------

/// Operator-facing name for a layer kind. Deliberately *not* the enum
/// variant name: "FX" reads, "FxLayer" does not (006 §B11).
pub fn kind_label(kind: &LayerKind) -> &'static str {
    match kind {
        LayerKind::Image { .. } => "Image",
        LayerKind::Video { .. } => "Video",
        LayerKind::Svg { .. } => "SVG",
        LayerKind::FxLayer { .. } => "FX",
        LayerKind::Ndi { .. } => "NDI",
    }
}

/// 007-T4.5b — turn a *stored* asset path into the filesystem path the
/// loaders actually open, using the same bases they use
/// (`project::resolve_asset_path`: asset root, else project dir, else CWD).
///
/// Anything in the UI that asks the filesystem about a layer's asset —
/// "does it exist", "reveal it in Finder" — must go through here. Asking
/// about the stored path instead tests it against the process CWD, which is
/// what made every project-relative demo asset report "Missing on disk"
/// while rendering perfectly.
fn resolve_for_ui(cx: &SectionCx, stored: &std::path::Path) -> std::path::PathBuf {
    crate::project::resolve_asset_path(
        cx.inputs.project_dir.as_deref(),
        cx.project.asset_root.as_deref(),
        stored,
    )
}

fn identity_rows(ui: &mut Ui, cx: &mut SectionCx, idx: usize) {
    let kind_text = kind_label(&cx.project.layers[idx].kind).to_string();
    let path = cx.project.layers[idx]
        .kind
        .asset_path()
        .map(|p| p.to_path_buf());

    ui.horizontal(|ui| {
        ui.set_min_height(theme::ROW_H);
        ui.label(egui::RichText::new("Kind").color(theme::TEXT_SECONDARY));
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            primitives::chip(ui, &kind_text, theme::TEXT_SECONDARY);
        });
    });

    match &path {
        Some(p) => {
            // 007-T4.5b — the stored path is what the *project file* says
            // ("window-glow/photo.jpg"); the loaders resolve it against the
            // project dir before touching the filesystem. Testing the stored
            // path with `exists()` tests it against the process CWD, which is
            // why every demo's image read "Missing on disk" while rendering
            // perfectly. Resolve first, then ask.
            let resolved = resolve_for_ui(cx, p);
            let full = resolved.display().to_string();
            let short = p
                .file_name()
                .map(|n| n.to_string_lossy().to_string())
                .unwrap_or_else(|| full.clone());
            let exists = resolved.exists();
            ui.horizontal(|ui| {
                ui.set_min_height(theme::ROW_H);
                ui.label(egui::RichText::new("File").color(theme::TEXT_SECONDARY));
                let color = if exists {
                    theme::TEXT_PRIMARY
                } else {
                    theme::DESTRUCTIVE
                };
                ui.label(egui::RichText::new(&short).color(color))
                    .on_hover_text(&full);
            });
            if !exists {
                ui.label(
                    egui::RichText::new("Missing on disk — Replace… to relink.")
                        .small()
                        .color(theme::DESTRUCTIVE),
                );
            }
            ui.horizontal(|ui| {
                if ui
                    .small_button("Reveal\u{2026}")
                    .on_hover_text("Show this file in Finder")
                    .clicked()
                {
                    // The resolved path, not the stored one — Finder has no
                    // idea what the project dir is (007-T4.5b).
                    reveal_in_finder(&resolved);
                }
                if ui
                    .small_button("Replace\u{2026}")
                    .on_hover_text("Point this layer at a different file")
                    .clicked()
                {
                    replace_asset(cx, idx, p);
                }
            });
        }
        None => {
            // FX and NDI carry no path; say what they carry instead so the
            // row is never a blank "File —".
            let detail = match &cx.project.layers[idx].kind {
                LayerKind::FxLayer { preset_id, .. } => format!("preset {preset_id}"),
                LayerKind::Ndi { source_name } => format!("NDI source {source_name}"),
                _ => "no file".to_string(),
            };
            ui.horizontal(|ui| {
                ui.set_min_height(theme::ROW_H);
                ui.label(egui::RichText::new("Source").color(theme::TEXT_SECONDARY));
                ui.label(egui::RichText::new(detail).color(theme::TEXT_PRIMARY));
            });
        }
    }
}

/// macOS: `open -R` selects the file in Finder. A spawn failure is logged,
/// never surfaced — "Reveal" is a convenience, not a step in any workflow.
fn reveal_in_finder(path: &std::path::Path) {
    #[cfg(target_os = "macos")]
    {
        if let Err(e) = std::process::Command::new("open")
            .arg("-R")
            .arg(path)
            .spawn()
        {
            tracing::warn!(target: "rmap::ux", error = %e, "reveal in Finder failed");
        }
    }
    #[cfg(not(target_os = "macos"))]
    {
        let _ = path;
    }
}

/// Swap the layer's asset path, keeping every other field of the kind.
/// Routed through `SetLayerKind` because the path lives inside the enum
/// payload — there is no narrower mutation, and the whole-enum Reverse rule
/// (`src/project/CLAUDE.md`) is exactly what `SetLayerKind` implements.
fn replace_asset(cx: &mut SectionCx, idx: usize, current: &std::path::Path) {
    let project_dir = None;
    let Some(new_path) =
        crate::windows::file_dialogs::pick_relink_replacement(current, project_dir)
    else {
        return;
    };
    let old = cx.project.layers[idx].kind.clone();
    let new = match old.clone() {
        LayerKind::Image { fit, focal, .. } => LayerKind::Image {
            path: new_path,
            fit,
            focal,
        },
        LayerKind::Svg { .. } => LayerKind::Svg { svg_path: new_path },
        LayerKind::Video {
            speed,
            loop_mode,
            clip_in,
            clip_out,
            bpm_lock,
            fit,
            focal,
            ..
        } => LayerKind::Video {
            path: new_path,
            speed,
            loop_mode,
            clip_in,
            clip_out,
            bpm_lock,
            fit,
            focal,
        },
        other => other,
    };
    // `LayerKind` is not `PartialEq` (its `FxLayer` payload carries a
    // `HashMap`), so compare the one field this edit touches.
    if new.asset_path() != old.asset_path() {
        cx.push_mutation(Mutation::SetLayerKind(SetLayerKind {
            layer_idx: idx,
            new,
            old,
        }));
        cx.act(crate::ui::UiAction::RebuildLayers);
    }
}

// ---------------------------------------------------------------------------
// Fit + focal
// ---------------------------------------------------------------------------

fn fit_applies(kind: &LayerKind) -> bool {
    matches!(kind, LayerKind::Image { .. } | LayerKind::Video { .. })
}

fn fit_label(fit: FitMode) -> &'static str {
    match fit {
        FitMode::Cover => "Cover",
        FitMode::Contain => "Contain",
        FitMode::Stretch => "Stretch",
    }
}

fn fit_rows(ui: &mut Ui, cx: &mut SectionCx, idx: usize) {
    let (fit, focal) = match &cx.project.layers[idx].kind {
        LayerKind::Image { fit, focal, .. } | LayerKind::Video { fit, focal, .. } => (*fit, *focal),
        _ => return,
    };

    ui.horizontal(|ui| {
        ui.set_min_height(theme::ROW_H);
        ui.label(egui::RichText::new("Fit").color(theme::TEXT_SECONDARY));
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            ui.label(egui::RichText::new(fit_label(fit)).color(theme::TEXT_PRIMARY))
                .on_hover_text("Set on import. A fit picker lands with the add flow (007-T1.7).");
        });
    });

    if !matches!(fit, FitMode::Cover) {
        ui.label(
            egui::RichText::new("Focal point applies to Cover fit only.")
                .small()
                .color(theme::TEXT_TERTIARY),
        );
        return;
    }

    let mut next = focal;
    let mut changed = false;
    if let Some(v) = primitives::slider_row(
        ui,
        "focal_x",
        "Focal X",
        focal[0],
        0.0..=1.0,
        "",
        Some(0.5),
        Some(crate::windows::glossary::GlossaryTerm::FocalPoint),
    ) {
        next[0] = v;
        changed = true;
    }
    if let Some(v) = primitives::slider_row(
        ui,
        "focal_y",
        "Focal Y",
        focal[1],
        0.0..=1.0,
        "",
        Some(0.5),
        Some(crate::windows::glossary::GlossaryTerm::FocalPoint),
    ) {
        next[1] = v;
        changed = true;
    }
    if changed {
        let clamped = [next[0].clamp(0.0, 1.0), next[1].clamp(0.0, 1.0)];
        let m = cx.project.set_layer_focal_mutation(idx, clamped);
        cx.push_mutation(m);
    }
}

// ---------------------------------------------------------------------------
// Blend + opacity
// ---------------------------------------------------------------------------

fn blend_label(m: BlendMode) -> &'static str {
    match m {
        BlendMode::Normal => "Normal",
        BlendMode::Add => "Add",
        BlendMode::Multiply => "Multiply",
        BlendMode::Screen => "Screen",
    }
}

fn blend_and_opacity_rows(ui: &mut Ui, cx: &mut SectionCx, idx: usize) {
    let current = cx.project.layers[idx].blend_mode;
    if let Some(new) = primitives::combo_row(
        ui,
        "layer_blend",
        "Blend",
        current,
        &[
            (BlendMode::Normal, blend_label(BlendMode::Normal)),
            (BlendMode::Add, blend_label(BlendMode::Add)),
            (BlendMode::Multiply, blend_label(BlendMode::Multiply)),
            (BlendMode::Screen, blend_label(BlendMode::Screen)),
        ],
        Some(crate::windows::glossary::GlossaryTerm::BlendMode),
    ) {
        let m = cx.project.set_layer_blend_mode_mutation(idx, new);
        cx.push_mutation(m);
    }

    let opacity = cx.project.layers[idx].opacity;
    if let Some(new) = primitives::slider_row(
        ui,
        "opacity",
        "Opacity",
        opacity,
        0.0..=1.0,
        "",
        Some(1.0),
        Some(crate::windows::glossary::GlossaryTerm::Opacity),
    ) {
        let m = cx.project.set_layer_opacity_mutation(idx, new);
        cx.push_mutation(m);
    }
}

// ---------------------------------------------------------------------------
// FX preset params (was `controls::show_fx_params_section`)
// ---------------------------------------------------------------------------

fn fx_param_rows(ui: &mut Ui, cx: &mut SectionCx, idx: usize) {
    let (preset_id, current) = match &cx.project.layers[idx].kind {
        LayerKind::FxLayer {
            preset_id, params, ..
        } => (preset_id.clone(), params.clone()),
        _ => return,
    };

    ui.horizontal(|ui| {
        ui.label(
            egui::RichText::new(format!("Preset \u{00B7} {preset_id}"))
                .small()
                .color(theme::TEXT_TERTIARY),
        );
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            if ui.small_button("Save as preset\u{2026}").clicked() {
                cx.panel.preset_browser.open_save_dialog(idx);
            }
            if ui.small_button("Browse\u{2026}").clicked() {
                cx.panel.preset_browser.open_for_layer(idx);
            }
        });
    });

    let descriptors = crate::render::fx_presets::fx_param_descriptors(preset_id.as_str());
    if descriptors.is_empty() {
        ui.label(
            egui::RichText::new("This FX preset has no tunable parameters.")
                .small()
                .color(theme::TEXT_TERTIARY),
        );
        return;
    }

    for d in descriptors {
        let cur = current.get(d.key).copied().unwrap_or(d.default);
        let Some(new) = primitives::slider_row(
            ui,
            &format!("fx_{}_{}", idx, d.key),
            d.label,
            cur,
            d.min..=d.max,
            "",
            Some(d.default),
            None,
        ) else {
            continue;
        };
        let mut next = current.clone();
        next.insert(d.key.to_string(), new);
        // Pre-flight the particle budget. Refusing here (rather than pushing
        // a no-op mutation) keeps a rejected drag out of the undo stack.
        if let Some((_key, _val, max)) = cx.project.fx_layer_params_over_budget(idx, &next) {
            cx.toast(crate::windows::toast::Toast::warn(format!(
                "Particle count exceeds budget (max: {max})"
            )));
        } else {
            let m = cx.project.set_fx_layer_params_mutation(idx, next);
            cx.push_mutation(m);
        }
        // One commit per frame: the remaining descriptors would compare
        // against the now-stale `current` clone.
        break;
    }
}

// ---------------------------------------------------------------------------
// Video transport (was the `Video` sub-section)
// ---------------------------------------------------------------------------

fn loop_mode_label(m: LoopMode) -> &'static str {
    match m {
        LoopMode::Once => "Once",
        LoopMode::Loop => "Loop",
        LoopMode::PingPong => "Ping-pong",
    }
}

fn video_rows(ui: &mut Ui, cx: &mut SectionCx, idx: usize) {
    let (speed, loop_mode, clip_in, clip_out, bpm_lock) = match &cx.project.layers[idx].kind {
        LayerKind::Video {
            speed,
            loop_mode,
            clip_in,
            clip_out,
            bpm_lock,
            ..
        } => (*speed, *loop_mode, *clip_in, *clip_out, *bpm_lock),
        _ => return,
    };

    if let Some(new) = primitives::slider_row(
        ui,
        "vid_speed",
        "Speed",
        speed,
        0.25..=4.0,
        "\u{00D7}",
        Some(1.0),
        None,
    ) {
        let m = cx.project.set_video_speed_mutation(idx, new);
        cx.push_mutation(m);
        cx.panel
            .pending_video_controls
            .push((idx, crate::video_layer::VideoControl::SetSpeed(new)));
    }

    let mut staged: Option<LoopMode> = None;
    ui.horizontal(|ui| {
        ui.set_min_height(theme::ROW_H);
        ui.label(egui::RichText::new("Loop").color(theme::TEXT_SECONDARY));
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            egui::ComboBox::from_id_salt(("rmap_loop_mode", idx))
                .selected_text(loop_mode_label(loop_mode))
                .show_ui(ui, |ui| {
                    for mode in [LoopMode::Loop, LoopMode::Once, LoopMode::PingPong] {
                        let resp = ui.selectable_label(loop_mode == mode, loop_mode_label(mode));
                        let resp = if matches!(mode, LoopMode::PingPong) {
                            resp.on_hover_text(
                                "Reverse decode needs the I-frame cache (Phase 7); \
                                 Ping-pong currently plays forward and loops.",
                            )
                        } else {
                            resp
                        };
                        if resp.clicked() {
                            staged = Some(mode);
                        }
                    }
                });
        });
    });
    if let Some(new) = staged {
        if new != loop_mode {
            let m = cx.project.set_video_loop_mode_mutation(idx, new);
            cx.push_mutation(m);
            cx.panel
                .pending_video_controls
                .push((idx, crate::video_layer::VideoControl::SetLoopMode(new)));
        }
    }

    // In / Out. `f32::INFINITY` is the "no out-trim" sentinel and renders as
    // "end"; an invalid range is dropped silently rather than committed, so
    // undo never carries a clip_out <= clip_in.
    let mut new_in = clip_in;
    let mut new_out = clip_out;
    let mut touched = false;
    if let Some(v) = primitives::drag_row(
        ui,
        "vid_in",
        "In",
        clip_in,
        0.0..=3600.0,
        " s",
        Some(0.0),
        Some(crate::windows::glossary::GlossaryTerm::InOutPoints),
    ) {
        new_in = v;
        touched = true;
    }
    ui.horizontal(|ui| {
        ui.set_min_height(theme::ROW_H);
        ui.label(egui::RichText::new("Out").color(theme::TEXT_SECONDARY));
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            let mut shown = clip_out;
            let resp = ui.add(
                egui::DragValue::new(&mut shown)
                    .range(0.0_f32..=3600.0_f32)
                    .speed(0.05)
                    .custom_formatter(|v, _| {
                        if v.is_infinite() {
                            "end".to_string()
                        } else {
                            format!("{v:.2}")
                        }
                    }),
            );
            if resp.drag_stopped() || resp.lost_focus() {
                new_out = shown;
                touched = true;
            }
        });
    });
    if touched {
        let valid = new_in >= 0.0 && new_out > new_in;
        let changed = (new_in - clip_in).abs() > 1e-4
            || !((new_out.is_infinite() && clip_out.is_infinite())
                || (new_out - clip_out).abs() < 1e-4);
        if valid && changed {
            let m = cx
                .project
                .set_video_clip_range_mutation(idx, new_in, new_out);
            cx.push_mutation(m);
            cx.panel.pending_video_controls.push((
                idx,
                crate::video_layer::VideoControl::SetClipRange {
                    clip_in: new_in,
                    clip_out: new_out,
                },
            ));
        }
    }

    let mut lock = bpm_lock;
    if ui
        .checkbox(&mut lock, "BPM-lock speed")
        .on_hover_text("Effective speed = speed \u{00D7} (BPM / 120).")
        .changed()
    {
        let m = cx.project.set_video_bpm_lock_mutation(idx, lock);
        cx.push_mutation(m);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    // 007-T4.5b — the Source section's "Missing on disk" verdict.
    // `resolve_for_ui` needs a `SectionCx` (and so an egui-free `Project`
    // plus `ControlPanelInputs`), so the test exercises the resolution rule
    // it delegates to directly: a project-relative path that exists under
    // the project dir must not be reported missing, even though the same
    // path relative to the process CWD does not exist.
    #[test]
    fn project_relative_asset_under_the_project_dir_is_not_missing() {
        use crate::project::resolve_asset_path;
        use std::path::Path;

        let dir = std::env::temp_dir().join(format!(
            "rmap_t45b_{}_{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        std::fs::create_dir_all(dir.join("media")).unwrap();
        let asset = dir.join("media").join("photo.jpg");
        std::fs::write(&asset, b"not really a jpeg").unwrap();

        let stored = Path::new("media/photo.jpg");
        assert!(
            !stored.exists(),
            "precondition: the stored path must not resolve against the CWD, \
             otherwise this test cannot tell the two bases apart",
        );

        let resolved = resolve_asset_path(Some(&dir), None, stored);
        assert_eq!(resolved, asset);
        assert!(
            resolved.exists(),
            "a relative path that resolves under the project dir is present, \
             so the Source section must not flag it as missing",
        );

        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn kind_labels_are_operator_facing() {
        assert_eq!(
            kind_label(&LayerKind::FxLayer {
                preset_id: "x".into(),
                params: Default::default(),
                seed: 0,
                t_layer_added_secs: 0.0,
            }),
            "FX",
            "the operator never sees the enum variant name (006 §B11)",
        );
        assert_eq!(
            kind_label(&LayerKind::Svg {
                svg_path: "a.svg".into()
            }),
            "SVG"
        );
    }

    #[test]
    fn fit_applies_only_to_raster_sources() {
        assert!(fit_applies(&LayerKind::Image {
            path: "a.png".into(),
            fit: FitMode::Cover,
            focal: [0.5, 0.5],
        }));
        assert!(!fit_applies(&LayerKind::Ndi {
            source_name: "cam".into()
        }));
    }
}
