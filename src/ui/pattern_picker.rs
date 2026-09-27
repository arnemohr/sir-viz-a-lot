//! 009-T2.5 — the "New Pattern layer" picker modal.
//!
//! Same rule as `ui::fx_picker` (006 §B0, 007-T1.7): **create only after
//! choice**. `+ Add layer ▾ → Pattern…` opens this modal; it lists every
//! pattern in the shared registry (`render::patterns::registry`, built-ins
//! first, then user files once Phase 3 lands) with its `@description`, and
//! nothing is created — no `Mutation`, no selection change — until the
//! operator confirms.
//!
//! State lives in egui memory under a fixed [`Id`] (sections are
//! zero-sized, `src/ui/CLAUDE.md`).
//!
//! The pure halves — [`filter`], [`new_pattern_layer`],
//! [`switch_pattern_kind`] — are unit-tested; the Source inspector's
//! pattern combo reuses [`switch_pattern_kind`] so "pick a pattern" means
//! the same thing in both places (params reset to the manifest defaults,
//! the pattern's `@palette` applied).

use egui::{Id, Key, Ui};

use crate::project::schema::{self, LayerConfig, LayerKind};
use crate::render::patterns::PatternDef;
use crate::render::patterns::registry;
use crate::ui::SectionCx;
use crate::ui::fx_picker::selection_after_add;
use crate::windows::theme;

#[derive(Clone, Default)]
struct PickerState {
    open: bool,
    query: String,
    highlighted: usize,
}

fn state_id() -> Id {
    Id::new("rmap_pattern_picker_state")
}

fn get_state(ui: &Ui) -> PickerState {
    ui.memory(|m| m.data.get_temp(state_id()))
        .unwrap_or_default()
}

fn set_state(ui: &Ui, state: PickerState) {
    ui.memory_mut(|m| m.data.insert_temp(state_id(), state));
}

/// Open the picker (the `Pattern…` menu item). Creates nothing.
pub fn open(ui: &Ui) {
    set_state(
        ui,
        PickerState {
            open: true,
            ..Default::default()
        },
    );
}

/// Case-insensitive substring match on name, description and id.
pub fn filter<'a>(query: &str, defs: &'a [std::sync::Arc<PatternDef>]) -> Vec<&'a PatternDef> {
    let q = query.trim().to_lowercase();
    defs.iter()
        .map(|d| d.as_ref())
        .filter(|d| {
            q.is_empty()
                || d.name.to_lowercase().contains(&q)
                || d.description.to_lowercase().contains(&q)
                || d.id.to_lowercase().contains(&q)
        })
        .collect()
}

/// The layer a confirmed pick creates: manifest-default params, the
/// pattern's `@palette` (or `""` = follow the pattern), full canvas.
/// `source_hash` is `PatternEntry::layer_hash` (009-T3.5; `""` for a
/// built-in).
pub fn new_pattern_layer(
    id: String,
    def: &PatternDef,
    seed: u64,
    source_hash: String,
) -> LayerConfig {
    let mut layer = schema::layer_from_pattern(
        id,
        def.id.clone(),
        def.default_mod_params(),
        seed,
        def.palette.clone().unwrap_or_default(),
    );
    if let LayerKind::Pattern { source_hash: h, .. } = &mut layer.kind {
        *h = source_hash;
    }
    layer.name = Some(def.name.clone());
    layer
}

/// `PatternEntry::layer_hash` of `id` in the shared registry (`""` when
/// unknown or built-in).
pub fn registry_layer_hash(id: &str) -> String {
    registry::read_global()
        .find(id)
        .map(|e| e.layer_hash())
        .unwrap_or_default()
}

/// The kind a pattern switch writes: new id, params reset to its defaults,
/// its `@palette` applied (a pattern without one keeps the layer's current
/// palette), seed kept. `None` if `current` is not a Pattern kind.
pub fn switch_pattern_kind(
    current: &LayerKind,
    def: &PatternDef,
    source_hash: String,
) -> Option<LayerKind> {
    let LayerKind::Pattern { seed, palette, .. } = current else {
        return None;
    };
    Some(LayerKind::Pattern {
        pattern_id: def.id.clone(),
        params: def.default_mod_params(),
        seed: *seed,
        palette: def.palette.clone().unwrap_or_else(|| palette.clone()),
        source_hash,
    })
}

/// Non-colliding `pattern_1`, `pattern_2`, … .
fn unique_pattern_layer_id(layers: &[LayerConfig]) -> String {
    (1u32..)
        .map(|n| format!("pattern_{n}"))
        .find(|c| !layers.iter().any(|l| &l.id == c))
        .expect("unbounded range")
}

/// Render the modal if open. Call once per frame after the add menu.
pub fn show(ui: &mut Ui, cx: &mut SectionCx) {
    let mut state = get_state(ui);
    if !state.open {
        return;
    }
    let defs: Vec<std::sync::Arc<PatternDef>> = registry::read_global()
        .entries()
        .iter()
        .map(|e| e.def.clone())
        .collect();
    let mut do_create = false;
    let mut do_cancel = false;
    let mut do_new_file = false;

    let modal = egui::Modal::new(Id::new("rmap_pattern_picker_modal")).show(ui.ctx(), |ui| {
        ui.set_min_width(440.0);
        ui.set_max_width(520.0);
        ui.heading("New Pattern layer");
        ui.label(
            egui::RichText::new(
                "A generative field on the whole canvas. LED strips on Canvas sample pick it up.",
            )
            .small()
            .color(theme::TEXT_TERTIARY),
        );
        ui.add_space(theme::SP_2);
        ui.add(
            egui::TextEdit::singleline(&mut state.query)
                .hint_text("Search patterns\u{2026}")
                .desired_width(f32::INFINITY),
        );
        ui.add_space(theme::SP_2);

        let matches = filter(&state.query, &defs);
        if matches.is_empty() {
            state.highlighted = 0;
        } else if state.highlighted >= matches.len() {
            state.highlighted = matches.len() - 1;
        }

        egui::ScrollArea::vertical()
            .max_height(360.0)
            .show(ui, |ui| {
                if matches.is_empty() {
                    ui.weak("No patterns match.");
                    return;
                }
                for (i, def) in matches.iter().enumerate() {
                    let hl = i == state.highlighted;
                    let frame = egui::Frame::default()
                        .inner_margin(egui::Margin::same(theme::SP_1 as i8))
                        .corner_radius(3.0)
                        .fill(if hl {
                            theme::BG_RAISED
                        } else {
                            egui::Color32::TRANSPARENT
                        })
                        .stroke(if hl {
                            egui::Stroke::new(1.0, theme::ACCENT)
                        } else {
                            egui::Stroke::NONE
                        });
                    frame.show(ui, |ui| {
                        ui.set_min_width(ui.available_width());
                        ui.label(
                            egui::RichText::new(&def.name)
                                .strong()
                                .color(theme::TEXT_PRIMARY),
                        );
                        if !def.description.is_empty() {
                            ui.label(
                                egui::RichText::new(&def.description)
                                    .small()
                                    .color(theme::TEXT_SECONDARY),
                            );
                        }
                        let resp = ui.interact(
                            ui.min_rect(),
                            ui.id().with(("pattern_picker_tile", &def.id)),
                            egui::Sense::click(),
                        );
                        if resp.clicked() {
                            state.highlighted = i;
                        }
                        if resp.double_clicked() {
                            state.highlighted = i;
                            do_create = true;
                        }
                    });
                    ui.add_space(2.0);
                }
            });

        ui.add_space(theme::SP_2);
        ui.separator();
        ui.horizontal(|ui| {
            // 009-T3.6 — a commented template in the patterns folder,
            // opened in the default editor; it shows up here once saved.
            if ui
                .button("New pattern file\u{2026}")
                .on_hover_text(
                    "Write a commented template into the patterns folder and open it in your \
                     editor. Every save reloads it (docs/patterns.md).",
                )
                .clicked()
            {
                do_new_file = true;
            }
            if ui.button("Cancel").clicked() {
                do_cancel = true;
            }
            if ui
                .add_enabled(!matches.is_empty(), egui::Button::new("Create"))
                .clicked()
            {
                do_create = true;
            }
        });
        if !matches.is_empty() && ui.input(|i| i.key_pressed(Key::Enter)) {
            do_create = true;
        }
    });
    if modal.should_close() {
        do_cancel = true;
    }

    if do_new_file {
        cx.act(crate::ui::UiAction::NewPatternFile);
        state.open = false;
    } else if do_create {
        if let Some(def) = filter(&state.query, &defs).get(state.highlighted).copied() {
            let seed = std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|d| d.as_nanos() as u64)
                .unwrap_or(0);
            let layer = new_pattern_layer(
                unique_pattern_layer_id(&cx.project.layers),
                def,
                seed,
                registry_layer_hash(&def.id),
            );
            let position = cx.project.layers.len();
            let m = cx.project.set_add_layer_mutation(layer, position);
            cx.push_mutation(m);
            cx.select(selection_after_add(position));
        }
        state.open = false;
    } else if do_cancel {
        state.open = false;
    }
    set_state(ui, state);
}

#[cfg(test)]
mod tests {
    use super::*;

    fn defs() -> Vec<std::sync::Arc<PatternDef>> {
        registry::read_global()
            .entries()
            .iter()
            .map(|e| e.def.clone())
            .collect()
    }

    #[test]
    fn filter_lists_every_builtin_and_matches_case_insensitively() {
        let d = defs();
        assert_eq!(filter("", &d).len(), d.len());
        let hits = filter("AMBER", &d);
        assert!(hits.iter().any(|p| p.id == "amber_swirl"));
        assert!(filter("no_such_pattern_xyz", &d).is_empty());
    }

    #[test]
    fn new_layer_starts_at_defaults_with_the_pattern_palette() {
        let d = registry::read_global().def("amber_swirl").unwrap();
        let l = new_pattern_layer("pattern_1".into(), &d, 7, String::new());
        let LayerKind::Pattern {
            pattern_id,
            params,
            seed,
            palette,
            ..
        } = &l.kind
        else {
            panic!("not a Pattern layer");
        };
        assert_eq!(pattern_id, "amber_swirl");
        assert_eq!(*seed, 7);
        assert_eq!(palette, "amber");
        assert_eq!(params, &d.default_mod_params());
        assert_eq!(l.name.as_deref(), Some(d.name.as_str()));
    }

    #[test]
    fn switching_pattern_resets_params_and_applies_its_palette() {
        let reg = registry::read_global();
        let swirl = reg.def("amber_swirl").unwrap();
        let mut params = swirl.default_mod_params();
        params.insert("speed".into(), crate::modulators::Modulator::Static(1.7));
        let cur = LayerKind::Pattern {
            pattern_id: "amber_swirl".into(),
            params,
            seed: 42,
            palette: "fire".into(),
            source_hash: String::new(),
        };
        for e in reg.entries() {
            let next = switch_pattern_kind(&cur, &e.def, e.layer_hash()).unwrap();
            let LayerKind::Pattern {
                pattern_id,
                params,
                seed,
                palette,
                source_hash,
            } = next
            else {
                unreachable!()
            };
            assert_eq!(pattern_id, e.def.id);
            assert_eq!(params, e.def.default_mod_params());
            assert_eq!(seed, 42, "seed survives a switch");
            assert_eq!(source_hash, "", "built-ins store no hash");
            match &e.def.palette {
                Some(p) => assert_eq!(&palette, p),
                None => assert_eq!(palette, "fire"),
            }
        }
        assert!(
            switch_pattern_kind(
                &LayerKind::Ndi {
                    source_name: "x".into()
                },
                &swirl,
                String::new()
            )
            .is_none()
        );
    }

    #[test]
    fn unique_ids_skip_taken_ones() {
        let d = registry::read_global().def("amber_swirl").unwrap();
        let layers = vec![new_pattern_layer("pattern_1".into(), &d, 0, String::new())];
        assert_eq!(unique_pattern_layer_id(&layers), "pattern_2");
        assert_eq!(unique_pattern_layer_id(&[]), "pattern_1");
    }
}
