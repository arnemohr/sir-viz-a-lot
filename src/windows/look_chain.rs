//! 004-T1.25–T1.29, T1.32 — Look chain section: unified per-layer effect
//! chain UI. Replaces the T1.24 stub.

use egui::{Color32, Frame, RichText, Sense, Ui, Vec2};

use crate::controls::midi_learn::LearnTarget;
use crate::effects::{Effect, EffectNode, IntentGroup, effect_is_no_op, intent_group};
use crate::modulators::Modulator;
use crate::project::command::{ModulatorField, Mutation};
use crate::project::schema::Project;
use crate::ui::primitives;
use crate::windows::control_panel::{ControlPanelState, EffectChange};
use crate::windows::theme;

/// 007-T1.9 — every effect-node parameter row now goes through
/// `primitives::modulator_row`, which returns the whole new [`Modulator`];
/// this wraps that into the `EffectChange::ModulatorSwitch` the rest of the
/// detail panel already expects (binding switch, Static edit and sub-param
/// edit are indistinguishable to the caller — all three replace the field).
#[allow(clippy::too_many_arguments)]
fn modulator_row(
    ui: &mut Ui,
    id: &str,
    label: &str,
    m: &Modulator,
    range: std::ops::RangeInclusive<f32>,
    unit: &str,
    field: ModulatorField,
    node_idx: usize,
    layer_idx: usize,
) -> Option<EffectChange> {
    let learn = LearnTarget::Effect {
        layer_idx,
        effect_idx: node_idx,
        field,
    };
    primitives::modulator_row(ui, id, label, m, range, unit, None, None, learn).map(|new| {
        EffectChange::ModulatorSwitch {
            effect_idx: node_idx,
            field,
            new,
        }
    })
}

// ---------------------------------------------------------------------------
// T1.25 helpers — intent group → glyph + color
// ---------------------------------------------------------------------------

/// Returns `(emoji_glyph, color)` for the given `IntentGroup`.
pub(crate) fn intent_group_glyph(g: IntentGroup) -> (&'static str, Color32) {
    match g {
        IntentGroup::Warp => ("\u{1F300}", Color32::from_rgb(0x7B, 0x9E, 0xFF)), // 🌀 soft blue
        IntentGroup::Color => ("\u{1F3A8}", Color32::from_rgb(0xFF, 0xA0, 0x60)), // 🎨 amber
        // 007-T4.3: 🧱/🧩 have no glyph in egui's bundled fonts (tofu) — a
        // fill pattern reads as "texture" / "composed layers" without one.
        IntentGroup::Texture => ("\u{25A9}", Color32::from_rgb(0xA0, 0xC8, 0x80)), // ▩ sage
        IntentGroup::Compose => ("\u{25A6}", Color32::from_rgb(0xCC, 0xCC, 0xCC)), // ▦ grey
        IntentGroup::Animate => ("\u{1F30A}", Color32::from_rgb(0x80, 0xE0, 0xD0)), // 🌊 teal
        IntentGroup::Generative => ("\u{2728}", Color32::from_rgb(0xE0, 0xC0, 0xFF)), // ✨ lavender
    }
}

/// A full-layer-quad polygon in normalized output-space `[0,1]²`.
///
/// Winding matches `zone_templates::window_rectangle` (clockwise, y-down):
/// top-left → top-right → bottom-right → bottom-left.
pub(crate) fn full_quad_polygon() -> Vec<[f32; 2]> {
    vec![[0.0, 0.0], [1.0, 0.0], [1.0, 1.0], [0.0, 1.0]]
}

// ---------------------------------------------------------------------------
// Effect display name helper (master-detail overhaul)
// ---------------------------------------------------------------------------

/// Human-readable name for displaying an effect in the chain row and detail panel header.
///
/// For non-Treatment variants, returns the variant name.
/// For `Effect::Treatment`, prettifies the preset id: replaces `_` with ` ` and
/// capitalizes the first letter (e.g. `"ripple_lens"` → `"Ripple lens"`).
fn effect_display_name(effect: &Effect) -> String {
    match effect {
        Effect::Color { .. } => "Color".to_string(),
        Effect::Blur { .. } => "Blur".to_string(),
        Effect::Tint { .. } => "Tint".to_string(),
        Effect::Transform { .. } => "Transform".to_string(),
        Effect::Feedback { .. } => "Feedback".to_string(),
        Effect::External { .. } => "External".to_string(),
        // 005-T2.2 — placeholder; full UI lands in T4.1.
        Effect::LightTrail { .. } => "Light trail".to_string(),
        Effect::Treatment { id, .. } => {
            // Replace underscores with spaces and capitalize the first letter.
            let with_spaces = id.replace('_', " ");
            let mut chars = with_spaces.chars();
            match chars.next() {
                None => String::new(),
                Some(first) => {
                    let up: String = first.to_uppercase().collect();
                    up + chars.as_str()
                }
            }
        }
    }
}

// ---------------------------------------------------------------------------
// T1.26 — expand-body: full param list
// ---------------------------------------------------------------------------

/// Staged treatment param change: (node_idx, key, value).
struct TreatmentParamChange {
    node_idx: usize,
    key: String,
    value: f32,
}

/// 005-T4.1 — Staged LightTrail scalar-field change for flush to `SetLayerEffects`.
/// Mirrors `TreatmentParamChange` but uses a typed field discriminant instead of
/// a string key, since `Effect::LightTrail` fields are known at compile time.
enum LightTrailFieldChange {
    TrailLength(f32),
    HeadSize(f32),
    StrokeWidth(f32),
    GlowBlur(f32),
    OpacityFade(f32),
    GradientSpread(f32),
    Start(f32),
    End(f32),
    Align(bool),
    PathIndex(u32),
    SampleResolution(u32),
    Palette(crate::effects::light_trail::Palette),
}

struct LightTrailParamChange {
    node_idx: usize,
    field: LightTrailFieldChange,
}

/// Render per-param sliders for a Treatment node.
/// Returns a list of (key, new_value) pairs for params that changed on
/// drag-stop or focus-loss. The caller dispatches SetLayerEffects after the loop.
fn show_treatment_params_read_only(
    ui: &mut Ui,
    id: &str,
    params: &std::collections::HashMap<String, f32>,
    node_idx: usize,
) -> Vec<TreatmentParamChange> {
    let mut changes = Vec::new();
    let descriptors = crate::render::treatments::param_descriptors(id);
    if descriptors.is_empty() {
        ui.weak(format!("'{id}' has no tunable parameters."));
        return changes;
    }
    for d in descriptors {
        let cur = params.get(d.key).copied().unwrap_or(d.default);
        if let Some(new) = primitives::slider_row(
            ui,
            &format!("{id}_{node_idx}_{}", d.key),
            d.label,
            cur,
            d.min..=d.max,
            "",
            Some(d.default),
            None,
        ) {
            changes.push(TreatmentParamChange {
                node_idx,
                key: d.key.to_string(),
                value: new,
            });
        }
    }
    changes
}

/// Render sliders for all fields of a non-Treatment Effect.
/// Returns staged `EffectChange`s; also returns treatment and light-trail param changes.
fn show_effect_full_params(
    ui: &mut Ui,
    effect: &Effect,
    node_idx: usize,
    layer_idx: usize,
    staged: &mut Vec<(usize, EffectChange)>,
    treatment_changes: &mut Vec<TreatmentParamChange>,
    light_trail_changes: &mut Vec<LightTrailParamChange>,
) {
    // We take `&Effect` (not `&mut Effect`) to avoid writing to the live
    // project during rendering. Modulator changes are returned as EffectChange;
    // Treatment param changes as TreatmentParamChange. Callers dispatch
    // mutations after the loop.
    //
    // Exception: Transform.translate is a plain [f32;2] — it's staged as
    // EffectChange::TransformTranslate{X,Y} and applied post-loop.
    match effect {
        Effect::Color {
            hue,
            saturation,
            brightness,
            contrast,
        } => {
            if let Some(c) = modulator_row(
                ui,
                &format!("{node_idx}_hue"),
                "Hue",
                hue,
                -180.0..=180.0,
                "\u{00B0}",
                ModulatorField::ColorHue,
                node_idx,
                layer_idx,
            ) {
                staged.push((node_idx, c));
            }
            if let Some(c) = modulator_row(
                ui,
                &format!("{node_idx}_sat"),
                "Saturation",
                saturation,
                0.0..=2.0,
                "",
                ModulatorField::ColorSaturation,
                node_idx,
                layer_idx,
            ) {
                staged.push((node_idx, c));
            }
            if let Some(c) = modulator_row(
                ui,
                &format!("{node_idx}_bri"),
                "Brightness",
                brightness,
                -1.0..=1.0,
                "",
                ModulatorField::ColorBrightness,
                node_idx,
                layer_idx,
            ) {
                staged.push((node_idx, c));
            }
            if let Some(c) = modulator_row(
                ui,
                &format!("{node_idx}_con"),
                "Contrast",
                contrast,
                0.0..=2.0,
                "",
                ModulatorField::ColorContrast,
                node_idx,
                layer_idx,
            ) {
                staged.push((node_idx, c));
            }
        }
        Effect::Tint { amount, .. } => {
            if let Some(c) = modulator_row(
                ui,
                &format!("{node_idx}_tamt"),
                "Amount",
                amount,
                0.0..=1.0,
                "",
                ModulatorField::TintAmount,
                node_idx,
                layer_idx,
            ) {
                staged.push((node_idx, c));
            }
        }
        Effect::Blur { radius_px } => {
            if let Some(c) = modulator_row(
                ui,
                &format!("{node_idx}_blur"),
                "Radius",
                radius_px,
                0.0..=32.0,
                "px",
                ModulatorField::BlurRadius,
                node_idx,
                layer_idx,
            ) {
                staged.push((node_idx, c));
            }
        }
        Effect::Transform {
            translate,
            rotate_deg,
            scale_x,
            scale_y,
        } => {
            // translate is a plain [f32; 2] — no Modulator, so it's a
            // straightforward pair of `slider_row`s rather than `modulator_row`.
            if let Some(v) = primitives::slider_row(
                ui,
                &format!("{node_idx}_tx"),
                "Translate X",
                translate[0],
                -1.0..=1.0,
                "",
                Some(0.0),
                None,
            ) {
                staged.push((node_idx, EffectChange::TransformTranslateX(v)));
            }
            if let Some(v) = primitives::slider_row(
                ui,
                &format!("{node_idx}_ty"),
                "Translate Y",
                translate[1],
                -1.0..=1.0,
                "",
                Some(0.0),
                None,
            ) {
                staged.push((node_idx, EffectChange::TransformTranslateY(v)));
            }
            if let Some(c) = modulator_row(
                ui,
                &format!("{node_idx}_rot"),
                "Rotate",
                rotate_deg,
                -180.0..=180.0,
                "\u{00B0}",
                ModulatorField::TransformRotateDeg,
                node_idx,
                layer_idx,
            ) {
                staged.push((node_idx, c));
            }
            if let Some(c) = modulator_row(
                ui,
                &format!("{node_idx}_scx"),
                "Scale X",
                scale_x,
                0.1..=3.0,
                "",
                ModulatorField::TransformScaleX,
                node_idx,
                layer_idx,
            ) {
                staged.push((node_idx, c));
            }
            if let Some(c) = modulator_row(
                ui,
                &format!("{node_idx}_scy"),
                "Scale Y",
                scale_y,
                0.1..=3.0,
                "",
                ModulatorField::TransformScaleY,
                node_idx,
                layer_idx,
            ) {
                staged.push((node_idx, c));
            }
        }
        Effect::Feedback { decay, offset } => {
            if let Some(c) = modulator_row(
                ui,
                &format!("{node_idx}_decay"),
                "Decay",
                decay,
                0.0..=1.0,
                "",
                ModulatorField::FeedbackDecay,
                node_idx,
                layer_idx,
            ) {
                staged.push((node_idx, c));
            }
            // offset is shown read-only since it's static [f32;2]
            ui.label(format!("offset x: {:.3}  y: {:.3}", offset[0], offset[1]));
            ui.weak("(offset editable via project file — drag-DragValue coming soon)");
        }
        Effect::External { id, params } => {
            ui.label(format!("id: {id}"));
            ui.label("params (JSON, edit via project file):");
            ui.label(
                serde_json::to_string_pretty(params).unwrap_or_else(|_| "<unprintable>".into()),
            );
        }
        Effect::Treatment { id, params, .. } => {
            let changes = show_treatment_params_read_only(ui, id, params, node_idx);
            treatment_changes.extend(changes);
        }
        // 005-T4.1 — full LightTrail parameter widgets.
        Effect::LightTrail {
            progress,
            trail_length,
            head_size,
            stroke_width,
            glow_blur,
            opacity_fade,
            palette,
            gradient_spread,
            start,
            end,
            align,
            path_index,
            sample_resolution,
        } => {
            // --- progress (Modulator-eligible) ---
            if let Some(c) = modulator_row(
                ui,
                &format!("{node_idx}_lt_prog"),
                "Progress",
                progress,
                0.0..=1.0,
                "",
                crate::project::command::ModulatorField::LightTrailProgress,
                node_idx,
                layer_idx,
            ) {
                staged.push((node_idx, c));
            }

            // --- trail_length ---
            if let Some(v) = primitives::slider_row(
                ui,
                &format!("lt_tl_{node_idx}"),
                "Trail length (%)",
                *trail_length,
                0.0..=1.0,
                "",
                Some(1.0),
                None,
            ) {
                light_trail_changes.push(LightTrailParamChange {
                    node_idx,
                    field: LightTrailFieldChange::TrailLength(v),
                });
            }

            // --- head_size ---
            if let Some(v) = primitives::slider_row(
                ui,
                &format!("lt_hs_{node_idx}"),
                "Head size",
                *head_size,
                1.0..=64.0,
                "px",
                Some(8.0),
                None,
            ) {
                light_trail_changes.push(LightTrailParamChange {
                    node_idx,
                    field: LightTrailFieldChange::HeadSize(v),
                });
            }

            // --- stroke_width ---
            if let Some(v) = primitives::slider_row(
                ui,
                &format!("lt_sw_{node_idx}"),
                "Stroke width",
                *stroke_width,
                0.5..=16.0,
                "px",
                Some(2.0),
                None,
            ) {
                light_trail_changes.push(LightTrailParamChange {
                    node_idx,
                    field: LightTrailFieldChange::StrokeWidth(v),
                });
            }

            // --- glow_blur ---
            if let Some(v) = primitives::slider_row(
                ui,
                &format!("lt_gb_{node_idx}"),
                "Glow blur",
                *glow_blur,
                0.0..=64.0,
                "px",
                Some(0.0),
                None,
            ) {
                light_trail_changes.push(LightTrailParamChange {
                    node_idx,
                    field: LightTrailFieldChange::GlowBlur(v),
                });
            }

            // --- opacity_fade ---
            if let Some(v) = primitives::slider_row(
                ui,
                &format!("lt_of_{node_idx}"),
                "Opacity fade",
                *opacity_fade,
                0.0..=1.0,
                "",
                Some(0.0),
                None,
            ) {
                light_trail_changes.push(LightTrailParamChange {
                    node_idx,
                    field: LightTrailFieldChange::OpacityFade(v),
                });
            }

            // --- palette ---
            {
                use crate::effects::light_trail::Palette;
                let is_fixed = matches!(palette, Palette::Fixed(_));
                let is_hue = matches!(palette, Palette::HueShift { .. });
                ui.separator();
                ui.label("Palette:");
                ui.horizontal(|ui| {
                    if ui.radio(is_fixed, "Fixed colors").clicked() && !is_fixed {
                        // Seed with one white swatch when switching to Fixed.
                        light_trail_changes.push(LightTrailParamChange {
                            node_idx,
                            field: LightTrailFieldChange::Palette(Palette::Fixed(vec![[
                                255, 255, 255, 255,
                            ]])),
                        });
                    }
                    if ui.radio(is_hue, "Hue shift").clicked() && !is_hue {
                        light_trail_changes.push(LightTrailParamChange {
                            node_idx,
                            field: LightTrailFieldChange::Palette(Palette::HueShift { speed: 0.2 }),
                        });
                    }
                });

                match palette {
                    Palette::Fixed(colors) => {
                        // Color swatches + remove buttons.
                        let mut to_remove: Option<usize> = None;
                        let mut modified_colors: Option<Vec<[u8; 4]>> = None;
                        for (i, rgba) in colors.iter().enumerate() {
                            ui.horizontal(|ui| {
                                // egui color button using Color32
                                let mut c32 = egui::Color32::from_rgba_unmultiplied(
                                    rgba[0], rgba[1], rgba[2], rgba[3],
                                );
                                if egui::color_picker::color_edit_button_srgba(
                                    ui,
                                    &mut c32,
                                    egui::color_picker::Alpha::OnlyBlend,
                                )
                                .changed()
                                {
                                    let mut new_colors = colors.clone();
                                    new_colors[i] = [c32.r(), c32.g(), c32.b(), c32.a()];
                                    modified_colors = Some(new_colors);
                                }
                                if ui
                                    .small_button("\u{2212}")
                                    .on_hover_text("Remove color")
                                    .clicked()
                                {
                                    to_remove = Some(i);
                                }
                            });
                        }
                        // Apply color edit (committed on close of popup).
                        if let Some(new_colors) = modified_colors {
                            light_trail_changes.push(LightTrailParamChange {
                                node_idx,
                                field: LightTrailFieldChange::Palette(Palette::Fixed(new_colors)),
                            });
                        }
                        // Apply removal.
                        if let Some(idx) = to_remove {
                            let mut new_colors = colors.clone();
                            new_colors.remove(idx);
                            light_trail_changes.push(LightTrailParamChange {
                                node_idx,
                                field: LightTrailFieldChange::Palette(Palette::Fixed(new_colors)),
                            });
                        }
                        // Add color (cap at 8).
                        let at_max =
                            colors.len() >= crate::effects::light_trail::MAX_PALETTE_COLORS;
                        if !at_max && ui.button("+ Add color").clicked() {
                            let mut new_colors = colors.clone();
                            new_colors.push([255, 255, 255, 255]);
                            light_trail_changes.push(LightTrailParamChange {
                                node_idx,
                                field: LightTrailFieldChange::Palette(Palette::Fixed(new_colors)),
                            });
                        } else if at_max {
                            ui.weak("(max 8 colors)");
                        }
                    }
                    Palette::HueShift { speed } => {
                        if let Some(v) = primitives::slider_row(
                            ui,
                            &format!("lt_hss_{node_idx}"),
                            "Hue cycle speed",
                            *speed,
                            0.0..=2.0,
                            "",
                            Some(0.2),
                            None,
                        ) {
                            light_trail_changes.push(LightTrailParamChange {
                                node_idx,
                                field: LightTrailFieldChange::Palette(Palette::HueShift {
                                    speed: v,
                                }),
                            });
                        }
                    }
                }
                ui.separator();
            }

            // --- gradient_spread ---
            if let Some(v) = primitives::slider_row(
                ui,
                &format!("lt_gs_{node_idx}"),
                "Gradient spread",
                *gradient_spread,
                0.0..=1.0,
                "",
                Some(0.0),
                None,
            ) {
                light_trail_changes.push(LightTrailParamChange {
                    node_idx,
                    field: LightTrailFieldChange::GradientSpread(v),
                });
            }

            // --- start / end (paired range) ---
            // Enforce start <= end at commit: clamp after drag-release.
            ui.label("Range:");
            if let Some(v) = primitives::slider_row(
                ui,
                &format!("lt_st_{node_idx}"),
                "Start",
                *start,
                0.0..=1.0,
                "",
                Some(0.0),
                None,
            ) {
                // Clamp: start must not exceed end.
                let clamped = v.min(*end);
                light_trail_changes.push(LightTrailParamChange {
                    node_idx,
                    field: LightTrailFieldChange::Start(clamped),
                });
            }
            if let Some(v) = primitives::slider_row(
                ui,
                &format!("lt_en_{node_idx}"),
                "End",
                *end,
                0.0..=1.0,
                "",
                Some(1.0),
                None,
            ) {
                // Clamp: end must not be less than start.
                let clamped = v.max(*start);
                light_trail_changes.push(LightTrailParamChange {
                    node_idx,
                    field: LightTrailFieldChange::End(clamped),
                });
            }

            // --- align ---
            if let Some(v) = primitives::toggle_row(ui, "Align head to tangent", *align, None) {
                light_trail_changes.push(LightTrailParamChange {
                    node_idx,
                    field: LightTrailFieldChange::Align(v),
                });
            }

            // --- path_index ---
            if let Some(v) = primitives::drag_row(
                ui,
                &format!("lt_pi_{node_idx}"),
                "Path index",
                *path_index as f32,
                0.0..=255.0,
                "",
                Some(0.0),
                None,
            ) {
                light_trail_changes.push(LightTrailParamChange {
                    node_idx,
                    field: LightTrailFieldChange::PathIndex(v.round().clamp(0.0, 255.0) as u32),
                });
            }

            // --- sample_resolution ---
            if let Some(v) = primitives::drag_row(
                ui,
                &format!("lt_sr_{node_idx}"),
                "Sample resolution",
                *sample_resolution as f32,
                64.0..=4096.0,
                "",
                Some(512.0),
                None,
            ) {
                light_trail_changes.push(LightTrailParamChange {
                    node_idx,
                    field: LightTrailFieldChange::SampleResolution(
                        v.round().clamp(64.0, 4096.0) as u32
                    ),
                });
            }
        }
    }
}

// ---------------------------------------------------------------------------
// Detail panel — master-detail overhaul
// ---------------------------------------------------------------------------

/// Render the detail panel for the currently selected effect.
#[allow(clippy::too_many_arguments)]
fn show_effect_detail_panel(
    ui: &mut Ui,
    project: &mut Project,
    st: &mut ControlPanelState,
    ui_state: &mut crate::ui::UiState,
    layer_idx: usize,
    effect_idx: usize,
    staged_changes: &mut Vec<(usize, EffectChange)>,
    treatment_param_changes: &mut Vec<TreatmentParamChange>,
    light_trail_changes: &mut Vec<LightTrailParamChange>,
) {
    let node = &project.layers[layer_idx].effects[effect_idx];
    let effect_snap = node.effect.clone();
    let layer = &project.layers[layer_idx];

    // Compute no-op reason before any borrows that touch project mutably.
    let no_op_reason = if node.enabled {
        effect_is_no_op(node, layer)
    } else {
        None
    };

    // Intent glyph + color for header.
    let group = intent_group(&effect_snap);
    let (glyph, glyph_color) = intent_group_glyph(group);
    let display_name = effect_display_name(&effect_snap);

    // ---- Header row --------------------------------------------------------
    ui.horizontal(|ui| {
        ui.label(RichText::new(glyph).color(glyph_color));
        ui.heading(&display_name);
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            if ui
                .add(egui::Button::new("\u{00D7}").small())
                .on_hover_text("Close detail panel")
                .clicked()
            {
                ui_state.effect_detail_open = None;
            }
        });
    });
    ui.separator();

    // ---- Autofix banner ----------------------------------------------------
    if let Some(reason) = no_op_reason {
        // Amber-tinted frame
        let amber_bg = Color32::from_rgba_unmultiplied(0xFF, 0xB0, 0x30, 0x30);
        Frame::default()
            .fill(amber_bg)
            .inner_margin(egui::Margin::same(6))
            .show(ui, |ui| {
                ui.horizontal(|ui| {
                    ui.label(RichText::new(format!("\u{26A0} {reason}")).strong());
                    if ui.button("Auto-fix").clicked() {
                        handle_autofix(reason, effect_idx, layer_idx, project, st);
                    }
                });
            });
        ui.add_space(4.0);
    }

    // ---- Body — full params ------------------------------------------------
    match &effect_snap {
        Effect::Treatment { id, params, .. } => {
            let changes = show_treatment_params_read_only(ui, id, params, effect_idx);
            treatment_param_changes.extend(changes);
        }
        _ => {
            show_effect_full_params(
                ui,
                &effect_snap,
                effect_idx,
                layer_idx,
                staged_changes,
                treatment_param_changes,
                light_trail_changes,
            );
        }
    }
}

// ---------------------------------------------------------------------------
// Main entry point — T1.25–T1.32
// ---------------------------------------------------------------------------

/// 004-T1.25–T1.32 — Unified Look chain section.
///
/// Renders the full Look-chain rail for the given layer: A/B compare header
/// (T1.29), drag-reorder rows (T1.25), master-detail param panel (overhaul),
/// and the Add picker (T1.27 / T1.32).
pub fn show_look_chain_section(
    ui: &mut Ui,
    project: &mut Project,
    st: &mut ControlPanelState,
    ui_state: &mut crate::ui::UiState,
    layer_idx: usize,
) {
    if layer_idx >= project.layers.len() {
        ui.weak("(no layer selected)");
        return;
    }

    // ---- Auto-close guard: clear stale detail selection --------------------
    let effects_len = project.layers[layer_idx].effects.len();
    if let Some((open_li, open_ei)) = ui_state.effect_detail_open {
        if open_li != layer_idx || open_ei >= effects_len {
            ui_state.effect_detail_open = None;
        }
    }

    // ---- T1.29 — A/B compare header toggle --------------------------------
    ui.horizontal(|ui| {
        ui.strong("Look chain");
        ui.add_space(8.0);
        let ab_label = if ui_state.ab_compare {
            "A/B compare: ON"
        } else {
            "A/B compare"
        };
        if ui.selectable_label(ui_state.ab_compare, ab_label).clicked() {
            ui_state.ab_compare = !ui_state.ab_compare;
        }
    });
    ui.separator();

    // 007-T1.3 — the `Preset: … Apply Reload` row that used to sit here is
    // gone. It rendered under *both* "Look chain" and the legacy "Effect
    // chain" heading (006 §B0), so the same control appeared twice on one
    // screen under two names. The single `Presets…` menu in the inspector's
    // Look section (`ui/inspector/look.rs`) replaces both.

    if effects_len == 0 {
        ui.weak("No effects. Use '+ Add to chain' below.");
    }

    // ---- Staged changes collected during the row loop / detail panel ------
    let mut staged_changes: Vec<(usize, EffectChange)> = Vec::new();
    let mut treatment_param_changes: Vec<TreatmentParamChange> = Vec::new();
    let mut light_trail_changes: Vec<LightTrailParamChange> = Vec::new();

    // ---- T1.25 — drag-reorder / remove state captured during loop ---------
    let mut pending_reorder: Option<(usize, usize)> = None;
    let mut pending_remove: Option<usize> = None;

    // ---- Master-detail layout split ----------------------------------------
    let detail_open = ui_state.effect_detail_open;
    let available = ui.available_width();
    let narrow = available < 520.0;

    if detail_open.is_some() && !narrow {
        // Side-by-side: left rail + right detail panel.
        let left_width = available * 0.55;
        let right_width = available - left_width - 8.0;

        ui.horizontal_top(|ui| {
            ui.allocate_ui_with_layout(
                egui::vec2(left_width, ui.available_height()),
                egui::Layout::top_down(egui::Align::Min),
                |ui| {
                    render_chain_rail(
                        ui,
                        project,
                        st,
                        ui_state,
                        layer_idx,
                        effects_len,
                        &mut pending_reorder,
                        &mut pending_remove,
                    );
                },
            );
            ui.separator();
            ui.allocate_ui_with_layout(
                egui::vec2(right_width, ui.available_height()),
                egui::Layout::top_down(egui::Align::Min),
                |ui| {
                    if let Some((open_li, open_ei)) = detail_open {
                        // Bounds re-checked: auto-close guard at top handles stale indices.
                        if open_li == layer_idx && open_ei < project.layers[layer_idx].effects.len()
                        {
                            show_effect_detail_panel(
                                ui,
                                project,
                                st,
                                ui_state,
                                open_li,
                                open_ei,
                                &mut staged_changes,
                                &mut treatment_param_changes,
                                &mut light_trail_changes,
                            );
                        }
                    }
                },
            );
        });
    } else {
        // Single-column: just the chain rail.
        render_chain_rail(
            ui,
            project,
            st,
            ui_state,
            layer_idx,
            effects_len,
            &mut pending_reorder,
            &mut pending_remove,
        );
        // Narrow-mode: detail panel stacked below when selected.
        if let Some((open_li, open_ei)) = detail_open {
            if narrow && open_li == layer_idx && open_ei < project.layers[layer_idx].effects.len() {
                ui.separator();
                show_effect_detail_panel(
                    ui,
                    project,
                    st,
                    ui_state,
                    open_li,
                    open_ei,
                    &mut staged_changes,
                    &mut treatment_param_changes,
                    &mut light_trail_changes,
                );
            }
        }
    }

    // ---- Apply drag-reorder (P2.7.1 pattern) --------------------------------
    if let Some((src, dst)) = pending_reorder {
        let old = project.layers[layer_idx].effects.clone();
        let mut new = old.clone();
        let item = new.remove(src);
        new.insert(dst, item);
        st.pending_mutations
            .push(project.set_layer_effects_mutation(layer_idx, new));
    }

    // ---- Apply remove (P2.7.2 pattern) ---------------------------------------
    if let Some(remove_idx) = pending_remove {
        tracing::debug!(
            target: "rmap",
            "look_chain pending_remove dispatched remove_idx={remove_idx}"
        );
        // Auto-close detail if the removed effect was open.
        if ui_state
            .effect_detail_open
            .map(|(l, e)| l == layer_idx && e == remove_idx)
            .unwrap_or(false)
        {
            ui_state.effect_detail_open = None;
        }
        let mut new = project.layers[layer_idx].effects.clone();
        new.remove(remove_idx);
        st.pending_mutations
            .push(project.set_layer_effects_mutation(layer_idx, new));
    }

    // ---- Flush staged Modulator / TransformTranslate changes ----------------
    if !staged_changes.is_empty() {
        let mut field_changes: Vec<(usize, EffectChange)> = Vec::new();
        for (effect_idx, change) in staged_changes {
            match change {
                EffectChange::ModulatorSwitch {
                    effect_idx: ei,
                    field,
                    new,
                } => {
                    st.pending_mutations
                        .push(project.set_modulator_mutation(layer_idx, ei, field, new));
                }
                other => field_changes.push((effect_idx, other)),
            }
        }
        if !field_changes.is_empty() {
            let old = project.layers[layer_idx].effects.clone();
            let mut new_effects = old.clone();
            for (eff_idx, change) in field_changes {
                if let Some(node) = new_effects.get_mut(eff_idx) {
                    if let Effect::Transform { translate, .. } = &mut node.effect {
                        match change {
                            EffectChange::TransformTranslateX(v) => translate[0] = v,
                            EffectChange::TransformTranslateY(v) => translate[1] = v,
                            EffectChange::ModulatorSwitch { .. } => unreachable!(),
                        }
                    }
                }
            }
            st.pending_mutations.push(Mutation::SetLayerEffects(
                crate::project::command::SetLayerEffects {
                    layer_idx,
                    new: new_effects,
                    old,
                },
            ));
        }
    }

    // ---- Flush Treatment param changes (T1.26) --------------------------------
    // Collect all treatment param edits from this frame into a single
    // SetLayerEffects mutation (Effects-Vec Reverse rule 2).
    if !treatment_param_changes.is_empty() {
        let old = project.layers[layer_idx].effects.clone();
        let mut new_effects = old.clone();
        for change in treatment_param_changes {
            if let Some(node) = new_effects.get_mut(change.node_idx) {
                if let Effect::Treatment { params, .. } = &mut node.effect {
                    params.insert(change.key, change.value);
                }
            }
        }
        st.pending_mutations.push(Mutation::SetLayerEffects(
            crate::project::command::SetLayerEffects {
                layer_idx,
                new: new_effects,
                old,
            },
        ));
    }

    // ---- Flush LightTrail param changes (005-T4.1) -------------------------
    // Same Effects-Vec Reverse rule 2 as Treatment param changes: one
    // SetLayerEffects per frame even when multiple fields changed.
    if !light_trail_changes.is_empty() {
        let old = project.layers[layer_idx].effects.clone();
        let mut new_effects = old.clone();
        for change in light_trail_changes {
            if let Some(node) = new_effects.get_mut(change.node_idx) {
                if let Effect::LightTrail {
                    trail_length,
                    head_size,
                    stroke_width,
                    glow_blur,
                    opacity_fade,
                    palette,
                    gradient_spread,
                    start,
                    end,
                    align,
                    path_index,
                    sample_resolution,
                    ..
                } = &mut node.effect
                {
                    match change.field {
                        LightTrailFieldChange::TrailLength(v) => *trail_length = v,
                        LightTrailFieldChange::HeadSize(v) => *head_size = v,
                        LightTrailFieldChange::StrokeWidth(v) => *stroke_width = v,
                        LightTrailFieldChange::GlowBlur(v) => *glow_blur = v,
                        LightTrailFieldChange::OpacityFade(v) => *opacity_fade = v,
                        LightTrailFieldChange::GradientSpread(v) => *gradient_spread = v,
                        LightTrailFieldChange::Start(v) => *start = v,
                        LightTrailFieldChange::End(v) => *end = v,
                        LightTrailFieldChange::Align(v) => *align = v,
                        LightTrailFieldChange::PathIndex(v) => *path_index = v,
                        LightTrailFieldChange::SampleResolution(v) => *sample_resolution = v,
                        LightTrailFieldChange::Palette(p) => *palette = p,
                    }
                }
            }
        }
        st.pending_mutations.push(Mutation::SetLayerEffects(
            crate::project::command::SetLayerEffects {
                layer_idx,
                new: new_effects,
                old,
            },
        ));
    }

    // ---- T1.27 / 007-T1.8 — Add picker: searchable 2-column grid -----------
    // 006 §B0 / §E0f: the old `menu_button` flat list ran to ~30 rows,
    // taller than the control window, with no descriptions and no search.
    // `egui::Popup` replaces the menu: fixed ~560pt width, search + group
    // chips, tiles with a one-line description and a capability chip.
    ui.add_space(4.0);
    let add_button = ui.button("+ Add to chain \u{25BE}");
    let just_opened = add_button.clicked();
    egui::Popup::from_toggle_button_response(&add_button)
        .id(ui.id().with(("add_to_chain_popup", layer_idx)))
        .close_behavior(egui::PopupCloseBehavior::CloseOnClickOutside)
        .width(ADD_PICKER_WIDTH)
        .show(|ui| {
            show_add_picker(ui, project, st, ui_state, layer_idx, just_opened);
        });
}

// ---------------------------------------------------------------------------
// Chain rail — row loop (extracted for master-detail split)
// ---------------------------------------------------------------------------

/// Render the drag-reorder row list. Collects `pending_reorder` and
/// `pending_remove`. The caller dispatches mutations and handles the detail
/// panel (which stages `staged_changes` / `treatment_param_changes`).
#[allow(clippy::too_many_arguments)]
fn render_chain_rail(
    ui: &mut Ui,
    project: &mut Project,
    st: &mut ControlPanelState,
    ui_state: &mut crate::ui::UiState,
    layer_idx: usize,
    effects_len: usize,
    pending_reorder: &mut Option<(usize, usize)>,
    pending_remove: &mut Option<usize>,
) {
    for idx in 0..effects_len {
        let (_, drop_payload) = ui.dnd_drop_zone::<usize, _>(egui::Frame::default(), |ui| {
            // Determine if this row is selected (for highlight frame).
            let is_selected = ui_state.effect_detail_open == Some((layer_idx, idx));
            let highlight_color = if is_selected {
                // Use selection bg_fill with reduced alpha for a subtle highlight.
                let sel = ui.visuals().selection.bg_fill;
                Color32::from_rgba_unmultiplied(sel.r(), sel.g(), sel.b(), 60)
            } else {
                Color32::TRANSPARENT
            };

            // `ui.interact` over the row rect resolves "last wins" against
            // children with `Sense::click()` underneath — clicks on the drag
            // handle, status dot, and delete × can land on the row rect.
            // We compare the click position to each child rect after the fact
            // and suppress row-open if the click was inside any of them.
            let mut handle_rect: Option<egui::Rect> = None;
            let mut dot_rect: Option<egui::Rect> = None;
            let mut del_rect: Option<egui::Rect> = None;

            let row_resp = Frame::default()
                .fill(highlight_color)
                .inner_margin(egui::Margin::symmetric(2, 1))
                .show(ui, |ui| {
                    ui.horizontal(|ui| {
                        // ---- Drag handle: ≡ glyph, payload = source index ------
                        let handle =
                            ui.add(egui::Label::new("\u{2261}").sense(Sense::click_and_drag()));
                        handle.dnd_set_drag_payload(idx);
                        handle_rect = Some(handle.rect);

                        // ---- Intent-group glyph --------------------------------
                        let group = intent_group(&project.layers[layer_idx].effects[idx].effect);
                        let (glyph, glyph_color) = intent_group_glyph(group);
                        ui.label(RichText::new(glyph).color(glyph_color));

                        // ---- T1.25 — status dot (click toggles enabled) --------
                        let layer = &project.layers[layer_idx];
                        let node = &layer.effects[idx];
                        let no_op_reason = if node.enabled {
                            effect_is_no_op(node, layer)
                        } else {
                            None
                        };
                        let dot_color = if !node.enabled {
                            Color32::from_rgb(0x88, 0x88, 0x88) // grey — bypassed
                        } else if no_op_reason.is_some() {
                            Color32::from_rgb(0xFF, 0xB0, 0x30) // amber — no-op
                        } else {
                            Color32::from_rgb(0x40, 0xD0, 0x60) // green — active
                        };

                        // Allocate a clickable 12×12 rect for the dot
                        let dot_resp = ui.allocate_response(Vec2::splat(12.0), Sense::click());
                        ui.painter()
                            .circle_filled(dot_resp.rect.center(), 5.0, dot_color);
                        dot_rect = Some(dot_resp.rect);
                        if dot_resp.clicked() {
                            let mut new_effects = project.layers[layer_idx].effects.clone();
                            new_effects[idx].enabled = !new_effects[idx].enabled;
                            st.pending_mutations
                                .push(project.set_layer_effects_mutation(layer_idx, new_effects));
                        }
                        dot_resp.on_hover_text(if !node.enabled {
                            "Bypassed \u{2014} click to enable".to_string()
                        } else if let Some(reason) = no_op_reason {
                            format!("\u{26A0} {reason}")
                        } else {
                            "Active".to_string()
                        });

                        // ---- Effect name (flex, truncates) ---------------------
                        let effect_ref = &project.layers[layer_idx].effects[idx].effect;
                        let name = effect_display_name(effect_ref);
                        ui.add(egui::Label::new(name).truncate());

                        // ---- Delete × button ----------------------------------
                        let del_resp = ui
                            .add(egui::Button::new("\u{00D7}").small())
                            .on_hover_text("Remove from chain");
                        del_rect = Some(del_resp.rect);
                        if del_resp.clicked() {
                            tracing::debug!(
                                target: "rmap",
                                "look_chain × click registered idx={idx}"
                            );
                            *pending_remove = Some(idx);
                        }
                    })
                });

            // Row-click sensing over the full row rect. Suppress when the
            // click landed inside the drag handle, status dot, or delete ×
            // (those have their own handlers), or while a drag is active.
            let row_rect = row_resp.response.rect;
            let row_click = ui.interact(row_rect, ui.id().with(("row_click", idx)), Sense::click());
            if row_click.clicked() && handle_not_dragged(ui) {
                let on_child = row_click.interact_pointer_pos().is_some_and(|p| {
                    handle_rect.is_some_and(|r| r.contains(p))
                        || dot_rect.is_some_and(|r| r.contains(p))
                        || del_rect.is_some_and(|r| r.contains(p))
                });
                if !on_child {
                    ui_state.effect_detail_open = Some((layer_idx, idx));
                }
            }
        });

        if let Some(source) = drop_payload {
            let source_idx = *source;
            if source_idx != idx {
                *pending_reorder = Some((source_idx, idx));
            }
        }
    }
}

/// Returns `true` when nothing is currently being DnD-dragged. A drag in
/// progress should not also open the detail panel.
fn handle_not_dragged(ui: &Ui) -> bool {
    ui.ctx().dragged_id().is_none()
}

// ---------------------------------------------------------------------------
// 007-T1.8 — Add picker: searchable, capability-hinted 2-column grid
// ---------------------------------------------------------------------------
//
// 006 §B0 / §E0f: the pre-007 `menu_button` flat list ran to ~30 rows with
// no descriptions and no search — taller than the control window. This
// replaces it with a fixed-size `egui::Popup` (Order::Foreground, closes on
// click-outside / Esc for free — see `Popup::show`'s `should_close` check)
// anchored under the button: a search box, group-filter chips, and a
// scrollable 2-column grid of tiles with a one-line description and a
// capability chip. The registry (`all_picker_entries`), the filter
// (`filter_entries`) and the row layout (`layout_grid_rows`) are all pure
// functions so they're unit-tested without a `Ui`.

/// Popup width (spec 007-T1.8: "≈ 560 pt"). Fixed so the grid doesn't
/// reflow to whatever's left of the inspector column.
const ADD_PICKER_WIDTH: f32 = 560.0;
/// Cap on the popup body's scroll height (spec: "min(620, available)").
/// Acceptance: "picker fits a 700 pt window" (006 §E0f) — capped, not
/// clipped, so it always leaves room for the search box and chips above it.
const ADD_PICKER_MAX_HEIGHT: f32 = 620.0;
/// Tile footprint inside the grid (spec: "≈ 260 × 56 pt").
const TILE_W: f32 = 260.0;
const TILE_MIN_H: f32 = 56.0;

/// One row in the add-picker's flat registry: static, filterable metadata
/// plus what clicking the tile constructs. Built fresh each frame by
/// [`all_picker_entries`] — ~30 `Copy` entries, cheap enough not to cache.
#[derive(Clone, Copy)]
struct PickerEntry {
    group: IntentGroup,
    name: &'static str,
    description: &'static str,
    action: PickerAction,
}

/// What clicking a tile does. A plain enum rather than a boxed closure, so
/// `PickerEntry` stays `Copy` and the registry is a flat, filterable `Vec`.
#[derive(Clone, Copy)]
enum PickerAction {
    /// A non-Treatment `Effect` variant. The factory is a plain fn pointer —
    /// every variant in [`non_treatment_variants_for_group`] is a literal
    /// struct constructor with no captured state.
    Effect(fn() -> Effect),
    /// 005-T4.2 — SVG layers only; hard-gated in [`tile_enabled`].
    LightTrail,
    /// A `render::treatments` preset, by id.
    Treatment(&'static str),
}

/// The full, ungrouped registry the picker searches and filters.
fn all_picker_entries() -> Vec<PickerEntry> {
    use crate::effects::IntentGroup::*;

    let mut entries = Vec::new();
    for group in [Warp, Color, Texture, Compose, Animate, Generative] {
        for (name, description, factory) in non_treatment_variants_for_group(group) {
            entries.push(PickerEntry {
                group,
                name,
                description,
                action: PickerAction::Effect(factory),
            });
        }
    }
    entries.push(PickerEntry {
        group: Animate,
        name: "Light trail",
        description: "Comet-style head + fading tail that travels an SVG path",
        action: PickerAction::LightTrail,
    });
    for (preset_id, preset_label) in crate::render::treatments::registry() {
        let preset_id: &str = preset_id;
        let preset_label: &str = preset_label;
        entries.push(PickerEntry {
            group: crate::render::treatments::intent_group_for_preset(preset_id),
            name: preset_label,
            description: crate::render::treatments::description(preset_id),
            action: PickerAction::Treatment(preset_id),
        });
    }

    // Stable-sort into the canonical group order (spec C.4). Treatments are
    // appended above in `registry()`'s own order (source-modifiers first,
    // then generic/utility) rather than grouped by `IntentGroup`, so without
    // this sort a group's tiles split into two runs — its non-Treatment
    // variants up front, its treatments trailing at the end — and
    // `layout_grid_rows` would print that group's header twice.
    entries.sort_by_key(|e| group_rank(e.group));
    entries
}

/// Canonical picker group order (spec C.4): Warp / Color / Texture / Compose
/// / Animate / Generative. A sort key rather than a match arm per group so
/// [`all_picker_entries`]'s stable sort is a one-liner.
fn group_rank(g: IntentGroup) -> u8 {
    match g {
        IntentGroup::Warp => 0,
        IntentGroup::Color => 1,
        IntentGroup::Texture => 2,
        IntentGroup::Compose => 3,
        IntentGroup::Animate => 4,
        IntentGroup::Generative => 5,
    }
}

/// Case-insensitive filter over the picker's registry: `query` matches name
/// or description; `group` restricts to one [`IntentGroup`] (`None` = All).
/// Pure — no project/layer access — so search behavior is unit-tested
/// without a project fixture.
fn filter_entries<'a>(
    query: &str,
    group: Option<IntentGroup>,
    entries: &'a [PickerEntry],
) -> Vec<&'a PickerEntry> {
    let q = query.trim().to_lowercase();
    entries
        .iter()
        .filter(|e| group.is_none_or(|g| g == e.group))
        .filter(|e| {
            q.is_empty()
                || e.name.to_lowercase().contains(&q)
                || e.description.to_lowercase().contains(&q)
        })
        .collect()
}

/// One logical row of the picker's 2-column grid: a group header spanning
/// the row, or up to two tile indices into the `filtered` slice passed to
/// [`layout_grid_rows`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum GridRow {
    Header(IntentGroup),
    Tiles(usize, Option<usize>),
}

/// Splits an already-ordered, filtered entry list into 2-column grid rows,
/// inserting a `Header` row whenever the group changes (meaningful only
/// when `show_headers` — i.e. no single-group filter is active). A pending
/// odd tile is flushed as a lone `Tiles(i, None)` before a header and at the
/// end, so a header never lands mid-pair.
fn layout_grid_rows(filtered: &[&PickerEntry], show_headers: bool) -> Vec<GridRow> {
    let mut rows = Vec::new();
    let mut last_group: Option<IntentGroup> = None;
    let mut pending: Option<usize> = None;
    for (idx, entry) in filtered.iter().enumerate() {
        if show_headers && last_group != Some(entry.group) {
            if let Some(p) = pending.take() {
                rows.push(GridRow::Tiles(p, None));
            }
            rows.push(GridRow::Header(entry.group));
            last_group = Some(entry.group);
        }
        match pending.take() {
            Some(p) => rows.push(GridRow::Tiles(p, Some(idx))),
            None => pending = Some(idx),
        }
    }
    if let Some(p) = pending {
        rows.push(GridRow::Tiles(p, None));
    }
    rows
}

/// Session-only picker state (search query, group filter, keyboard
/// highlight — an index into the *filtered* list, not the full registry).
/// Kept in egui's temp data, keyed off the layer index; temp data expires
/// when it goes unread for a while, so a closed-and-forgotten popup resets.
#[derive(Clone, Default)]
struct AddPickerState {
    query: String,
    group_filter: Option<IntentGroup>,
    highlight: usize,
    focused_once: bool,
}

/// Capability chip text + whether the *current* layer satisfies it, for
/// `entry`'s tile. `None` when there's nothing worth flagging (plain Effect
/// variants; treatments with no `requires_*`/`is_particle` flag at all).
/// Reuses [`build_capability_hint`] so the wording matches the detail
/// panel's autofix chip exactly (`handle_autofix` matches on that text).
fn capability_chip(
    entry: &PickerEntry,
    project: &Project,
    layer_idx: usize,
) -> Option<(String, bool)> {
    match entry.action {
        PickerAction::LightTrail => {
            let is_svg = matches!(
                project.layers[layer_idx].kind,
                crate::project::schema::LayerKind::Svg { .. }
            );
            Some(("SVG only".to_string(), !is_svg))
        }
        PickerAction::Treatment(preset_id) => {
            let cap = crate::render::treatments::capability(preset_id);
            if !cap.requires_sdf && !cap.requires_zone && !cap.is_particle {
                return None;
            }
            let unmet = (cap.requires_sdf
                && project.layers[layer_idx].warp.mask_polygon.is_empty())
                || (cap.requires_zone && project.layers[layer_idx].warp.zone_role.is_none());
            Some((build_capability_hint(&cap), unmet))
        }
        PickerAction::Effect(_) => None,
    }
}

/// `false` only for the hard SVG-only gate on LightTrail (005-T4.2, carried
/// over unchanged from the pre-007 picker); treatment capability gaps are
/// soft — flagged by [`capability_chip`], fixed by the detail panel's
/// autofix — and never block adding the node.
fn tile_enabled(entry: &PickerEntry, project: &Project, layer_idx: usize) -> bool {
    match entry.action {
        PickerAction::LightTrail => matches!(
            project.layers[layer_idx].kind,
            crate::project::schema::LayerKind::Svg { .. }
        ),
        PickerAction::Effect(_) | PickerAction::Treatment(_) => true,
    }
}

/// Builds the `EffectNode` for `entry`, appends it to the chain (T1.32
/// smart-fill preserved for SDF-keyed treatments), and opens the new node's
/// detail. Called on tile click and on Enter.
fn apply_picker_entry(
    entry: &PickerEntry,
    project: &mut Project,
    st: &mut ControlPanelState,
    ui_state: &mut crate::ui::UiState,
    layer_idx: usize,
) {
    // Appended at the end, so this is the new node's index once the queued
    // `SetLayerEffects` mutation is drained (`app.rs`, before the next frame).
    let new_idx = project.layers[layer_idx].effects.len();

    match entry.action {
        PickerAction::Effect(factory) => {
            let new_node = EffectNode {
                enabled: true,
                effect: factory(),
            };
            add_node_to_chain(new_node, project, st, layer_idx);
        }
        PickerAction::LightTrail => {
            if !tile_enabled(entry, project, layer_idx) {
                return; // gated tile — unreachable via the UI; defence in depth.
            }
            use crate::effects::light_trail::Palette;
            let new_node = EffectNode {
                enabled: true,
                effect: Effect::LightTrail {
                    progress: Modulator::Static(0.0),
                    trail_length: 0.2,
                    head_size: 12.0,
                    stroke_width: 3.0,
                    glow_blur: 8.0,
                    opacity_fade: 0.7,
                    palette: Palette::default(),
                    gradient_spread: 1.0,
                    start: 0.0,
                    end: 1.0,
                    align: false,
                    path_index: 0,
                    sample_resolution: 512,
                },
            };
            add_node_to_chain(new_node, project, st, layer_idx);
        }
        PickerAction::Treatment(preset_id) => {
            let mut params = std::collections::HashMap::new();
            for d in crate::render::treatments::param_descriptors(preset_id) {
                params.insert(d.key.to_string(), d.default);
            }
            let new_node = EffectNode {
                enabled: true,
                effect: Effect::Treatment {
                    id: preset_id.to_string(),
                    params,
                    overlay_path: None,
                    collage_paths: vec![],
                },
            };

            // T1.32 — smart-fill: SDF-keyed preset + empty mask_polygon →
            // SetLayerEffectsAndMask (single undo step).
            let cap = crate::render::treatments::capability(preset_id);
            let mask_empty = project.layers[layer_idx].warp.mask_polygon.is_empty();
            if cap.requires_sdf && mask_empty {
                let mut new_effects = project.layers[layer_idx].effects.clone();
                new_effects.push(new_node);
                st.pending_mutations
                    .push(project.set_layer_effects_and_mask_mutation(
                        layer_idx,
                        new_effects,
                        full_quad_polygon(),
                    ));
                // TODO(004-T1.32): zone-fill deferred — cap.requires_zone &&
                // zone_role.is_none() → SetLayerEffectsAndMask doesn't carry
                // zone_role; zone-role assignment is a separate field not
                // covered by a combined mutation in v1.
            } else {
                add_node_to_chain(new_node, project, st, layer_idx);
            }
        }
    }

    // 007-T1.8: land on the new node's detail instead of leaving the
    // operator to find the row it appeared at.
    ui_state.effect_detail_open = Some((layer_idx, new_idx));
}

/// Renders one grid tile: glyph, name, one-line description, and a
/// capability chip when the entry needs something the current layer
/// doesn't yet have. Records `idx` into `*chosen` on click — the caller
/// applies it once the grid loop is done borrowing `filtered`.
#[allow(clippy::too_many_arguments)]
fn draw_tile(
    ui: &mut Ui,
    filtered: &[&PickerEntry],
    idx: usize,
    highlight: usize,
    project: &Project,
    layer_idx: usize,
    chosen: &mut Option<usize>,
) {
    let entry = filtered[idx];
    let is_highlighted = idx == highlight;
    let enabled = tile_enabled(entry, project, layer_idx);
    let chip_info = capability_chip(entry, project, layer_idx);
    let (glyph, glyph_color) = intent_group_glyph(entry.group);
    let fade = if enabled { 1.0 } else { 0.4 };

    let frame = egui::Frame::new()
        .fill(if is_highlighted {
            theme::BG_RAISED
        } else {
            theme::BG_DEEP
        })
        .stroke(egui::Stroke::new(
            1.0,
            if is_highlighted {
                theme::ACCENT
            } else {
                theme::BORDER
            },
        ))
        .corner_radius(egui::CornerRadius::same(4))
        .inner_margin(egui::Margin::symmetric(8, 6));

    let inner = frame.show(ui, |ui| {
        ui.set_width(TILE_W - 16.0);
        ui.set_min_height(TILE_MIN_H - 12.0);
        ui.vertical(|ui| {
            ui.horizontal(|ui| {
                ui.label(RichText::new(glyph).color(glyph_color.linear_multiply(fade)));
                ui.add(
                    egui::Label::new(
                        RichText::new(entry.name).color(theme::TEXT_PRIMARY.linear_multiply(fade)),
                    )
                    .truncate(),
                );
            });
            ui.add(
                egui::Label::new(
                    RichText::new(entry.description)
                        .small()
                        .color(theme::TEXT_SECONDARY.linear_multiply(fade)),
                )
                .truncate(),
            );
            // Own row, left-aligned: a long name + a long chip sharing the
            // name row overflowed the tile and overlapped (both are
            // `.truncate()`d against `available_width()` *at the time each
            // is added*, so the chip — added second — got none left to
            // reserve). Two texts racing for one row is exactly what 006
            // §B0 flagged as illegible; a dedicated row sidesteps it.
            if let Some((label, unmet)) = &chip_info {
                let color = if *unmet {
                    theme::WARNING
                } else {
                    theme::TEXT_TERTIARY
                };
                primitives::chip(ui, label, color);
            }
        });
    });

    let sense = if enabled {
        Sense::click()
    } else {
        Sense::hover()
    };
    let resp = ui.interact(
        inner.response.rect,
        ui.id().with(("add_picker_tile", idx)),
        sense,
    );
    if enabled {
        if resp.hovered() {
            ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
        }
        if resp.clicked() {
            *chosen = Some(idx);
        }
    } else {
        resp.on_hover_text("Requires an SVG layer");
    }
}

/// The add-picker's popup content: search + group chips (header), a
/// scrollable 2-column grid of tiles (body). `just_opened` comes from the
/// call site's button response so the search box can grab focus the instant
/// the popup opens, without egui-memory bookkeeping about "is this the
/// first frame".
fn show_add_picker(
    ui: &mut Ui,
    project: &mut Project,
    st: &mut ControlPanelState,
    ui_state: &mut crate::ui::UiState,
    layer_idx: usize,
    just_opened: bool,
) {
    use crate::effects::IntentGroup::*;

    let state_id = ui.id().with(("add_picker_state", layer_idx));
    let mut state = ui
        .data(|d| d.get_temp::<AddPickerState>(state_id))
        .unwrap_or_default();

    ui.set_max_width(ADD_PICKER_WIDTH);

    // ---- Search --------------------------------------------------------
    let prev_query = state.query.clone();
    let prev_group = state.group_filter;
    let search_resp = ui.add(
        egui::TextEdit::singleline(&mut state.query)
            .hint_text("Search effects\u{2026}")
            .desired_width(f32::INFINITY),
    );
    if just_opened || !state.focused_once {
        search_resp.request_focus();
        state.focused_once = true;
    }

    // ---- Group filter chips: All · Warp · Color · Texture · Compose ·
    // Animate · Generative --------------------------------------------------
    ui.add_space(4.0);
    ui.horizontal_wrapped(|ui| {
        if ui
            .selectable_label(state.group_filter.is_none(), "All")
            .clicked()
        {
            state.group_filter = None;
        }
        for group in [Warp, Color, Texture, Compose, Animate, Generative] {
            let name = intent_group_name(group);
            if ui
                .selectable_label(state.group_filter == Some(group), name)
                .clicked()
            {
                state.group_filter = Some(group);
            }
        }
    });
    ui.separator();

    // A search/filter change re-aims the highlight at the first match, so
    // Enter always adds "the first visible match" until the operator
    // arrows away from it.
    if state.query != prev_query || state.group_filter != prev_group {
        state.highlight = 0;
    }

    let entries = all_picker_entries();
    let filtered = filter_entries(&state.query, state.group_filter, &entries);
    if !filtered.is_empty() && state.highlight >= filtered.len() {
        state.highlight = filtered.len() - 1;
    }

    // ---- Keyboard nav: arrows move the highlight, Enter adds it ------------
    let (arrow_down, arrow_up, enter) = ui.input(|i| {
        (
            i.key_pressed(egui::Key::ArrowDown),
            i.key_pressed(egui::Key::ArrowUp),
            i.key_pressed(egui::Key::Enter),
        )
    });
    if !filtered.is_empty() {
        if arrow_down {
            state.highlight = (state.highlight + 1).min(filtered.len() - 1);
        }
        if arrow_up {
            state.highlight = state.highlight.saturating_sub(1);
        }
    }
    let mut chosen = enter
        .then_some(state.highlight)
        .filter(|_| !filtered.is_empty());

    // ---- Body: scrollable 2-column grid -------------------------------
    let show_headers = state.group_filter.is_none();
    let max_h = ADD_PICKER_MAX_HEIGHT.min(ui.available_height().max(160.0));
    egui::ScrollArea::vertical()
        .max_height(max_h)
        .show(ui, |ui| {
            if filtered.is_empty() {
                ui.weak("No matches.");
                return;
            }
            egui::Grid::new(state_id.with("grid"))
                .num_columns(2)
                .spacing(egui::vec2(10.0, 8.0))
                .min_col_width(TILE_W)
                .show(ui, |ui| {
                    for row in layout_grid_rows(&filtered, show_headers) {
                        match row {
                            GridRow::Header(group) => {
                                let (glyph, color) = intent_group_glyph(group);
                                ui.label(
                                    RichText::new(format!("{glyph} {}", intent_group_name(group)))
                                        .color(color)
                                        .strong(),
                                );
                                ui.end_row();
                            }
                            GridRow::Tiles(a, b) => {
                                draw_tile(
                                    ui,
                                    &filtered,
                                    a,
                                    state.highlight,
                                    project,
                                    layer_idx,
                                    &mut chosen,
                                );
                                if let Some(b) = b {
                                    draw_tile(
                                        ui,
                                        &filtered,
                                        b,
                                        state.highlight,
                                        project,
                                        layer_idx,
                                        &mut chosen,
                                    );
                                }
                                ui.end_row();
                            }
                        }
                    }
                });
        });

    if let Some(idx) = chosen {
        let entry = *filtered[idx];
        apply_picker_entry(&entry, project, st, ui_state, layer_idx);
        ui.close();
    }

    ui.data_mut(|d| d.insert_temp(state_id, state));
}

/// Append `new_node` to the chain and dispatch `SetLayerEffects`.
fn add_node_to_chain(
    new_node: EffectNode,
    project: &mut Project,
    st: &mut ControlPanelState,
    layer_idx: usize,
) {
    let mut new_effects = project.layers[layer_idx].effects.clone();
    new_effects.push(new_node);
    st.pending_mutations
        .push(project.set_layer_effects_mutation(layer_idx, new_effects));
}

/// Human-readable name for an IntentGroup (section headers in the picker).
fn intent_group_name(g: IntentGroup) -> &'static str {
    match g {
        IntentGroup::Warp => "Warp",
        IntentGroup::Color => "Color",
        IntentGroup::Texture => "Texture",
        IntentGroup::Compose => "Compose",
        IntentGroup::Animate => "Animate",
        IntentGroup::Generative => "Generative",
    }
}

/// One Effect variant entry in the add-picker. `(display_label, description,
/// factory_fn)`. The factory is a plain `fn() -> Effect` — every entry below
/// is a literal struct constructor with no captured state, so it coerces
/// from a closure without boxing (007-T1.8: [`PickerEntry`] needs `Copy`).
type EffectPickerEntry = (&'static str, &'static str, fn() -> Effect);

/// Non-Treatment Effect variants belonging to a given IntentGroup.
fn non_treatment_variants_for_group(group: IntentGroup) -> Vec<EffectPickerEntry> {
    match group {
        IntentGroup::Warp => vec![("Transform", "Translate, rotate, scale the layer", || {
            Effect::Transform {
                translate: [0.0, 0.0],
                rotate_deg: Modulator::Static(0.0),
                scale_x: Modulator::Static(1.0),
                scale_y: Modulator::Static(1.0),
            }
        })],
        IntentGroup::Color => vec![
            (
                "Color grade",
                "Hue shift, saturation, brightness, contrast",
                || Effect::Color {
                    hue: Modulator::Static(0.0),
                    saturation: Modulator::Static(1.0),
                    brightness: Modulator::Static(0.0),
                    contrast: Modulator::Static(1.0),
                },
            ),
            (
                "Tint",
                "Solid colour wash \u{2014} multiply, add, or screen blend",
                || Effect::Tint {
                    rgba: [1.0, 1.0, 1.0, 1.0],
                    amount: Modulator::Static(0.0),
                    mode: crate::effects::tint::TintMode::Multiply,
                },
            ),
        ],
        IntentGroup::Texture => vec![("Blur", "Gaussian blur", || Effect::Blur {
            radius_px: Modulator::Static(0.0),
        })],
        IntentGroup::Animate => vec![(
            "Feedback",
            "Trails / echo with decay \u{2014} blends the previous frame back in",
            || Effect::Feedback {
                decay: Modulator::Static(0.0),
                offset: [0.0, 0.0],
            },
        )],
        IntentGroup::Compose | IntentGroup::Generative => vec![],
    }
}

/// Short description + capability hints for a treatment picker row.
fn build_capability_hint(cap: &crate::render::treatments::PresetCapability) -> String {
    let mut parts = Vec::new();
    if cap.requires_sdf {
        parts.push("Needs a mask polygon");
    }
    if cap.requires_zone {
        parts.push("Needs a zone role");
    }
    if cap.is_particle {
        parts.push("Particle-based");
    }
    if parts.is_empty() {
        "No special requirements".to_string()
    } else {
        parts.join(" \u{00B7} ")
    }
}

// ---------------------------------------------------------------------------
// T1.28 — autofix dispatch
// ---------------------------------------------------------------------------

/// Dispatch the appropriate mutation for an autofix chip click.
///
/// Cases handled end-to-end:
/// - `"Needs a mask polygon"` → `SetLayerMaskPolygon` with a full-quad polygon.
/// - `"Amplitude at 0"` → `SetLayerEffects` with headline param nudged to mid-range.
/// - `"All params at identity"` → `SetLayerEffects` with `exposure` nudged to 1.0.
///
/// Deferred stubs:
/// - `"Needs a zone role"` — zone-role assignment is a separate field not covered
///   by the combined `SetLayerEffectsAndMask` mutation in v1.
/// - `"Overlay file missing"` — detection requires extending `effect_is_no_op` to
///   check `overlay_path` (not yet wired in `src/effects/mod.rs`).
///   TODO(004-T1.28): wire overlay-missing via rfd file dialog once detection lands.
fn handle_autofix(
    reason: &str,
    node_idx: usize,
    layer_idx: usize,
    project: &mut Project,
    st: &mut ControlPanelState,
) {
    match reason {
        "Needs a mask polygon" => {
            // Acceptance criterion: mask case works end-to-end (spec §C.5).
            st.pending_mutations
                .push(project.set_layer_mask_polygon_mutation(layer_idx, full_quad_polygon()));
        }
        "Amplitude at 0" => {
            let mut new_effects = project.layers[layer_idx].effects.clone();
            if let Some(node) = new_effects.get_mut(node_idx) {
                if let Effect::Treatment { id, params, .. } = &mut node.effect {
                    let cap = crate::render::treatments::capability(id);
                    if let Some(key) = cap.headline_param {
                        let descs = crate::render::treatments::param_descriptors(id);
                        let nudge = descs
                            .iter()
                            .find(|d| d.key == key)
                            .map(|d| (d.default + d.max) * 0.5_f32)
                            .unwrap_or(0.3);
                        params.insert(key.to_string(), nudge);
                    }
                }
            }
            st.pending_mutations
                .push(project.set_layer_effects_mutation(layer_idx, new_effects));
        }
        "All params at identity" => {
            let mut new_effects = project.layers[layer_idx].effects.clone();
            if let Some(node) = new_effects.get_mut(node_idx) {
                if let Effect::Treatment { params, .. } = &mut node.effect {
                    // For tone_map at identity: nudge exposure to 1.0 stop
                    params.insert("exposure".to_string(), 1.0_f32);
                }
            }
            st.pending_mutations
                .push(project.set_layer_effects_mutation(layer_idx, new_effects));
        }
        "Needs a zone role" => {
            // Deferred: SetLayerEffectsAndMask doesn't carry zone_role.
            // Zone-role assignment needs a separate mutation not yet wired here.
            tracing::warn!(
                reason,
                "autofix chip: 'Needs a zone role' — zone-role assignment deferred"
            );
        }
        _ => {
            // TODO(004-T1.28): overlay-missing detection requires extending
            // effect_is_no_op to check overlay_path in src/effects/mod.rs.
            tracing::warn!(reason, "autofix chip: unknown reason, no action taken");
        }
    }
}

// ---------------------------------------------------------------------------
// Unit tests
// ---------------------------------------------------------------------------

#[cfg(test)]
mod tests {
    use super::*;
    use crate::modulators::Modulator;

    #[test]
    fn effect_display_name_non_treatment_variants() {
        assert_eq!(
            effect_display_name(&Effect::Color {
                hue: Modulator::Static(0.0),
                saturation: Modulator::Static(1.0),
                brightness: Modulator::Static(0.0),
                contrast: Modulator::Static(1.0),
            }),
            "Color"
        );
        assert_eq!(
            effect_display_name(&Effect::Blur {
                radius_px: Modulator::Static(0.0),
            }),
            "Blur"
        );
        assert_eq!(
            effect_display_name(&Effect::Tint {
                rgba: [1.0, 1.0, 1.0, 1.0],
                amount: Modulator::Static(0.0),
                mode: crate::effects::tint::TintMode::Multiply,
            }),
            "Tint"
        );
        assert_eq!(
            effect_display_name(&Effect::Transform {
                translate: [0.0, 0.0],
                rotate_deg: Modulator::Static(0.0),
                scale_x: Modulator::Static(1.0),
                scale_y: Modulator::Static(1.0),
            }),
            "Transform"
        );
        assert_eq!(
            effect_display_name(&Effect::Feedback {
                decay: Modulator::Static(0.0),
                offset: [0.0, 0.0],
            }),
            "Feedback"
        );
        assert_eq!(
            effect_display_name(&Effect::External {
                id: "test".to_string(),
                params: Default::default(),
            }),
            "External"
        );
    }

    #[test]
    fn effect_display_name_treatment_prettify() {
        let treatment = Effect::Treatment {
            id: "ripple_lens".to_string(),
            params: Default::default(),
            overlay_path: None,
            collage_paths: vec![],
        };
        assert_eq!(effect_display_name(&treatment), "Ripple lens");

        let single = Effect::Treatment {
            id: "tone_map".to_string(),
            params: Default::default(),
            overlay_path: None,
            collage_paths: vec![],
        };
        assert_eq!(effect_display_name(&single), "Tone map");

        let no_underscore = Effect::Treatment {
            id: "blur".to_string(),
            params: Default::default(),
            overlay_path: None,
            collage_paths: vec![],
        };
        assert_eq!(effect_display_name(&no_underscore), "Blur");
    }

    // -----------------------------------------------------------------------
    // 007-T1.8 — add-picker registry, search filter, grid layout
    // -----------------------------------------------------------------------

    fn dummy_entry(
        group: IntentGroup,
        name: &'static str,
        description: &'static str,
    ) -> PickerEntry {
        PickerEntry {
            group,
            name,
            description,
            action: PickerAction::Effect(|| Effect::Blur {
                radius_px: Modulator::Static(0.0),
            }),
        }
    }

    #[test]
    fn filter_entries_matches_name_and_description_case_insensitively() {
        let entries = vec![
            dummy_entry(
                IntentGroup::Warp,
                "Ripple lens",
                "Concentric refraction rings",
            ),
            dummy_entry(IntentGroup::Color, "Tint", "Solid colour wash"),
        ];

        // Name match, any case.
        let by_name = filter_entries("RIPPLE", None, &entries);
        assert_eq!(by_name.len(), 1);
        assert_eq!(by_name[0].name, "Ripple lens");

        // Description match.
        let by_desc = filter_entries("colour", None, &entries);
        assert_eq!(by_desc.len(), 1);
        assert_eq!(by_desc[0].name, "Tint");

        // Empty query matches everything.
        assert_eq!(filter_entries("", None, &entries).len(), 2);

        // No match.
        assert!(filter_entries("nonexistent", None, &entries).is_empty());
    }

    #[test]
    fn filter_entries_restricts_by_group() {
        let entries = vec![
            dummy_entry(IntentGroup::Warp, "Transform", "Translate, rotate, scale"),
            dummy_entry(IntentGroup::Color, "Color grade", "Hue, sat, brightness"),
        ];

        let warp_only = filter_entries("", Some(IntentGroup::Warp), &entries);
        assert_eq!(warp_only.len(), 1);
        assert_eq!(warp_only[0].name, "Transform");

        assert_eq!(filter_entries("", None, &entries).len(), 2);
    }

    #[test]
    fn layout_grid_rows_pairs_tiles_and_inserts_headers_on_group_change() {
        let entries = [
            dummy_entry(IntentGroup::Warp, "A", "d"),
            dummy_entry(IntentGroup::Warp, "B", "d"),
            dummy_entry(IntentGroup::Warp, "C", "d"),
            dummy_entry(IntentGroup::Color, "D", "d"),
        ];
        let refs: Vec<&PickerEntry> = entries.iter().collect();

        let rows = layout_grid_rows(&refs, true);
        assert_eq!(
            rows,
            vec![
                GridRow::Header(IntentGroup::Warp),
                GridRow::Tiles(0, Some(1)),
                GridRow::Tiles(2, None), // odd tile flushed before the next header
                GridRow::Header(IntentGroup::Color),
                GridRow::Tiles(3, None),
            ]
        );
    }

    #[test]
    fn layout_grid_rows_omits_headers_when_a_single_group_is_filtered() {
        let entries = [
            dummy_entry(IntentGroup::Warp, "A", "d"),
            dummy_entry(IntentGroup::Warp, "B", "d"),
        ];
        let refs: Vec<&PickerEntry> = entries.iter().collect();

        let rows = layout_grid_rows(&refs, false);
        assert_eq!(rows, vec![GridRow::Tiles(0, Some(1))]);
    }

    /// Acceptance (007-T1.8): every entry in the picker's full registry has
    /// a non-empty, ≤ 90-char description and a unique name — the 006 §B0
    /// complaint was "no descriptions, no search" over ~30 entries with no
    /// guardrail keeping them honest or distinguishable.
    #[test]
    fn every_registry_entry_has_a_description_and_unique_name() {
        let entries = all_picker_entries();
        assert!(
            entries.len() >= 25,
            "expected ~30 registry entries, got {}",
            entries.len()
        );

        let mut seen_names = std::collections::HashSet::new();
        for entry in &entries {
            assert!(
                !entry.description.is_empty(),
                "{} has an empty description",
                entry.name
            );
            assert!(
                entry.description.chars().count() <= 90,
                "{} description is {} chars, over the 90-char cap: {:?}",
                entry.name,
                entry.description.chars().count(),
                entry.description
            );
            assert_ne!(
                entry.description, "No description available",
                "{} fell through to the placeholder description",
                entry.name
            );
            assert!(
                seen_names.insert(entry.name),
                "duplicate picker entry name: {}",
                entry.name
            );
        }
    }
}
