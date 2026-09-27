//! 007-T2.6 — **Fixture**: identity, shape, DMX patch, and stage placement.
//!
//! Spec §4's Fixture row. All edits go through whole-struct `SetRigFixture`
//! (kind/name/enabled) or the narrower `SetFixturePatch`/`SetFixturePlacement`
//! setters (`src/project/command.rs`, 007-T2.1) — never a direct write to
//! `cx.project.rig`, per `SectionCx` rule #1.

use egui::Ui;

use crate::project::schema::Project;
use crate::rig::mapper;
use crate::rig::schema::{
    ColorOrder, FixtureKind, PanelOrigin, Patch, Placement, RigFixture, RigFixtureId, RowSpan,
    Wiring,
};
use crate::ui::browser::rig::fixture_kind_label;
use crate::ui::primitives;
use crate::ui::{SectionCx, Selection};
use crate::windows::theme;

use super::InspectorSection;

pub struct FixtureSection;

impl InspectorSection for FixtureSection {
    fn id(&self) -> &'static str {
        "fixture"
    }
    fn title(&self) -> &str {
        "Fixture"
    }
    fn glyph(&self) -> &'static str {
        "\u{25A4}" // ▤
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

        identity_rows(ui, cx, id, &fixture);
        ui.add_space(theme::SP_2);
        kind_rows(ui, cx, id, &fixture);
        ui.add_space(theme::SP_2);
        ui.separator();
        patch_rows(ui, cx, id, &fixture);
        ui.add_space(theme::SP_2);
        ui.separator();
        placement_rows(ui, cx, id, &fixture);
        ui.add_space(theme::SP_2);
        ui.separator();
        danger_zone(ui, cx, id);
    }
}

fn replace_and_push(cx: &mut SectionCx, id: RigFixtureId, new: RigFixture) {
    if let Some(m) = cx.project.set_rig_fixture_mutation(id, new) {
        cx.push_mutation(m);
    }
}

// ---------------------------------------------------------------------------
// Identity
// ---------------------------------------------------------------------------

fn identity_rows(ui: &mut Ui, cx: &mut SectionCx, id: RigFixtureId, fixture: &RigFixture) {
    let buf_key = ui.id().with(("rig_fixture_name_buf", id.0));
    let mut name: String = ui
        .memory(|m| m.data.get_temp(buf_key))
        .unwrap_or_else(|| fixture.name.clone());

    ui.horizontal(|ui| {
        ui.set_min_height(theme::ROW_H);
        ui.label(egui::RichText::new("Name").color(theme::TEXT_SECONDARY));
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            let resp = ui.text_edit_singleline(&mut name);
            if resp.lost_focus() {
                ui.memory_mut(|m| m.data.remove::<String>(buf_key));
                if name != fixture.name {
                    let mut new = fixture.clone();
                    new.name = name.clone();
                    replace_and_push(cx, id, new);
                }
            } else {
                ui.memory_mut(|m| m.data.insert_temp(buf_key, name.clone()));
            }
        });
    });

    let mut enabled = fixture.enabled;
    if ui.checkbox(&mut enabled, "Enabled").changed() {
        let mut new = fixture.clone();
        new.enabled = enabled;
        replace_and_push(cx, id, new);
    }
}

// ---------------------------------------------------------------------------
// Kind + kind-specific params
// ---------------------------------------------------------------------------

fn kind_rows(ui: &mut Ui, cx: &mut SectionCx, id: RigFixtureId, fixture: &RigFixture) {
    let mut staged_kind: Option<FixtureKind> = None;

    ui.horizontal(|ui| {
        ui.set_min_height(theme::ROW_H);
        ui.label(egui::RichText::new("Kind").color(theme::TEXT_SECONDARY));
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            if matches!(fixture.kind, FixtureKind::Group { .. }) {
                primitives::chip(ui, "Group", theme::TEXT_SECONDARY);
                return;
            }
            egui::ComboBox::from_id_salt(("rig_fixture_kind", id.0))
                .selected_text(fixture_kind_label(&fixture.kind))
                .show_ui(ui, |ui| {
                    if ui
                        .selectable_label(
                            matches!(fixture.kind, FixtureKind::Strip { .. }),
                            "Strip",
                        )
                        .clicked()
                        && !matches!(fixture.kind, FixtureKind::Strip { .. })
                    {
                        staged_kind = Some(FixtureKind::Strip {
                            count: 60,
                            reverse: false,
                        });
                    }
                    if ui
                        .selectable_label(
                            matches!(fixture.kind, FixtureKind::Panel { .. }),
                            "Panel",
                        )
                        .clicked()
                        && !matches!(fixture.kind, FixtureKind::Panel { .. })
                    {
                        staged_kind = Some(FixtureKind::Panel {
                            cols: 16,
                            rows: 16,
                            wiring: Wiring::default(),
                            origin: PanelOrigin::default(),
                        });
                    }
                    // 010-T0.3 — switching to Rows seeds the booth canvas
                    // (150/88/34 in wire order), not an empty list: an
                    // empty `Rows` fixture drives no pixels and would look
                    // like a broken kind switch.
                    if ui
                        .selectable_label(matches!(fixture.kind, FixtureKind::Rows { .. }), "Rows")
                        .clicked()
                        && !matches!(fixture.kind, FixtureKind::Rows { .. })
                    {
                        staged_kind = Some(FixtureKind::booth_rows());
                    }
                });
        });
    });
    if let Some(new_kind) = staged_kind {
        let mut new = fixture.clone();
        new.kind = new_kind;
        replace_and_push(cx, id, new);
        return; // fixture is stale for the rows below this frame.
    }

    match &fixture.kind {
        FixtureKind::Strip { count, reverse } => strip_rows(ui, cx, id, fixture, *count, *reverse),
        FixtureKind::Panel {
            cols,
            rows,
            wiring,
            origin,
        } => panel_rows(ui, cx, id, fixture, *cols, *rows, *wiring, *origin),
        FixtureKind::Rows { rows } => rows_rows(ui, cx, id, fixture, rows),
        FixtureKind::Group { .. } => {
            ui.label(
                egui::RichText::new(
                    "Group fixtures bridge to the legacy Art-Net fixture groups \
                     (Output section) and are not edited here.",
                )
                .small()
                .color(theme::TEXT_TERTIARY),
            );
        }
    }
}

fn strip_rows(
    ui: &mut Ui,
    cx: &mut SectionCx,
    id: RigFixtureId,
    fixture: &RigFixture,
    count: u16,
    reverse: bool,
) {
    if let Some(v) = primitives::drag_row(
        ui,
        "rig_strip_count",
        "Count",
        f32::from(count),
        1.0..=2048.0,
        " px",
        Some(60.0),
        None,
    ) {
        let mut new = fixture.clone();
        new.kind = FixtureKind::Strip {
            count: v.round().clamp(1.0, 2048.0) as u16,
            reverse,
        };
        replace_and_push(cx, id, new);
        return;
    }
    let mut rev = reverse;
    if ui.checkbox(&mut rev, "Reverse").changed() {
        let mut new = fixture.clone();
        new.kind = FixtureKind::Strip {
            count,
            reverse: rev,
        };
        replace_and_push(cx, id, new);
    }
}

#[allow(clippy::too_many_arguments)]
fn panel_rows(
    ui: &mut Ui,
    cx: &mut SectionCx,
    id: RigFixtureId,
    fixture: &RigFixture,
    cols: u16,
    rows: u16,
    wiring: Wiring,
    origin: PanelOrigin,
) {
    if let Some(v) = primitives::drag_row(
        ui,
        "rig_panel_cols",
        "Cols",
        f32::from(cols),
        1.0..=64.0,
        "",
        Some(16.0),
        None,
    ) {
        let mut new = fixture.clone();
        new.kind = FixtureKind::Panel {
            cols: v.round().clamp(1.0, 64.0) as u16,
            rows,
            wiring,
            origin,
        };
        replace_and_push(cx, id, new);
        return;
    }
    if let Some(v) = primitives::drag_row(
        ui,
        "rig_panel_rows",
        "Rows",
        f32::from(rows),
        1.0..=64.0,
        "",
        Some(16.0),
        None,
    ) {
        let mut new = fixture.clone();
        new.kind = FixtureKind::Panel {
            cols,
            rows: v.round().clamp(1.0, 64.0) as u16,
            wiring,
            origin,
        };
        replace_and_push(cx, id, new);
        return;
    }

    let mut staged_wiring: Option<Wiring> = None;
    ui.horizontal(|ui| {
        ui.set_min_height(theme::ROW_H);
        ui.label(egui::RichText::new("Wiring").color(theme::TEXT_SECONDARY));
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            egui::ComboBox::from_id_salt(("rig_panel_wiring", id.0))
                .selected_text(match wiring {
                    Wiring::Serpentine => "Serpentine",
                    Wiring::Progressive => "Progressive",
                })
                .show_ui(ui, |ui| {
                    if ui
                        .selectable_label(wiring == Wiring::Serpentine, "Serpentine")
                        .clicked()
                    {
                        staged_wiring = Some(Wiring::Serpentine);
                    }
                    if ui
                        .selectable_label(wiring == Wiring::Progressive, "Progressive")
                        .clicked()
                    {
                        staged_wiring = Some(Wiring::Progressive);
                    }
                });
        });
    });
    if let Some(w) = staged_wiring {
        if w != wiring {
            let mut new = fixture.clone();
            new.kind = FixtureKind::Panel {
                cols,
                rows,
                wiring: w,
                origin,
            };
            replace_and_push(cx, id, new);
            return;
        }
    }

    let origin_labels = [
        (PanelOrigin::TopLeft, "Top-left"),
        (PanelOrigin::TopRight, "Top-right"),
        (PanelOrigin::BottomLeft, "Bottom-left"),
        (PanelOrigin::BottomRight, "Bottom-right"),
    ];
    let mut staged_origin: Option<PanelOrigin> = None;
    ui.horizontal(|ui| {
        ui.set_min_height(theme::ROW_H);
        ui.label(egui::RichText::new("Origin").color(theme::TEXT_SECONDARY));
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            let current_label = origin_labels
                .iter()
                .find(|(o, _)| *o == origin)
                .map(|(_, l)| *l)
                .unwrap_or("Top-left");
            egui::ComboBox::from_id_salt(("rig_panel_origin", id.0))
                .selected_text(current_label)
                .show_ui(ui, |ui| {
                    for (o, l) in origin_labels {
                        if ui.selectable_label(origin == o, l).clicked() {
                            staged_origin = Some(o);
                        }
                    }
                });
        });
    });
    if let Some(o) = staged_origin {
        if o != origin {
            let mut new = fixture.clone();
            new.kind = FixtureKind::Panel {
                cols,
                rows,
                wiring,
                origin: o,
            };
            replace_and_push(cx, id, new);
        }
    }
}

/// 010-T3.3 — the `Vec<RowSpan>` that unticking "Auto y" on row `i`
/// should commit.
///
/// `rows_local_y` (`src/rig/mapper.rs`) has **one regime per fixture**: all
/// rows `None` spreads them evenly by index, and a single `Some` flips the
/// whole fixture into the authored regime where every remaining `None` row
/// falls to `0.0`. So unticking one row of an all-auto fixture used to
/// collapse every *other* row onto the centre line — the operator touched
/// one control and the picture jumped.
///
/// Seeding each row with the spread value it already had
/// (`(r + 0.5)/R − 0.5`, mapper's formula) makes the flip invisible:
/// nothing moves until the operator drags a slider. On a fixture that is
/// already authored there is nothing to seed — the `None` rows are at
/// `0.0` and `Some(0.0)` is where row `i` already sat.
fn rows_with_y_authored(rows: &[RowSpan], i: usize) -> Vec<RowSpan> {
    let all_auto = rows.iter().all(|r| r.y.is_none());
    let count = rows.len().max(1) as f32;
    let mut next = rows.to_vec();
    for (r, row) in next.iter_mut().enumerate() {
        if !all_auto {
            // Authored already: only the toggled row changes, and the
            // authored regime already had it at 0.0.
            if r == i {
                row.y = Some(row.y.unwrap_or(0.0));
            }
            continue;
        }
        row.y = Some((r as f32 + 0.5) / count - 0.5);
    }
    next
}

/// 010-T0.3 — the `Rows` editor: one line per row (length, wiring
/// direction, x offset, y placement), plus remove and add.
///
/// Mirrors [`panel_rows`]'s shape deliberately, including its **one
/// mutation per frame** discipline (`src/ui/CLAUDE.md`, `SectionCx` rule
/// #1): every committed edit rebuilds the whole `Vec<RowSpan>`, pushes a
/// single `SetRigFixture` and returns, because `fixture` is stale for the
/// rest of the frame after that.
fn rows_rows(
    ui: &mut Ui,
    cx: &mut SectionCx,
    id: RigFixtureId,
    fixture: &RigFixture,
    rows: &[RowSpan],
) {
    let total: u32 = rows.iter().map(|r| u32::from(r.len)).sum();
    ui.label(
        egui::RichText::new(format!("{} rows \u{00B7} {total} px", rows.len()))
            .small()
            .color(theme::TEXT_TERTIARY),
    );

    // An edit staged this frame: the whole new span list, committed once
    // below. `None` means nothing changed.
    let mut staged: Option<Vec<RowSpan>> = None;

    for (i, row) in rows.iter().enumerate() {
        ui.horizontal(|ui| {
            ui.set_min_height(theme::ROW_H);
            ui.label(
                egui::RichText::new(format!("Row {i}"))
                    .small()
                    .color(theme::TEXT_TERTIARY),
            );
            if rows.len() > 1 && ui.small_button("\u{00D7}").clicked() && staged.is_none() {
                let mut next = rows.to_vec();
                next.remove(i);
                staged = Some(next);
            }
        });

        if let Some(v) = primitives::drag_row(
            ui,
            &format!("rig_rows_len_{i}"),
            "Length",
            f32::from(row.len),
            1.0..=1000.0,
            " px",
            Some(60.0),
            None,
        ) {
            if staged.is_none() {
                let mut next = rows.to_vec();
                next[i].len = v.round().clamp(1.0, 1000.0) as u16;
                staged = Some(next);
            }
        }

        let mut reverse = row.reverse;
        if ui
            .checkbox(&mut reverse, "Reverse")
            .on_hover_text("This row was soldered right-to-left.")
            .changed()
            && staged.is_none()
        {
            let mut next = rows.to_vec();
            next[i].reverse = reverse;
            staged = Some(next);
        }

        if let Some(v) = primitives::slider_row(
            ui,
            &format!("rig_rows_x_{i}"),
            "X offset",
            row.x,
            -0.5..=0.5,
            "",
            Some(0.0),
            None,
        ) {
            if staged.is_none() {
                let mut next = rows.to_vec();
                next[i].x = v.clamp(-0.5, 0.5);
                staged = Some(next);
            }
        }

        // `y` is an `Option`: "auto y" off hands the row an explicit
        // offset, on returns it to the by-index spread. The checkbox is the
        // whole `None`/`Some` story, so the slider below never has to show
        // a value the fixture is not actually using.
        let mut auto_y = row.y.is_none();
        if ui
            .checkbox(&mut auto_y, "Auto y")
            .on_hover_text(
                "Off: this row sits at the offset below. On for every row: \
                 rows spread evenly by index, first row at the top.",
            )
            .changed()
            && staged.is_none()
        {
            let mut next = if auto_y {
                rows.to_vec()
            } else {
                rows_with_y_authored(rows, i)
            };
            if auto_y {
                next[i].y = None;
            }
            staged = Some(next);
        }
        if let Some(y) = row.y {
            if let Some(v) = primitives::slider_row(
                ui,
                &format!("rig_rows_y_{i}"),
                "Y offset",
                y,
                -0.5..=0.5,
                "",
                Some(0.0),
                None,
            ) {
                if staged.is_none() {
                    let mut next = rows.to_vec();
                    next[i].y = Some(v.clamp(-0.5, 0.5));
                    staged = Some(next);
                }
            }
        }
        ui.add_space(theme::SP_1);
    }

    if ui.button("+ row").clicked() && staged.is_none() {
        let mut next = rows.to_vec();
        // A new row inherits the previous one's placement regime, so
        // adding a row to an authored fixture does not silently re-space
        // every other row (see `RowSpan::y`).
        let y = if rows.iter().any(|r| r.y.is_some()) {
            Some(0.0)
        } else {
            None
        };
        next.push(RowSpan {
            len: rows.last().map(|r| r.len).unwrap_or(60),
            reverse: false,
            x: 0.0,
            y,
        });
        staged = Some(next);
    }

    if let Some(next) = staged {
        let mut new = fixture.clone();
        new.kind = FixtureKind::Rows { rows: next };
        replace_and_push(cx, id, new);
    }
}

// ---------------------------------------------------------------------------
// Patch
// ---------------------------------------------------------------------------

/// `channels: {total} · ends U{u} ch {end}` for a single-universe fixture,
/// or `channels: {total} · U{u0} ch {s0}–{e0} → U{u1} ch {s1}–{e1} → …` when
/// [`mapper::channel_layout`] rolls over into more than one universe.
pub fn channel_readout(chunks: &[(u16, u16, u16)], per_pixel: u32) -> String {
    if chunks.is_empty() {
        return "channels: 0".to_string();
    }
    let total: u32 = chunks
        .iter()
        .map(|(_, _, count)| u32::from(*count) * per_pixel)
        .sum();
    if chunks.len() == 1 {
        let (u, start, count) = chunks[0];
        let end = u32::from(start) + u32::from(count) * per_pixel - 1;
        format!("channels: {total} \u{00B7} ends U{u} ch {end}")
    } else {
        let parts: Vec<String> = chunks
            .iter()
            .map(|(u, start, count)| {
                let end = u32::from(*start) + u32::from(*count) * per_pixel - 1;
                format!("U{u} ch {start}\u{2013}{end}")
            })
            .collect();
        format!("channels: {total} \u{00B7} {}", parts.join(" \u{2192} "))
    }
}

fn patch_rows(ui: &mut Ui, cx: &mut SectionCx, id: RigFixtureId, fixture: &RigFixture) {
    ui.label(
        egui::RichText::new("Patch")
            .small()
            .color(theme::TEXT_TERTIARY),
    );

    let universes: Vec<u16> = cx.project.rig.universes.iter().map(|u| u.id).collect();
    let mut staged_universe: Option<u16> = None;
    let mut create_new_universe = false;

    ui.horizontal(|ui| {
        ui.set_min_height(theme::ROW_H);
        ui.label(egui::RichText::new("Universe").color(theme::TEXT_SECONDARY));
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            let selected_text = if universes.contains(&fixture.patch.universe) {
                format!("U{}", fixture.patch.universe)
            } else {
                format!("U{} (unpatched)", fixture.patch.universe)
            };
            egui::ComboBox::from_id_salt(("rig_fixture_universe", id.0))
                .selected_text(selected_text)
                .show_ui(ui, |ui| {
                    for u in &universes {
                        if ui
                            .selectable_label(fixture.patch.universe == *u, format!("U{u}"))
                            .clicked()
                        {
                            staged_universe = Some(*u);
                        }
                    }
                    ui.separator();
                    if ui.selectable_label(false, "New universe\u{2026}").clicked() {
                        create_new_universe = true;
                    }
                });
        });
    });

    if create_new_universe {
        let next_id = cx
            .project
            .rig
            .universes
            .iter()
            .map(|u| u.id)
            .max()
            .map(|m| m + 1)
            .unwrap_or(1);
        let universe = crate::rig::schema::UniverseConfig {
            id: next_id,
            ..Default::default()
        };
        cx.push_mutation(cx.project.add_universe_mutation(universe));
        staged_universe = Some(next_id);
    }
    if let Some(new_u) = staged_universe {
        if new_u != fixture.patch.universe {
            let new_patch = Patch {
                universe: new_u,
                ..fixture.patch.clone()
            };
            if let Some(m) = cx.project.set_fixture_patch_mutation(id, new_patch) {
                cx.push_mutation(m);
            }
        }
    }

    if let Some(v) = primitives::drag_row(
        ui,
        "rig_fixture_start_ch",
        "Start ch",
        f32::from(fixture.patch.start_channel),
        1.0..=512.0,
        "",
        Some(1.0),
        None,
    ) {
        let new_patch = Patch {
            start_channel: v.round().clamp(1.0, 512.0) as u16,
            ..fixture.patch.clone()
        };
        if let Some(m) = cx.project.set_fixture_patch_mutation(id, new_patch) {
            cx.push_mutation(m);
        }
    }

    let order_labels = [
        (ColorOrder::Rgb, "RGB"),
        (ColorOrder::Grb, "GRB"),
        (ColorOrder::Brg, "BRG"),
        (ColorOrder::Rgbw, "RGBW"),
    ];
    let mut staged_order: Option<ColorOrder> = None;
    ui.horizontal(|ui| {
        ui.set_min_height(theme::ROW_H);
        ui.label(egui::RichText::new("Colour order").color(theme::TEXT_SECONDARY));
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            let current_label = order_labels
                .iter()
                .find(|(o, _)| *o == fixture.patch.color_order)
                .map(|(_, l)| *l)
                .unwrap_or("GRB");
            egui::ComboBox::from_id_salt(("rig_fixture_color_order", id.0))
                .selected_text(current_label)
                .show_ui(ui, |ui| {
                    for (o, l) in order_labels {
                        if ui
                            .selectable_label(fixture.patch.color_order == o, l)
                            .clicked()
                        {
                            staged_order = Some(o);
                        }
                    }
                });
        });
    });
    if let Some(o) = staged_order {
        if o != fixture.patch.color_order {
            let new_patch = Patch {
                color_order: o,
                ..fixture.patch.clone()
            };
            if let Some(m) = cx.project.set_fixture_patch_mutation(id, new_patch) {
                cx.push_mutation(m);
            }
        }
    }

    // 009-T1.7 — LED transfer (pack-time gamma), next to colour order
    // because it is the same kind of thing: how this fixture's bytes are
    // shaped on the wire, never part of its content.
    let range = crate::rig::schema::Transfer::GAMMA_RANGE;
    if let Some(g) = primitives::slider_row(
        ui,
        &format!("rig_fixture_led_gamma_{}", id.0),
        "LED gamma",
        fixture.patch.transfer.gamma_clamped(),
        range,
        "",
        Some(crate::rig::schema::Transfer::LED.gamma),
        Some(crate::windows::glossary::GlossaryTerm::Transfer),
    ) {
        let g = (g * 100.0).round() / 100.0;
        if g != fixture.patch.transfer.gamma {
            let new_patch = Patch {
                transfer: crate::rig::schema::Transfer {
                    gamma: g,
                    ..fixture.patch.transfer
                },
                ..fixture.patch.clone()
            };
            if let Some(m) = cx.project.set_fixture_patch_mutation(id, new_patch) {
                cx.push_mutation(m);
            }
        }
    }
    ui.label(
        egui::RichText::new(
            "2.2 for WS2812-class strips \u{00B7} 1.0 if the node applies its own gamma",
        )
        .small()
        .color(theme::TEXT_TERTIARY),
    );
    // 009-T5.3 — temporal dither for the gamma curve's crushed low end.
    let dither = fixture.patch.transfer.dither;
    if let Some(on) = primitives::toggle_row(ui, "Temporal dither", dither, None) {
        if on != dither {
            let new_patch = Patch {
                transfer: crate::rig::schema::Transfer {
                    dither: on,
                    ..fixture.patch.transfer
                },
                ..fixture.patch.clone()
            };
            if let Some(m) = cx.project.set_fixture_patch_mutation(id, new_patch) {
                cx.push_mutation(m);
            }
        }
    }

    let chunks = mapper::channel_layout(fixture);
    let per_pixel = u32::from(fixture.patch.color_order.channels_per_pixel());
    ui.label(
        egui::RichText::new(channel_readout(&chunks, per_pixel))
            .small()
            .color(theme::TEXT_TERTIARY),
    );

    let conflicts = mapper::conflicts(&cx.project.rig);
    if let Some(c) = conflicts
        .iter()
        .find(|c| c.fixtures.0 == id || c.fixtures.1 == id)
    {
        let other = if c.fixtures.0 == id {
            c.fixtures.1
        } else {
            c.fixtures.0
        };
        let other_name = cx
            .project
            .rig_fixture(other)
            .map(|f| {
                if f.name.is_empty() {
                    format!("Fixture {}", f.id.0)
                } else {
                    f.name.clone()
                }
            })
            .unwrap_or_else(|| format!("Fixture {}", other.0));
        ui.label(
            egui::RichText::new(format!(
                "Channel conflict with {other_name} on U{} ch {}",
                c.universe, c.channel
            ))
            .small()
            .color(theme::WARNING),
        );
    }
}

// ---------------------------------------------------------------------------
// Placement
// ---------------------------------------------------------------------------

fn placement_rows(ui: &mut Ui, cx: &mut SectionCx, id: RigFixtureId, fixture: &RigFixture) {
    ui.label(
        egui::RichText::new("Placement")
            .small()
            .color(theme::TEXT_TERTIARY),
    );
    let p = &fixture.placement;
    let mut new_p = p.clone();
    let mut changed = false;

    if let Some(v) = primitives::drag_row(
        ui,
        "rig_pos_x",
        "Pos X",
        p.pos[0] * 100.0,
        0.0..=100.0,
        "%",
        Some(50.0),
        None,
    ) {
        new_p.pos[0] = (v / 100.0).clamp(0.0, 1.0);
        changed = true;
    }
    if let Some(v) = primitives::drag_row(
        ui,
        "rig_pos_y",
        "Pos Y",
        p.pos[1] * 100.0,
        0.0..=100.0,
        "%",
        Some(50.0),
        None,
    ) {
        new_p.pos[1] = (v / 100.0).clamp(0.0, 1.0);
        changed = true;
    }
    if let Some(v) = primitives::drag_row(
        ui,
        "rig_size_w",
        "Width",
        p.size[0] * 100.0,
        0.1..=100.0,
        "%",
        Some(60.0),
        None,
    ) {
        new_p.size[0] = (v / 100.0).clamp(0.001, 1.0);
        changed = true;
    }
    if let Some(v) = primitives::drag_row(
        ui,
        "rig_size_h",
        "Height",
        p.size[1] * 100.0,
        0.1..=100.0,
        "%",
        Some(2.0),
        None,
    ) {
        new_p.size[1] = (v / 100.0).clamp(0.001, 1.0);
        changed = true;
    }
    if let Some(v) = primitives::drag_row(
        ui,
        "rig_rotation",
        "Rotation",
        p.rotation_deg,
        -180.0..=180.0,
        "\u{00B0}",
        Some(0.0),
        None,
    ) {
        new_p.rotation_deg = v;
        changed = true;
    }
    if changed {
        if let Some(m) = cx.project.set_fixture_placement_mutation(id, new_p) {
            cx.push_mutation(m);
        }
    }

    if ui.button("Center on stage").clicked() {
        let centered = Placement {
            pos: [0.5, 0.5],
            ..fixture.placement.clone()
        };
        if let Some(m) = cx.project.set_fixture_placement_mutation(id, centered) {
            cx.push_mutation(m);
        }
    }
}

// ---------------------------------------------------------------------------
// Danger zone
// ---------------------------------------------------------------------------

fn danger_zone(ui: &mut Ui, cx: &mut SectionCx, id: RigFixtureId) {
    let confirm_id = ui.id().with("rig_fixture_remove_confirm");
    let confirming: bool = ui.memory(|m| m.data.get_temp(confirm_id).unwrap_or(false));

    if !confirming {
        if ui
            .button(egui::RichText::new("Remove fixture\u{2026}").color(theme::DESTRUCTIVE))
            .clicked()
        {
            ui.memory_mut(|m| m.data.insert_temp(confirm_id, true));
        }
        return;
    }

    ui.label(
        egui::RichText::new("Remove this fixture? (\u{2318}Z undoes it.)")
            .small()
            .color(theme::DESTRUCTIVE),
    );
    ui.horizontal(|ui| {
        if ui
            .button(egui::RichText::new("Remove").color(theme::DESTRUCTIVE))
            .clicked()
        {
            let m = cx.project.remove_rig_fixture_mutation(id);
            cx.push_mutation(m);
            cx.select(Selection::None);
            ui.memory_mut(|m| m.data.insert_temp(confirm_id, false));
        }
        if ui.button("Cancel").clicked() {
            ui.memory_mut(|m| m.data.insert_temp(confirm_id, false));
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn channel_readout_single_chunk() {
        let s = channel_readout(&[(1, 1, 100)], 3);
        assert_eq!(s, "channels: 300 \u{00B7} ends U1 ch 300");
    }

    #[test]
    fn channel_readout_rollover_two_chunks() {
        let s = channel_readout(&[(1, 400, 37), (2, 1, 23)], 3);
        // universe 1: ch 400..=(400+37*3-1)=510; universe 2: ch 1..=69.
        assert_eq!(
            s,
            "channels: 180 \u{00B7} U1 ch 400\u{2013}510 \u{2192} U2 ch 1\u{2013}69"
        );
    }

    #[test]
    fn channel_readout_empty() {
        assert_eq!(channel_readout(&[], 3), "channels: 0");
    }

    fn row(len: u16, y: Option<f32>) -> RowSpan {
        RowSpan {
            len,
            reverse: false,
            x: 0.0,
            y,
        }
    }

    /// 010-T3.3 — unticking "Auto y" on one row of an all-auto fixture
    /// seeds *every* row with the spread it already had, so nothing moves.
    /// The values are the mapper's `((r + 0.5)/R − 0.5)`.
    #[test]
    fn unticking_auto_y_seeds_the_existing_spread() {
        let rows = [row(150, None), row(88, None), row(34, None)];
        let next = rows_with_y_authored(&rows, 1);
        let got: Vec<f32> = next.iter().map(|r| r.y.expect("all authored")).collect();
        let want = [0.5 / 3.0 - 0.5, 1.5 / 3.0 - 0.5, 2.5 / 3.0 - 0.5];
        for (g, w) in got.iter().zip(want) {
            assert!((g - w).abs() < 1e-6, "got {got:?}, want {want:?}");
        }
        // The lengths and the rest of each row are untouched.
        assert_eq!(
            next.iter().map(|r| r.len).collect::<Vec<_>>(),
            vec![150, 88, 34]
        );
    }

    /// On a fixture that is **already** authored the regime does not
    /// change, so only the toggled row is touched — and it lands where the
    /// authored regime already drew it (`0.0`).
    #[test]
    fn unticking_auto_y_on_an_authored_fixture_touches_one_row() {
        let rows = [row(10, Some(0.25)), row(10, None), row(10, Some(-0.25))];
        let next = rows_with_y_authored(&rows, 1);
        assert_eq!(next[0].y, Some(0.25));
        assert_eq!(next[1].y, Some(0.0));
        assert_eq!(next[2].y, Some(-0.25));
    }

    /// A one-row fixture is the degenerate case the `max(1)` guard exists
    /// for: the only row's spread value is the centre.
    #[test]
    fn unticking_auto_y_on_a_single_row() {
        let next = rows_with_y_authored(&[row(60, None)], 0);
        assert_eq!(next[0].y, Some(0.0));
    }
}
