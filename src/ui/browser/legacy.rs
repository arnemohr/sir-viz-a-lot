//! 007-T0.5 — placeholder browser sections.
//!
//! [`LegacyLayers`] wraps the pre-007 `layer_strip` rows so the shell can land
//! without losing eye / solo / mute / reorder; 007-T1.2 replaces it with
//! `ui/browser/layers.rs` (kind glyph, `display_name()`, inline rename, drag
//! reorder) and deletes `windows/layer_strip.rs`.
//!
//! [`LegacyCues`] is a stub: the cue tiles still live in the bottom strip, and
//! the real Cues section (numbered rows with idle / NEXT / LIVE state) is
//! 007-T1.6. It exists now so the tree has its third branch and the empty
//! state is written.

use super::{BrowserSection, empty_state};
use crate::ui::SectionCx;

/// Height of one `layer_strip` row: a 36 px thumbnail plus its controls and
/// the 2 px inter-row gap the strip sets.
const LEGACY_ROW_H: f32 = 58.0;
/// Ceiling so a 20-layer show still leaves room for the Cues section.
const MAX_LEGACY_STRIP_H: f32 = 340.0;

/// Wraps `windows::layer_strip::show`.
pub struct LegacyLayers;

impl BrowserSection for LegacyLayers {
    fn id(&self) -> &'static str {
        "legacy_layers"
    }
    fn title(&self) -> &str {
        "Layers"
    }
    fn show(&mut self, ui: &mut egui::Ui, cx: &mut SectionCx) {
        if cx.project.layers.is_empty() {
            empty_state(
                ui,
                "No layers yet. Drop a photo, video or SVG on the stage.",
            );
            return;
        }
        // `layer_strip::show` wraps its rows in a `ScrollArea` with
        // `auto_shrink([false, false])` — as a side panel of its own that was
        // right, but inside a browser section it claims the entire column and
        // pushes every section below it off-screen. Bound the height to what
        // the rows actually need (capped) so Cues stays reachable. 007-T1.2's
        // real Layers section drops the inner scroll area entirely.
        let rows = cx.project.layers.len() as f32;
        let height = (rows * LEGACY_ROW_H).min(MAX_LEGACY_STRIP_H);
        ui.allocate_ui(egui::vec2(ui.available_width(), height), |ui| {
            crate::windows::layer_strip::show(ui, cx.project, cx.panel, cx.scene);
        });
    }
}

/// Stub for the Cues section (007-T1.6).
pub struct LegacyCues;

impl BrowserSection for LegacyCues {
    fn id(&self) -> &'static str {
        "legacy_cues"
    }
    fn title(&self) -> &str {
        "Cues"
    }
    fn default_open(&self) -> bool {
        false
    }
    fn show(&mut self, ui: &mut egui::Ui, cx: &mut SectionCx) {
        if cx.project.cues.is_empty() {
            empty_state(
                ui,
                "Save your first cue — arrange the stage, then press Save cue \
                 in the strip below.",
            );
            return;
        }
        empty_state(
            ui,
            "Cue rows land in 007-T1.6. Use the cue strip below the stage \
             for now.",
        );
    }
}
