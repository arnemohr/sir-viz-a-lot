//! 011-T4.6 — the **Decks** browser section: what the Pioneer players on
//! the DJ Link are doing, at a glance (tempo, beat, master / on air, and the
//! loaded track once metadata arrives). Read-only; the settings live in
//! Show › DJ Link. Only present in builds with the `djlink` feature, and it
//! shows an empty state naming the next action while DJ Link is off.

use super::BrowserSection;
use crate::ui::SectionCx;
use crate::windows::theme;

pub struct DecksSection;

impl BrowserSection for DecksSection {
    fn id(&self) -> &'static str {
        "browser_decks"
    }

    fn title(&self) -> &str {
        "Decks"
    }

    fn default_open(&self) -> bool {
        false
    }

    fn show(&mut self, ui: &mut egui::Ui, cx: &mut SectionCx) {
        let Some(s) = cx.inputs.djlink.as_ref() else {
            ui.label(
                egui::RichText::new("DJ Link is off \u{2014} turn it on in Show \u{203A} DJ Link.")
                    .small()
                    .color(theme::TEXT_TERTIARY),
            );
            return;
        };
        if s.decks.is_empty() {
            ui.label(
                egui::RichText::new("No players seen yet.")
                    .small()
                    .color(theme::TEXT_TERTIARY),
            );
            return;
        }
        for d in &s.decks {
            ui.horizontal(|ui| {
                ui.set_min_height(theme::ROW_H);
                let glyph = if d.playing { "\u{25b6}" } else { "\u{23f8}" };
                let color = if s.locked_to == Some(d.number) {
                    theme::LIVE
                } else if d.playing {
                    theme::TEXT_PRIMARY
                } else {
                    theme::TEXT_TERTIARY
                };
                ui.label(
                    egui::RichText::new(format!("{glyph} {}", d.number))
                        .monospace()
                        .color(color),
                );
                if let Some(bpm) = d.bpm {
                    ui.label(
                        egui::RichText::new(format!("{bpm:.1}"))
                            .monospace()
                            .color(color),
                    );
                }
                if d.beat_in_bar > 0 {
                    // Four beat pips, the current one lit.
                    let pips: String = (1..=4)
                        .map(|b| {
                            if b == d.beat_in_bar {
                                '\u{25cf}'
                            } else {
                                '\u{00b7}'
                            }
                        })
                        .collect();
                    ui.label(egui::RichText::new(pips).monospace().color(color));
                }
                if d.master {
                    ui.label(egui::RichText::new("M").strong().color(theme::ACCENT));
                }
                if d.on_air {
                    ui.label(egui::RichText::new("AIR").small().color(theme::LIVE));
                }
            });
            if let Some(t) = &d.title {
                ui.label(egui::RichText::new(t).small().color(theme::TEXT_SECONDARY));
            }
            let pos = d
                .position_ms
                .map(|ms| format!("{}:{:02}", ms / 60_000, (ms / 1000) % 60));
            match (&d.phrase, pos) {
                (Some(p), Some(t)) => {
                    ui.label(
                        egui::RichText::new(format!("{t} \u{00b7} {p}"))
                            .small()
                            .color(theme::TEXT_TERTIARY),
                    );
                }
                (Some(p), None) => {
                    ui.label(egui::RichText::new(p).small().color(theme::TEXT_TERTIARY));
                }
                (None, Some(t)) => {
                    ui.label(egui::RichText::new(t).small().color(theme::TEXT_TERTIARY));
                }
                (None, None) => {}
            }
        }
    }
}
