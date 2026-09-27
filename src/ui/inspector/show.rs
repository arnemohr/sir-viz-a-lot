//! 007-T1.3 — **Show**: what the inspector says when nothing is selected.
//!
//! Spec §4 row 11. Pre-007 these five groups sat *above* the per-layer
//! controls in the floating Controls window, so an operator scrolled past
//! global settings to reach the thing they had just clicked (006 §B4). Making
//! them the empty-selection state inverts that: global settings are what you
//! see when you are not working on anything, and never otherwise.
//!
//! Five groups, in the order an operator needs them: **Master** trims,
//! **Outputs** (each row selects that output), **Art-Net**, **Project**,
//! **Diagnostics**.

#[cfg(feature = "lighting")]
use std::time::Instant;

use egui::Ui;

use crate::project::schema::Project;
use crate::rig::schema::UniverseConfig;
use crate::ui::primitives;
use crate::ui::{SectionCx, Selection};
use crate::windows::theme;
use crate::windows::toast::Toast;

use super::InspectorSection;

pub struct ShowSection;

impl InspectorSection for ShowSection {
    fn id(&self) -> &'static str {
        "show"
    }
    fn title(&self) -> &str {
        "Show"
    }
    fn glyph(&self) -> &'static str {
        "\u{229E}" // ⊞ (007-T4.3: ☷ is tofu; matches Selection::None)
    }
    fn applies(&self, sel: &Selection, _p: &Project) -> bool {
        sel.is_none()
    }
    fn show(&mut self, ui: &mut Ui, cx: &mut SectionCx) {
        master_rows(ui, cx);
        ui.add_space(theme::SP_2);
        ui.separator();
        outputs_rows(ui, cx);
        ui.add_space(theme::SP_2);
        ui.separator();
        artnet_rows(ui, cx);
        ui.add_space(theme::SP_2);
        ui.separator();
        project_rows(ui, cx);
        ui.add_space(theme::SP_2);
        ui.separator();
        diagnostics_rows(ui, cx);
        #[cfg(feature = "djlink")]
        djlink_rows(ui, cx);
    }
}

// ---------------------------------------------------------------------------
// Master
// ---------------------------------------------------------------------------

fn master_rows(ui: &mut Ui, cx: &mut SectionCx) {
    group_label(ui, "Master");
    if let Some(v) = primitives::slider_row(
        ui,
        "show_gamma",
        "Gamma",
        cx.project.gamma,
        0.2..=4.0,
        "",
        Some(1.0),
        Some(crate::windows::glossary::GlossaryTerm::Gamma),
    ) {
        let m = cx.project.set_gamma_mutation(v);
        cx.push_mutation(m);
    }
    if let Some(v) = primitives::slider_row(
        ui,
        "show_brightness",
        "Brightness",
        cx.project.brightness,
        -1.0..=1.0,
        "",
        Some(0.0),
        Some(crate::windows::glossary::GlossaryTerm::Brightness),
    ) {
        let m = cx.project.set_brightness_mutation(v);
        cx.push_mutation(m);
    }
    if let Some(v) = primitives::slider_row(
        ui,
        "show_contrast",
        "Contrast",
        cx.project.contrast,
        0.0..=4.0,
        "",
        Some(1.0),
        Some(crate::windows::glossary::GlossaryTerm::Contrast),
    ) {
        let m = cx.project.set_contrast_mutation(v);
        cx.push_mutation(m);
    }
}

// ---------------------------------------------------------------------------
// Outputs
// ---------------------------------------------------------------------------

fn outputs_rows(ui: &mut Ui, cx: &mut SectionCx) {
    group_label(ui, "Outputs");
    let rows: Vec<(usize, String, bool)> = cx
        .project
        .output_targets
        .iter()
        .enumerate()
        .map(|(i, t)| {
            let name = cx
                .inputs
                .monitor_names
                .get(t.fallback_index)
                .cloned()
                .unwrap_or_else(|| format!("Display {}", t.fallback_index));
            let trimmed = t.gamma_override.is_some()
                || t.brightness_override.is_some()
                || t.contrast_override.is_some()
                || t.rgb_matrix != crate::project::schema::rgb_matrix_identity();
            (i, name, trimmed)
        })
        .collect();

    for (i, name, trimmed) in rows {
        let mut clicked = false;
        ui.horizontal(|ui| {
            ui.set_min_height(theme::ROW_H);
            if ui
                .selectable_label(false, format!("{i} \u{00B7} {name}"))
                .on_hover_text("Open this output's trims, RGB matrix and edge blend")
                .clicked()
            {
                clicked = true;
            }
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if trimmed {
                    primitives::chip(ui, "trimmed", theme::ACCENT_DIM);
                }
            });
        });
        if clicked {
            cx.select(Selection::Output(i));
        }
    }
}

// ---------------------------------------------------------------------------
// Art-Net
// ---------------------------------------------------------------------------

/// Art-Net is configured in **one obvious place**: a compact table, one row
/// per rig universe, with the destination and rate editable inline (same
/// validator + commit-on-blur contract as `universe.rs::settings_rows`, via
/// the shared `crate::rig::net::parse_artnet_dest`). `Configure…` on a row
/// jumps to that universe's full inspector page (patch table, Identify,
/// blackout/remove). Phase-5's `Project.artnet_dest` (fixture groups) is a
/// separate send path that predates the rig — it gets its own row below the
/// table rather than silently vanishing, with a one-shot offer to fold it
/// into the rig when there is nothing else configured yet.
fn artnet_rows(ui: &mut Ui, cx: &mut SectionCx) {
    group_label(ui, "Art-Net");

    #[cfg(feature = "lighting")]
    let has_legacy_dest = cx.project.artnet_dest.is_some();
    #[cfg(not(feature = "lighting"))]
    let has_legacy_dest = false;

    if cx.project.rig.universes.is_empty() {
        if !has_legacy_dest {
            ui.label(
                egui::RichText::new("No universes yet \u{2014} add one to drive LEDs.")
                    .small()
                    .color(theme::TEXT_TERTIARY),
            );
        }
    } else {
        let uids: Vec<u16> = cx.project.rig.universes.iter().map(|u| u.id).collect();
        egui::Grid::new("show_artnet_table")
            .num_columns(5)
            .striped(true)
            .spacing([8.0, 4.0])
            .show(ui, |ui| {
                ui.weak("U");
                ui.weak("Label");
                ui.weak("Dest");
                ui.weak("Rate");
                ui.weak("");
                ui.end_row();
                for uid in uids {
                    artnet_row(ui, cx, uid);
                    ui.end_row();
                }
            });
    }

    ui.add_space(theme::SP_1);
    if ui.button("+ Add universe").clicked() {
        add_show_universe(cx);
    }

    legacy_artnet_row(ui, cx);
}

/// One row: `U n`, label, editable dest, editable rate, activity dot +
/// `Configure…`.
fn artnet_row(ui: &mut Ui, cx: &mut SectionCx, uid: u16) {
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

    ui.label(egui::RichText::new(format!("U{uid}")).color(theme::TEXT_SECONDARY));

    if universe.label.is_empty() {
        ui.label(egui::RichText::new("\u{2014}").color(theme::TEXT_TERTIARY));
    } else {
        ui.label(egui::RichText::new(&universe.label).color(theme::TEXT_PRIMARY));
    }

    // Dest — inline-editable text field, staged in egui memory until the
    // field loses focus (same contract as `universe.rs::settings_rows`, so
    // typing here and typing on the Universe page behave identically).
    let dest_key = ui.id().with(("show_artnet_dest_buf", uid));
    let mut dest: String = ui
        .memory(|m| m.data.get_temp(dest_key))
        .unwrap_or_else(|| universe.artnet_dest.clone().unwrap_or_default());
    // One cell — text field plus an inline warning glyph when invalid, so
    // an invalid entry never breaks the grid's fixed column count.
    ui.horizontal(|ui| {
        let resp = ui.add(
            egui::TextEdit::singleline(&mut dest)
                .hint_text("host:port")
                .desired_width(100.0),
        );
        if resp.lost_focus() {
            ui.memory_mut(|m| m.data.remove::<String>(dest_key));
            match super::universe::validate_artnet_dest(&dest) {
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
        if super::universe::validate_artnet_dest(&dest).is_err() {
            ui.label(
                egui::RichText::new("\u{26A0}")
                    .small()
                    .color(theme::WARNING),
            )
            .on_hover_text("Invalid host:port \u{2014} not saved");
        }
    });

    // Rate — compact drag value, 1..=60 Hz (spec's rate-drag control).
    let mut rate = f32::from(universe.rate_hz);
    let rate_resp = ui.add(
        egui::DragValue::new(&mut rate)
            .range(1.0..=60.0)
            .suffix(" Hz")
            .speed(0.25),
    );
    if rate_resp.changed() {
        let new = UniverseConfig {
            rate_hz: rate.round().clamp(1.0, 60.0) as u16,
            ..universe.clone()
        };
        if let Some(m) = cx.project.set_universe_mutation(uid, new) {
            cx.push_mutation(m);
        }
    }

    ui.horizontal(|ui| {
        artnet_activity_dot(ui, cx, uid);
        if ui.small_button("Configure\u{2026}").clicked() {
            cx.select(Selection::Universe(uid));
        }
    });
}

/// Green within `rig::runtime::ACTIVITY_WINDOW`, grey otherwise; hover shows
/// the exact age. Without the `lighting` feature there is no activity
/// signal at all (`ControlPanelInputs::dmx_universe_activity` doesn't
/// exist), so this renders a plain dash with an explanatory hover instead
/// of a dot that would silently always read "off".
fn artnet_activity_dot(ui: &mut Ui, cx: &SectionCx, uid: u16) {
    #[cfg(feature = "lighting")]
    {
        let now = Instant::now();
        let last = cx.inputs.dmx_universe_activity.get(&uid).copied();
        let state = crate::rig::net::activity_state(last, now);
        let tip = match (state, last) {
            (crate::rig::net::Activity::Never, _) => "no packet sent yet".to_string(),
            (_, Some(t)) => format!("last packet {} ms ago", t.elapsed().as_millis()),
            (_, None) => "no packet sent yet".to_string(),
        };
        let color = if state == crate::rig::net::Activity::Live {
            theme::LIVE
        } else {
            theme::TEXT_TERTIARY
        };
        let (rect, _) = ui.allocate_exact_size(egui::vec2(8.0, 8.0), egui::Sense::hover());
        ui.painter().circle_filled(rect.center(), 3.0, color);
        ui.interact(
            rect,
            ui.id().with(("show_artnet_dot", uid)),
            egui::Sense::hover(),
        )
        .on_hover_text(tip);
    }
    #[cfg(not(feature = "lighting"))]
    {
        let _ = (cx, uid);
        ui.label(
            egui::RichText::new("\u{2014}")
                .small()
                .color(theme::TEXT_TERTIARY),
        )
        .on_hover_text("Built without the `lighting` feature \u{2014} Art-Net cannot send.");
    }
}

/// Allocate the next universe id (`max + 1`, or `1` if none exist yet) —
/// same allocation `ui/browser/rig.rs::add_universe` uses — and add it with
/// otherwise-default settings.
fn add_show_universe(cx: &mut SectionCx) {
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

/// Phase-5 fixture groups still send to `Project.artnet_dest` independently
/// of the rig's universes — a separate path that predates 007-T2.6. Surface
/// it here rather than leaving it invisible, and offer to fold it into the
/// rig as Universe 1 when there is nothing else configured yet.
fn legacy_artnet_row(ui: &mut Ui, cx: &mut SectionCx) {
    #[cfg(feature = "lighting")]
    {
        let Some(dest) = cx.project.artnet_dest.clone() else {
            return;
        };
        ui.add_space(theme::SP_1);
        ui.horizontal(|ui| {
            ui.set_min_height(theme::ROW_H);
            ui.label(
                egui::RichText::new("Legacy fixture groups \u{2192} dest")
                    .color(theme::TEXT_SECONDARY),
            );
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                ui.label(
                    egui::RichText::new(&dest)
                        .monospace()
                        .small()
                        .color(theme::TEXT_PRIMARY),
                );
            });
        });
        ui.label(
            egui::RichText::new(
                "Phase-5 fixture groups send here, independently of the rig's universes.",
            )
            .small()
            .color(theme::TEXT_TERTIARY),
        );
        if cx.project.rig.universes.is_empty() && ui.button("Adopt as Universe 1").clicked() {
            let universe = UniverseConfig {
                id: 1,
                artnet_dest: Some(dest),
                ..Default::default()
            };
            let m = cx.project.add_universe_mutation(universe);
            cx.push_mutation(m);
            cx.select(Selection::Universe(1));
        }
    }
    #[cfg(not(feature = "lighting"))]
    {
        let _ = (ui, cx);
    }
}

// ---------------------------------------------------------------------------
// Project
// ---------------------------------------------------------------------------

fn project_rows(ui: &mut Ui, cx: &mut SectionCx) {
    group_label(ui, "Project");

    ui.horizontal(|ui| {
        ui.set_min_height(theme::ROW_H);
        ui.label(egui::RichText::new("File").color(theme::TEXT_SECONDARY));
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            let (text, color) = if cx.inputs.dirty {
                (
                    format!("\u{2022} {}", cx.inputs.project_name),
                    theme::WARNING,
                )
            } else {
                (cx.inputs.project_name.clone(), theme::TEXT_PRIMARY)
            };
            ui.label(egui::RichText::new(text).color(color))
                .on_hover_text(if cx.inputs.dirty {
                    "Unsaved changes"
                } else {
                    "Saved"
                });
        });
    });

    ui.horizontal(|ui| {
        if ui.button("Save").clicked() {
            cx.act(crate::ui::UiAction::RequestSave);
        }
        if ui.button("Save as\u{2026}").clicked() {
            cx.act(crate::ui::UiAction::RequestSaveAs);
        }
    });

    let windowed = cx.project.output_windowed;
    let mut edit = windowed;
    if ui
        .checkbox(&mut edit, "Windowed output")
        .on_hover_text("Opens a 1280\u{00D7}720 window instead of fullscreen. Restart to apply.")
        .changed()
    {
        let m = cx.project.set_output_windowed_mutation(edit);
        cx.push_mutation(m);
    }

    if let Some(v) = primitives::slider_row(
        ui,
        "show_crossfade",
        "Cue crossfade",
        cx.project.crossfade_duration_s,
        0.0..=5.0,
        " s",
        Some(0.0),
        Some(crate::windows::glossary::GlossaryTerm::Crossfade),
    ) {
        let m = cx.project.set_crossfade_duration_s_mutation(v);
        cx.push_mutation(m);
    }
    ui.label(
        egui::RichText::new(
            "0 = snap. Crossfade only fires when both cues share the same layer \
             topology; structural changes snap regardless.",
        )
        .small()
        .color(theme::TEXT_TERTIARY),
    );
}

// ---------------------------------------------------------------------------
// Diagnostics
// ---------------------------------------------------------------------------

fn diagnostics_rows(ui: &mut Ui, cx: &mut SectionCx) {
    group_label(ui, "Diagnostics");

    // egui's smoothed frame time is the control window's own cadence, which
    // is what an operator is looking at; the projector runs the same loop.
    let dt = ui.ctx().input(|i| i.stable_dt).max(1e-6);
    ui.horizontal(|ui| {
        ui.set_min_height(theme::ROW_H);
        ui.label(egui::RichText::new("Frame rate").color(theme::TEXT_SECONDARY));
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            let fps = 1.0 / dt;
            let color = if fps >= 50.0 {
                theme::SUCCESS
            } else {
                theme::WARNING
            };
            ui.label(
                egui::RichText::new(format!("{fps:.0} fps"))
                    .monospace()
                    .color(color),
            );
        });
    });

    let audio_dropped = crate::modulators::audio::dropped_count();
    let total_dropped = audio_dropped.saturating_add(cx.inputs.texture_upload_dropped);
    ui.horizontal(|ui| {
        ui.set_min_height(theme::ROW_H);
        ui.label(egui::RichText::new("Dropped frames").color(theme::TEXT_SECONDARY));
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            let color = if total_dropped == 0 {
                theme::TEXT_TERTIARY
            } else {
                theme::WARNING
            };
            ui.label(
                egui::RichText::new(format!("{total_dropped}"))
                    .monospace()
                    .color(color),
            )
            .on_hover_text(format!(
                "audio: {audio_dropped} \u{00B7} texture-upload: {}",
                cx.inputs.texture_upload_dropped
            ));
        });
    });

    // Non-zero means the renderer panicked mid-frame and the show survived it
    // (`show_day::panic_restore`). Silence here is the healthy state, so the
    // badge only appears when there is something to say.
    let restored = crate::show_day::panic_restore::panic_restored_count();
    if restored > 0 {
        ui.horizontal(|ui| {
            ui.set_min_height(theme::ROW_H);
            ui.label(egui::RichText::new("Panic-restored").color(theme::TEXT_SECONDARY));
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                primitives::chip(ui, &format!("{restored} frames"), theme::DESTRUCTIVE);
            });
        });
    }

    #[cfg(feature = "lighting")]
    {
        ui.horizontal(|ui| {
            ui.set_min_height(theme::ROW_H);
            ui.label(egui::RichText::new("DMX").color(theme::TEXT_SECONDARY));
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                let color = if cx.inputs.dmx_active {
                    theme::LIVE
                } else {
                    theme::TEXT_TERTIARY
                };
                ui.label(
                    egui::RichText::new(format!("\u{25CF} {} pkt/s", cx.inputs.dmx_packet_rate))
                        .monospace()
                        .color(color),
                );
            });
        });
    }
}

// ---------------------------------------------------------------------------
// DJ Link (011-T1.10)
// ---------------------------------------------------------------------------

/// Pioneer Pro DJ Link: on/off, where rmap sits on the network, the decks
/// it sees and how well the clock follows. Session settings, not the show —
/// the toggle persists to `rmap.toml` via `Command::SetDjLinkEnabled`.
#[cfg(feature = "djlink")]
fn djlink_rows(ui: &mut Ui, cx: &mut SectionCx) {
    group_label(ui, "DJ Link");
    let summary = cx.inputs.djlink.as_ref();
    let mut on = summary.is_some();
    ui.horizontal(|ui| {
        ui.set_min_height(theme::ROW_H);
        if ui
            .checkbox(&mut on, "Follow Pioneer players (Pro DJ Link)")
            .on_hover_text(
                "rmap joins the DJ network as a virtual player (it announces \
                 itself; it never sends commands) and can drive the show clock \
                 from the tempo master — pick \u{201c}DJ Link\u{201d} as the clock \
                 source in the top bar.",
            )
            .changed()
        {
            cx.act(crate::ui::UiAction::EmitCommand(
                crate::controls::Command::SetDjLinkEnabled(on),
            ));
        }
    });
    // 011 Q9 — latency compensation for every clock source: the rig and
    // the video path sample the beat grid this far ahead (set by ear).
    let (mut artnet_ms, mut video_ms) = cx.inputs.clock_offsets_ms;
    ui.horizontal(|ui| {
        ui.set_min_height(theme::ROW_H);
        ui.label(egui::RichText::new("Latency").color(theme::TEXT_SECONDARY))
            .on_hover_text(
                "Shift the beat grid ahead to compensate output latency: LEDs                  (Art-Net tick + strip) and projector lag differ, so each has                  its own offset. Tune by ear against the kick at soundcheck.",
            );
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            let v = ui.add(egui::DragValue::new(&mut video_ms).range(-500..=500).suffix(" ms video"));
            let a = ui.add(egui::DragValue::new(&mut artnet_ms).range(-500..=500).suffix(" ms LED"));
            if (a.drag_stopped() || a.lost_focus() || v.drag_stopped() || v.lost_focus())
                && (artnet_ms, video_ms) != cx.inputs.clock_offsets_ms
            {
                cx.act(crate::ui::UiAction::EmitCommand(
                    crate::controls::Command::SetClockOffsets { artnet_ms, video_ms },
                ));
            }
        });
    });
    let Some(s) = summary else {
        return;
    };
    // 011-T2.7 — which deck drives the clock.
    let follow = cx.inputs.djlink_follow;
    ui.horizontal(|ui| {
        ui.set_min_height(theme::ROW_H);
        ui.label(egui::RichText::new("Follow").color(theme::TEXT_SECONDARY));
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            let label = |f: Option<u8>| match f {
                None => "tempo master".to_string(),
                Some(n) => format!("CDJ {n}"),
            };
            egui::ComboBox::from_id_salt("djlink_follow")
                .selected_text(label(follow))
                .show_ui(ui, |ui| {
                    for f in [None, Some(1), Some(2), Some(3), Some(4)] {
                        if ui.selectable_label(f == follow, label(f)).clicked() && f != follow {
                            cx.act(crate::ui::UiAction::EmitCommand(
                                crate::controls::Command::SetDjLinkFollow(f),
                            ));
                        }
                    }
                });
        });
    });
    let row = |ui: &mut Ui, label: &str, value: String, color: egui::Color32| {
        ui.horizontal(|ui| {
            ui.set_min_height(theme::ROW_H);
            ui.label(egui::RichText::new(label).color(theme::TEXT_SECONDARY));
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                ui.label(egui::RichText::new(value).monospace().color(color));
            });
        });
    };
    let iface = match (&s.status.interface, s.status.ip) {
        (Some(n), Some(ip)) => format!("{n} {ip}"),
        _ => "waiting for a player\u{2026}".into(),
    };
    // 011-T1.9 / Q12 — auto-pick (the interface a player is seen on), or
    // pin one; pinning restarts DJ Link.
    ui.horizontal(|ui| {
        ui.set_min_height(theme::ROW_H);
        ui.label(egui::RichText::new("Network").color(theme::TEXT_SECONDARY));
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            let pinned = cx.inputs.djlink_interface.clone();
            egui::ComboBox::from_id_salt("djlink_iface")
                .selected_text(pinned.clone().unwrap_or_else(|| "auto".into()))
                .width(64.0)
                .show_ui(ui, |ui| {
                    let mut choices: Vec<Option<String>> = vec![None];
                    choices.extend(s.interfaces.iter().cloned().map(Some));
                    for c in choices {
                        let label = c.clone().unwrap_or_else(|| "auto".into());
                        if ui.selectable_label(c == pinned, label).clicked() && c != pinned {
                            cx.act(crate::ui::UiAction::EmitCommand(
                                crate::controls::Command::SetDjLinkInterface(c),
                            ));
                        }
                    }
                });
            ui.label(
                egui::RichText::new(iface)
                    .monospace()
                    .color(theme::TEXT_TERTIARY),
            );
        });
    });
    let phase_color = if s.status.own_number.is_some() {
        theme::LIVE
    } else if s.status.phase.starts_with("failed") {
        theme::DESTRUCTIVE
    } else {
        theme::TEXT_TERTIARY
    };
    row(ui, "rmap", s.status.phase.clone(), phase_color);
    for d in &s.decks {
        let mut parts = Vec::new();
        parts.push(if d.playing {
            "\u{25b6}".to_string()
        } else {
            "\u{23f8}".to_string()
        });
        if let Some(bpm) = d.bpm {
            parts.push(format!("{bpm:.1}"));
        }
        if d.beat_in_bar > 0 {
            parts.push(format!("\u{00b7}{}", d.beat_in_bar));
        }
        if d.master {
            parts.push("MASTER".into());
        }
        if d.on_air {
            parts.push("ON AIR".into());
        }
        let name = s
            .devices
            .iter()
            .find(|(n, _, _)| *n == d.number)
            .map(|(_, name, _)| name.as_str())
            .unwrap_or("player");
        let color = if s.locked_to == Some(d.number) {
            theme::LIVE
        } else if d.playing {
            theme::TEXT_PRIMARY
        } else {
            theme::TEXT_TERTIARY
        };
        let resp = ui.horizontal(|ui| {
            ui.set_min_height(theme::ROW_H);
            ui.label(
                egui::RichText::new(format!("{} {}", d.number, name)).color(theme::TEXT_SECONDARY),
            );
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                ui.label(
                    egui::RichText::new(parts.join(" "))
                        .monospace()
                        .color(color),
                );
            });
        });
        if d.title.is_some() || d.phrase.is_some() {
            let text = match (&d.title, &d.phrase) {
                (Some(t), Some(p)) => format!("{t} \u{00b7} {p}"),
                (Some(t), None) => t.clone(),
                (None, Some(p)) => p.clone(),
                (None, None) => String::new(),
            };
            ui.label(
                egui::RichText::new(text)
                    .small()
                    .color(theme::TEXT_TERTIARY),
            );
        }
        if let Some(t) = d.track {
            resp.response.on_hover_text(format!(
                "track {} from player {} ({:?}, {:?}) \u{00b7} firmware {}",
                t.rekordbox_id, t.src_player, t.slot, t.kind, d.firmware
            ));
        }
    }
    if s.devices.is_empty() {
        row(ui, "Devices", "none".into(), theme::TEXT_TERTIARY);
    }
    if s.duplicates > 0 {
        row(
            ui,
            "Duplicates",
            format!(
                "{} \u{2014} two interfaces on the DJ network? Pin one",
                s.duplicates
            ),
            theme::WARNING,
        );
    }
    if let Some(e) = &s.meta_error {
        row(ui, "Metadata", e.clone(), theme::WARNING);
    }
    if let Some(n) = s.locked_to {
        row(
            ui,
            "Clock lock",
            format!("CDJ {n} \u{00b7} {:.1} ms rms", s.lock_rms_ms),
            theme::LIVE,
        );
    }
    if s.status.dropped > 0 || s.status.parse_errors > 0 {
        row(
            ui,
            "Packets",
            format!(
                "{} rx \u{00b7} {} dropped \u{00b7} {} bad",
                s.status.received, s.status.dropped, s.status.parse_errors
            ),
            theme::WARNING,
        );
    }
}

/// Sub-heading inside the Show card. Not a nested `section_card` — cards
/// inside cards is the "disclosure as layout" pattern 006 §B4 flagged.
fn group_label(ui: &mut Ui, text: &str) {
    ui.label(
        egui::RichText::new(text)
            .small()
            .strong()
            .color(theme::TEXT_SECONDARY),
    );
}
