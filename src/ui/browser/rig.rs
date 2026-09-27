//! 007-T2.6 — the browser's **Rig** section.
//!
//! Tree: one row per universe (`≡ Universe n`, `used/512 ch`, an Art-Net dot
//! when it has a destination) with its patched fixtures nested underneath
//! (glyph, name, `{px} px · U{u} ch {start}`). Fixtures whose `patch.universe`
//! doesn't name a universe in `Rig::universes` render under a pseudo
//! "Unpatched" header in [`theme::WARNING`] rather than silently vanishing —
//! deleting a universe (`universe.rs`'s Danger zone) leaves its fixtures
//! behind on purpose (spec §4), and this is where the operator finds them
//! again.
//!
//! Clicking a row updates the one [`Selection`] (`SectionCx` rule #2);
//! `Selection::implies_mode` (`ui/selection.rs`) takes care of switching the
//! stage into Rig mode. Row click resolution mirrors
//! `browser::layers::resolve_row_click` — one row-wide `interact`, icon
//! clicks (none here yet) would win, a double-click starts an inline rename,
//! a plain click selects.

use egui::{Rect, Sense, Ui, Vec2};

use crate::rig::mapper;
use crate::rig::schema::{
    FixtureContent, FixtureKind, PanelOrigin, Patch, Placement, Rig, RigFixture, RigFixtureId,
    UniverseConfig, Wiring,
};
use crate::ui::browser::layers::{RowClickAction, resolve_row_click};
use crate::ui::browser::{BrowserSection, empty_state};
use crate::ui::{SectionCx, Selection};
use crate::windows::theme;

const ROW_H: f32 = theme::ROW_H;
const INDENT: f32 = 16.0;

pub struct RigSection;

impl BrowserSection for RigSection {
    fn id(&self) -> &'static str {
        "rig"
    }
    fn title(&self) -> &str {
        "Rig"
    }
    fn show(&mut self, ui: &mut Ui, cx: &mut SectionCx) {
        let rig_empty = cx.project.rig.universes.is_empty() && cx.project.rig.fixtures.is_empty();
        if rig_empty {
            empty_state(
                ui,
                "No rig yet \u{2014} + Add a strip or panel, then place it on the stage (R).",
            );
            add_menu(ui, cx);
            return;
        }

        ui.spacing_mut().item_spacing.y = 0.0;

        let universe_ids: Vec<u16> = cx.project.rig.universes.iter().map(|u| u.id).collect();
        for uid in &universe_ids {
            universe_row(ui, cx, *uid);
            let fixture_idxs: Vec<usize> = cx
                .project
                .rig
                .fixtures
                .iter()
                .enumerate()
                .filter(|(_, f)| f.patch.universe == *uid)
                .map(|(i, _)| i)
                .collect();
            for idx in fixture_idxs {
                fixture_row(ui, cx, idx);
            }
        }

        let unpatched_idxs: Vec<usize> = cx
            .project
            .rig
            .fixtures
            .iter()
            .enumerate()
            .filter(|(_, f)| !universe_ids.contains(&f.patch.universe))
            .map(|(i, _)| i)
            .collect();
        if !unpatched_idxs.is_empty() {
            unpatched_header(ui);
            for idx in unpatched_idxs {
                fixture_row(ui, cx, idx);
            }
        }

        ui.add_space(theme::SP_1);
        add_menu(ui, cx);
    }
}

// ── rows ─────────────────────────────────────────────────────────────────

fn universe_row(ui: &mut Ui, cx: &mut SectionCx, uid: u16) {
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
    let is_selected = matches!(cx.selection, Selection::Universe(u) if u == uid);
    let used = mapper::universe_usage(&cx.project.rig)
        .get(&uid)
        .copied()
        .unwrap_or(0);

    let (rect, row_resp) = ui.allocate_exact_size(
        Vec2::new(ui.available_width(), ROW_H),
        Sense::click_and_drag(),
    );
    let hovered = row_resp.hovered();
    let painter = ui.painter_at(rect);

    if is_selected {
        painter.rect_filled(rect, 0.0, theme::BG_RAISED);
        let bar = Rect::from_min_size(rect.min, Vec2::new(2.0, rect.height()));
        painter.rect_filled(bar, 0.0, theme::ACCENT);
    } else if hovered {
        painter.rect_filled(rect, 0.0, theme::BG_RAISED.linear_multiply(0.5));
    }

    // ── Art-Net dot ──────────────────────────────────────────────────────
    let dot_rect = Rect::from_min_size(
        egui::pos2(rect.right() - 14.0, rect.center().y - 4.0),
        Vec2::splat(8.0),
    );
    if universe.artnet_dest.is_some() {
        painter.circle_filled(dot_rect.center(), 3.0, theme::SUCCESS);
    }

    // ── used/512 ch ──────────────────────────────────────────────────────
    let usage_rect = Rect::from_min_size(
        egui::pos2(dot_rect.left() - 78.0, rect.top()),
        Vec2::new(70.0, rect.height()),
    );
    painter.text(
        usage_rect.right_center(),
        egui::Align2::RIGHT_CENTER,
        format!("{used}/512 ch"),
        egui::FontId::proportional(11.0),
        theme::TEXT_TERTIARY,
    );

    // ── glyph + name / inline rename ─────────────────────────────────────
    let name_left = rect.left() + 4.0;
    let name_right = usage_rect.left() - 6.0;
    let name_rect = Rect::from_min_max(
        egui::pos2(name_left, rect.top()),
        egui::pos2(name_right.max(name_left), rect.bottom()),
    );
    let display_name = if universe.label.is_empty() {
        // 007-T4.3: ⌁ is tofu; ≡ matches Selection::Universe's glyph elsewhere.
        format!("\u{2261} Universe {uid}")
    } else {
        format!("\u{2261} {}", universe.label)
    };

    let renaming_key = ui.id().with("browser_universe_renaming");
    let renaming: Option<u16> = ui.memory(|m| m.data.get_temp(renaming_key)).unwrap_or(None);

    if renaming == Some(uid) {
        let buf_key = ui.id().with(("browser_universe_rename_buf", uid));
        let mut buf: String = ui
            .memory(|m| m.data.get_temp(buf_key))
            .unwrap_or_else(|| universe.label.clone());
        let edit_id = ui.id().with(("browser_universe_rename_edit", uid));
        let focused_key = ui.id().with("browser_universe_rename_focused");
        let already_focused: bool = ui.memory(|m| m.data.get_temp(focused_key)).unwrap_or(false);

        let edit_resp = ui.put(
            name_rect,
            egui::TextEdit::singleline(&mut buf)
                .id(edit_id)
                .desired_width(name_rect.width()),
        );
        if !already_focused {
            edit_resp.request_focus();
            ui.memory_mut(|m| m.data.insert_temp(focused_key, true));
        }
        ui.memory_mut(|m| m.data.insert_temp(buf_key, buf.clone()));

        if ui.input(|i| i.key_pressed(egui::Key::Escape)) {
            ui.memory_mut(|m| {
                m.data.remove::<Option<u16>>(renaming_key);
                m.data.remove::<bool>(focused_key);
            });
        } else if edit_resp.lost_focus() {
            if buf.trim() != universe.label {
                let new = UniverseConfig {
                    label: buf.trim().to_string(),
                    ..universe.clone()
                };
                if let Some(m) = cx.project.set_universe_mutation(uid, new) {
                    cx.push_mutation(m);
                }
            }
            ui.memory_mut(|m| {
                m.data.remove::<Option<u16>>(renaming_key);
                m.data.remove::<bool>(focused_key);
            });
        }
    } else {
        ui.put(
            name_rect,
            egui::Label::new(egui::RichText::new(&display_name).color(theme::TEXT_PRIMARY))
                .truncate(),
        );
    }

    match resolve_row_click(false, row_resp.double_clicked(), row_resp.clicked()) {
        RowClickAction::Select => cx.select(Selection::Universe(uid)),
        RowClickAction::StartRename => {
            let buf_key = ui.id().with(("browser_universe_rename_buf", uid));
            ui.memory_mut(|m| {
                m.data.insert_temp(renaming_key, Some(uid));
                m.data.insert_temp(buf_key, universe.label.clone());
                m.data
                    .remove::<bool>(ui.id().with("browser_universe_rename_focused"));
            });
        }
        RowClickAction::None => {}
    }

    // ── drop target: re-patch a dragged fixture to this universe ────────
    if let Some(dropped) = row_resp.dnd_release_payload::<RigFixtureId>() {
        repatch_to_universe(cx, *dropped, uid);
    }

    row_resp.context_menu(|ui| {
        if ui.button("Remove universe\u{2026}").clicked() {
            cx.push_mutation(cx.project.remove_universe_mutation(uid));
            ui.close();
        }
    });
}

fn unpatched_header(ui: &mut Ui) {
    let (rect, _) = ui.allocate_exact_size(Vec2::new(ui.available_width(), ROW_H), Sense::hover());
    ui.painter().text(
        egui::pos2(rect.left() + 4.0, rect.center().y),
        egui::Align2::LEFT_CENTER,
        "Unpatched",
        egui::FontId::proportional(12.0),
        theme::WARNING,
    );
}

fn fixture_row(ui: &mut Ui, cx: &mut SectionCx, idx: usize) {
    let Some(fixture) = cx.project.rig.fixtures.get(idx).cloned() else {
        return;
    };
    let is_selected = matches!(cx.selection, Selection::Fixture(id) if id == fixture.id);
    let display_name = if fixture.name.is_empty() {
        format!("Fixture {}", fixture.id.0)
    } else {
        fixture.name.clone()
    };
    let unpatched = !cx
        .project
        .rig
        .universes
        .iter()
        .any(|u| u.id == fixture.patch.universe);

    let (rect, row_resp) = ui.allocate_exact_size(
        Vec2::new(ui.available_width(), ROW_H),
        Sense::click_and_drag(),
    );
    let hovered = row_resp.hovered();
    let painter = ui.painter_at(rect);

    if is_selected {
        painter.rect_filled(rect, 0.0, theme::BG_RAISED);
        let bar = Rect::from_min_size(rect.min, Vec2::new(2.0, rect.height()));
        painter.rect_filled(bar, 0.0, theme::ACCENT);
    } else if hovered {
        painter.rect_filled(rect, 0.0, theme::BG_RAISED.linear_multiply(0.5));
    }

    let name_color = if unpatched {
        theme::WARNING
    } else {
        theme::TEXT_PRIMARY
    };

    // ── glyph ────────────────────────────────────────────────────────────
    let glyph_x = rect.left() + INDENT;
    painter.text(
        egui::pos2(glyph_x, rect.center().y),
        egui::Align2::LEFT_CENTER,
        fixture_kind_glyph(&fixture.kind),
        egui::FontId::proportional(13.0),
        name_color,
    );

    // ── right meta: "{px} px · U{u} ch {start}" ─────────────────────────
    let meta = format!(
        "{} px \u{00B7} U{} ch {}",
        fixture.pixel_count(),
        fixture.patch.universe,
        fixture.patch.start_channel
    );
    let meta_rect = Rect::from_min_size(
        egui::pos2(rect.right() - 130.0, rect.top()),
        Vec2::new(124.0, rect.height()),
    );
    painter.text(
        meta_rect.right_center(),
        egui::Align2::RIGHT_CENTER,
        meta,
        egui::FontId::proportional(11.0),
        theme::TEXT_TERTIARY,
    );

    // ── name / inline rename ─────────────────────────────────────────────
    let name_left = glyph_x + 16.0;
    let name_right = meta_rect.left() - 8.0;
    let name_rect = Rect::from_min_max(
        egui::pos2(name_left, rect.top()),
        egui::pos2(name_right.max(name_left), rect.bottom()),
    );

    let renaming_key = ui.id().with("browser_fixture_renaming");
    let renaming: Option<u64> = ui.memory(|m| m.data.get_temp(renaming_key)).unwrap_or(None);

    if renaming == Some(fixture.id.0) {
        let buf_key = ui.id().with(("browser_fixture_rename_buf", fixture.id.0));
        let mut buf: String = ui
            .memory(|m| m.data.get_temp(buf_key))
            .unwrap_or_else(|| display_name.clone());
        let edit_id = ui.id().with(("browser_fixture_rename_edit", fixture.id.0));
        let focused_key = ui.id().with("browser_fixture_rename_focused");
        let already_focused: bool = ui.memory(|m| m.data.get_temp(focused_key)).unwrap_or(false);

        let edit_resp = ui.put(
            name_rect,
            egui::TextEdit::singleline(&mut buf)
                .id(edit_id)
                .desired_width(name_rect.width()),
        );
        if !already_focused {
            edit_resp.request_focus();
            ui.memory_mut(|m| m.data.insert_temp(focused_key, true));
        }
        ui.memory_mut(|m| m.data.insert_temp(buf_key, buf.clone()));

        if ui.input(|i| i.key_pressed(egui::Key::Escape)) {
            ui.memory_mut(|m| {
                m.data.remove::<Option<u64>>(renaming_key);
                m.data.remove::<bool>(focused_key);
            });
        } else if edit_resp.lost_focus() {
            let trimmed = buf.trim();
            if trimmed != fixture.name {
                let mut new = fixture.clone();
                new.name = trimmed.to_string();
                if let Some(m) = cx.project.set_rig_fixture_mutation(fixture.id, new) {
                    cx.push_mutation(m);
                }
            }
            ui.memory_mut(|m| {
                m.data.remove::<Option<u64>>(renaming_key);
                m.data.remove::<bool>(focused_key);
            });
        }
    } else {
        ui.put(
            name_rect,
            egui::Label::new(egui::RichText::new(&display_name).color(name_color)).truncate(),
        );
    }

    row_resp.dnd_set_drag_payload(fixture.id);

    match resolve_row_click(false, row_resp.double_clicked(), row_resp.clicked()) {
        RowClickAction::Select => cx.select(Selection::Fixture(fixture.id)),
        RowClickAction::StartRename => {
            let buf_key = ui.id().with(("browser_fixture_rename_buf", fixture.id.0));
            ui.memory_mut(|m| {
                m.data.insert_temp(renaming_key, Some(fixture.id.0));
                m.data.insert_temp(buf_key, display_name.clone());
                m.data
                    .remove::<bool>(ui.id().with("browser_fixture_rename_focused"));
            });
        }
        RowClickAction::None => {}
    }

    // ── drop target: reorder within, above, or below this row ───────────
    if let Some(dropped) = row_resp.dnd_release_payload::<RigFixtureId>() {
        let dropped = *dropped;
        if dropped != fixture.id {
            if let Some(from) = cx.project.rig.fixtures.iter().position(|f| f.id == dropped) {
                if cx.project.rig.fixtures[from].patch.universe == fixture.patch.universe {
                    let to = idx;
                    let m = cx.project.reorder_rig_fixture_mutation(from, to);
                    cx.push_mutation(m);
                } else {
                    repatch_to_universe(cx, dropped, fixture.patch.universe);
                }
            }
        }
    }

    row_resp.context_menu(|ui| {
        if ui.button("Remove fixture\u{2026}").clicked() {
            let m = cx.project.remove_rig_fixture_mutation(fixture.id);
            cx.push_mutation(m);
            if is_selected {
                cx.select(Selection::None);
            }
            ui.close();
        }
    });
}

/// Re-patch `fixture` onto `universe`, keeping its start channel (spec:
/// "drag fixture between/within universes → `SetFixturePatch` (universe
/// change, keep start channel)").
fn repatch_to_universe(cx: &mut SectionCx, fixture: RigFixtureId, universe: u16) {
    let Some(current) = cx.project.rig_fixture(fixture) else {
        return;
    };
    if current.patch.universe == universe {
        return;
    }
    let new_patch = Patch {
        universe,
        ..current.patch.clone()
    };
    if let Some(m) = cx.project.set_fixture_patch_mutation(fixture, new_patch) {
        cx.push_mutation(m);
    }
}

// ── add flow ────────────────────────────────────────────────────────────

fn add_menu(ui: &mut Ui, cx: &mut SectionCx) {
    ui.menu_button("+ Add \u{25BE}", |ui| {
        if ui.button("Strip (60 px)\u{2026}").clicked() {
            ui.close();
            add_fixture(
                cx,
                FixtureKind::Strip {
                    count: 60,
                    reverse: false,
                },
            );
        }
        if ui.button("Panel (16\u{00D7}16)\u{2026}").clicked() {
            ui.close();
            add_fixture(
                cx,
                FixtureKind::Panel {
                    cols: 16,
                    rows: 16,
                    wiring: Wiring::default(),
                    origin: PanelOrigin::default(),
                },
            );
        }
        // 010-T0.3 — the booth canvas, seeded in wire order (spec 010 §A2).
        if ui.button("Rows (booth 150/88/34)\u{2026}").clicked() {
            ui.close();
            add_fixture(cx, FixtureKind::booth_rows());
        }
        ui.separator();
        if ui.button("Universe").clicked() {
            ui.close();
            add_universe(cx);
        }
    });
}

fn add_universe(cx: &mut SectionCx) {
    let next_id = cx
        .project
        .rig
        .universes
        .iter()
        .map(|u| u.id)
        .max()
        .map(|m| m + 1)
        .unwrap_or(1);
    let universe = UniverseConfig {
        id: next_id,
        ..Default::default()
    };
    let m = cx.project.add_universe_mutation(universe);
    cx.push_mutation(m);
    cx.select(Selection::Universe(next_id));
}

/// Add a fixture with sensible, immediately-visible defaults (spec:
/// "new fixtures ... become the selection"): an `Effect{rainbow, spectrum}`
/// content so it isn't invisible, a stage-centre placement nudged by a
/// small per-fixture offset so successive adds don't stack exactly on top
/// of each other, and a patch to the current/first universe at the first
/// free channel run.
fn add_fixture(cx: &mut SectionCx, kind: FixtureKind) {
    let id = cx.project.rig.next_fixture_id();

    let offset = (cx.project.rig.fixtures.len() as f32 * 0.04) % 0.3;
    let placement = Placement {
        pos: [
            (0.5 + offset).clamp(0.05, 0.95),
            (0.5 + offset).clamp(0.05, 0.95),
        ],
        ..Placement::default()
    };

    let target_universe = match cx.selection {
        Selection::Universe(u) => Some(u),
        Selection::Fixture(fid) => cx.project.rig_fixture(fid).map(|f| f.patch.universe),
        _ => None,
    }
    .filter(|u| cx.project.rig.universes.iter().any(|x| x.id == *u))
    .or_else(|| cx.project.rig.universes.first().map(|u| u.id));

    let mut patch = Patch::default();
    if let Some(uid) = target_universe {
        patch.universe = uid;
        let pixel_count = pixel_count_of(&kind);
        let per_pixel = u32::from(patch.color_order.channels_per_pixel());
        let span = (pixel_count * per_pixel).min(u32::from(u16::MAX)) as u16;
        if let Some(ch) = first_free_channel(&cx.project.rig, uid, span) {
            patch.start_channel = ch;
        }
    }

    let fixture = RigFixture {
        id,
        name: String::new(),
        kind,
        patch,
        placement,
        content: FixtureContent::default(),
        enabled: true,
    };
    let m = cx.project.add_rig_fixture_mutation(fixture);
    cx.push_mutation(m);
    cx.select(Selection::Fixture(id));
}

fn pixel_count_of(kind: &FixtureKind) -> u32 {
    match kind {
        FixtureKind::Strip { count, .. } => u32::from(*count),
        FixtureKind::Panel { cols, rows, .. } => u32::from(*cols) * u32::from(*rows),
        FixtureKind::Rows { rows } => rows.iter().map(|r| u32::from(r.len)).sum(),
        FixtureKind::Group { .. } => 0,
    }
}

// ── shared glyph / label helpers (also used by inspector/{fixture,content,universe}.rs) ──

/// Glyph for a fixture kind, per spec §4: `┈` strip, `▦` panel, `☰` rows,
/// `◍` group. `☰` reads as stacked lines of different lengths, which is
/// exactly what a `Rows` fixture is, and is distinct from the panel's grid.
pub(crate) fn fixture_kind_glyph(kind: &FixtureKind) -> &'static str {
    match kind {
        FixtureKind::Strip { .. } => "\u{2504}",
        FixtureKind::Panel { .. } => "\u{25A6}",
        FixtureKind::Rows { .. } => "\u{2630}",
        FixtureKind::Group { .. } => "\u{25CD}",
    }
}

/// Operator-facing label for a fixture kind.
pub(crate) fn fixture_kind_label(kind: &FixtureKind) -> &'static str {
    match kind {
        FixtureKind::Strip { .. } => "Strip",
        FixtureKind::Panel { .. } => "Panel",
        FixtureKind::Rows { .. } => "Rows",
        FixtureKind::Group { .. } => "Group",
    }
}

/// Short human summary of a fixture's content, for the universe patch table.
pub(crate) fn content_summary(content: &FixtureContent) -> String {
    match content {
        FixtureContent::Solid { rgb } => {
            format!("Solid #{:02X}{:02X}{:02X}", rgb[0], rgb[1], rgb[2])
        }
        FixtureContent::Effect { effect_id, .. } => {
            let name = crate::rig::effects::find(effect_id)
                .map(|e| e.name())
                .unwrap_or(effect_id.as_str());
            format!("Effect \u{00B7} {name}")
        }
        FixtureContent::CanvasSample { .. } => "Canvas".to_string(),
    }
}

/// The first 1-based DMX start channel in `universe` where `span` contiguous
/// channels (`pixel_count * channels_per_pixel`) fit without overlapping any
/// channel already used by another enabled, patched fixture in that
/// universe. `span == 0` (a `Group` fixture, which owns no channels of its
/// own from the Rig's point of view) always fits at channel 1. Returns
/// `None` when no run of `span` free channels exists in the 512-channel
/// universe (including when `span > 512`, which can never fit in one).
pub(crate) fn first_free_channel(rig: &Rig, universe: u16, span: u16) -> Option<u16> {
    if span == 0 {
        return Some(1);
    }
    if span > 512 {
        return None;
    }
    let mut used = [false; 513]; // 1-based; index 0 unused.
    for fixture in rig.fixtures.iter().filter(|f| f.enabled) {
        let per_pixel = u16::from(fixture.patch.color_order.channels_per_pixel());
        for (u, start, count) in mapper::channel_layout(fixture) {
            if u != universe {
                continue;
            }
            let chunk_span = count.saturating_mul(per_pixel);
            let end = start.saturating_add(chunk_span).min(513);
            for ch in start..end {
                if (ch as usize) < used.len() {
                    used[ch as usize] = true;
                }
            }
        }
    }
    let mut start = 1u16;
    while u32::from(start) + u32::from(span) - 1 <= 512 {
        let end = start + span - 1;
        if (start..=end).all(|ch| !used[ch as usize]) {
            return Some(start);
        }
        start += 1;
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::rig::schema::{ColorOrder, RigFixtureId};

    fn strip_fixture(id: u64, universe: u16, start: u16, count: u16) -> RigFixture {
        RigFixture {
            id: RigFixtureId(id),
            name: String::new(),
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

    #[test]
    fn first_free_channel_empty_universe_starts_at_one() {
        let rig = Rig::default();
        assert_eq!(first_free_channel(&rig, 1, 300), Some(1));
    }

    #[test]
    fn first_free_channel_zero_span_always_fits() {
        let rig = Rig::default();
        assert_eq!(first_free_channel(&rig, 1, 0), Some(1));
    }

    #[test]
    fn first_free_channel_over_512_never_fits() {
        let rig = Rig::default();
        assert_eq!(first_free_channel(&rig, 1, 600), None);
    }

    #[test]
    fn first_free_channel_after_existing_fixture() {
        let rig = Rig {
            universes: Vec::new(),
            fixtures: vec![strip_fixture(1, 1, 1, 100)], // occupies ch 1..=300
        };
        // The first 300 channels are taken; a 100-channel span fits right
        // after them (301..=400 — a 512-channel universe has no room for
        // a second 300-channel span once the first one is patched).
        assert_eq!(first_free_channel(&rig, 1, 100), Some(301));
    }

    #[test]
    fn first_free_channel_ignores_other_universes() {
        let rig = Rig {
            universes: Vec::new(),
            fixtures: vec![strip_fixture(1, 2, 1, 100)], // universe 2, not 1
        };
        assert_eq!(first_free_channel(&rig, 1, 300), Some(1));
    }

    #[test]
    fn first_free_channel_ignores_disabled_fixtures() {
        let mut rig = Rig {
            universes: Vec::new(),
            fixtures: vec![strip_fixture(1, 1, 1, 100)],
        };
        rig.fixtures[0].enabled = false;
        assert_eq!(first_free_channel(&rig, 1, 300), Some(1));
    }

    #[test]
    fn first_free_channel_fills_a_gap_between_fixtures() {
        // ch 1..=30 used, ch 481..=510 used; a 450-channel span fits only
        // in the gap starting at 31.
        let rig = Rig {
            universes: Vec::new(),
            fixtures: vec![
                strip_fixture(1, 1, 1, 10),   // 10 px * 3 ch = 30 ch: 1..=30
                strip_fixture(2, 1, 481, 10), // 481..=510
            ],
        };
        assert_eq!(first_free_channel(&rig, 1, 450), Some(31));
    }

    #[test]
    fn first_free_channel_none_when_universe_is_full() {
        let rig = Rig {
            universes: Vec::new(),
            fixtures: vec![strip_fixture(1, 1, 1, 170)], // 170 * 3 = 510 ch
        };
        assert_eq!(first_free_channel(&rig, 1, 5), None);
    }

    // ── content_summary ──────────────────────────────────────────────────

    #[test]
    fn content_summary_solid_formats_hex() {
        assert_eq!(
            content_summary(&FixtureContent::Solid { rgb: [255, 0, 128] }),
            "Solid #FF0080"
        );
    }

    #[test]
    fn content_summary_effect_falls_back_to_id_when_unknown() {
        let s = content_summary(&FixtureContent::Effect {
            effect_id: "not_a_real_effect".to_string(),
            params: Default::default(),
            palette: "spectrum".to_string(),
        });
        assert!(s.contains("not_a_real_effect"), "got {s:?}");
    }

    #[test]
    fn content_summary_canvas_sample() {
        assert_eq!(
            content_summary(&FixtureContent::CanvasSample {
                params: std::collections::HashMap::new()
            }),
            "Canvas"
        );
    }

    // ── kind glyph / label ───────────────────────────────────────────────

    #[test]
    fn fixture_kind_glyphs_are_distinct() {
        let strip = FixtureKind::Strip {
            count: 1,
            reverse: false,
        };
        let panel = FixtureKind::Panel {
            cols: 1,
            rows: 1,
            wiring: Wiring::default(),
            origin: PanelOrigin::default(),
        };
        let group = FixtureKind::Group { group_id: 0 };
        // 010-T0.3 — `Rows` needs its own glyph; a booth fixture that reads
        // as a panel in the browser tree is a wiring mistake waiting to
        // happen.
        let rows = FixtureKind::booth_rows();
        let glyphs = [
            fixture_kind_glyph(&strip),
            fixture_kind_glyph(&panel),
            fixture_kind_glyph(&rows),
            fixture_kind_glyph(&group),
        ];
        let mut set = std::collections::HashSet::new();
        for g in glyphs {
            assert!(set.insert(g), "duplicate fixture kind glyph: {g:?}");
        }
        assert_eq!(fixture_kind_label(&rows), "Rows");
        assert_eq!(pixel_count_of(&rows), 272);
        assert_eq!(
            pixel_count_of(&FixtureKind::Rows { rows: Vec::new() }),
            0,
            "an empty Rows fixture drives nothing"
        );
    }
}
