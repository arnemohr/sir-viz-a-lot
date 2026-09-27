//! 007-T1.1 — the workspace **top bar** (spec `007-ui-overhaul.md` §3.2).
//!
//! Replaces `windows/toolbar.rs` (006 §B0/§B1: fourteen controls from seven
//! categories in one un-wrapped `ui.horizontal`, wrapping to two rows at full
//! width and overlapping the output thumbnail). This version is **five fixed
//! groups with separators, in fixed order, that never wrap**:
//!
//! ```text
//! [● name.rmap.json] [⟲][⟳] ┃ [Layer V][Warp W][Mask M][Rig R] ┃
//!     ♩124 [Tap] Q:[Off 1 2 4 8] · Cue n/N ▸ name ┃
//!     [● BenQ 1920×1200] [● Art-Net U1] ┃ [… ▾] [Perform ▶]
//! ```
//!
//! ## Collapse policy
//!
//! Width is measured once, at the top of [`show`], via `ui.available_width()`
//! — no `horizontal_wrapped` anywhere in this file. Two thresholds, checked
//! against that one measurement:
//!
//! * below [`TRANSPORT_COLLAPSE_W`] (1180 pt; +80 for 009-T5.1's clock pause/speed) the transport group (BPM / Tap /
//!   Quantize / Cue) collapses into a single `♩124 ▾` menu button that opens
//!   the same widgets, stacked, in a menu;
//! * below [`OUTPUT_COLLAPSE_W`] (900 pt) the output and Art-Net chips
//!   collapse from `[● BenQ 1920×1200]` to a bare coloured dot (hover for the
//!   name).
//!
//! Both thresholds are driven by the same up-front measurement, so a resize
//! never leaves the bar in a state where two groups disagree about how much
//! room is left.
//!
//! ## What moved out of the bar
//!
//! * **Save / Save as…** — already live in the native File menu
//!   (`src/macos/menu.rs`); the bar no longer duplicates them.
//! * **Scene wizard… / Preview toggle** — moved into the `…` overflow menu at
//!   the right edge. `app.rs` and `src/macos/menu.rs` are being edited
//!   concurrently by other 007 tasks; wiring new `NSMenuItem`s is out of
//!   scope for this task; the overflow menu is spec's explicitly sanctioned
//!   fallback ("§3.2 … a `…` overflow menu on the bar, not as a primary
//!   button").
//! * **Glossary / `?`** — removed outright (007-T4.3 turns the glossary into
//!   `?` hovers on section headers). `UiState.glossary_open` is left in place,
//!   unused by this bar — see the `// T4.3` note on the field.
//! * **Controls / Output panel toggles** — already gone (007-T0.5): the
//!   inspector is those panels, docked, and a *selection* (`Selection::Output`)
//!   is not a panel toggle.
//!
//! ## Known simplifications (left for later tasks)
//!
//! * **"saved N s ago"** is not shown. `ControlPanelInputs` carries `dirty`
//!   but no save timestamp, and plumbing one through means touching
//!   `app.rs`/`control_panel.rs`'s `ControlPanelInputs`, which are owned by
//!   concurrent 007 work this task does not touch. Only the dirty dot is
//!   shown, per this task's own fallback instruction.
//! * **Output "live" dot** is always green: `ControlPanelInputs` has no
//!   per-output liveness signal yet (the output window is live for the whole
//!   `Editing`/`GoLive` lifetime today). A real per-output signal is future
//!   work, not gated on this task.
//! * **Art-Net activity dot** — 007-T2.7 wired a real per-universe signal
//!   (`ControlPanelInputs::dmx_universe_activity`, classified through
//!   `crate::rig::net::activity_state`): each chip's dot reflects that
//!   universe's own last-packet timestamp, not a global flag. Without the
//!   `lighting` feature the chip is shown with no dot at all, per spec.
//! * **`V W M R` keys** are not bound here — left to 007-T1.10's unified
//!   keymap, per this task's own allowance.

use egui::Ui;

use crate::project::schema::Project;
use crate::ui::{Selection, UiAction};
use crate::windows::control_panel::{ControlPanelInputs, ControlPanelState};
use crate::windows::scene_editor::{EditMode, SceneEditorState};
use crate::windows::theme;

/// Below this available width the transport group collapses to a menu button
/// (spec §3.2).
pub const TRANSPORT_COLLAPSE_W: f32 = 1180.0;
/// Below this available width output / Art-Net chips collapse to dots.
pub const OUTPUT_COLLAPSE_W: f32 = 900.0;

// ---------------------------------------------------------------------------
// Pure helpers (unit-tested below)
// ---------------------------------------------------------------------------

/// 004-V31.8.2 — Compute `(width, height)` for a projector-output thumbnail.
///
/// `output_size` is the projector framebuffer dimensions; `(0, 0)` falls back
/// to 16:9. Moved verbatim from `windows/toolbar.rs`, which rendered a
/// thumbnail on the far right of the old bar — spec §3.2's bar has no
/// thumbnail (see the module docs), so nothing calls this today. Kept because
/// it is a pure, already-tested helper the Perform space's "live output
/// thumbnail" (spec §3.1) will want.
#[allow(dead_code)] // no caller until the Perform-space thumbnail lands (T4.1)
pub(crate) fn thumbnail_size(output_size: (u32, u32), thumb_height: f32) -> (f32, f32) {
    let aspect = if output_size.0 > 0 && output_size.1 > 0 {
        output_size.0 as f32 / output_size.1 as f32
    } else {
        16.0 / 9.0
    };
    (thumb_height * aspect, thumb_height)
}

/// Spec §3.3: a selection that implies a mode other than `mode` no longer
/// makes sense once the operator switches mode via the pills — drop it to
/// the owning layer (e.g. leaving Mask drops `MaskVertex` to `Layer(i)`), or
/// to `None` when the selection has no owning layer (`Fixture`, `Universe`).
// 007-T1.10 — `pub(crate)` so `ui::keymap`'s key-action dispatch
// (`shell.rs`) can apply the exact same reconciliation when `V`/`W`/`M`/`R`
// arrive from the keyboard as `mode_pills` applies for a mouse click; a
// second, drifted copy of this match is exactly the kind of desync
// `src/ui/CLAUDE.md`'s "Selection is the single source of truth" warns about.
pub(crate) fn selection_for_mode(sel: Selection, mode: EditMode) -> Selection {
    match sel.implies_mode() {
        Some(implied) if implied != mode => match sel.layer_index() {
            Some(i) => Selection::Layer(i),
            None => Selection::None,
        },
        _ => sel,
    }
}

/// Two-tone label + key-hint text for a mode pill (`Layer` + small `V`).
fn mode_pill_text(label: &str, key: &str, selected: bool) -> egui::WidgetText {
    use egui::text::{LayoutJob, TextFormat};
    let label_color = if selected {
        theme::ACCENT
    } else {
        theme::TEXT_PRIMARY
    };
    let mut job = LayoutJob::default();
    job.append(
        label,
        0.0,
        TextFormat {
            color: label_color,
            ..Default::default()
        },
    );
    job.append(
        "  ",
        0.0,
        TextFormat {
            color: theme::TEXT_TERTIARY,
            ..Default::default()
        },
    );
    job.append(
        key,
        0.0,
        TextFormat {
            color: theme::TEXT_TERTIARY,
            font_id: egui::FontId::monospace(10.0),
            valign: egui::Align::Center,
            ..Default::default()
        },
    );
    job.into()
}

/// A small tinted, clickable pill: `● label`. Used for output / Art-Net
/// chips. Unlike `primitives::chip` this one senses clicks — chips in the
/// top bar are selection affordances, not just metadata.
fn clickable_chip(
    ui: &mut Ui,
    id_source: impl std::hash::Hash,
    text: &str,
    dot: Option<egui::Color32>,
    selected: bool,
) -> egui::Response {
    let fill = if selected {
        theme::BG_RAISED
    } else {
        theme::BG_PANEL
    };
    let frame_resp = egui::Frame::new()
        .fill(fill)
        .inner_margin(egui::Margin::symmetric(6, 2))
        .corner_radius(egui::CornerRadius::same(8))
        .show(ui, |ui| {
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 4.0;
                if let Some(color) = dot {
                    let (rect, _) =
                        ui.allocate_exact_size(egui::vec2(6.0, 6.0), egui::Sense::hover());
                    ui.painter().circle_filled(rect.center(), 3.0, color);
                }
                ui.label(egui::RichText::new(text).small().color(if selected {
                    theme::ACCENT
                } else {
                    theme::TEXT_PRIMARY
                }));
            });
        })
        .response;
    ui.interact(
        frame_resp.rect,
        ui.id().with(id_source),
        egui::Sense::click(),
    )
    .on_hover_cursor(egui::CursorIcon::PointingHand)
}

/// Collapsed sibling of [`clickable_chip`]: a bare dot, name in the tooltip.
/// Returns the click response so the caller can act on it.
fn dot_only(
    ui: &mut Ui,
    id_source: impl std::hash::Hash,
    name: &str,
    color: egui::Color32,
) -> egui::Response {
    let (rect, _) = ui.allocate_exact_size(egui::vec2(10.0, 10.0), egui::Sense::hover());
    ui.painter().circle_filled(rect.center(), 4.0, color);
    ui.interact(rect, ui.id().with(id_source), egui::Sense::click())
        .on_hover_text(name)
        .on_hover_cursor(egui::CursorIcon::PointingHand)
}

/// This universe's own Art-Net activity dot colour, or `None` when the
/// `lighting` feature has no signal at all — the caller then draws the chip
/// with no dot. 007-T2.7: per-universe, via
/// `ControlPanelInputs::dmx_universe_activity` /
/// `crate::rig::net::activity_state`, not the old single global flag.
fn artnet_dot(inputs: &ControlPanelInputs, universe_id: u16) -> Option<egui::Color32> {
    #[cfg(feature = "lighting")]
    {
        let live = crate::rig::net::activity_state(
            inputs.dmx_universe_activity.get(&universe_id).copied(),
            std::time::Instant::now(),
        ) == crate::rig::net::Activity::Live;
        Some(if live {
            theme::LIVE
        } else {
            theme::TEXT_TERTIARY
        })
    }
    #[cfg(not(feature = "lighting"))]
    {
        let _ = (inputs, universe_id);
        None
    }
}

// ---------------------------------------------------------------------------
// Groups
// ---------------------------------------------------------------------------

/// File group: dirty dot + project name, then Undo/Redo icon buttons.
fn file_group(ui: &mut Ui, inputs: &ControlPanelInputs, action: &mut Option<UiAction>) {
    let (dot_color, dot_tip) = if inputs.dirty {
        (theme::WARNING, "Unsaved changes")
    } else {
        (theme::TEXT_TERTIARY, "All changes saved")
    };
    // Painter-drawn, not a `●` glyph: the default egui font has no glyph for
    // U+25CF at small sizes and falls back to a tofu box (caught in the
    // driven capture for this task).
    let (rect, _) = ui.allocate_exact_size(egui::vec2(8.0, 8.0), egui::Sense::hover());
    ui.painter().circle_filled(rect.center(), 3.0, dot_color);
    ui.interact(rect, ui.id().with("topbar_dirty_dot"), egui::Sense::hover())
        .on_hover_text(dot_tip);
    ui.label(&inputs.project_name);
    ui.add_space(theme::SP_2);
    let undo_resp = ui
        .add_enabled(inputs.can_undo, egui::Button::new("\u{27F2}"))
        .on_hover_text("Undo (\u{2318}Z)");
    if undo_resp.clicked() {
        // 007-T1.10 — see `mode_pills`: a focused Undo button is exactly
        // what T3.2 found `Enter` (closing a mask-draw polygon) fake-
        // clicking. Surrender focus on every click, not only the pills.
        undo_resp.surrender_focus();
        *action = Some(UiAction::RequestUndo);
    }
    let redo_resp = ui
        .add_enabled(inputs.can_redo, egui::Button::new("\u{27F3}"))
        // `⇧` (U+21E7) has no glyph in egui's bundled fonts (tofu box); spelled
        // out instead of guessing at another symbol that might be missing too.
        .on_hover_text("Redo (\u{2318} Shift Z)");
    if redo_resp.clicked() {
        redo_resp.surrender_focus();
        *action = Some(UiAction::RequestRedo);
    }
}

/// Mode pills: segmented control over `EditMode::{Layer,Warp,Mask,Rig}`.
fn mode_pills(ui: &mut Ui, scene: &mut SceneEditorState) {
    ui.spacing_mut().item_spacing.x = theme::SP_1;
    for (mode, key, label) in [
        (EditMode::Layer, "V", "Layer"),
        (EditMode::Warp, "W", "Warp"),
        (EditMode::Mask, "M", "Mask"),
        (EditMode::Rig, "R", "Rig"),
    ] {
        let selected = scene.mode == mode;
        let btn = egui::Button::new(mode_pill_text(label, key, selected)).fill(if selected {
            theme::BG_RAISED
        } else {
            egui::Color32::TRANSPARENT
        });
        let resp = ui.add(btn);
        if resp.clicked() {
            // 007-T1.10 — a clicked button keeps egui keyboard focus, which
            // egui 0.34 converts into a synthetic click the next time the
            // operator presses `Space`/`Enter` (see `ui::keymap`'s module
            // doc — this is the "click Rig, then Space flips it back to
            // Layer" bug T2.5 found). Surrendering focus right after the
            // click is the belt half of the belt-and-suspenders fix; the
            // suspenders are `keymap::dispatch_egui` consuming those keys
            // before this button (or any other) renders next frame.
            resp.surrender_focus();
            if !selected {
                scene.selected = selection_for_mode(scene.selected, mode);
                scene.mode = mode;
            }
        }
    }
}

/// Transport group contents: BPM readout + Tap + Quantize + Cue read-out.
/// Called either inline (horizontal, full width) or inside the collapsed
/// menu button (vertical) — it only ever appends widgets in sequence, so it
/// reads correctly either way.
fn transport_widgets(
    ui: &mut Ui,
    project: &Project,
    st: &mut ControlPanelState,
    ui_state: &crate::ui::UiState,
    inputs: &ControlPanelInputs,
    action: &mut Option<UiAction>,
) {
    use std::time::Duration;

    let bpm_tooltip = "Beats-per-minute clock: drives Modulator::Bpm, BPM-locked video \
         playback, and scene-recall quantization. Tap twice on the beat (Space, \
         or the Tap button) to set it.";
    let fresh_tap = inputs
        .bpm_telemetry
        .last_tap_at
        .map(|t| t.elapsed() < Duration::from_millis(250))
        .unwrap_or(false);
    // 011-T0.10 — which source drives the clock. Exactly one is
    // authoritative; the others are ignored (spec 011 §13 Q1).
    clock_source_picker(ui, inputs, action);
    let bpm_text = format!("\u{2669}{:.0}", inputs.bpm_telemetry.current_bpm);
    let bpm_label: egui::WidgetText = if fresh_tap {
        egui::RichText::new(bpm_text)
            .color(theme::ACCENT)
            .strong()
            .into()
    } else {
        bpm_text.into()
    };
    ui.label(bpm_label).on_hover_text(bpm_tooltip);
    if fresh_tap {
        ui.ctx().request_repaint_after(Duration::from_millis(50));
    }
    if let Some(src) = inputs.bpm_telemetry.last_tap_source {
        ui.weak(format!("({})", src.label()))
            .on_hover_text("Where the last tap came from.");
    }

    if ui
        .button("Tap")
        .on_hover_text("Tap twice in time with the beat (or press Space).")
        .clicked()
    {
        *action = Some(UiAction::EmitCommand(crate::controls::Command::TapTempo(
            crate::clock::TapSource::Keyboard,
        )));
    }

    // 009-T5.1 — show-clock pause + speed (musical time; see
    // `specs/009-clock-time-decision.md`).
    clock_controls(ui, inputs, action);

    ui.add_space(theme::SP_1);
    ui.label("Q:").on_hover_text(
        "Scene-recall quantize. Off fires scene keys instantly; N arms them to \
         the next N-bar boundary.",
    );
    for opt in [None, Some(1u8), Some(2u8), Some(4u8), Some(8u8)] {
        let label = match opt {
            None => "Off",
            Some(n) => match n {
                1 => "1",
                2 => "2",
                4 => "4",
                8 => "8",
                _ => unreachable!(),
            },
        };
        let is_active = project.quantize_bars == opt;
        let btn = egui::Button::new(label).fill(if is_active {
            theme::ACCENT.linear_multiply(0.25)
        } else {
            egui::Color32::TRANSPARENT
        });
        if ui.add(btn).clicked() && !is_active {
            st.pending_mutations
                .push(project.set_quantize_bars_mutation(opt));
        }
    }

    ui.add_space(theme::SP_2);
    let cue_text = match ui_state.next_cue {
        Some(idx) => {
            let name = project
                .cues
                .get(idx)
                .map(|c| c.name.as_str())
                .unwrap_or("?");
            format!("Cue {}/{} \u{203A} {}", idx + 1, project.cues.len(), name)
        }
        None => format!("Cue \u{2014}/{}", project.cues.len()),
    };
    ui.weak(cue_text)
        .on_hover_text("Next cue to fire (Space / GO). Armed from the Cues browser section.");
}

/// Output + Art-Net chips.
fn output_group(
    ui: &mut Ui,
    project: &Project,
    scene: &mut SceneEditorState,
    inputs: &ControlPanelInputs,
    collapsed: bool,
) {
    for (i, target) in project.output_targets.iter().enumerate() {
        let name = inputs
            .monitor_names
            .get(target.fallback_index)
            .cloned()
            .unwrap_or_else(|| format!("Output {}", i + 1));
        // `ControlPanelInputs::output_size` only carries the primary output's
        // framebuffer dimensions today, so only output 0 gets a `W×H` suffix.
        let label = if i == 0 && inputs.output_size != (0, 0) {
            format!(
                "{} {}\u{00D7}{}",
                name, inputs.output_size.0, inputs.output_size.1
            )
        } else {
            name.clone()
        };
        let selected = scene.selected == Selection::Output(i);
        let clicked = if collapsed {
            dot_only(ui, ("topbar_output", i), &label, theme::LIVE).clicked()
        } else {
            clickable_chip(
                ui,
                ("topbar_output", i),
                &label,
                Some(theme::LIVE),
                selected,
            )
            .clicked()
        };
        if clicked {
            scene.selected = Selection::Output(i);
        }
    }

    for uni in project
        .rig
        .universes
        .iter()
        .filter(|u| u.artnet_dest.is_some())
    {
        let label = if uni.label.is_empty() {
            format!("Art-Net U{}", uni.id)
        } else {
            format!("Art-Net {}", uni.label)
        };
        let dot = artnet_dot(inputs, uni.id);
        let selected = scene.selected == Selection::Universe(uni.id);
        let clicked = if collapsed {
            dot_only(
                ui,
                ("topbar_universe", uni.id),
                &label,
                dot.unwrap_or(theme::TEXT_TERTIARY),
            )
            .clicked()
        } else {
            clickable_chip(ui, ("topbar_universe", uni.id), &label, dot, selected).clicked()
        };
        if clicked {
            scene.selected = Selection::Universe(uni.id);
        }
    }
}

/// Rightmost group: overflow `…` menu, then Perform ▶ / Build ◼.
///
/// 007-T4.1 — `Build ◼` also has to return from a **windowed** Perform
/// (`SetWorkspace(Build)`, no fullscreen involved), not just from
/// `AppState::GoLive` (`RequestExitGoLive`); `ui_state.workspace` is what
/// tells the two apart when `inputs.is_go_live` is false. The chevron menu
/// gained a third entry, `Perform (windowed)`, for rehearsing the Perform
/// layout without fullscreening a projector (spec §3.1's "rehearse mode").
fn perform_group(
    ui: &mut Ui,
    ui_state: &crate::ui::UiState,
    inputs: &ControlPanelInputs,
    action: &mut Option<UiAction>,
) {
    use crate::controls::GoLiveTarget;
    use crate::ui::Workspace;

    let windowed_perform = !inputs.is_go_live && ui_state.workspace == Workspace::Perform;

    // `right_to_left` renders children in the order added, right-most first —
    // add the Perform/Build button first so it lands at the true right edge.
    if inputs.is_go_live || windowed_perform {
        let build_resp = ui.button("Build \u{25FC}");
        if build_resp.clicked() {
            build_resp.surrender_focus(); // 007-T1.10 — see `mode_pills`
            *action = Some(if inputs.is_go_live {
                UiAction::RequestExitGoLive
            } else {
                UiAction::SetWorkspace(Workspace::Build)
            });
        }
    } else {
        ui.menu_button("\u{02C7}", |menu| {
            if inputs.output_count >= 2 {
                if menu.button("Lead only (keep Follow as preview)").clicked() {
                    *action = Some(UiAction::RequestEnterGoLive(GoLiveTarget::LeadOnly));
                    menu.close();
                }
                if menu.button("Both projectors").clicked() {
                    *action = Some(UiAction::RequestEnterGoLive(GoLiveTarget::Both));
                    menu.close();
                }
            }
            if menu.button("Perform (windowed)").clicked() {
                *action = Some(UiAction::SetWorkspace(Workspace::Perform));
                menu.close();
            }
        });
        let perform =
            egui::Button::new(egui::RichText::new("Perform \u{25B6}").color(theme::ACCENT))
                .stroke(egui::Stroke::new(1.0, theme::ACCENT))
                .fill(egui::Color32::TRANSPARENT);
        let perform_resp = ui.add(perform);
        if perform_resp.clicked() {
            perform_resp.surrender_focus(); // 007-T1.10 — see `mode_pills`
            *action = Some(UiAction::RequestEnterGoLive(GoLiveTarget::Both));
        }
    }

    ui.add_space(theme::SP_2);

    // Overflow menu: "Scene wizard…" and the preview-window toggle — both
    // used to be primary buttons (006 §B1); spec §3.2 wants only Perform ▶
    // as a primary action here.
    //
    // 007-T1.7 renamed this from "New scene…": the browser `+ Add layer ▾`
    // menu now has its own `Scene wizard…` entry at the bottom emitting the
    // same `RequestEnterSceneWizard` action (`ui::browser::layers`), so two
    // menus said "New scene…" for the same destination — "Scene wizard…"
    // names what actually opens, in both places.
    ui.menu_button("\u{2026}", |menu| {
        if !inputs.is_go_live && menu.button("Scene wizard\u{2026}").clicked() {
            *action = Some(UiAction::RequestEnterSceneWizard);
            menu.close();
        }
        let preview_label = if inputs.has_preview {
            "Close preview"
        } else {
            "Open preview window"
        };
        if menu.button(preview_label).clicked() {
            *action = Some(if inputs.has_preview {
                UiAction::RequestClosePreview
            } else {
                UiAction::RequestOpenPreview
            });
            menu.close();
        }
    });
}

// ---------------------------------------------------------------------------
// Entry point
// ---------------------------------------------------------------------------

/// Render the top bar. Returns the single [`UiAction`] the shell should act
/// on this frame, if any — mode-pill and output-chip clicks write directly
/// into `scene` (session state, same precedent as the pre-007 toolbar) rather
/// than going through an action.
#[allow(clippy::too_many_arguments)]
pub fn show(
    ui: &mut Ui,
    project: &Project,
    st: &mut ControlPanelState,
    ui_state: &crate::ui::UiState,
    scene: &mut SceneEditorState,
    inputs: &ControlPanelInputs,
) -> Option<UiAction> {
    let available = ui.available_width();
    let collapse_transport = available < TRANSPORT_COLLAPSE_W;
    let collapse_outputs = available < OUTPUT_COLLAPSE_W;

    let mut action: Option<UiAction> = None;

    ui.horizontal(|ui| {
        file_group(ui, inputs, &mut action);

        ui.add_space(theme::SP_3);
        ui.separator();
        ui.add_space(theme::SP_3);
        mode_pills(ui, scene);

        ui.add_space(theme::SP_3);
        ui.separator();
        ui.add_space(theme::SP_3);
        if collapse_transport {
            let bpm_text = format!("\u{2669}{:.0} \u{02C7}", inputs.bpm_telemetry.current_bpm);
            ui.menu_button(bpm_text, |ui| {
                transport_widgets(ui, project, st, ui_state, inputs, &mut action);
            });
        } else {
            transport_widgets(ui, project, st, ui_state, inputs, &mut action);
        }

        ui.add_space(theme::SP_3);
        ui.separator();
        ui.add_space(theme::SP_3);
        output_group(ui, project, scene, inputs, collapse_outputs);

        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            perform_group(ui, ui_state, inputs, &mut action);
        });
    });

    action
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::rig::schema::RigFixtureId;

    // ---- thumbnail_size (moved from windows/toolbar.rs) --------------------

    #[test]
    fn thumbnail_size_zero_falls_back_to_16x9() {
        let (w, h) = thumbnail_size((0, 0), 56.0);
        assert!((h - 56.0).abs() < 1e-4, "height must equal thumb_height");
        let expected_w = 56.0 * (16.0 / 9.0);
        assert!(
            (w - expected_w).abs() < 1e-3,
            "width should be 56×16/9 ≈ {expected_w:.2}, got {w:.2}"
        );
    }

    #[test]
    fn thumbnail_size_1920x1080() {
        let (w, h) = thumbnail_size((1920, 1080), 56.0);
        assert!((h - 56.0).abs() < 1e-4);
        let expected_w = 56.0 * (1920.0 / 1080.0);
        assert!(
            (w - expected_w).abs() < 1e-3,
            "expected {expected_w:.2}, got {w:.2}"
        );
    }

    #[test]
    fn thumbnail_size_800x600_4x3() {
        let (w, h) = thumbnail_size((800, 600), 56.0);
        assert!((h - 56.0).abs() < 1e-4);
        let expected_w = 56.0 * (800.0 / 600.0);
        assert!(
            (w - expected_w).abs() < 1e-3,
            "expected {expected_w:.2}, got {w:.2}"
        );
    }

    // ---- selection_for_mode -------------------------------------------------

    #[test]
    fn leaving_mask_drops_mask_vertex_to_its_layer() {
        let sel = Selection::MaskVertex {
            layer: 2,
            vertex: 5,
        };
        assert_eq!(
            selection_for_mode(sel, EditMode::Layer),
            Selection::Layer(2)
        );
    }

    #[test]
    fn leaving_warp_drops_warp_corner_to_its_layer() {
        let sel = Selection::WarpCorner {
            layer: 1,
            corner: (0, 0),
        };
        assert_eq!(selection_for_mode(sel, EditMode::Mask), Selection::Layer(1));
    }

    #[test]
    fn leaving_rig_drops_fixture_to_none() {
        let sel = Selection::Fixture(RigFixtureId(9));
        assert_eq!(selection_for_mode(sel, EditMode::Layer), Selection::None);
    }

    #[test]
    fn selection_matching_the_new_mode_is_kept() {
        let sel = Selection::MaskVertex {
            layer: 0,
            vertex: 0,
        };
        assert_eq!(selection_for_mode(sel, EditMode::Mask), sel);
    }

    #[test]
    fn mode_agnostic_selection_is_untouched_by_any_mode() {
        assert_eq!(
            selection_for_mode(Selection::Layer(3), EditMode::Rig),
            Selection::Layer(3)
        );
        assert_eq!(
            selection_for_mode(Selection::None, EditMode::Warp),
            Selection::None
        );
    }
}

/// 009-T5.1 — speed presets the top bar's clock menu offers.
pub const CLOCK_SPEEDS: [f32; 7] = [0.25, 0.5, 0.75, 1.0, 1.5, 2.0, 4.0];

/// Label for a clock speed multiplier (`1×`, `0.5×`, `1.5×`).
pub fn speed_label(speed: f32) -> String {
    let s = format!("{speed:.2}");
    let s = s.trim_end_matches('0').trim_end_matches('.');
    format!("{s}\u{d7}")
}

/// 011-T0.10 — the clock-source picker plus the "source silent" chip. A
/// silent external source keeps the clock freewheeling at its last tempo
/// and stays selected (Q1b); the chip is the only indication.
fn clock_source_picker(
    ui: &mut egui::Ui,
    inputs: &ControlPanelInputs,
    action: &mut Option<UiAction>,
) {
    use crate::clock::ClockSource;
    let t = &inputs.bpm_telemetry;
    let sources: &[ClockSource] = if cfg!(feature = "djlink") {
        &[
            ClockSource::Internal,
            ClockSource::MidiClock,
            ClockSource::DjLink,
        ]
    } else {
        &[ClockSource::Internal, ClockSource::MidiClock]
    };
    let selected = if t.source.is_external() {
        egui::RichText::new(t.source.label()).color(theme::ACCENT)
    } else {
        egui::RichText::new(t.source.label())
    };
    egui::ComboBox::from_id_salt("clock_source")
        .selected_text(selected)
        .width(84.0)
        .show_ui(ui, |ui| {
            for &s in sources {
                if ui.selectable_label(t.source == s, s.label()).clicked() && t.source != s {
                    *action = Some(UiAction::EmitCommand(
                        crate::controls::Command::SetClockSource(s),
                    ));
                }
            }
        })
        .response
        .on_hover_text(
            "Clock source \u{2014} exactly one drives tempo and phase. Internal = tap / \
             keyboard / OSC. An external source that goes silent keeps the clock \
             running at its last tempo.",
        );
    if t.source_silent {
        ui.label(egui::RichText::new("\u{26a0} no signal").color(theme::WARNING))
            .on_hover_text("The selected clock source is silent; the clock is freewheeling.");
    }
}

fn clock_controls(ui: &mut egui::Ui, inputs: &ControlPanelInputs, action: &mut Option<UiAction>) {
    let t = &inputs.bpm_telemetry;
    let tip = format!(
        "Show clock \u{2014} patterns, strip effects, modulators and quantise run on \
         it. Video, crossfades and the Art-Net send keep real time.\n\
         Musical {:.1} s \u{b7} wall {:.1} s. Press P to pause.",
        t.musical_secs, t.wall_secs
    );
    let (glyph, color) = if t.paused {
        ("\u{25b6}", Some(theme::ACCENT))
    } else {
        ("\u{23f8}", None)
    };
    let mut text = egui::RichText::new(glyph);
    if let Some(c) = color {
        text = text.color(c).strong();
    }
    let resp = ui.button(text).on_hover_text(tip);
    if resp.clicked() {
        resp.surrender_focus();
        *action = Some(UiAction::EmitCommand(
            crate::controls::Command::ToggleClockPause,
        ));
    }
    let speed_text = if t.paused {
        egui::RichText::new("paused").color(theme::ACCENT)
    } else if (t.speed - 1.0).abs() > 1e-3 {
        egui::RichText::new(speed_label(t.speed)).color(theme::ACCENT)
    } else {
        egui::RichText::new(speed_label(t.speed))
    };
    egui::ComboBox::from_id_salt("clock_speed")
        .selected_text(speed_text)
        .width(52.0)
        .show_ui(ui, |ui| {
            for s in CLOCK_SPEEDS {
                if ui
                    .selectable_label((t.speed - s).abs() < 1e-3, speed_label(s))
                    .clicked()
                {
                    *action = Some(UiAction::EmitCommand(
                        crate::controls::Command::SetClockSpeed(s),
                    ));
                }
            }
        })
        .response
        .on_hover_text("Show-clock speed (musical time). 1\u{d7} is real time.");
}

#[cfg(test)]
mod clock_control_tests {
    use super::*;

    #[test]
    fn speed_labels_are_trimmed() {
        assert_eq!(speed_label(1.0), "1\u{d7}");
        assert_eq!(speed_label(0.5), "0.5\u{d7}");
        assert_eq!(speed_label(0.25), "0.25\u{d7}");
        assert_eq!(speed_label(2.0), "2\u{d7}");
        assert!(CLOCK_SPEEDS.contains(&1.0));
        for s in CLOCK_SPEEDS {
            assert!((crate::clock::SPEED_MIN..=crate::clock::SPEED_MAX).contains(&s));
        }
    }
}
