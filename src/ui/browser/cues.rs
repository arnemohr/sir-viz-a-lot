//! 007-T1.6 — the browser's **Cues** section.
//!
//! Replaces the `LegacyCues` stub: numbered rows (`n  name`), a right-aligned
//! idle / NEXT / LIVE state marker (`crate::ui::cues::cue_state`), and a
//! timing summary line (`in · hold · out`). Clicking a row selects the cue
//! (the inspector's `cue.rs` shows its detail, T1.3); double-click fires it
//! immediately; the context menu can also arm it as next, fire it, rename it
//! inline, or delete it.
//!
//! `Live` truth comes from `cx.inputs.transport.current_cue` — not
//! duplicated here (`src/ui/cues.rs` module docs). `Next` truth is
//! `cx.ui_state.next_cue`, armed here via `UiAction::SetNextCue` and by the
//! cue strip (`windows/cue_strip.rs`).

use egui::{Rect, Sense, Ui, Vec2};

use crate::project::schema::Cue;
use crate::ui::browser::{BrowserSection, empty_state};
use crate::ui::cues::{CueState, cue_state};
use crate::ui::{SectionCx, Selection, UiAction};
use crate::windows::theme;

/// Row height for the two-line cue row (number/name/marker + timing).
const ROW_H: f32 = theme::ROW_H + 16.0;
const NUMBER_W: f32 = 20.0;
const MARKER_W: f32 = 60.0;

pub struct CuesSection;

impl BrowserSection for CuesSection {
    fn id(&self) -> &'static str {
        "cues"
    }
    fn title(&self) -> &str {
        "Cues"
    }
    fn default_open(&self) -> bool {
        false
    }
    fn show(&mut self, ui: &mut Ui, cx: &mut SectionCx) {
        if cx.project.cues.is_empty() {
            empty_state(ui, "No cues yet — arrange the stage, then Save cue.");
            footer(ui, cx);
            return;
        }

        let next_cue = cx.ui_state.next_cue;
        let live_cue = cx.inputs.transport.as_ref().and_then(|t| t.current_cue);

        ui.spacing_mut().item_spacing.y = 0.0;
        let n = cx.project.cues.len();
        for idx in 0..n {
            cue_row(ui, cx, idx, next_cue, live_cue);
        }

        ui.add_space(theme::SP_1);
        footer(ui, cx);
    }
}

fn footer(ui: &mut Ui, cx: &mut SectionCx) {
    if ui.button("+ Save cue").clicked() {
        cx.act(UiAction::EmitCommand(crate::controls::Command::SceneSave));
    }
}

fn cue_row(
    ui: &mut Ui,
    cx: &mut SectionCx,
    idx: usize,
    next_cue: Option<usize>,
    live_cue: Option<usize>,
) {
    // Snapshot before touching `cx` mutably — same borrowing discipline as
    // `browser::layers::layer_row` (SectionCx rule #1/#2).
    let cue: Cue = cx.project.cues[idx].clone();
    let is_selected = matches!(cx.selection, Selection::Cue(i) if i == idx);
    let state = cue_state(idx, next_cue, live_cue);

    let (rect, row_resp) =
        ui.allocate_exact_size(Vec2::new(ui.available_width(), ROW_H), Sense::click());
    let hovered = row_resp.hovered();
    let painter = ui.painter_at(rect);

    if is_selected {
        painter.rect_filled(rect, 0.0, theme::BG_RAISED);
        let bar = Rect::from_min_size(rect.min, Vec2::new(2.0, rect.height()));
        painter.rect_filled(bar, 0.0, theme::ACCENT);
    } else if hovered {
        painter.rect_filled(rect, 0.0, theme::BG_RAISED.linear_multiply(0.5));
    }

    let top = rect.top() + 2.0;
    let header_h = theme::ROW_H;

    // ── number ───────────────────────────────────────────────────────────
    painter.text(
        egui::pos2(rect.left() + 4.0, top + header_h * 0.5),
        egui::Align2::LEFT_CENTER,
        (idx + 1).to_string(),
        egui::FontId::proportional(12.0),
        theme::TEXT_TERTIARY,
    );

    // ── state marker (right-aligned) ────────────────────────────────────
    let marker_rect = Rect::from_min_size(
        egui::pos2(rect.right() - MARKER_W - 6.0, top),
        Vec2::new(MARKER_W, header_h),
    );
    let (marker_text, marker_color) = match state {
        CueState::Live => ("\u{25B6} LIVE", theme::LIVE),
        CueState::Next => ("\u{25CF} NEXT", theme::ACCENT),
        CueState::Idle => ("", theme::TEXT_TERTIARY),
    };
    if !marker_text.is_empty() {
        painter.text(
            marker_rect.right_center(),
            egui::Align2::RIGHT_CENTER,
            marker_text,
            egui::FontId::proportional(10.0),
            marker_color,
        );
    }

    // ── name / inline rename ─────────────────────────────────────────────
    let name_left = rect.left() + NUMBER_W;
    let name_right = marker_rect.left() - 6.0;
    let name_rect = Rect::from_min_max(
        egui::pos2(name_left, top),
        egui::pos2(name_right.max(name_left), top + header_h),
    );

    let renaming_key = ui.id().with("browser_cues_renaming");
    let focused_key = ui.id().with("browser_cues_rename_focused");
    let renaming: Option<usize> = ui.memory(|m| m.data.get_temp(renaming_key)).unwrap_or(None);
    let mut start_rename = false;

    if renaming == Some(idx) {
        let buf_key = ui.id().with(("browser_cues_rename_buf", idx));
        let mut buf: String = ui
            .memory(|m| m.data.get_temp(buf_key))
            .unwrap_or_else(|| cue.name.clone());
        let edit_id = ui.id().with(("browser_cues_rename_edit", idx));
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

        let escape = ui.input(|i| i.key_pressed(egui::Key::Escape));
        if escape {
            ui.memory_mut(|m| {
                m.data.remove::<Option<usize>>(renaming_key);
                m.data.remove::<bool>(focused_key);
            });
        } else if edit_resp.lost_focus() {
            let trimmed = buf.trim().to_string();
            if !trimmed.is_empty() && trimmed != cue.name {
                let m = cx.project.set_cue_name_mutation(idx, trimmed);
                cx.push_mutation(m);
            }
            ui.memory_mut(|m| {
                m.data.remove::<Option<usize>>(renaming_key);
                m.data.remove::<bool>(focused_key);
            });
        }
    } else {
        // 007-T4.3 (T1.7 pattern, `browser::layers::layer_row`'s doc):
        // no separate `ui.interact` over `name_rect` here — a second
        // interact on top of `row_resp` shadows it for anything under that
        // rect, so a click on the cue name never reached `row_resp` and the
        // row never selected. `row_resp.double_clicked()` already fires the
        // cue for a double-click anywhere on the row, name text included,
        // so the shadowing interact bought nothing but the bug.
        painter.text(
            egui::pos2(name_rect.left(), name_rect.center().y),
            egui::Align2::LEFT_CENTER,
            &cue.name,
            egui::FontId::proportional(13.0),
            theme::TEXT_PRIMARY,
        );
    }

    // ── timing summary (second line, tertiary) ──────────────────────────
    let hold_str = match cue.hold_time_s {
        Some(h) => format!("{h:.1}"),
        None => "\u{221E}".to_string(),
    };
    let timing = format!(
        "in {:.1} \u{00B7} hold {} \u{00B7} out {:.1}",
        cue.in_time_s, hold_str, cue.out_time_s
    );
    painter.text(
        egui::pos2(name_left, rect.bottom() - 2.0),
        egui::Align2::LEFT_BOTTOM,
        timing,
        egui::FontId::proportional(10.0),
        theme::TEXT_TERTIARY,
    );

    // ── click → select; double-click → fire ─────────────────────────────
    if row_resp.double_clicked() {
        cx.act(UiAction::EmitCommand(
            crate::controls::Command::SceneRecall(idx),
        ));
        cx.select(Selection::Cue(idx));
    } else if row_resp.clicked() {
        cx.select(Selection::Cue(idx));
    }

    // ── right-click menu ─────────────────────────────────────────────────
    row_resp.context_menu(|ui| {
        if ui.button("Set as next").clicked() {
            cx.act(UiAction::SetNextCue(Some(idx)));
            ui.close();
        }
        if ui.button("Fire").clicked() {
            cx.act(UiAction::EmitCommand(
                crate::controls::Command::SceneRecall(idx),
            ));
            ui.close();
        }
        if ui.button("Rename").clicked() {
            start_rename = true;
            ui.close();
        }
        if ui.button("Delete").clicked() {
            let mut new_cues = cx.project.cues.clone();
            new_cues.remove(idx);
            let m = cx.project.set_project_scenes_mutation(new_cues);
            cx.push_mutation(m);
            ui.close();
        }
    });

    if start_rename {
        let buf_key = ui.id().with(("browser_cues_rename_buf", idx));
        ui.memory_mut(|m| {
            m.data.insert_temp(renaming_key, Some(idx));
            m.data.insert_temp(buf_key, cue.name.clone());
            m.data.remove::<bool>(focused_key);
        });
    }
}
