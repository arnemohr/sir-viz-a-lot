//! 007-T0.5 — placeholder browser sections.
//!
//! The Layers placeholder (`LegacyLayers`, wrapping `windows/layer_strip.rs`)
//! is gone as of 007-T1.2 — see `ui/browser/layers.rs` (kind glyph,
//! `display_name()`, inline rename, drag reorder) — and `layer_strip.rs`
//! itself is deleted.
//!
//! [`LegacyCues`] is a stub: the cue tiles still live in the bottom strip, and
//! the real Cues section (numbered rows with idle / NEXT / LIVE state) is
//! 007-T1.6. It exists now so the tree has its third branch and the empty
//! state is written.

use super::{BrowserSection, empty_state};
use crate::ui::SectionCx;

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
