//! 007-T1.5 — the Perform bar: replaces `windows/show_day_strip.rs`.
//!
//! Spec `007-ui-overhaul.md` §3.2: "Blackout red, 1.5× height, leftmost;
//! Freeze / Test; cue transport ◀ GO ▶ with `Space`; meters right. `Outlines`
//! moves to the View menu." §7 keys: `Space` GO, `B` Blackout, `F` Freeze,
//! `T` test pattern. §8 colour rules: red = destructive + Blackout, green =
//! live.
//!
//! 006 §B7 flagged the predecessor strip: four *identical* 90×36 buttons put
//! `Outlines` (a debug overlay toggle) at the same visual weight, 90 px from
//! Blackout — the one control that must never be mis-hit. This bar fixes
//! that by (a) giving Blackout a distinct size and colour and (b) moving
//! Outlines off the bar entirely, onto a native View-menu item
//! (`src/macos/menu.rs`).
//!
//! Layout — three fixed-width regions summing to the available width, so
//! nothing overlaps and nothing needs manual cursor math:
//!
//! ```text
//! [■ BLACKOUT  B]  [Freeze F] [Test T]      [◀] [ GO  Space ] [▶]  next: "Chorus"      60 fps · ● DMX 2/3 · ♪ ▂▃▅▃
//! └────────────── left (natural) ──────────┘└────────── centre ──────────┘└──────────── right (meters) ───────────┘
//! ```

use egui::{Color32, Layout, RichText, Stroke, Ui, Vec2};

use crate::controls::Command;
use crate::project::schema::{Cue, Project};
use crate::ui::{UiAction, UiState, primitives};
use crate::windows::control_panel::ControlPanelInputs;
use crate::windows::theme;

/// Bar height in points (spec §3.2: "44 pt tall").
pub const BAR_HEIGHT: f32 = 44.0;

/// Blackout button height — 1.5× its neighbours (spec §3.2 / T1.5).
const BLACKOUT_H: f32 = 36.0;
/// Freeze / Test button height.
const NEIGHBOUR_H: f32 = 24.0;

/// Snapshot of output state the bar reads without borrowing `EditingState`
/// directly. Moved here from the deleted `windows::show_day_strip`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct OutputStateSnapshot {
    pub blackout: bool,
    pub freeze: bool,
    /// `true` when any test pattern other than `None` is active.
    pub test_pattern_active: bool,
    pub overlay_on: bool,
}

// ---------------------------------------------------------------------------
// Pure helpers (unit tested below)
// ---------------------------------------------------------------------------

/// FPS meter colour: `LIVE` at a healthy frame rate, `WARNING` when the show
/// is struggling, neutral in between. Thresholds per T1.5: `>= 55` live,
/// `< 30` warning.
pub fn fps_color(fps: f32) -> Color32 {
    if fps >= 55.0 {
        theme::LIVE
    } else if fps < 30.0 {
        theme::WARNING
    } else {
        theme::TEXT_TERTIARY
    }
}

/// Label for the "next:" field — the name of the cue GO will actually
/// fire, in quotes, or a dashed empty state.
///
/// 007-T4.5h: resolves through [`crate::ui::cues::go_target`] rather than
/// reading `next` raw, so the bar says what GO does. It used to print
/// "— no cues" whenever nothing was armed *even with a full cue list*,
/// which was both wrong and, since GO really did nothing then, an accurate
/// description of a bug.
pub fn next_cue_label(next: Option<usize>, current: Option<usize>, cues: &[Cue]) -> String {
    match crate::ui::cues::go_target(next, current, cues.len()).and_then(|i| cues.get(i)) {
        Some(cue) => format!("\"{}\"", cue.name),
        None if cues.is_empty() => "\u{2014} no cues".to_string(),
        // Cues exist but the list has run out — say so rather than
        // claiming there are none.
        None => "\u{2014} end of list".to_string(),
    }
}

/// What `◀` / `▶` should set `next_cue` to, given the currently-armed index
/// and the cue count. No wrap: both ends clamp in place rather than jumping
/// to the opposite end of the list. `len == 0` disables both (`None, None`);
/// an unset `next` is treated as sitting just before the first cue, so `▶`
/// arms cue 0 and `◀` stays unset.
pub fn prev_next(next: Option<usize>, len: usize) -> (Option<usize>, Option<usize>) {
    if len == 0 {
        return (None, None);
    }
    match next {
        None => (None, Some(0)),
        Some(i) => {
            let i = i.min(len - 1);
            (Some(i.saturating_sub(1)), Some((i + 1).min(len - 1)))
        }
    }
}

/// Alpha (0..1) for the Blackout button's 1 Hz pulse while blackout is
/// active, given seconds elapsed (`ui.input(|i| i.time)`). A live blackout
/// must be unmistakable (spec T1.5) — this keeps the button visibly
/// breathing rather than sitting in a static "maybe I hit it, maybe I
/// didn't" state.
pub fn blackout_pulse_alpha(t: f32) -> f32 {
    0.5 + 0.5 * (t * std::f32::consts::TAU).sin()
}

/// Collapse the 8-band snapshot into 4 magnitudes (adjacent pairs averaged),
/// each clamped to 0..1. Feeds the painted mini-bar meter — spec: "4 bars
/// from the audio bands snapshot".
///
/// Painted, not text: the block-element glyphs (`▁▂▃…`) have no glyph in
/// egui's bundled fonts and render as tofu boxes (caught in this task's own
/// driven capture — same class of bug `topbar.rs`'s `file_group` dirty dot
/// hit with `●`).
#[cfg(feature = "audio")]
fn collapse_bands_to_4(bands: &[f32; crate::modulators::audio::NUM_BANDS]) -> [f32; 4] {
    std::array::from_fn(|i| ((bands[i * 2] + bands[i * 2 + 1]) * 0.5).clamp(0.0, 1.0))
}

// ---------------------------------------------------------------------------
// Rendering
// ---------------------------------------------------------------------------

/// Render the Perform bar. Returns the single `UiAction` to dispatch this
/// frame, if any control was activated (mouse or the `Space` GO key).
pub fn show(
    ui: &mut Ui,
    project: &Project,
    ui_state: &UiState,
    inputs: &ControlPanelInputs,
) -> Option<UiAction> {
    let snap = &inputs.output_state_snapshot;
    // 007-T1.10 — `Space` no longer read here: `ui::keymap::dispatch_egui`
    // resolves and consumes it once, at the top of `shell::show`, before
    // this bar (or anything else) renders — see that module's doc comment
    // for why order matters (the focused-button fake-click bug).
    let mut action: Option<UiAction> = None;

    egui::Frame::new()
        .fill(theme::BG_PANEL)
        .inner_margin(egui::Margin::symmetric(
            theme::SP_3 as i8,
            theme::SP_2 as i8,
        ))
        .show(ui, |ui| {
            // Top border — a single hairline, not a full box (spec: "top
            // border" only; a full stroke would double up against the cue
            // strip panel directly above it).
            let top = ui.max_rect().top();
            let (left, right) = (ui.max_rect().left(), ui.max_rect().right());
            ui.painter()
                .hline(left..=right, top, Stroke::new(1.0, theme::BORDER));

            ui.set_min_height(BAR_HEIGHT - theme::SP_2 * 2.0);

            let total_w = ui.available_width();
            let meter_w = (total_w * 0.32).clamp(180.0, 340.0);
            let center_w = (total_w * 0.34).clamp(220.0, 420.0);
            let left_w = (total_w - meter_w - center_w).max(160.0);

            ui.horizontal(|ui| {
                ui.allocate_ui_with_layout(
                    Vec2::new(left_w, BAR_HEIGHT),
                    Layout::left_to_right(egui::Align::Center),
                    |ui| {
                        if let Some(cmd) = show_transport_cluster(ui, snap, project, inputs) {
                            action = Some(UiAction::EmitCommand(cmd));
                        }
                    },
                );

                ui.allocate_ui_with_layout(
                    Vec2::new(center_w, BAR_HEIGHT),
                    Layout::top_down(egui::Align::Center),
                    |ui| {
                        ui.horizontal(|ui| {
                            if let Some(a) = show_cue_transport(
                                ui,
                                project,
                                ui_state,
                                inputs.transport.as_ref().and_then(|t| t.current_cue),
                            ) {
                                action = Some(a);
                            }
                        });
                    },
                );

                ui.allocate_ui_with_layout(
                    Vec2::new(meter_w, BAR_HEIGHT),
                    Layout::right_to_left(egui::Align::Center),
                    |ui| {
                        // A single nested left-to-right child so the meters
                        // read fps → dmx → audio while the whole block hugs
                        // the bar's right edge.
                        ui.horizontal(|ui| {
                            show_meters(ui, project, inputs);
                        });
                    },
                );
            });
        });

    action
}

/// Blackout / Freeze / Test — the left cluster. Returns the `Command` to
/// dispatch if a button was clicked.
fn show_transport_cluster(
    ui: &mut Ui,
    snap: &OutputStateSnapshot,
    project: &Project,
    inputs: &ControlPanelInputs,
) -> Option<Command> {
    let mut out = None;

    // ── Blackout ─────────────────────────────────────────────────────
    // 006 §B7: this must never read as "the same button" as its neighbours.
    // Distinct height (1.5x), distinct colour (DESTRUCTIVE, not the neutral
    // text-only highlight the old strip used), and — while active — an
    // inverted, pulsing fill so a live blackout can never be missed.
    {
        let pulse = blackout_pulse_alpha(ui.input(|i| i.time) as f32);
        let (fill, text_color, stroke) = if snap.blackout {
            (
                theme::BG_DEEP,
                theme::DESTRUCTIVE.linear_multiply(0.55 + 0.45 * pulse),
                Stroke::new(2.0, theme::DESTRUCTIVE.linear_multiply(0.55 + 0.45 * pulse)),
            )
        } else {
            (theme::DESTRUCTIVE, theme::BG_DEEP, Stroke::NONE)
        };

        let resp = ui
            .add(
                egui::Button::new(
                    RichText::new("\u{25A0} BLACKOUT")
                        .strong()
                        .color(text_color),
                )
                .fill(fill)
                .stroke(stroke)
                .min_size(Vec2::new(130.0, BLACKOUT_H)),
            )
            .on_hover_text("Keyboard: B \u{2014} kills all output instantly");
        primitives::kbd(ui, "B");
        if resp.clicked() {
            resp.surrender_focus(); // 007-T1.10 — see `ui::keymap`'s module doc
            out = Some(Command::Blackout);
        }
    }

    ui.add_space(theme::SP_3);

    // ── Freeze ───────────────────────────────────────────────────────
    // Normal weight; active state is a WARNING outline only (006 §B7: same
    // weight as Blackout is exactly the mistake to avoid, so "active" here
    // must read as clearly less severe).
    {
        let stroke = if snap.freeze {
            Stroke::new(2.0, theme::WARNING)
        } else {
            Stroke::NONE
        };
        let resp = ui
            .add(
                egui::Button::new("Freeze")
                    .stroke(stroke)
                    .min_size(Vec2::new(72.0, NEIGHBOUR_H)),
            )
            .on_hover_text("Keyboard: F");
        primitives::kbd(ui, "F");
        if resp.clicked() {
            resp.surrender_focus();
            out = Some(Command::Freeze);
        }
    }

    ui.add_space(theme::SP_2);

    // ── Test pattern ─────────────────────────────────────────────────
    // 007-T4.3: was `theme::ACCENT` on activation — accent means selection
    // and focus only (spec §8). An active toggle that isn't a selection
    // reads the same as Freeze's own active state: a WARNING outline.
    {
        let stroke = if snap.test_pattern_active {
            Stroke::new(2.0, theme::WARNING)
        } else {
            Stroke::NONE
        };
        let resp = ui
            .add(
                egui::Button::new("Test")
                    .stroke(stroke)
                    .min_size(Vec2::new(60.0, NEIGHBOUR_H)),
            )
            .on_hover_text("Keyboard: T");
        primitives::kbd(ui, "T");
        if resp.clicked() {
            resp.surrender_focus();
            out = Some(Command::CycleTestPattern);
        }

        // 007-T3.3 — output picker. Spec §6's "per-output test pattern from
        // the Perform bar" with a documented gap: `OutputState::test_pattern`
        // (`src/windows/output.rs`) is one *global* value, and `app.rs`'s
        // per-frame render loop applies it identically to every entry in
        // `state.outputs` (the `state.output_state.test_pattern !=
        // TestPattern::None` branch loops over all outputs with the same
        // `pattern`) — there is no per-output override in the render state
        // today. Wiring a true per-output pattern means threading an output
        // index through `Command::CycleTestPattern`, `OutputState` and that
        // render loop; deliberately out of scope here since `app.rs` is
        // being edited concurrently by other in-flight 007 tasks. This menu
        // is the honest UI half: every entry cycles the same global
        // pattern, and says so.
        let output_names: Vec<String> = project
            .output_targets
            .iter()
            .enumerate()
            .map(|(i, _)| {
                inputs
                    .monitor_names
                    .get(i)
                    .cloned()
                    .unwrap_or_else(|| format!("Output {i}"))
            })
            .collect();
        // 007-T4.3: the per-output entries used to all fire the same
        // `Command::CycleTestPattern` regardless of which one was clicked —
        // a clickable non-op that contradicted its own disclaimer label
        // ("BenQ only" did not, in fact, target only BenQ). Fewer dead
        // controls: one honest action, plus a disabled hint naming what's
        // not there yet, not a menu of buttons that lie about scope.
        ui.menu_button(RichText::new("\u{02C7}").small(), |ui| {
            ui.label(
                RichText::new("Pattern applies to all outputs")
                    .small()
                    .italics()
                    .color(theme::TEXT_TERTIARY),
            );
            if !output_names.is_empty() {
                ui.label(
                    RichText::new(format!("({})", output_names.join(", ")))
                        .small()
                        .color(theme::TEXT_TERTIARY),
                );
            }
            if ui.button("Cycle test pattern").clicked() {
                out = Some(Command::CycleTestPattern);
                ui.close();
            }
        })
        .response
        .on_hover_text("Today: one test pattern for every output");
    }

    out
}

/// `◀ GO ▶` plus the "next:" label. Returns the `UiAction` to dispatch.
fn show_cue_transport(
    ui: &mut Ui,
    project: &Project,
    ui_state: &UiState,
    // 007-T4.5h — the live cue, so the "next:" label can resolve the same
    // fallback `fire_next_cue` uses (`ui::cues::go_target`).
    live_cue: Option<usize>,
) -> Option<UiAction> {
    let cues = &project.cues;
    let has_cues = !cues.is_empty();
    let (prev_idx, next_idx) = prev_next(ui_state.next_cue, cues.len());
    let mut action = None;

    let prev_resp = ui.add_enabled(has_cues, egui::Button::new("\u{25C0}"));
    if prev_resp.clicked() {
        prev_resp.surrender_focus(); // 007-T1.10 — see `ui::keymap`'s module doc
        action = Some(UiAction::SetNextCue(prev_idx));
    }

    let go = ui.add_enabled(
        has_cues,
        egui::Button::new(RichText::new("GO").strong().color(theme::ACCENT))
            .stroke(Stroke::new(2.0, theme::ACCENT))
            .min_size(Vec2::new(84.0, 32.0)),
    );
    let go = if has_cues {
        go.on_hover_text("Fire the next cue")
    } else {
        go.on_disabled_hover_text("No cues in this show yet")
    };
    if go.clicked() {
        // GO is the button most likely to still hold focus when `Space` is
        // pressed again a moment later (it's the biggest target on the
        // bar) — surrendering focus here is what keeps a second `Space`
        // firing the *next* cue instead of re-clicking GO synthetically.
        go.surrender_focus();
        action = Some(UiAction::FireNextCue);
    }
    primitives::kbd(ui, "Space");

    let next_resp = ui.add_enabled(has_cues, egui::Button::new("\u{25B6}"));
    if next_resp.clicked() {
        next_resp.surrender_focus();
        action = Some(UiAction::SetNextCue(next_idx));
    }

    ui.add_space(theme::SP_2);
    ui.label(
        RichText::new(format!(
            "next: {}",
            next_cue_label(ui_state.next_cue, live_cue, cues)
        ))
        .color(theme::TEXT_SECONDARY),
    );

    action
}

/// fps · dropped uploads · DMX · audio bands — right-aligned, fixed-width.
fn show_meters(ui: &mut Ui, project: &Project, inputs: &ControlPanelInputs) {
    #[cfg(not(feature = "lighting"))]
    let _ = project;
    let fps = {
        let dt = ui.ctx().input(|i| i.stable_dt);
        if dt > 0.0 { 1.0 / dt } else { 0.0 }
    };
    ui.label(
        RichText::new(format!("{:>3} fps", fps.round() as i64))
            .monospace()
            .small()
            .color(fps_color(fps)),
    );

    if inputs.texture_upload_dropped > 0 {
        ui.add_space(theme::SP_2);
        ui.label(
            RichText::new(format!(
                "\u{26A0} {} dropped",
                inputs.texture_upload_dropped
            ))
            .small()
            .color(theme::WARNING),
        );
    }

    // 007-T2.7 — `DMX n/m ●`: n universes active (sent within
    // `rig::runtime::ACTIVITY_WINDOW`) of m configured, using the same
    // `crate::rig::net::dmx_counts` the Show ▸ Art-Net table's activity
    // dots are built from, so the two never disagree. `dmx_packet_rate`
    // stays a single global pkt/s figure (item 3: it sums the rig's
    // per-destination senders *and* any legacy Phase-5 fixture-group
    // traffic — that combined total isn't split per-universe, so it is
    // surfaced in the hover rather than pretended away).
    #[cfg(feature = "lighting")]
    {
        ui.add_space(theme::SP_2);
        let now = std::time::Instant::now();
        let (active, configured) =
            crate::rig::net::dmx_counts(&inputs.dmx_universe_activity, &project.rig.universes, now);
        let dot_color = if active > 0 {
            theme::LIVE
        } else {
            theme::TEXT_TERTIARY
        };
        // Painter-drawn, not a `●` glyph — see `collapse_bands_to_4`'s doc
        // comment: egui's bundled fonts have no glyph for U+25CF at small
        // sizes (tofu box), same bug `topbar.rs`'s dirty-dot already avoids.
        let (dot_rect, _) = ui.allocate_exact_size(egui::vec2(8.0, 8.0), egui::Sense::hover());
        ui.painter()
            .circle_filled(dot_rect.center(), 3.0, dot_color);
        let mut tooltip = if configured == 0 {
            "No rig universes configured yet \u{2014} Show \u{203A} Art-Net.".to_string()
        } else {
            project
                .rig
                .universes
                .iter()
                .map(|u| {
                    let live = crate::rig::net::activity_state(
                        inputs.dmx_universe_activity.get(&u.id).copied(),
                        now,
                    ) == crate::rig::net::Activity::Live;
                    let label = if u.label.is_empty() {
                        format!("U{}", u.id)
                    } else {
                        format!("U{} \u{00B7} {}", u.id, u.label)
                    };
                    format!(
                        "{} {label}: {} Hz",
                        if live { "\u{25CF}" } else { "\u{25CB}" },
                        u.rate_hz
                    )
                })
                .collect::<Vec<_>>()
                .join("\n")
        };
        tooltip.push_str(&format!(
            "\nOverall send rate: {} pkt/s (rig + any legacy Art-Net fixture groups)",
            inputs.dmx_packet_rate
        ));
        ui.label(
            RichText::new(format!("DMX {active}/{configured}"))
                .monospace()
                .small()
                .color(theme::TEXT_TERTIARY),
        )
        .on_hover_text(tooltip);
    }
    #[cfg(not(feature = "lighting"))]
    {
        ui.add_space(theme::SP_2);
        ui.label(
            RichText::new("DMX \u{2014}")
                .monospace()
                .small()
                .color(theme::TEXT_TERTIARY),
        )
        .on_hover_text("Built without the `lighting` feature \u{2014} Art-Net cannot send.");
    }

    #[cfg(feature = "audio")]
    if crate::modulators::audio::is_audio_active() {
        ui.add_space(theme::SP_2);
        ui.label(
            RichText::new("\u{266A}")
                .small()
                .color(theme::TEXT_TERTIARY),
        );
        let bands = crate::modulators::audio::current_bands_snapshot();
        show_audio_mini_bars(ui, &collapse_bands_to_4(&bands));
    }
}

/// Four fixed-width painted bars, one per `collapse_bands_to_4` magnitude.
/// Same fixed-size-allocation approach as `windows::audio_bands_strip`, just
/// small enough for the meters row.
#[cfg(feature = "audio")]
fn show_audio_mini_bars(ui: &mut Ui, mags: &[f32; 4]) {
    const BAR_W: f32 = 4.0;
    const GAP: f32 = 2.0;
    const H: f32 = 14.0;
    let total_w = mags.len() as f32 * BAR_W + (mags.len() - 1) as f32 * GAP;
    let (rect, _) = ui.allocate_exact_size(egui::vec2(total_w, H), egui::Sense::hover());
    for (i, &mag) in mags.iter().enumerate() {
        let x0 = rect.left() + i as f32 * (BAR_W + GAP);
        let bar_h = (H * mag).max(1.0);
        let bar_rect = egui::Rect::from_min_max(
            egui::pos2(x0, rect.bottom() - bar_h),
            egui::pos2(x0 + BAR_W, rect.bottom()),
        );
        ui.painter()
            .rect_filled(bar_rect, egui::CornerRadius::same(1), theme::ACCENT_DIM);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn cue(name: &str) -> Cue {
        Cue::new(name, serde_json::Value::Null, None)
    }

    #[test]
    fn fps_color_thresholds() {
        assert_eq!(fps_color(60.0), theme::LIVE);
        assert_eq!(fps_color(55.0), theme::LIVE);
        assert_eq!(fps_color(45.0), theme::TEXT_TERTIARY);
        assert_eq!(fps_color(29.9), theme::WARNING);
        assert_eq!(fps_color(0.0), theme::WARNING);
    }

    #[test]
    fn next_cue_label_reports_armed_name() {
        let cues = vec![cue("Intro"), cue("Chorus")];
        assert_eq!(next_cue_label(Some(1), None, &cues), "\"Chorus\"");
        assert_eq!(next_cue_label(Some(0), None, &cues), "\"Intro\"");
    }

    #[test]
    fn next_cue_label_empty_states() {
        let cues: Vec<Cue> = Vec::new();
        assert_eq!(next_cue_label(None, None, &cues), "\u{2014} no cues");
        let some_cues = vec![cue("Intro")];
        // 007-T4.5h — with cues present and nothing armed, the bar now names
        // the cue GO will actually fire (the first one), not "no cues".
        assert_eq!(next_cue_label(None, None, &some_cues), "\"Intro\"");
        // Stale/out-of-range index falls through to the derived answer
        // rather than panicking or claiming the list is empty.
        assert_eq!(next_cue_label(Some(5), None, &some_cues), "\"Intro\"");
        // Ran off the end of the list: say that, don't claim there are none.
        assert_eq!(
            next_cue_label(None, Some(0), &some_cues),
            "\u{2014} end of list"
        );
    }

    #[test]
    fn prev_next_no_cues_disables_both() {
        assert_eq!(prev_next(None, 0), (None, None));
        assert_eq!(prev_next(Some(0), 0), (None, None));
    }

    #[test]
    fn prev_next_unset_arms_first_going_forward() {
        assert_eq!(prev_next(None, 3), (None, Some(0)));
    }

    #[test]
    fn prev_next_clamps_at_both_ends_without_wrapping() {
        // Start of list: prev clamps at 0, never wraps to the last cue.
        assert_eq!(prev_next(Some(0), 3), (Some(0), Some(1)));
        // Middle: both directions move by one.
        assert_eq!(prev_next(Some(1), 3), (Some(0), Some(2)));
        // End of list: next clamps at len-1, never wraps to the first cue.
        assert_eq!(prev_next(Some(2), 3), (Some(1), Some(2)));
    }

    #[test]
    fn prev_next_tolerates_stale_out_of_range_index() {
        // If `next_cue` somehow outlived a cue deletion, don't panic or
        // return an out-of-bounds index.
        let (prev, next) = prev_next(Some(50), 3);
        assert_eq!(prev, Some(1));
        assert_eq!(next, Some(2));
    }

    #[test]
    fn blackout_pulse_alpha_stays_in_unit_range() {
        for i in 0..200 {
            let t = i as f32 * 0.037;
            let a = blackout_pulse_alpha(t);
            assert!((0.0..=1.0).contains(&a), "alpha {a} out of range at t={t}");
        }
    }

    #[test]
    fn blackout_pulse_alpha_is_periodic_at_one_hertz() {
        let a0 = blackout_pulse_alpha(0.0);
        let a1 = blackout_pulse_alpha(1.0);
        assert!((a0 - a1).abs() < 1e-4, "pulse must repeat every 1.0s");
    }

    #[test]
    fn output_state_snapshot_bits() {
        let snap = OutputStateSnapshot {
            blackout: true,
            freeze: false,
            test_pattern_active: true,
            overlay_on: false,
        };
        assert!(snap.blackout);
        assert!(!snap.freeze);
        assert!(snap.test_pattern_active);
        assert!(!snap.overlay_on);
    }

    #[cfg(feature = "audio")]
    #[test]
    fn collapse_bands_to_4_averages_adjacent_pairs() {
        let bands = [0.0, 1.0, 0.5, 0.5, 0.0, 0.0, 1.0, 1.0];
        assert_eq!(collapse_bands_to_4(&bands), [0.5, 0.5, 0.0, 1.0]);
    }

    #[cfg(feature = "audio")]
    #[test]
    fn collapse_bands_to_4_clamps_out_of_range_input() {
        // The FFT provider is expected to hand back 0..1, but this must not
        // panic or produce an out-of-range bar height if it doesn't.
        let bands = [2.0, 2.0, -1.0, -1.0, 0.0, 0.0, 0.0, 0.0];
        let mags = collapse_bands_to_4(&bands);
        for m in mags {
            assert!((0.0..=1.0).contains(&m), "magnitude {m} out of range");
        }
    }
}
