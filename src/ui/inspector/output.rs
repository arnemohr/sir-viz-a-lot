//! 007-T1.3 — **Output**: one projector, everything about it.
//!
//! Spec §4 row 10. This is `windows/output_panel.rs` moved into the registry
//! and re-ordered. Three 006 findings drove the changes:
//!
//! * §B0 — the Output panel opened as a right `SidePanel` *behind* the
//!   floating Controls window, and the stage did not re-fit, so two of four
//!   warp handles sat under it. There is no separate panel now: selecting an
//!   output (top-bar chip, or the Outputs list in the Show state) fills the
//!   inspector that is already there.
//! * §B0 — `Edge-Blend Region` rendered *above* the output heading, orphaned
//!   from the output it belongs to. It now sits inside the card, under the
//!   output that owns the seam.
//! * the old code documented an egui id collision between the single-output
//!   RGB grid and the per-output one (`rmap_rgb_matrix_grid_0` twice). Every
//!   id here is salted with the output index, so the two can never collide
//!   again — there is only ever one output rendered per selection anyway.

use egui::Ui;

use crate::project::schema::{EdgeBlendConfig, FalloffCurve, Project};
use crate::ui::{SectionCx, Selection};
use crate::windows::control_panel::ControlPanelState;
use crate::windows::glossary::{GlossaryTerm, glossary_label};
use crate::windows::theme;

use super::InspectorSection;

#[cfg(feature = "lighting")]
use crate::lighting::fixture::FixtureGroup;
#[cfg(feature = "lighting")]
use crate::project::command::Mutation;

pub struct OutputSection;

impl InspectorSection for OutputSection {
    fn id(&self) -> &'static str {
        "output"
    }
    fn title(&self) -> &str {
        "Output"
    }
    fn glyph(&self) -> &'static str {
        "\u{25A7}" // ▧
    }
    fn applies(&self, sel: &Selection, p: &Project) -> bool {
        matches!(sel, Selection::Output(i) if *i < p.output_targets.len())
    }
    fn show(&mut self, ui: &mut Ui, cx: &mut SectionCx) {
        let Selection::Output(i) = cx.selection else {
            return;
        };
        if i >= cx.project.output_targets.len() {
            return;
        }

        monitor_row(ui, cx, i);
        ui.add_space(theme::SP_2);
        show_rgb_matrix_editor(ui, cx.project, cx.panel, i);
        ui.add_space(theme::SP_2);
        trim_rows(ui, cx, i);

        // Edge blend belongs to the *seam*, which v0.4 models as one shared
        // `Project.edge_blend` between outputs 0 and 1. Rendering it under
        // output 0 keeps it attached to an output (006 §B0) without claiming
        // it belongs to only one of the pair — the heading names both.
        if i == 0 && cx.project.output_targets.len() >= 2 {
            ui.add_space(theme::SP_2);
            ui.separator();
            edge_blend_rows(ui, cx);
        }

        #[cfg(feature = "lighting")]
        {
            ui.add_space(theme::SP_2);
            ui.separator();
            egui::CollapsingHeader::new(
                egui::RichText::new("Art-Net \u{00B7} legacy fixture groups")
                    .color(theme::TEXT_SECONDARY),
            )
            .id_salt(("rmap_output_lighting", i))
            .default_open(false)
            .show(ui, |ui| {
                ui.label(
                    egui::RichText::new(
                        "Superseded by the Rig (universes + fixtures) in 007-T2.6; \
                         kept so existing shows stay editable.",
                    )
                    .small()
                    .color(theme::TEXT_TERTIARY),
                );
                show_lighting_section(ui, cx.project, cx.panel);
            });
        }
    }
}

/// Monitor picker + resolution readout. The picker lists the *live*
/// monitors (`inputs.monitor_names`, re-enumerated every frame, so a
/// projector plugged in after launch appears without a restart). Picking
/// one does two things, deliberately split per `src/ui/CLAUDE.md`:
/// `Mutation::SetOutputTargetMonitor` re-binds the project's target (index +
/// UUID, undoable) and `UiAction::MoveOutputToMonitor` asks `app.rs` to move
/// the window — a section must never touch windows itself.
fn monitor_row(ui: &mut Ui, cx: &mut SectionCx, i: usize) {
    let fallback = cx.project.output_targets[i].fallback_index;
    // Copy the `&ControlPanelInputs` out so `options` borrows the inputs,
    // not `cx` — `push_mutation` / `act` below need `&mut cx`.
    let inputs = cx.inputs;
    let names = &inputs.monitor_names;
    let missing = format!("Display {fallback} (not connected)");
    let mut options: Vec<(usize, &str)> = names
        .iter()
        .enumerate()
        .map(|(idx, n)| (idx, n.as_str()))
        .collect();
    if fallback >= names.len() {
        options.push((fallback, missing.as_str()));
    }
    let picked = crate::ui::primitives::combo_row(
        ui,
        &format!("rmap_output_monitor_{i}"),
        "Monitor",
        fallback,
        &options,
        None,
    );
    if let Some(idx) = picked {
        let uuid = inputs.monitor_uuids.get(idx).cloned().flatten();
        let m = cx.project.set_output_target_monitor_mutation(i, idx, uuid);
        cx.push_mutation(m);
        cx.act(crate::ui::UiAction::MoveOutputToMonitor {
            output: i,
            monitor: idx,
        });
    }
    let (w, h) = cx
        .project
        .output_resolution
        .unwrap_or(cx.inputs.output_size);
    if w > 0 && h > 0 {
        ui.horizontal(|ui| {
            ui.set_min_height(theme::ROW_H);
            ui.label(egui::RichText::new("Resolution").color(theme::TEXT_SECONDARY));
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                ui.label(
                    egui::RichText::new(format!("{w}\u{00D7}{h}"))
                        .monospace()
                        .color(theme::TEXT_PRIMARY),
                );
            });
        });
    }
}

/// Per-projector gamma / brightness / contrast. Each is `Option<f32>`:
/// unticked means "inherit", and the inherited value is shown so the operator
/// can see what they would be overriding.
fn trim_rows(ui: &mut Ui, cx: &mut SectionCx, i: usize) {
    ui.label(
        egui::RichText::new("Trims (this output only)")
            .small()
            .color(theme::TEXT_TERTIARY),
    );

    let inherited = [
        cx.project.gamma_override.unwrap_or(cx.project.gamma),
        cx.project
            .brightness_override
            .unwrap_or(cx.project.brightness),
        cx.project.contrast_override.unwrap_or(cx.project.contrast),
    ];
    let current = [
        cx.project.output_targets[i].gamma_override,
        cx.project.output_targets[i].brightness_override,
        cx.project.output_targets[i].contrast_override,
    ];
    let specs: [(&str, std::ops::RangeInclusive<f32>); 3] = [
        ("Gamma", 0.5..=2.5),
        ("Brightness", -1.0..=1.0),
        ("Contrast", 0.5..=2.0),
    ];

    for (slot, (label, range)) in specs.into_iter().enumerate() {
        // 007-T4.3: this used to hand-roll the checkbox + DragValue pair
        // T1.9 gave every other row primitive — `optional_drag_row` is that
        // primitive, generalised to an `Option<f32>` override-of-a-default.
        let new_value = crate::ui::primitives::optional_drag_row(
            ui,
            &format!("output_trim_{i}_{slot}"),
            label,
            current[slot],
            inherited[slot],
            range,
            "",
        );
        let Some(v) = new_value else { continue };
        let m = match slot {
            0 => cx.project.set_output_gamma_override_mutation(i, v),
            1 => cx.project.set_output_brightness_override_mutation(i, v),
            _ => cx.project.set_output_contrast_override_mutation(i, v),
        };
        cx.push_mutation(m);
    }
}

fn edge_blend_rows(ui: &mut Ui, cx: &mut SectionCx) {
    ui.label(
        egui::RichText::new("Edge blend \u{00B7} Output 0 \u{2194} 1")
            .small()
            .color(theme::TEXT_TERTIARY),
    );

    let mut enabled = cx.project.edge_blend.is_some();
    if ui.checkbox(&mut enabled, "Blend the seam").changed() {
        let cfg = enabled.then(EdgeBlendConfig::default);
        let m = cx.project.set_edge_blend_mutation(cfg);
        cx.push_mutation(m);
    }
    let Some(cfg) = cx.project.edge_blend else {
        return;
    };

    // 007-T4.3: adopts `primitives::drag_row` instead of a hand-rolled
    // `DragValue` — `overlap_px` isn't itself optional (it only exists once
    // `edge_blend` is `Some`, gated by the checkbox above it), so this is
    // `drag_row`, not `optional_drag_row`.
    if let Some(new_px) = crate::ui::primitives::drag_row(
        ui,
        "edge_blend_overlap",
        "Overlap",
        cfg.overlap_px as f32,
        0.0..=512.0,
        "px",
        Some(EdgeBlendConfig::default().overlap_px as f32),
        None,
    ) {
        let px = new_px.round().clamp(0.0, 512.0) as u32;
        if px != cfg.overlap_px {
            let m = cx.project.set_edge_blend_mutation(Some(EdgeBlendConfig {
                overlap_px: px,
                falloff_curve: cfg.falloff_curve,
            }));
            cx.push_mutation(m);
        }
    }

    let mut staged: Option<FalloffCurve> = None;
    ui.horizontal(|ui| {
        ui.set_min_height(theme::ROW_H);
        ui.label(egui::RichText::new("Falloff").color(theme::TEXT_SECONDARY));
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            for (curve, label) in [
                (FalloffCurve::Cosine, "Cosine"),
                (FalloffCurve::Linear, "Linear"),
            ] {
                if ui
                    .selectable_label(cfg.falloff_curve == curve, label)
                    .clicked()
                {
                    staged = Some(curve);
                }
            }
        });
    });
    if let Some(curve) = staged {
        if curve != cfg.falloff_curve {
            let m = cx.project.set_edge_blend_mutation(Some(EdgeBlendConfig {
                overlap_px: cfg.overlap_px,
                falloff_curve: curve,
            }));
            cx.push_mutation(m);
        }
    }
}

// ---------------------------------------------------------------------------
// RGB matrix (moved verbatim from `windows::controls::show_rgb_matrix_editor`)
// ---------------------------------------------------------------------------

/// 3×3 RGB matrix editor with per-cell spinners + reset-to-identity.
///
/// The grid id is salted with `output_idx`; the pre-007 code had the same
/// widget mounted twice (single-output path and per-output sub-card) and
/// documented the resulting `rmap_rgb_matrix_grid_0` collision.
fn show_rgb_matrix_editor(
    ui: &mut Ui,
    project: &mut Project,
    st: &mut ControlPanelState,
    output_idx: usize,
) {
    use crate::project::schema::rgb_matrix_identity;

    let identity = rgb_matrix_identity();
    let current_matrix = project
        .output_targets
        .get(output_idx)
        .map(|t| t.rgb_matrix)
        .unwrap_or(identity);
    let is_identity = current_matrix == identity;

    ui.horizontal(|ui| {
        glossary_label(ui, GlossaryTerm::RgbMatrix);
        if !is_identity {
            // 007-T4.3: was `theme::ACCENT` — this dot means "overridden from
            // identity", not a selection, so it takes the same WARNING
            // treatment as every other non-default-value indicator.
            ui.colored_label(theme::WARNING, "\u{25CF}")
                .on_hover_text("Overridden from identity");
        }
    });

    let mut new_matrix = current_matrix;
    let mut changed = false;
    let row_labels = ["R out", "G out", "B out"];
    let col_labels = ["\u{00B7}R", "\u{00B7}G", "\u{00B7}B"];
    egui::Grid::new(("rmap_rgb_matrix_grid", output_idx))
        .num_columns(4)
        .spacing([6.0, 4.0])
        .show(ui, |ui| {
            ui.label("");
            for col in col_labels {
                ui.weak(col);
            }
            ui.end_row();
            for (r, row_label) in row_labels.iter().enumerate() {
                ui.weak(*row_label);
                for cell in new_matrix[r].iter_mut() {
                    let mut v = *cell;
                    let resp = ui.add(
                        egui::DragValue::new(&mut v)
                            .speed(0.005)
                            .range(-2.0..=2.0_f32)
                            .fixed_decimals(3),
                    );
                    if resp.changed() && (v - *cell).abs() > 0.0 {
                        *cell = v;
                        changed = true;
                    }
                }
                ui.end_row();
            }
        });

    if changed && new_matrix != current_matrix {
        st.pending_mutations
            .push(project.set_output_rgb_matrix_mutation(output_idx, new_matrix));
    }

    ui.horizontal(|ui| {
        if ui
            .add_enabled(!is_identity, egui::Button::new("Reset to identity"))
            .clicked()
        {
            st.pending_mutations
                .push(project.set_output_rgb_matrix_mutation(output_idx, identity));
        }
        ui.add_enabled(false, egui::Button::new("Calibrate\u{2026}"))
            .on_disabled_hover_text(
                "Hardware measurement workflow — Phase 7. Edit cells manually \
                 in the meantime.",
            );
    });
}

// ---------------------------------------------------------------------------
// Legacy Art-Net fixture groups (moved verbatim from `windows::output_panel`)
//
// Superseded by the Rig in Wave 2 (007-T2.6: universes → fixtures, patch table
// with conflict highlight). Moved rather than rewritten so a show authored
// against `Project.fixture_groups` keeps every control it had.
// ---------------------------------------------------------------------------

/// P5.8.1-P5.8.4 — Render the Lighting sub-section of the Output panel.
///
/// Called inside a `CollapsingHeader`; gated on `feature = "lighting"`.
#[cfg(feature = "lighting")]
fn show_lighting_section(ui: &mut Ui, project: &mut Project, st: &mut ControlPanelState) {
    // --- Art-Net destination ---
    ui.horizontal(|ui| {
        ui.label("Art-Net dest:");
        let mut dest = project
            .artnet_dest
            .clone()
            .unwrap_or_else(|| "255.255.255.255:6454".to_string());
        let resp = ui.text_edit_singleline(&mut dest);
        if resp.lost_focus() {
            project.artnet_dest = Some(dest);
        }
    });

    ui.add_space(4.0);

    // --- Fixture group list ---
    if project.fixture_groups.is_empty() {
        ui.label(
            egui::RichText::new("No fixture groups — add one below.")
                .color(theme::TEXT_SECONDARY)
                .italics(),
        );
    } else {
        // Collect mutations to emit after the loop (avoid borrow conflict).
        let mut pending: Vec<Mutation> = Vec::new();

        // Iterate by index so we can reference project.fixture_groups[i]
        // without keeping a reference across a mutable call.
        let group_ids: Vec<_> = project.fixture_groups.iter().map(|g| g.id).collect();

        for (i, group_id) in group_ids.iter().copied().enumerate() {
            let group = &project.fixture_groups[i];

            egui::Frame::group(ui.style())
                .inner_margin(egui::Margin::same(6))
                .show(ui, |ui| {
                    // --- Label row ---
                    ui.horizontal(|ui| {
                        ui.label("Label:");
                        let mut label = group.label.clone();
                        if ui.text_edit_singleline(&mut label).lost_focus()
                            && label != group.label
                        {
                            let mut params = crate::lighting::fixture::FixtureGroupParams::from_group(&project.fixture_groups[i]);
                            params.label = label;
                            pending.push(Mutation::SetFixtureGroupParams(
                                crate::project::command::SetFixtureGroupParams::new(&project.fixture_groups[i], params),
                            ));
                        }

                        // Delete button.
                        if ui
                            .button(egui::RichText::new("×").color(egui::Color32::from_rgb(200, 60, 60)))
                            .on_hover_text("Remove this fixture group")
                            .clicked()
                        {
                            pending.push(Mutation::RemoveFixtureGroup { id: group_id });
                        }
                    });

                    let group = &project.fixture_groups[i];

                    // --- Universe / base channel / fixture count ---
                    ui.horizontal(|ui| {
                        ui.label("Universe:");
                        let mut univ = group.universe_id.as_u16();
                        if ui
                            .add(egui::DragValue::new(&mut univ).range(0u16..=32767))
                            .changed()
                        {
                            let mut params = crate::lighting::fixture::FixtureGroupParams::from_group(&project.fixture_groups[i]);
                            params.universe_id = crate::lighting::universe::UniverseId(univ);
                            pending.push(Mutation::SetFixtureGroupParams(
                                crate::project::command::SetFixtureGroupParams::new(&project.fixture_groups[i], params),
                            ));
                        }

                        ui.label("Base ch:");
                        let mut base = group.base_channel;
                        if ui
                            .add(egui::DragValue::new(&mut base).range(0u8..=255))
                            .changed()
                        {
                            let mut params = crate::lighting::fixture::FixtureGroupParams::from_group(&project.fixture_groups[i]);
                            params.base_channel = base;
                            pending.push(Mutation::SetFixtureGroupParams(
                                crate::project::command::SetFixtureGroupParams::new(&project.fixture_groups[i], params),
                            ));
                        }

                        ui.label("Fixtures:");
                        let mut count = group.fixture_count;
                        if ui
                            .add(egui::DragValue::new(&mut count).range(1u8..=255))
                            .changed()
                        {
                            let mut params = crate::lighting::fixture::FixtureGroupParams::from_group(&project.fixture_groups[i]);
                            params.fixture_count = count;
                            pending.push(Mutation::SetFixtureGroupParams(
                                crate::project::command::SetFixtureGroupParams::new(&project.fixture_groups[i], params),
                            ));
                        }
                    });

                    let group = &project.fixture_groups[i];

                    // --- P5.8.3 — Personality sub-section ---
                    ui.collapsing(
                        format!("Personality: {} ({}ch)", group.personality.label, group.personality.channel_count()),
                        |ui| {
                            use crate::lighting::fixture::ChannelRole;
                            let group = &project.fixture_groups[i];
                            for (ch_idx, role) in group.personality.channels.iter().enumerate() {
                                ui.horizontal(|ui| {
                                    ui.label(format!("Ch {}:", ch_idx + 1));
                                    let mut sel = role.clone();
                                    egui::ComboBox::from_id_salt(format!("ch_role_{}_{}", i, ch_idx))
                                        .selected_text(channel_role_label(&sel))
                                        .show_ui(ui, |ui| {
                                            ui.selectable_value(&mut sel, ChannelRole::Red, "Red");
                                            ui.selectable_value(&mut sel, ChannelRole::Green, "Green");
                                            ui.selectable_value(&mut sel, ChannelRole::Blue, "Blue");
                                        });
                                    if sel != *role {
                                        let mut params = crate::lighting::fixture::FixtureGroupParams::from_group(&project.fixture_groups[i]);
                                        params.personality.channels[ch_idx] = sel;
                                        pending.push(Mutation::SetFixtureGroupParams(
                                            crate::project::command::SetFixtureGroupParams::new(&project.fixture_groups[i], params),
                                        ));
                                    }
                                });
                            }
                        },
                    );

                    let group = &project.fixture_groups[i];

                    // --- P7.9.3 — RGBW + CCT inspector ---
                    {
                        use crate::lighting::rgbw::RgbwConfig;
                        let mut enabled = group.rgbw_config.enabled;
                        let mut cct = group.rgbw_config.w_channel_cct_k;
                        let mut w_scale = group.rgbw_config.w_scale;

                        ui.horizontal(|ui| {
                            if ui.checkbox(&mut enabled, "RGBW").changed() {
                                let mut params = crate::lighting::fixture::FixtureGroupParams::from_group(&project.fixture_groups[i]);
                                params.rgbw_config.enabled = enabled;
                                pending.push(Mutation::SetFixtureGroupParams(
                                    crate::project::command::SetFixtureGroupParams::new(&project.fixture_groups[i], params),
                                ));
                            }
                            if enabled {
                                // CCT dropdown (common presets + Custom placeholder).
                                // Glossary term: hover to see the CCT definition.
                                glossary_label(ui, GlossaryTerm::Cct);
                                let cct_presets: &[(u16, &str)] = &[
                                    (2700, "2700 K (warm white)"),
                                    (3000, "3000 K"),
                                    (3200, "3200 K (studio)"),
                                    (4000, "4000 K"),
                                    (5600, "5600 K (daylight)"),
                                    (6500, "6500 K (neutral)"),
                                ];
                                let label = cct_presets
                                    .iter()
                                    .find(|&&(k, _)| k == cct)
                                    .map(|(_, l)| *l)
                                    .unwrap_or("Custom");
                                egui::ComboBox::from_id_salt(format!("cct_{}_{}", i, group_id.0))
                                    .selected_text(label)
                                    .show_ui(ui, |ui| {
                                        for &(k, l) in cct_presets {
                                            ui.selectable_value(&mut cct, k, l);
                                        }
                                    });
                                if cct != group.rgbw_config.w_channel_cct_k {
                                    let mut params = crate::lighting::fixture::FixtureGroupParams::from_group(&project.fixture_groups[i]);
                                    params.rgbw_config.w_channel_cct_k = cct;
                                    pending.push(Mutation::SetFixtureGroupParams(
                                        crate::project::command::SetFixtureGroupParams::new(&project.fixture_groups[i], params),
                                    ));
                                }
                            }
                        });

                        if enabled {
                            ui.horizontal(|ui| {
                                ui.label("W scale:");
                                if ui
                                    .add(
                                        egui::DragValue::new(&mut w_scale)
                                            .range(0.0f32..=2.0)
                                            .speed(0.01),
                                    )
                                    .on_hover_text("White-channel extraction scale (1.0 = normal, >1.0 boosts W)")
                                    .changed()
                                {
                                    let mut params = crate::lighting::fixture::FixtureGroupParams::from_group(&project.fixture_groups[i]);
                                    params.rgbw_config = RgbwConfig { enabled, w_channel_cct_k: cct, w_scale };
                                    pending.push(Mutation::SetFixtureGroupParams(
                                        crate::project::command::SetFixtureGroupParams::new(&project.fixture_groups[i], params),
                                    ));
                                }
                            });
                        }
                    }

                    let group = &project.fixture_groups[i];

                    // --- P5.8.4 — Canvas region (UV text fields; drag UI is a future enhancement) ---
                    if let crate::lighting::fixture::FixtureSource::CanvasRegion { uv_min, uv_max } = &group.source {
                        ui.collapsing("Canvas region", |ui| {
                            let (uv_min, uv_max) = (*uv_min, *uv_max);
                            ui.horizontal(|ui| {
                                ui.label("UV min:");
                                let mut u0 = uv_min.0;
                                let mut v0 = uv_min.1;
                                let changed_u = ui
                                    .add(egui::DragValue::new(&mut u0).range(0.0f32..=1.0).speed(0.005))
                                    .changed();
                                let changed_v = ui
                                    .add(egui::DragValue::new(&mut v0).range(0.0f32..=1.0).speed(0.005))
                                    .changed();
                                if changed_u || changed_v {
                                    let mut params = crate::lighting::fixture::FixtureGroupParams::from_group(&project.fixture_groups[i]);
                                    params.source = crate::lighting::fixture::FixtureSource::CanvasRegion {
                                        uv_min: (u0, v0),
                                        uv_max,
                                    };
                                    pending.push(Mutation::SetFixtureGroupParams(
                                        crate::project::command::SetFixtureGroupParams::new(&project.fixture_groups[i], params),
                                    ));
                                }
                            });
                            ui.horizontal(|ui| {
                                ui.label("UV max:");
                                let mut u1 = uv_max.0;
                                let mut v1 = uv_max.1;
                                let changed_u = ui
                                    .add(egui::DragValue::new(&mut u1).range(0.0f32..=1.0).speed(0.005))
                                    .changed();
                                let changed_v = ui
                                    .add(egui::DragValue::new(&mut v1).range(0.0f32..=1.0).speed(0.005))
                                    .changed();
                                if changed_u || changed_v {
                                    let mut params = crate::lighting::fixture::FixtureGroupParams::from_group(&project.fixture_groups[i]);
                                    params.source = crate::lighting::fixture::FixtureSource::CanvasRegion {
                                        uv_min,
                                        uv_max: (u1, v1),
                                    };
                                    pending.push(Mutation::SetFixtureGroupParams(
                                        crate::project::command::SetFixtureGroupParams::new(&project.fixture_groups[i], params),
                                    ));
                                }
                            });
                        });
                    }
                });

            ui.add_space(4.0);
        }

        // Emit accumulated mutations after the loop.
        st.pending_mutations.extend(pending);
    }

    ui.add_space(4.0);

    // --- "+ Add fixture group" button ---
    if ui.button("+ Add fixture group").clicked() {
        let group = FixtureGroup::new_default();
        st.pending_mutations
            .push(Mutation::AddFixtureGroup { group });
    }
}

/// Short label for a `ChannelRole` for display in the personality editor.
#[cfg(feature = "lighting")]
fn channel_role_label(role: &crate::lighting::fixture::ChannelRole) -> &'static str {
    use crate::lighting::fixture::ChannelRole;
    match role {
        ChannelRole::Red => "Red",
        ChannelRole::Green => "Green",
        ChannelRole::Blue => "Blue",
        #[allow(unreachable_patterns)]
        _ => "Other",
    }
}
