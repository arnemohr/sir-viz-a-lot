//! 007-T4.1 — the **Perform** space (spec `007-ui-overhaul.md` §3.1 / §3.2,
//! 006 §D2's mock-up).
//!
//! Same window as Build, different layout: `shell::show` swaps browser +
//! stage + inspector for this module's cue list + output feed when
//! `UiState.workspace == Workspace::Perform`. The top bar and the perform
//! bar (`ui::performbar`) are unchanged — they're rendered by `shell.rs`
//! before/after this module regardless of workspace.
//!
//! ```text
//! ┌ cue list (≥ 60 % width) ─────────────────────────────┬ right column ─────────┐
//! │  1  Intro        in 2.0 · hold ∞ · out 1.0            │ Output feed           │
//! │  2  Verse    ▶ LIVE                                   │ [ live thumbnail ]    │
//! │  3  Chorus   ● NEXT     [ GO  Space ]                 │ BenQ · 1920×1200      │
//! │  4  Bridge                                            │ Art-Net · U1 312 ch ● │
//! │  5  Outro                                             │ ♩ 124 · quantize 1    │
//! └──────────────────────────────────────────────────────┴───────────────────────┘
//! ```
//!
//! No editing affordances: rows don't open the inspector (it isn't drawn in
//! this space at all) and the current `Selection` is left untouched. `Space`
//! is owned by the perform bar (`performbar::show`'s own key check), so this
//! module never reads it — a second reader would fire the cue twice in one
//! frame. `1`–`9` are owned by `shell::show`'s digit-key handler, which runs
//! unconditionally of workspace, so they keep working here unchanged.

use egui::{Align, Color32, Layout, Rect, RichText, Sense, Ui, Vec2};

use crate::project::schema::{Cue, Project};
use crate::ui::cues::{CueState, cue_state};
use crate::ui::{UiAction, UiState};
use crate::windows::control_panel::ControlPanelInputs;
use crate::windows::theme;

/// One cue row's height (spec: "rows are large (≈ 48 pt)").
const ROW_H: f32 = 56.0;
/// Gap between cue-row cards (spec: "8 pt gaps").
const ROW_GAP: f32 = theme::SP_2;
/// Live-output thumbnail height in the right column.
const THUMB_H: f32 = 140.0;

// ---------------------------------------------------------------------------
// Pure helpers (unit tested below)
// ---------------------------------------------------------------------------

/// One cue row's display model — everything [`cue_row`] needs to paint,
/// computed once so it's testable without egui.
#[derive(Debug, Clone, PartialEq)]
pub struct RowModel {
    pub index: usize,
    pub name: String,
    pub state: CueState,
    /// `"in 2.0 · hold ∞ · out 1.0"` — same format as the browser's Cues
    /// section (`ui::browser::cues`), so the two surfaces never disagree
    /// about how a cue's timing reads.
    pub timing: String,
}

/// Derive every row's display model from the cue list plus the next/live
/// pointers. Pure so the row layout can be verified without an egui context.
pub fn perform_rows(cues: &[Cue], next: Option<usize>, live: Option<usize>) -> Vec<RowModel> {
    cues.iter()
        .enumerate()
        .map(|(i, cue)| RowModel {
            index: i,
            name: cue.name.clone(),
            state: cue_state(i, next, live),
            timing: timing_line(cue),
        })
        .collect()
}

fn timing_line(cue: &Cue) -> String {
    let hold_str = match cue.hold_time_s {
        Some(h) => format!("{h:.1}"),
        None => "\u{221E}".to_string(),
    };
    format!(
        "in {:.1} \u{00B7} hold {} \u{00B7} out {:.1}",
        cue.in_time_s, hold_str, cue.out_time_s
    )
}

/// Which cue row the list should scroll to keep visible: LIVE takes
/// priority (it's what's actually on the projector), falling back to NEXT,
/// falling back to nothing (an idle cuelist doesn't need to move).
pub fn autoscroll_target(next: Option<usize>, live: Option<usize>) -> Option<usize> {
    live.or(next)
}

/// The workspace `EditingTransition::{Enter,Exit}GoLive` should land on
/// once the fullscreen transition itself has succeeded (`app.rs`). Entering
/// GoLive always lands on Perform; leaving it always lands on Build — a
/// pure mapping so the app.rs hunk that calls it is a one-liner and the
/// mapping itself is unit-tested here rather than only exercised by a
/// driven capture.
pub fn workspace_after_golive(entered: bool) -> crate::ui::Workspace {
    if entered {
        crate::ui::Workspace::Perform
    } else {
        crate::ui::Workspace::Build
    }
}

/// Total DMX channels patched into universe `universe_id` by enabled
/// fixtures, per the universe's colour order and pixel count. Pure so the
/// "312 ch" read-out is testable without a `Project`.
fn universe_channel_usage(rig: &crate::rig::schema::Rig, universe_id: u16) -> u16 {
    rig.fixtures
        .iter()
        .filter(|f| f.enabled && f.patch.universe == universe_id)
        .map(|f| f.patch.channel_span(f.pixel_count()))
        .fold(0u16, |acc, ch| acc.saturating_add(ch))
}

/// `(name, "WxH")` for the primary output, mirroring the top bar's
/// `output_group` (`ui::topbar`) lookup: monitor name from
/// `ControlPanelInputs::monitor_names` via the output's `fallback_index`,
/// resolution from `ControlPanelInputs::output_size`.
fn primary_output_label(project: &Project, inputs: &ControlPanelInputs) -> (String, String) {
    let name = project
        .output_targets
        .first()
        .and_then(|t| inputs.monitor_names.get(t.fallback_index).cloned())
        .unwrap_or_else(|| "Output".to_string());
    let res = if inputs.output_size != (0, 0) {
        format!("{}\u{00D7}{}", inputs.output_size.0, inputs.output_size.1)
    } else {
        "\u{2014}".to_string()
    };
    (name, res)
}

fn quantize_label(bars: Option<u8>) -> String {
    match bars {
        Some(n) => format!("quantize {n}"),
        None => "quantize off".to_string(),
    }
}

// ---------------------------------------------------------------------------
// Rendering
// ---------------------------------------------------------------------------

/// Render the Perform space. Returns the single `UiAction` to dispatch this
/// frame, if a row or the inline GO button was activated.
pub fn show(
    ui: &mut Ui,
    project: &Project,
    ui_state: &UiState,
    inputs: &ControlPanelInputs,
) -> Option<UiAction> {
    let mut action = None;

    if inputs.output_state_snapshot.blackout {
        blackout_banner(ui);
    }

    egui::Frame::new()
        .inner_margin(egui::Margin::symmetric(
            theme::SP_4 as i8,
            theme::SP_3 as i8,
        ))
        .show(ui, |ui| {
            let total_w = ui.available_width();
            // Right column is capped so the cue list keeps its spec-mandated
            // >= 60% share even on a narrow control window.
            let right_w = (total_w * 0.28).clamp(220.0, 320.0);
            let left_w = (total_w - right_w - theme::SP_4).max(0.0);
            let avail_h = ui.available_height();

            ui.horizontal(|ui| {
                ui.allocate_ui_with_layout(
                    Vec2::new(left_w, avail_h),
                    Layout::top_down(Align::LEFT),
                    |ui| {
                        if let Some(a) = show_cue_list(ui, project, ui_state, inputs) {
                            action = Some(a);
                        }
                    },
                );
                ui.add_space(theme::SP_4);
                ui.allocate_ui_with_layout(
                    Vec2::new(right_w, avail_h),
                    Layout::top_down(Align::LEFT),
                    |ui| {
                        show_output_feed(ui, project, inputs);
                    },
                );
            });
        });

    action
}

/// Full-width red banner while blackout is active — spec: "impossible to
/// miss". The perform bar's own Blackout button already pulses (T1.5); this
/// is the space-level restatement so the operator can tell the projector is
/// dark without looking at the bar at all.
fn blackout_banner(ui: &mut Ui) {
    let full_w = ui.available_width();
    egui::Frame::new()
        .fill(theme::DESTRUCTIVE)
        .inner_margin(egui::Margin::symmetric(
            theme::SP_3 as i8,
            theme::SP_2 as i8,
        ))
        .show(ui, |ui| {
            ui.set_min_width(full_w);
            ui.with_layout(Layout::top_down(Align::Center), |ui| {
                ui.label(
                    RichText::new("\u{25A0} BLACKOUT")
                        .strong()
                        .size(18.0)
                        .color(theme::BG_DEEP),
                );
            });
        });
}

fn show_cue_list(
    ui: &mut Ui,
    project: &Project,
    ui_state: &UiState,
    inputs: &ControlPanelInputs,
) -> Option<UiAction> {
    let mut action = None;
    let live_cue = inputs.transport.as_ref().and_then(|t| t.current_cue);

    if project.cues.is_empty() {
        crate::ui::browser::empty_state(ui, "No cues yet \u{2014} go to Build and Save cue.");
        return None;
    }

    let rows = perform_rows(&project.cues, ui_state.next_cue, live_cue);
    let target = autoscroll_target(ui_state.next_cue, live_cue);

    egui::ScrollArea::vertical()
        .id_salt("perform_cue_list")
        .auto_shrink([false, false])
        .show(ui, |ui| {
            for row in &rows {
                let resp = cue_row(ui, row, &mut action);
                if Some(row.index) == target {
                    resp.scroll_to_me(Some(Align::Center));
                }
                ui.add_space(ROW_GAP);
            }
        });

    action
}

/// One cue row: a `BG_PANEL` card, a coloured state bar on the left, and
/// either nothing (idle), an inline GO (next) or a LIVE marker (live) on the
/// right. Click the name/timing area to arm as next; double-click to fire
/// immediately — same gestures as the browser's Cues section
/// (`ui::browser::cues`), so Build and Perform never disagree about what a
/// click on a cue does.
fn cue_row(ui: &mut Ui, row: &RowModel, action: &mut Option<UiAction>) -> egui::Response {
    // Allocate the whole row's rect up front and paint everything against
    // *that* known rect, rather than nesting `ui.horizontal` +
    // `available_height()` — a horizontal layout doesn't know its own
    // height until it's finished laying out, so text anchored to
    // `available_height()` inside one collapsed onto a single line instead
    // of stacking name-over-timing. `ui.put` (used below for the GO button)
    // doesn't have that problem: it places a widget at an explicit rect
    // inside the current `Ui`, independent of any layout cursor.
    let width = ui.available_width();
    let (rect, row_resp) = ui.allocate_exact_size(Vec2::new(width, ROW_H), Sense::hover());
    let painter = ui.painter_at(rect);

    let bg = match row.state {
        CueState::Live => theme::BG_RAISED,
        _ => theme::BG_PANEL,
    };
    painter.rect_filled(rect, egui::CornerRadius::same(6), bg);

    if let Some(color) = match row.state {
        CueState::Live => Some(theme::LIVE),
        CueState::Next => Some(theme::ACCENT),
        CueState::Idle => None,
    } {
        let bar_rect = Rect::from_min_size(rect.min, Vec2::new(3.0, rect.height()));
        painter.rect_filled(bar_rect, 0.0, color);
    }

    // Right-hand affordance width: a GO button needs more room than a bare
    // "LIVE" label, which needs more than nothing.
    let right_w: f32 = match row.state {
        CueState::Next => 108.0,
        CueState::Live => 84.0,
        CueState::Idle => 0.0,
    };
    let text_left = rect.left() + 16.0;
    let text_right = (rect.right() - 16.0 - right_w).max(text_left + 40.0);
    let text_rect = Rect::from_min_max(
        egui::pos2(text_left, rect.top()),
        egui::pos2(text_right, rect.bottom()),
    );

    painter.text(
        egui::pos2(text_rect.left(), rect.top() + rect.height() * 0.34),
        egui::Align2::LEFT_CENTER,
        format!("{}  {}", row.index + 1, row.name),
        egui::FontId::proportional(17.0),
        theme::TEXT_PRIMARY,
    );
    painter.text(
        egui::pos2(text_rect.left(), rect.bottom() - 12.0),
        egui::Align2::LEFT_CENTER,
        &row.timing,
        egui::FontId::proportional(11.0),
        theme::TEXT_TERTIARY,
    );

    match row.state {
        CueState::Live => {
            painter.text(
                egui::pos2(rect.right() - 16.0, rect.center().y),
                egui::Align2::RIGHT_CENTER,
                "\u{25B6} LIVE",
                egui::FontId::proportional(13.0),
                theme::LIVE,
            );
        }
        CueState::Next => {
            let go_rect = Rect::from_min_size(
                egui::pos2(rect.right() - right_w, rect.center().y - 16.0),
                Vec2::new(right_w - 16.0, 32.0),
            );
            let go = ui.put(
                go_rect,
                egui::Button::new(RichText::new("GO").strong().color(theme::ACCENT))
                    .stroke(egui::Stroke::new(2.0, theme::ACCENT)),
            );
            if go.clicked() {
                *action = Some(UiAction::FireNextCue);
            }
        }
        CueState::Idle => {}
    }

    // A separate interact over just the name/timing area (not the whole
    // row) so a click on the GO button never also arms-as-next in the same
    // frame — the two regions don't overlap.
    let text_resp = ui.interact(
        text_rect,
        ui.id().with(("perform_cue_row", row.index)),
        Sense::click(),
    );
    if text_resp.double_clicked() {
        *action = Some(UiAction::EmitCommand(
            crate::controls::Command::SceneRecall(row.index),
        ));
    } else if text_resp.clicked() {
        *action = Some(UiAction::SetNextCue(Some(row.index)));
    }

    row_resp
}

/// Right column: output feed thumbnail, output identity, Art-Net summary,
/// BPM + quantize.
fn show_output_feed(ui: &mut Ui, project: &Project, inputs: &ControlPanelInputs) {
    ui.label(
        RichText::new("Output feed")
            .strong()
            .color(theme::TEXT_SECONDARY),
    );
    ui.add_space(theme::SP_2);

    let (name, resolution) = primary_output_label(project, inputs);
    show_output_thumbnail(ui, inputs, &name);

    ui.add_space(theme::SP_2);
    ui.label(RichText::new(format!("{name} \u{00B7} {resolution}")).color(theme::TEXT_PRIMARY));

    ui.add_space(theme::SP_3);
    show_artnet_summary(ui, project, inputs);

    ui.add_space(theme::SP_3);
    ui.label(
        RichText::new(format!(
            "\u{2669} {:.0} \u{00B7} {}",
            inputs.bpm_telemetry.current_bpm,
            quantize_label(project.quantize_bars)
        ))
        .color(theme::TEXT_SECONDARY),
    );
}

/// The live output thumbnail: the same readback texture the old toolbar
/// showed (`ControlPanelInputs::scene_texture`), sized by
/// `topbar::thumbnail_size`. No texture yet (still connecting) draws a
/// placeholder frame naming the output instead of doing any extra GPU work.
fn show_output_thumbnail(ui: &mut Ui, inputs: &ControlPanelInputs, output_name: &str) {
    let avail_w = ui.available_width();
    let (w, h) = crate::ui::topbar::thumbnail_size(inputs.output_size, THUMB_H);
    let (w, h) = if w > avail_w {
        (avail_w, (avail_w * h / w).max(1.0))
    } else {
        (w, h)
    };
    let (rect, _) = ui.allocate_exact_size(Vec2::new(w, h), Sense::hover());

    match inputs.scene_texture {
        Some(tex) => {
            ui.painter().image(
                tex,
                rect,
                Rect::from_min_max(egui::pos2(0.0, 0.0), egui::pos2(1.0, 1.0)),
                Color32::WHITE,
            );
        }
        None => {
            ui.painter()
                .rect_filled(rect, egui::CornerRadius::same(4), theme::BG_DEEP);
            ui.painter().text(
                rect.center(),
                egui::Align2::CENTER_CENTER,
                output_name,
                egui::FontId::proportional(13.0),
                theme::TEXT_TERTIARY,
            );
        }
    }
}

fn show_artnet_summary(ui: &mut Ui, project: &Project, inputs: &ControlPanelInputs) {
    let active: Vec<_> = project
        .rig
        .universes
        .iter()
        .filter(|u| u.artnet_dest.is_some())
        .collect();

    if active.is_empty() {
        ui.label(
            RichText::new("No Art-Net universes patched")
                .small()
                .color(theme::TEXT_TERTIARY),
        );
        return;
    }

    for uni in active {
        let channels = universe_channel_usage(&project.rig, uni.id);
        let label = if uni.label.is_empty() {
            format!("Art-Net \u{00B7} U{} {channels} ch", uni.id)
        } else {
            format!("Art-Net \u{00B7} {} {channels} ch", uni.label)
        };
        ui.horizontal(|ui| {
            ui.label(RichText::new(label).color(theme::TEXT_SECONDARY));
            #[cfg(feature = "lighting")]
            {
                let dot_color = if inputs.dmx_active {
                    theme::LIVE
                } else {
                    theme::TEXT_TERTIARY
                };
                let (dot_rect, _) = ui.allocate_exact_size(egui::vec2(8.0, 8.0), Sense::hover());
                ui.painter()
                    .circle_filled(dot_rect.center(), 3.0, dot_color);
            }
            #[cfg(not(feature = "lighting"))]
            let _ = inputs;
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn cue(name: &str, in_s: f32, hold_s: Option<f32>, out_s: f32) -> Cue {
        let mut c = Cue::new(name, serde_json::Value::Null, None);
        c.in_time_s = in_s;
        c.hold_time_s = hold_s;
        c.out_time_s = out_s;
        c
    }

    // ── perform_rows ─────────────────────────────────────────────────────

    #[test]
    fn perform_rows_carries_index_name_and_state() {
        let cues = vec![
            cue("Intro", 2.0, None, 1.0),
            cue("Verse", 1.0, Some(4.0), 1.0),
            cue("Chorus", 0.5, Some(8.0), 0.5),
        ];
        let rows = perform_rows(&cues, Some(2), Some(1));
        assert_eq!(rows.len(), 3);

        assert_eq!(rows[0].index, 0);
        assert_eq!(rows[0].name, "Intro");
        assert_eq!(rows[0].state, CueState::Idle);
        assert_eq!(
            rows[0].timing,
            "in 2.0 \u{00B7} hold \u{221E} \u{00B7} out 1.0"
        );

        assert_eq!(rows[1].state, CueState::Live);
        assert_eq!(rows[1].timing, "in 1.0 \u{00B7} hold 4.0 \u{00B7} out 1.0");

        assert_eq!(rows[2].state, CueState::Next);
    }

    #[test]
    fn perform_rows_empty_list() {
        assert!(perform_rows(&[], None, None).is_empty());
    }

    #[test]
    fn perform_rows_live_wins_over_next_on_the_same_cue() {
        let cues = vec![cue("Only", 1.0, None, 1.0)];
        let rows = perform_rows(&cues, Some(0), Some(0));
        assert_eq!(rows[0].state, CueState::Live);
    }

    // ── autoscroll_target ────────────────────────────────────────────────

    #[test]
    fn autoscroll_prefers_live_over_next() {
        assert_eq!(autoscroll_target(Some(3), Some(1)), Some(1));
    }

    #[test]
    fn autoscroll_falls_back_to_next_without_live() {
        assert_eq!(autoscroll_target(Some(3), None), Some(3));
    }

    #[test]
    fn autoscroll_none_when_idle() {
        assert_eq!(autoscroll_target(None, None), None);
    }

    // ── workspace_after_golive ───────────────────────────────────────────

    #[test]
    fn workspace_after_golive_entering_is_perform() {
        assert_eq!(workspace_after_golive(true), crate::ui::Workspace::Perform);
    }

    #[test]
    fn workspace_after_golive_exiting_is_build() {
        assert_eq!(workspace_after_golive(false), crate::ui::Workspace::Build);
    }

    // ── universe_channel_usage ───────────────────────────────────────────

    fn fixture(
        universe: u16,
        pixel_count: u16,
        order: crate::rig::schema::ColorOrder,
        enabled: bool,
    ) -> crate::rig::schema::RigFixture {
        use crate::rig::schema::{FixtureKind, Patch, RigFixture, RigFixtureId};
        RigFixture {
            id: RigFixtureId(1),
            name: String::new(),
            kind: FixtureKind::Strip {
                count: pixel_count,
                reverse: false,
            },
            patch: Patch {
                universe,
                start_channel: 1,
                color_order: order,
                transfer: crate::rig::schema::Transfer::default(),
            },
            placement: Default::default(),
            content: Default::default(),
            enabled,
        }
    }

    #[test]
    fn universe_channel_usage_sums_enabled_fixtures_on_that_universe() {
        use crate::rig::schema::{ColorOrder, Rig};
        let rig = Rig {
            universes: vec![],
            fixtures: vec![
                fixture(1, 100, ColorOrder::Grb, true), // 300 ch
                fixture(1, 3, ColorOrder::Rgbw, true),  // 12 ch
                fixture(2, 50, ColorOrder::Grb, true),  // different universe
                fixture(1, 20, ColorOrder::Grb, false), // disabled
            ],
        };
        assert_eq!(universe_channel_usage(&rig, 1), 312);
        assert_eq!(universe_channel_usage(&rig, 2), 150);
        assert_eq!(universe_channel_usage(&rig, 3), 0);
    }

    // ── quantize_label ───────────────────────────────────────────────────

    #[test]
    fn quantize_label_formats() {
        assert_eq!(quantize_label(None), "quantize off");
        assert_eq!(quantize_label(Some(1)), "quantize 1");
        assert_eq!(quantize_label(Some(4)), "quantize 4");
    }
}
