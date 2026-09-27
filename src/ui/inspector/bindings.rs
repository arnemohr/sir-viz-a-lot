//! 007-T1.3 — **Bindings**: every live input attached to this layer.
//!
//! Spec §4 row 5. 006 §B4's finding was blunt: *bindings have no home*.
//! MIDI-learn existed, OSC bindings existed, audio modulators existed — and
//! the only surface was a read-only OSC summary at the **global** level, so an
//! operator could not answer "what is driving this layer?" without reading the
//! project JSON.
//!
//! This is the read-only half (the task's initial scope): one row per
//! non-`Static` [`Modulator`] on the layer, with a source chip and a
//! `Learn…` button that re-arms MIDI learn for that exact parameter. Binding
//! *from* a slider (right-click → bind) is 007-T1.9 / Wave 2.

use egui::Ui;

use crate::controls::midi_learn::LearnTarget;
use crate::effects::Effect;
use crate::modulators::Modulator;
use crate::project::command::ModulatorField;
use crate::project::schema::{LayerConfig, LayerKind, Project};
use crate::ui::primitives;
use crate::ui::{SectionCx, Selection};
use crate::windows::theme;

use super::InspectorSection;

pub struct BindingsSection;

impl InspectorSection for BindingsSection {
    fn id(&self) -> &'static str {
        "bindings"
    }
    fn title(&self) -> &str {
        "Bindings"
    }
    fn glyph(&self) -> &'static str {
        "\u{266B}" // ♫
    }
    fn default_open(&self) -> bool {
        false
    }
    fn applies(&self, sel: &Selection, p: &Project) -> bool {
        match sel {
            Selection::Layer(i) | Selection::EffectNode { layer: i, .. } => *i < p.layers.len(),
            // 009-T5.4b — a strip effect's params are bindable too.
            Selection::Fixture(id) => p.rig.fixtures.iter().any(|f| f.id == *id),
            _ => false,
        }
    }
    fn show(&mut self, ui: &mut Ui, cx: &mut SectionCx) {
        let rows = match cx.selection {
            Selection::Fixture(id) => match cx.project.rig.fixtures.iter().find(|f| f.id == id) {
                Some(fx) => collect_fixture_bindings(fx),
                None => return,
            },
            _ => {
                let Some(idx) = cx.selected_layer() else {
                    return;
                };
                let layer = &cx.project.layers[idx];
                let mut rows = collect_bindings(idx, layer);
                rows.extend(collect_pattern_bindings(idx, layer));
                rows
            }
        };

        if rows.is_empty() {
            ui.label(
                egui::RichText::new(
                    "No bindings \u{2014} click a slider's chip to bind, or right-click its label \
                     to learn a MIDI control",
                )
                .small()
                .color(theme::TEXT_TERTIARY),
            );
            return;
        }

        for row in rows {
            ui.horizontal(|ui| {
                ui.set_min_height(theme::ROW_H);
                ui.label(
                    egui::RichText::new(format!("{} \u{00B7} {}", row.effect, row.param))
                        .color(theme::TEXT_SECONDARY),
                );
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    if let Some(target) = &row.learn {
                        let armed = crate::controls::midi_learn::is_armed_for(target);
                        let label = if armed {
                            "Listening\u{2026}"
                        } else {
                            "Learn\u{2026}"
                        };
                        if ui
                            .small_button(label)
                            .on_hover_text("Move a MIDI control to bind it to this parameter")
                            .clicked()
                        {
                            if armed {
                                crate::controls::midi_learn::cancel();
                            } else {
                                crate::controls::midi_learn::arm(
                                    target.clone(),
                                    row.learn_scale,
                                    row.learn_offset,
                                );
                            }
                        }
                    }
                    primitives::chip(ui, &row.chip, row.color);
                });
            });
        }
    }
}

// ---------------------------------------------------------------------------
// Walk
// ---------------------------------------------------------------------------

/// One bound parameter, flattened for display.
pub struct BindingRow {
    pub effect: String,
    pub param: String,
    /// `None` for a modulator with no learn address (so MIDI-learn cannot
    /// target it); the row still lists its source.
    pub learn: Option<LearnTarget>,
    /// `MidiBound` scale/offset a re-learn captures (the param's range;
    /// `1, 0` for effect-chain fields, which have no range here).
    pub learn_scale: f32,
    pub learn_offset: f32,
    pub chip: String,
    pub color: egui::Color32,
}

/// Operator-facing chip text for a modulator source.
///
/// Pure — the formatting is the contract the header chips and the future
/// perform-bar meters share, so it is tested rather than eyeballed.
pub fn chip_label(m: &Modulator) -> Option<String> {
    match m {
        Modulator::Static(_) => None,
        Modulator::Audio { band, .. } => Some(format!("\u{266A} audio b{band}")),
        Modulator::MidiBound { cc, channel, .. } => {
            Some(format!("MIDI CC {cc} \u{00B7} ch {channel}"))
        }
        Modulator::OscBound { addr, .. } => Some(format!("OSC {addr}")),
        Modulator::Bpm { divisor, .. } => Some(format!("BPM \u{00F7}{divisor:.0}")),
        Modulator::Sine { period_s, .. } => Some(format!("LFO sine {period_s:.2}s")),
        Modulator::Triangle { period_s, .. } => Some(format!("LFO tri {period_s:.2}s")),
        Modulator::Noise { period_s, .. } => Some(format!("Noise {period_s:.2}s")),
        Modulator::DjLink { source, .. } => Some(format!("DJ Link {}", source.label())),
    }
}

/// Colour a binding chip by source family: live inputs (audio / MIDI / OSC)
/// are the accent, clock-derived and free-running shapes are secondary.
/// Spec §8 keeps accent for selection and focus, so bindings use
/// `ACCENT_DIM` — present, never competing with the selection.
fn chip_color(m: &Modulator) -> egui::Color32 {
    match m {
        Modulator::Audio { .. }
        | Modulator::MidiBound { .. }
        | Modulator::OscBound { .. }
        | Modulator::DjLink { .. } => theme::ACCENT_DIM,
        _ => theme::TEXT_SECONDARY,
    }
}

/// Every non-`Static` modulator on the layer's effect chain.
///
/// `LayerConfig::opacity` is a plain `f32`, not a `Modulator`, so there is
/// nothing to walk there; the chain is the whole modulatable surface today.
pub fn collect_bindings(layer_idx: usize, layer: &LayerConfig) -> Vec<BindingRow> {
    let mut out = Vec::new();
    for (effect_idx, node) in layer.effects.iter().enumerate() {
        let effect_name = effect_label(&node.effect);
        for (param, field, m) in modulators_of(&node.effect) {
            let Some(chip) = chip_label(m) else {
                continue;
            };
            out.push(BindingRow {
                effect: effect_name.to_string(),
                param: param.to_string(),
                learn: field.map(|field| LearnTarget::Effect {
                    layer_idx,
                    effect_idx,
                    field,
                }),
                learn_scale: 1.0,
                learn_offset: 0.0,
                chip,
                color: chip_color(m),
            });
        }
    }
    out
}

/// 009-T5.4b — every non-`Static` param of a Pattern layer, labelled from
/// the pattern's manifest (the raw key when the pattern is unknown), in
/// manifest order then key order. Re-learn sweeps the declared range.
pub fn collect_pattern_bindings(layer_idx: usize, layer: &LayerConfig) -> Vec<BindingRow> {
    let LayerKind::Pattern {
        pattern_id, params, ..
    } = &layer.kind
    else {
        return Vec::new();
    };
    let def = crate::render::patterns::registry::read_global().def(pattern_id);
    let name = def
        .as_ref()
        .map(|d| d.name.clone())
        .unwrap_or_else(|| pattern_id.clone());
    let spec = |key: &str| def.as_ref().and_then(|d| d.param(key).cloned());
    let order = |key: &str| {
        def.as_ref()
            .and_then(|d| d.params.iter().position(|p| p.key == key))
            .unwrap_or(usize::MAX)
    };
    let mut keys: Vec<&String> = params.keys().collect();
    keys.sort_by(|a, b| order(a).cmp(&order(b)).then(a.cmp(b)));
    keys.into_iter()
        .filter_map(|key| {
            let m = &params[key];
            let chip = chip_label(m)?;
            let sp = spec(key);
            let (scale, offset) = sp
                .as_ref()
                .map(|p| (p.max - p.min, p.min))
                .unwrap_or((1.0, 0.0));
            Some(BindingRow {
                effect: name.clone(),
                param: sp.map(|p| p.label).unwrap_or_else(|| key.clone()),
                learn: Some(LearnTarget::PatternParam {
                    layer_idx,
                    key: key.clone(),
                }),
                learn_scale: scale,
                learn_offset: offset,
                chip,
                color: chip_color(m),
            })
        })
        .collect()
}

/// 009-T5.4b — every non-`Static` param of a fixture's strip effect, in
/// the effect's `ParamDesc` order then key order.
pub fn collect_fixture_bindings(fx: &crate::rig::schema::RigFixture) -> Vec<BindingRow> {
    let crate::rig::schema::FixtureContent::Effect {
        effect_id, params, ..
    } = &fx.content
    else {
        return Vec::new();
    };
    let effect = crate::rig::effects::find(effect_id);
    let name = effect
        .map(|e| e.name().to_string())
        .unwrap_or_else(|| effect_id.clone());
    let desc = |key: &str| effect.and_then(|e| e.params().iter().find(|d| d.key == key).copied());
    let order = |key: &str| {
        effect
            .and_then(|e| e.params().iter().position(|d| d.key == key))
            .unwrap_or(usize::MAX)
    };
    let mut keys: Vec<&String> = params.keys().collect();
    keys.sort_by(|a, b| order(a).cmp(&order(b)).then(a.cmp(b)));
    keys.into_iter()
        .filter_map(|key| {
            let m = &params[key];
            let chip = chip_label(m)?;
            let d = desc(key);
            Some(BindingRow {
                effect: name.clone(),
                param: d
                    .map(|d| d.label.to_string())
                    .unwrap_or_else(|| key.clone()),
                learn: Some(LearnTarget::FixtureParam {
                    fixture_id: fx.id,
                    key: key.clone(),
                }),
                learn_scale: d.map(|d| d.max - d.min).unwrap_or(1.0),
                learn_offset: d.map(|d| d.min).unwrap_or(0.0),
                chip,
                color: chip_color(m),
            })
        })
        .collect()
}

fn effect_label(e: &Effect) -> &'static str {
    match e {
        Effect::Color { .. } => "Color",
        Effect::Tint { .. } => "Tint",
        Effect::Blur { .. } => "Blur",
        Effect::Transform { .. } => "Transform",
        Effect::External { .. } => "External",
        Effect::Treatment { .. } => "Treatment",
        Effect::Feedback { .. } => "Feedback",
        Effect::LightTrail { .. } => "Light trail",
    }
}

/// `(param name, learn address, modulator)` for each `Modulator`-typed field
/// of an effect. `External` carries a JSON blob and `Treatment` a
/// `HashMap<String, f32>` of static scalars — neither holds modulators.
fn modulators_of(e: &Effect) -> Vec<(&'static str, Option<ModulatorField>, &Modulator)> {
    match e {
        Effect::Color {
            hue,
            saturation,
            brightness,
            contrast,
        } => vec![
            ("hue", Some(ModulatorField::ColorHue), hue),
            (
                "saturation",
                Some(ModulatorField::ColorSaturation),
                saturation,
            ),
            (
                "brightness",
                Some(ModulatorField::ColorBrightness),
                brightness,
            ),
            ("contrast", Some(ModulatorField::ColorContrast), contrast),
        ],
        Effect::Tint { amount, .. } => {
            vec![("amount", Some(ModulatorField::TintAmount), amount)]
        }
        Effect::Blur { radius_px } => {
            vec![("radius", Some(ModulatorField::BlurRadius), radius_px)]
        }
        Effect::Transform {
            rotate_deg,
            scale_x,
            scale_y,
            ..
        } => vec![
            (
                "rotate",
                Some(ModulatorField::TransformRotateDeg),
                rotate_deg,
            ),
            ("scale x", Some(ModulatorField::TransformScaleX), scale_x),
            ("scale y", Some(ModulatorField::TransformScaleY), scale_y),
        ],
        Effect::Feedback { decay, .. } => {
            vec![("decay", Some(ModulatorField::FeedbackDecay), decay)]
        }
        Effect::LightTrail { progress, .. } => vec![(
            "progress",
            Some(ModulatorField::LightTrailProgress),
            progress,
        )],
        Effect::External { .. } | Effect::Treatment { .. } => Vec::new(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn static_modulators_are_not_bindings() {
        assert!(chip_label(&Modulator::Static(0.5)).is_none());
    }

    #[test]
    fn chip_labels_name_the_source_for_every_bound_variant() {
        assert_eq!(
            chip_label(&Modulator::Audio {
                band: 2,
                smoothing: 0.0,
                amp: 1.0,
                offset: 0.0,
            })
            .unwrap(),
            "\u{266A} audio b2"
        );
        assert_eq!(
            chip_label(&Modulator::MidiBound {
                cc: 21,
                channel: 1,
                scale: 1.0,
                offset: 0.0,
            })
            .unwrap(),
            "MIDI CC 21 \u{00B7} ch 1"
        );
        assert_eq!(
            chip_label(&Modulator::OscBound {
                addr: "/rmap/hue".to_string(),
                scale: 1.0,
                offset: 0.0,
            })
            .unwrap(),
            "OSC /rmap/hue"
        );
        assert_eq!(
            chip_label(&Modulator::Bpm {
                divisor: 4.0,
                amp: 1.0,
                offset: 0.0,
            })
            .unwrap(),
            "BPM \u{00F7}4"
        );
        assert!(
            chip_label(&Modulator::Sine {
                period_s: 2.0,
                amp: 1.0,
                phase: 0.0,
                offset: 0.0,
            })
            .unwrap()
            .starts_with("LFO sine")
        );
        assert!(
            chip_label(&Modulator::Triangle {
                period_s: 1.5,
                amp: 1.0,
                offset: 0.0,
            })
            .unwrap()
            .starts_with("LFO tri")
        );
        assert!(
            chip_label(&Modulator::Noise {
                period_s: 1.0,
                amp: 1.0,
                offset: 0.0,
            })
            .unwrap()
            .starts_with("Noise")
        );
    }

    #[test]
    fn collect_skips_static_chains_and_finds_bound_ones() {
        use crate::effects::EffectNode;

        let mut layer = crate::project::schema::LayerConfig {
            id: "l".into(),
            name: None,
            kind: crate::project::schema::LayerKind::Ndi {
                source_name: "cam".into(),
            },
            enabled: true,
            transform: Default::default(),
            effects: vec![EffectNode {
                enabled: true,
                effect: Effect::Color {
                    hue: Modulator::Static(0.0),
                    saturation: Modulator::Static(1.0),
                    brightness: Modulator::Static(0.0),
                    contrast: Modulator::Static(1.0),
                },
            }],
            blend_mode: crate::project::schema::BlendMode::Normal,
            opacity: 1.0,
            warp: crate::project::schema::WarpMesh::identity(),
            muted: false,
            bezier_mesh: None,
            mask_graph: None,
            outputs: Default::default(),
        };
        assert!(collect_bindings(0, &layer).is_empty());

        if let Effect::Color { hue, .. } = &mut layer.effects[0].effect {
            *hue = Modulator::MidiBound {
                cc: 7,
                channel: 0,
                scale: 1.0,
                offset: 0.0,
            };
        }
        let rows = collect_bindings(0, &layer);
        assert_eq!(rows.len(), 1, "only the bound field is listed");
        assert_eq!(rows[0].param, "hue");
        let rows = collect_bindings(3, &layer);
        assert_eq!(
            rows[0].learn,
            Some(LearnTarget::Effect {
                layer_idx: 3,
                effect_idx: 0,
                field: ModulatorField::ColorHue
            })
        );
    }
}
