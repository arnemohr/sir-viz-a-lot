//! 007-T2.6 — **Universe**: Art-Net destination, the patch table, and
//! per-universe actions (spec §4).
//!
//! The patch table is built by the pure [`patch_table_rows`] — sorted by
//! start channel, one row per [`mapper::channel_layout`] chunk that lands in
//! this universe (a rollover continuation renders with `↳`), flagged
//! against [`mapper::conflicts`] — so the row logic is unit-testable
//! without an egui `Ui`.

use std::time::Instant;

use egui::Ui;

use crate::project::schema::Project;
use crate::rig::mapper;
use crate::rig::schema::{Rig, RigFixtureId, UniverseConfig};
use crate::ui::browser::rig::{content_summary, fixture_kind_label};
use crate::ui::primitives;
use crate::ui::{SectionCx, Selection};
use crate::windows::theme;
use crate::windows::toast::Toast;

use super::InspectorSection;

pub struct UniverseSection;

impl InspectorSection for UniverseSection {
    fn id(&self) -> &'static str {
        "universe"
    }
    fn title(&self) -> &str {
        "Universe"
    }
    fn glyph(&self) -> &'static str {
        "\u{2261}" // ≡
    }
    fn applies(&self, sel: &Selection, p: &Project) -> bool {
        matches!(sel, Selection::Universe(n) if p.rig.universes.iter().any(|u| u.id == *n))
    }
    fn show(&mut self, ui: &mut Ui, cx: &mut SectionCx) {
        let Selection::Universe(uid) = cx.selection else {
            return;
        };
        let Some(universe) = cx
            .project
            .rig
            .universes
            .iter()
            .find(|u| u.id == uid)
            .cloned()
        else {
            return;
        };

        settings_rows(ui, cx, uid, &universe);
        ui.add_space(theme::SP_2);
        ui.separator();
        patch_table(ui, cx, uid);
        ui.add_space(theme::SP_2);
        ui.separator();
        actions_row(ui, cx, uid);
    }
}

// ---------------------------------------------------------------------------
// Settings
// ---------------------------------------------------------------------------

/// Validate an operator-entered Art-Net destination string.
///
/// `""` (or whitespace-only) is valid and clears the override (falls back
/// to the project-wide Art-Net destination) — `Ok(None)`. Anything else is
/// checked against the shared [`crate::rig::net::parse_artnet_dest`] (host,
/// `host:port`, or bracketed IPv6) — `Ok(Some(trimmed))`, the raw text as
/// typed — or the caller shows a [`theme::WARNING`] line and does not
/// commit. 007-T2.7 moved the actual parsing here from a private
/// `SocketAddr`-only check so the Show \u{203A} Art-Net table (`show.rs`)
/// validates identically.
pub fn validate_artnet_dest(s: &str) -> Result<Option<String>, ()> {
    let trimmed = s.trim();
    if trimmed.is_empty() {
        return Ok(None);
    }
    crate::rig::net::parse_artnet_dest(trimmed)
        .map(|_| Some(trimmed.to_string()))
        .map_err(|_| ())
}

fn settings_rows(ui: &mut Ui, cx: &mut SectionCx, uid: u16, universe: &UniverseConfig) {
    let label_key = ui.id().with(("rig_universe_label_buf", uid));
    let mut label: String = ui
        .memory(|m| m.data.get_temp(label_key))
        .unwrap_or_else(|| universe.label.clone());
    ui.horizontal(|ui| {
        ui.set_min_height(theme::ROW_H);
        ui.label(egui::RichText::new("Label").color(theme::TEXT_SECONDARY));
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            let resp = ui.text_edit_singleline(&mut label);
            if resp.lost_focus() {
                ui.memory_mut(|m| m.data.remove::<String>(label_key));
                let trimmed = label.trim().to_string();
                if trimmed != universe.label {
                    let new = UniverseConfig {
                        label: trimmed,
                        ..universe.clone()
                    };
                    if let Some(m) = cx.project.set_universe_mutation(uid, new) {
                        cx.push_mutation(m);
                    }
                }
            } else {
                ui.memory_mut(|m| m.data.insert_temp(label_key, label.clone()));
            }
        });
    });

    let dest_key = ui.id().with(("rig_universe_dest_buf", uid));
    let mut dest: String = ui
        .memory(|m| m.data.get_temp(dest_key))
        .unwrap_or_else(|| universe.artnet_dest.clone().unwrap_or_default());
    ui.horizontal(|ui| {
        ui.set_min_height(theme::ROW_H);
        ui.label(egui::RichText::new("Art-Net dest").color(theme::TEXT_SECONDARY));
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            let resp = ui.add(
                egui::TextEdit::singleline(&mut dest)
                    .hint_text("host:port")
                    .desired_width(140.0),
            );
            if resp.lost_focus() {
                ui.memory_mut(|m| m.data.remove::<String>(dest_key));
                match validate_artnet_dest(&dest) {
                    Ok(new_dest) => {
                        if new_dest != universe.artnet_dest {
                            let new = UniverseConfig {
                                artnet_dest: new_dest,
                                ..universe.clone()
                            };
                            if let Some(m) = cx.project.set_universe_mutation(uid, new) {
                                cx.push_mutation(m);
                            }
                        }
                    }
                    Err(()) => {
                        cx.toast(Toast::warn(
                            "Invalid Art-Net destination \u{2014} expected host:port".to_string(),
                        ));
                    }
                }
            } else {
                ui.memory_mut(|m| m.data.insert_temp(dest_key, dest.clone()));
            }
        });
    });
    if validate_artnet_dest(&dest).is_err() {
        ui.label(
            egui::RichText::new("Invalid host:port \u{2014} not saved")
                .small()
                .color(theme::WARNING),
        );
    }

    if let Some(v) = primitives::drag_row(
        ui,
        "rig_universe_rate",
        "Rate",
        f32::from(universe.rate_hz),
        1.0..=60.0,
        " Hz",
        Some(44.0),
        None,
    ) {
        let new = UniverseConfig {
            rate_hz: v.round().clamp(1.0, 60.0) as u16,
            ..universe.clone()
        };
        if let Some(m) = cx.project.set_universe_mutation(uid, new) {
            cx.push_mutation(m);
        }
    }
}

// ---------------------------------------------------------------------------
// Patch table
// ---------------------------------------------------------------------------

/// One row of the Universe inspector's patch table.
#[derive(Debug, Clone, PartialEq)]
pub struct PatchRow {
    pub fixture: RigFixtureId,
    pub name: String,
    pub kind_label: &'static str,
    pub start: u16,
    pub end: u16,
    pub qty: u16,
    pub content: String,
    /// `true` when this row is a rollover continuation of a fixture whose
    /// first chunk lives in an earlier universe.
    pub continuation: bool,
    pub conflict: bool,
}

/// Build the patch-table rows for `universe`: one per
/// [`mapper::channel_layout`] chunk that lands there, sorted by start
/// channel, flagged against [`mapper::conflicts`]. Disabled fixtures still
/// appear (the table is "what's patched here", not "what's transmitting") —
/// `mapper::conflicts`/`mapper::universe_usage` are the ones that skip them
/// for the transmit-truth numbers elsewhere in this section.
pub fn patch_table_rows(rig: &Rig, universe: u16) -> Vec<PatchRow> {
    let conflicts = mapper::conflicts(rig);
    let mut rows = Vec::new();
    for fixture in &rig.fixtures {
        let chunks = mapper::channel_layout(fixture);
        let per_pixel = u32::from(fixture.patch.color_order.channels_per_pixel());
        for (i, (u, start, count)) in chunks.iter().enumerate() {
            if *u != universe {
                continue;
            }
            let span = u32::from(*count) * per_pixel;
            let end = (u32::from(*start) + span - 1).min(u32::from(u16::MAX)) as u16;
            let conflict = conflicts.iter().any(|c| {
                c.universe == universe
                    && c.channel >= *start
                    && c.channel <= end
                    && (c.fixtures.0 == fixture.id || c.fixtures.1 == fixture.id)
            });
            rows.push(PatchRow {
                fixture: fixture.id,
                name: if fixture.name.is_empty() {
                    format!("Fixture {}", fixture.id.0)
                } else {
                    fixture.name.clone()
                },
                kind_label: fixture_kind_label(&fixture.kind),
                start: *start,
                end,
                qty: *count,
                content: content_summary(&fixture.content),
                continuation: i > 0,
                conflict,
            });
        }
    }
    rows.sort_by_key(|r| r.start);
    rows
}

fn patch_table(ui: &mut Ui, cx: &mut SectionCx, uid: u16) {
    let rows = patch_table_rows(&cx.project.rig, uid);
    if rows.is_empty() {
        ui.label(
            egui::RichText::new("No fixtures patched to this universe.")
                .small()
                .color(theme::TEXT_TERTIARY),
        );
        return;
    }

    egui::Grid::new(("rig_patch_table", uid))
        .num_columns(6)
        .striped(true)
        .spacing([8.0, 3.0])
        .show(ui, |ui| {
            ui.weak("Ch");
            ui.weak("Name");
            ui.weak("Kind");
            ui.weak("Qty");
            ui.weak("Content");
            ui.label("");
            ui.end_row();
            for row in &rows {
                let color = if row.conflict {
                    theme::DESTRUCTIVE
                } else {
                    theme::TEXT_PRIMARY
                };
                let ch_text = format!("{}\u{2013}{}", row.start, row.end);
                let ch_text = if row.continuation {
                    format!("\u{21B3} {ch_text}")
                } else {
                    ch_text
                };
                let ch_resp = ui.label(egui::RichText::new(ch_text).color(color));
                if row.conflict {
                    ch_resp.on_hover_text("Overlaps another fixture's patch in this universe");
                }
                if ui
                    .selectable_label(false, egui::RichText::new(&row.name).color(color))
                    .clicked()
                {
                    cx.select(Selection::Fixture(row.fixture));
                }
                ui.label(egui::RichText::new(row.kind_label).color(color));
                ui.label(egui::RichText::new(row.qty.to_string()).color(color));
                ui.label(egui::RichText::new(&row.content).color(color));
                if ui.small_button("Identify").clicked() {
                    cx.ui_state.identify = Some((row.fixture, Instant::now()));
                }
                ui.end_row();
            }
        });

    let used = mapper::universe_usage(&cx.project.rig)
        .get(&uid)
        .copied()
        .unwrap_or(0);
    ui.add_space(theme::SP_1);
    ui.add(egui::ProgressBar::new(f32::from(used) / 512.0).text(format!("{used} / 512")));
}

// ---------------------------------------------------------------------------
// Actions
// ---------------------------------------------------------------------------

fn actions_row(ui: &mut Ui, cx: &mut SectionCx, uid: u16) {
    let blacked = cx.ui_state.universe_blackout.contains(&uid);
    ui.horizontal(|ui| {
        let label = if blacked {
            "Un-blackout universe"
        } else {
            "Blackout universe"
        };
        let color = if blacked {
            theme::DESTRUCTIVE
        } else {
            theme::TEXT_PRIMARY
        };
        if ui.button(egui::RichText::new(label).color(color)).clicked() {
            if blacked {
                cx.ui_state.universe_blackout.remove(&uid);
            } else {
                cx.ui_state.universe_blackout.insert(uid);
            }
        }
    });

    let confirm_id = ui.id().with(("rig_universe_remove_confirm", uid));
    let confirming: bool = ui.memory(|m| m.data.get_temp(confirm_id).unwrap_or(false));
    if !confirming {
        if ui
            .button(egui::RichText::new("Remove universe\u{2026}").color(theme::DESTRUCTIVE))
            .clicked()
        {
            ui.memory_mut(|m| m.data.insert_temp(confirm_id, true));
        }
        return;
    }

    ui.label(
        egui::RichText::new("Remove this universe? Patched fixtures stay but become unpatched.")
            .small()
            .color(theme::DESTRUCTIVE),
    );
    ui.horizontal(|ui| {
        if ui
            .button(egui::RichText::new("Remove").color(theme::DESTRUCTIVE))
            .clicked()
        {
            let m = cx.project.remove_universe_mutation(uid);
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
    use crate::rig::schema::{
        ColorOrder, FixtureContent, FixtureKind, Patch, Placement, RigFixture,
    };

    fn strip(id: u64, universe: u16, start: u16, count: u16) -> RigFixture {
        RigFixture {
            id: RigFixtureId(id),
            name: format!("Strip {id}"),
            kind: FixtureKind::Strip {
                count,
                reverse: false,
            },
            patch: Patch {
                universe,
                start_channel: start,
                color_order: ColorOrder::Rgb,
                transfer: crate::rig::schema::Transfer::default(),
            },
            placement: Placement::default(),
            content: FixtureContent::default(),
            enabled: true,
        }
    }

    // ── validate_artnet_dest ─────────────────────────────────────────────

    #[test]
    fn validate_artnet_dest_empty_clears() {
        assert_eq!(validate_artnet_dest(""), Ok(None));
        assert_eq!(validate_artnet_dest("   "), Ok(None));
    }

    #[test]
    fn validate_artnet_dest_valid_ipv4() {
        assert_eq!(
            validate_artnet_dest("192.168.1.20:6454"),
            Ok(Some("192.168.1.20:6454".to_string()))
        );
    }

    #[test]
    fn validate_artnet_dest_valid_broadcast() {
        assert_eq!(
            validate_artnet_dest("255.255.255.255:6454"),
            Ok(Some("255.255.255.255:6454".to_string()))
        );
    }

    #[test]
    fn validate_artnet_dest_rejects_hostname() {
        assert!(validate_artnet_dest("art-net.local:6454").is_err());
    }

    #[test]
    fn validate_artnet_dest_accepts_host_without_port() {
        // 007-T2.7: `parse_artnet_dest` defaults a bare host to
        // `ARTNET_PORT`; the stored string keeps the operator's original
        // text (no port appended) — resolution happens at send time.
        assert_eq!(
            validate_artnet_dest("192.168.1.20"),
            Ok(Some("192.168.1.20".to_string()))
        );
    }

    #[test]
    fn validate_artnet_dest_rejects_garbage() {
        assert!(validate_artnet_dest("not an address").is_err());
    }

    #[test]
    fn validate_artnet_dest_trims_whitespace() {
        assert_eq!(
            validate_artnet_dest("  192.168.1.20:6454  "),
            Ok(Some("192.168.1.20:6454".to_string()))
        );
    }

    // ── patch_table_rows ─────────────────────────────────────────────────

    #[test]
    fn patch_table_rows_empty_universe() {
        let rig = Rig::default();
        assert!(patch_table_rows(&rig, 1).is_empty());
    }

    #[test]
    fn patch_table_rows_sorted_by_start_channel() {
        let rig = Rig {
            universes: Vec::new(),
            fixtures: vec![strip(1, 1, 100, 10), strip(2, 1, 1, 10)],
        };
        let rows = patch_table_rows(&rig, 1);
        assert_eq!(rows.len(), 2);
        assert_eq!(rows[0].fixture, RigFixtureId(2));
        assert_eq!(rows[1].fixture, RigFixtureId(1));
    }

    #[test]
    fn patch_table_rows_ignores_other_universes() {
        let rig = Rig {
            universes: Vec::new(),
            fixtures: vec![strip(1, 2, 1, 10)],
        };
        assert!(patch_table_rows(&rig, 1).is_empty());
    }

    #[test]
    fn patch_table_rows_marks_rollover_continuation() {
        // 200-pixel RGB strip starting near the end of universe 1 rolls
        // over into universe 2.
        let rig = Rig {
            universes: Vec::new(),
            fixtures: vec![strip(1, 1, 400, 200)],
        };
        let rows_u1 = patch_table_rows(&rig, 1);
        let rows_u2 = patch_table_rows(&rig, 2);
        assert_eq!(rows_u1.len(), 1);
        assert!(
            !rows_u1[0].continuation,
            "first chunk is not a continuation"
        );
        assert_eq!(rows_u2.len(), 1);
        assert!(rows_u2[0].continuation, "rollover chunk is a continuation");
    }

    #[test]
    fn patch_table_rows_flags_conflicts() {
        let rig = Rig {
            universes: Vec::new(),
            fixtures: vec![strip(1, 1, 1, 100), strip(2, 1, 50, 100)],
        };
        let rows = patch_table_rows(&rig, 1);
        assert!(rows.iter().all(|r| r.conflict), "both fixtures overlap");
    }

    #[test]
    fn patch_table_rows_no_conflict_when_disjoint() {
        let rig = Rig {
            universes: Vec::new(),
            fixtures: vec![strip(1, 1, 1, 10), strip(2, 1, 100, 10)],
        };
        let rows = patch_table_rows(&rig, 1);
        assert!(rows.iter().all(|r| !r.conflict));
    }

    #[test]
    fn patch_table_rows_falls_back_to_fixture_id_name() {
        let mut fixture = strip(1, 1, 1, 10);
        fixture.name = String::new();
        let rig = Rig {
            universes: Vec::new(),
            fixtures: vec![fixture],
        };
        let rows = patch_table_rows(&rig, 1);
        assert_eq!(rows[0].name, "Fixture 1");
    }
}
