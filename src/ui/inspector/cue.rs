//! 007-T1.3 — **Cue**: name and timing for the selected cue.
//!
//! Spec §4 row 9. Pre-007 this was a resizable bottom `TopBottomPanel` that
//! appeared under the cue strip and ate up to 240 pt of stage height whenever
//! a cue was selected. Cues are objects like any other, so their detail
//! belongs where every other object's detail is (006 §C2, "one selection, one
//! inspector") — the bottom panel is deleted and the cue strip now just sets
//! `Selection::Cue(i)`.

use egui::Ui;

use crate::project::command::CueTimingSnapshot;
use crate::project::schema::{BpmQuantize, CueFireMode, Project, TimecodePosition};
use crate::ui::primitives;
use crate::ui::{SectionCx, Selection};
use crate::windows::theme;

use super::InspectorSection;

pub struct CueSection;

impl InspectorSection for CueSection {
    fn id(&self) -> &'static str {
        "cue"
    }
    fn title(&self) -> &str {
        "Cue"
    }
    fn glyph(&self) -> &'static str {
        "\u{25B8}" // ▸
    }
    fn applies(&self, sel: &Selection, p: &Project) -> bool {
        matches!(sel, Selection::Cue(i) if *i < p.cues.len())
    }
    fn show(&mut self, ui: &mut Ui, cx: &mut SectionCx) {
        let Selection::Cue(idx) = cx.selection else {
            return;
        };
        let Some(cue) = cx.project.cues.get(idx).cloned() else {
            return;
        };

        name_row(ui, cx, idx, &cue);
        timing_rows(ui, cx, idx, &cue);
        fire_mode_row(ui, cx, idx, &cue);
        quantize_row(ui, cx, idx, &cue);
        timecode_rows(ui, cx, idx, &cue);
        djlink_trigger_rows(ui, cx, idx, &cue);
    }
}

/// Push a `SetCueTiming` built by mutating a snapshot of the cue. Every
/// timing control edits one field of the same snapshot type, so this is the
/// single write path — undo restores the whole snapshot byte-equally.
fn push_timing(
    cx: &mut SectionCx,
    idx: usize,
    cue: &crate::project::schema::Cue,
    edit: impl FnOnce(&mut CueTimingSnapshot),
) {
    let mut snap = CueTimingSnapshot::from_cue(cue);
    edit(&mut snap);
    let m = cx.project.set_cue_timing_mutation(idx, snap);
    cx.push_mutation(m);
}

fn name_row(ui: &mut Ui, cx: &mut SectionCx, idx: usize, cue: &crate::project::schema::Cue) {
    let edit_id = ui.id().with(("rmap_cue_name", idx));
    let mut buf: String = ui
        .memory(|m| m.data.get_temp::<String>(edit_id))
        .unwrap_or_else(|| cue.name.clone());

    ui.horizontal(|ui| {
        ui.set_min_height(theme::ROW_H);
        ui.label(egui::RichText::new("Name").color(theme::TEXT_SECONDARY));
        let resp = ui.add(
            egui::TextEdit::singleline(&mut buf)
                .desired_width(f32::INFINITY)
                .hint_text("Cue name"),
        );
        if resp.changed() {
            ui.memory_mut(|m| m.data.insert_temp(edit_id, buf.clone()));
        }
        if resp.lost_focus() {
            ui.memory_mut(|m| m.data.remove::<String>(edit_id));
            let trimmed = buf.trim().to_string();
            if !trimmed.is_empty() && trimmed != cue.name {
                let m = cx.project.set_cue_name_mutation(idx, trimmed);
                cx.push_mutation(m);
            }
        }
    });
}

fn timing_rows(ui: &mut Ui, cx: &mut SectionCx, idx: usize, cue: &crate::project::schema::Cue) {
    if let Some(v) = primitives::drag_row(
        ui,
        &format!("cue_in_{idx}"),
        "In",
        cue.in_time_s,
        0.0..=60.0,
        " s",
        Some(0.0),
        None,
    ) {
        push_timing(cx, idx, cue, |s| s.in_time_s = v);
    }

    // Hold is `Option<f32>`: `None` is an indefinite hold, shown as ∞ rather
    // than a magic sentinel number in a spinner.
    let mut infinite = cue.hold_time_s.is_none();
    ui.horizontal(|ui| {
        ui.set_min_height(theme::ROW_H);
        ui.label(egui::RichText::new("Hold").color(theme::TEXT_SECONDARY));
        if ui
            .checkbox(&mut infinite, "\u{221E}")
            .on_hover_text("Hold until the next GO")
            .changed()
        {
            push_timing(cx, idx, cue, |s| {
                s.hold_time_s = if infinite { None } else { Some(0.0) };
            });
        }
    });
    if let Some(hold) = cue.hold_time_s {
        if let Some(v) = primitives::drag_row(
            ui,
            &format!("cue_hold_{idx}"),
            "Hold for",
            hold,
            0.0..=300.0,
            " s",
            Some(0.0),
            None,
        ) {
            push_timing(cx, idx, cue, |s| s.hold_time_s = Some(v));
        }
    }

    if let Some(v) = primitives::drag_row(
        ui,
        &format!("cue_out_{idx}"),
        "Out",
        cue.out_time_s,
        0.0..=60.0,
        " s",
        Some(0.0),
        None,
    ) {
        push_timing(cx, idx, cue, |s| s.out_time_s = v);
    }
}

fn fire_mode_row(ui: &mut Ui, cx: &mut SectionCx, idx: usize, cue: &crate::project::schema::Cue) {
    let current = cue.fire_mode;
    let mut staged: Option<CueFireMode> = None;
    ui.horizontal(|ui| {
        ui.set_min_height(theme::ROW_H);
        ui.label(egui::RichText::new("Fire").color(theme::TEXT_SECONDARY));
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            for (mode, label) in [
                (CueFireMode::Follow, "Follow"),
                (CueFireMode::GoOnTrigger, "Go"),
            ] {
                if ui.selectable_label(current == mode, label).clicked() {
                    staged = Some(mode);
                }
            }
        });
    });
    if let Some(new) = staged {
        if new != current {
            push_timing(cx, idx, cue, |s| s.fire_mode = new);
        }
    }
}

fn quantize_row(ui: &mut Ui, cx: &mut SectionCx, idx: usize, cue: &crate::project::schema::Cue) {
    let current = match cue.bpm_quantize {
        BpmQuantize::Off => 0u8,
        BpmQuantize::Bars(n) => n,
    };
    let mut staged: Option<u8> = None;
    ui.horizontal(|ui| {
        ui.set_min_height(theme::ROW_H);
        ui.label(egui::RichText::new("Quantize").color(theme::TEXT_SECONDARY));
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            for (bars, label) in [(8u8, "8"), (4, "4"), (2, "2"), (1, "1"), (0, "Off")] {
                if ui.selectable_label(current == bars, label).clicked() {
                    staged = Some(bars);
                }
            }
        });
    });
    if let Some(bars) = staged {
        if bars != current {
            push_timing(cx, idx, cue, |s| {
                s.bpm_quantize = if bars == 0 {
                    BpmQuantize::Off
                } else {
                    BpmQuantize::Bars(bars)
                };
            });
        }
    }
}

fn timecode_rows(ui: &mut Ui, cx: &mut SectionCx, idx: usize, cue: &crate::project::schema::Cue) {
    let mut enabled = cue.timecode_trigger.is_some();
    let pos = cue.timecode_trigger.unwrap_or(TimecodePosition {
        hh: 0,
        mm: 0,
        ss: 0,
        ff: 0,
    });
    ui.horizontal(|ui| {
        ui.set_min_height(theme::ROW_H);
        if ui.checkbox(&mut enabled, "Timecode").changed() {
            push_timing(cx, idx, cue, |s| {
                s.timecode_trigger = if enabled { Some(pos) } else { None };
            });
        }
        if !enabled {
            return;
        }
        let (mut hh, mut mm, mut ss, mut ff) = (pos.hh, pos.mm, pos.ss, pos.ff);
        let a = ui.add(egui::DragValue::new(&mut hh).range(0..=23u8).suffix("h"));
        let b = ui.add(egui::DragValue::new(&mut mm).range(0..=59u8).suffix("m"));
        let c = ui.add(egui::DragValue::new(&mut ss).range(0..=59u8).suffix("s"));
        let d = ui.add(egui::DragValue::new(&mut ff).range(0..=29u8).suffix("f"));
        if a.drag_stopped() || b.drag_stopped() || c.drag_stopped() || d.drag_stopped() {
            push_timing(cx, idx, cue, |s| {
                s.timecode_trigger = Some(TimecodePosition { hh, mm, ss, ff });
            });
        }
    });
}

/// 011-T3.4 — the cue's DJ Link trigger: what on the DJ network fires it.
/// Stored through `push_timing` (the whole-struct `CueTimingSnapshot`
/// Reverse), so it undoes like every other timing field.
fn djlink_trigger_rows(
    ui: &mut Ui,
    cx: &mut SectionCx,
    idx: usize,
    cue: &crate::project::schema::Cue,
) {
    use crate::modulators::djlink::DeckSel;
    use crate::project::schema::DjTrigger;

    #[derive(Clone, Copy, PartialEq)]
    enum Kind {
        Off,
        TrackChange,
        TrackMatch,
        OnAir,
        MasterChange,
        Phrase,
    }
    let kind = match &cue.djlink_trigger {
        None => Kind::Off,
        Some(DjTrigger::TrackChange { .. }) => Kind::TrackChange,
        Some(DjTrigger::TrackMatch { .. }) => Kind::TrackMatch,
        Some(DjTrigger::OnAir { .. }) => Kind::OnAir,
        Some(DjTrigger::MasterChange) => Kind::MasterChange,
        Some(DjTrigger::Phrase { .. }) => Kind::Phrase,
    };
    let label = |k: Kind| match k {
        Kind::Off => "Off",
        Kind::TrackChange => "Track change",
        Kind::TrackMatch => "Track match",
        Kind::OnAir => "On air",
        Kind::MasterChange => "Master change",
        Kind::Phrase => "Phrase",
    };
    let deck = match &cue.djlink_trigger {
        Some(DjTrigger::TrackChange { deck })
        | Some(DjTrigger::TrackMatch { deck, .. })
        | Some(DjTrigger::OnAir { deck }) => *deck,
        _ => DeckSel::Master,
    };
    let mut staged: Option<Option<DjTrigger>> = None;
    ui.horizontal(|ui| {
        ui.set_min_height(theme::ROW_H);
        ui.label(egui::RichText::new("DJ Link").color(theme::TEXT_SECONDARY))
            .on_hover_text(
                "Fire this cue from the DJ network. Needs Show \u{203A} DJ Link on; \
                 On air needs a DJM on the Link; Track match needs metadata; \
                 Phrase needs a rekordbox 6+ export. Quantize still applies.",
            );
        egui::ComboBox::from_id_salt(("cue_djl_kind", idx))
            .selected_text(label(kind))
            .show_ui(ui, |ui| {
                for k in [
                    Kind::Off,
                    Kind::TrackChange,
                    Kind::TrackMatch,
                    Kind::OnAir,
                    Kind::MasterChange,
                    Kind::Phrase,
                ] {
                    if ui.selectable_label(k == kind, label(k)).clicked() && k != kind {
                        staged = Some(match k {
                            Kind::Off => None,
                            Kind::TrackChange => Some(DjTrigger::TrackChange { deck }),
                            Kind::TrackMatch => Some(DjTrigger::TrackMatch {
                                deck,
                                title: String::new(),
                                artist: String::new(),
                                signature: None,
                            }),
                            Kind::OnAir => Some(DjTrigger::OnAir { deck }),
                            Kind::MasterChange => Some(DjTrigger::MasterChange),
                            Kind::Phrase => Some(DjTrigger::Phrase {
                                kind: "chorus".into(),
                            }),
                        });
                    }
                }
            });
        if matches!(kind, Kind::TrackChange | Kind::TrackMatch | Kind::OnAir) {
            let deck_label = |d: DeckSel| match d {
                DeckSel::Master => "master".to_string(),
                DeckSel::Any => "any".to_string(),
                DeckSel::Player(n) => format!("CDJ {n}"),
            };
            egui::ComboBox::from_id_salt(("cue_djl_deck", idx))
                .selected_text(deck_label(deck))
                .width(72.0)
                .show_ui(ui, |ui| {
                    let mut choices = vec![DeckSel::Master, DeckSel::Any];
                    choices.extend((1..=6).map(DeckSel::Player));
                    for d in choices {
                        if ui.selectable_label(d == deck, deck_label(d)).clicked() && d != deck {
                            let mut t = cue.djlink_trigger.clone();
                            match t.as_mut() {
                                Some(DjTrigger::TrackChange { deck })
                                | Some(DjTrigger::TrackMatch { deck, .. })
                                | Some(DjTrigger::OnAir { deck }) => *deck = d,
                                _ => {}
                            }
                            staged = Some(t);
                        }
                    }
                });
        }
    });
    match &cue.djlink_trigger {
        Some(DjTrigger::TrackMatch {
            deck,
            title,
            artist,
            signature,
        }) => {
            let (mut t, mut a) = (title.clone(), artist.clone());
            let rt = ui
                .horizontal(|ui| {
                    ui.label(egui::RichText::new("Title").color(theme::TEXT_SECONDARY));
                    ui.text_edit_singleline(&mut t)
                })
                .inner;
            let ra = ui
                .horizontal(|ui| {
                    ui.label(egui::RichText::new("Artist").color(theme::TEXT_SECONDARY));
                    ui.text_edit_singleline(&mut a)
                })
                .inner;
            if (rt.lost_focus() && t != *title) || (ra.lost_focus() && a != *artist) {
                staged = Some(Some(DjTrigger::TrackMatch {
                    deck: *deck,
                    title: t,
                    artist: a,
                    signature: signature.clone(),
                }));
            }
            if signature.is_some() {
                ui.weak("matched by track signature when the player reports one");
            }
        }
        Some(DjTrigger::Phrase { kind }) => {
            let mut k = kind.clone();
            ui.horizontal(|ui| {
                ui.label(egui::RichText::new("Phrase").color(theme::TEXT_SECONDARY));
                egui::ComboBox::from_id_salt(("cue_djl_phrase", idx))
                    .selected_text(k.clone())
                    .show_ui(ui, |ui| {
                        for p in ["intro", "verse", "chorus", "bridge", "outro", "up", "down"] {
                            ui.selectable_value(&mut k, p.to_string(), p);
                        }
                    });
            });
            if k != *kind {
                staged = Some(Some(DjTrigger::Phrase { kind: k }));
            }
        }
        _ => {}
    }
    if let Some(new) = staged {
        push_timing(cx, idx, cue, |s| s.djlink_trigger = new);
    }
}
