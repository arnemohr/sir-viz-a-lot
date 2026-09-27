//! 007-T0.5 — the left **browser** and the [`BrowserSection`] registry.
//!
//! "Everything lives in a tree" (006 §C5): Layers, Rig, Cues — one panel,
//! collapsible sections, drag to reorder. It replaces the 136 px layer strip,
//! which could show a colour block and a truncated internal id and had no room
//! to grow into outputs / fixtures / universes (006 §B2).
//!
//! Sections are registered exactly like inspector sections — one file, one
//! line in [`registry`] — and share the same [`SectionCx`], so a browser row
//! that changes the selection uses `cx.select(..)` and every other region
//! follows in the same frame.
//!
//! Unlike the inspector, browser sections are **not** filtered by selection:
//! the tree always shows everything. A section that has nothing to list shows
//! an empty state whose copy names the next action (spec §8).

pub mod cues;
#[cfg(feature = "djlink")]
pub mod decks;
pub mod layers;
pub mod registry;
pub mod rig;

use crate::ui::SectionCx;
use crate::ui::primitives;
use crate::windows::theme;

/// One collapsible section of the browser tree.
pub trait BrowserSection {
    /// Stable id-salt for the section's open/closed state.
    fn id(&self) -> &'static str;
    /// Operator-facing heading.
    fn title(&self) -> &str;
    /// Whether the section starts expanded.
    fn default_open(&self) -> bool {
        true
    }
    /// Render the rows.
    fn show(&mut self, ui: &mut egui::Ui, cx: &mut SectionCx);
}

/// The registered browser sections, top to bottom.
pub fn registry() -> Vec<Box<dyn BrowserSection>> {
    registry::sections()
}

/// Render the browser body. Call inside the left `SidePanel`.
pub fn show_browser(ui: &mut egui::Ui, cx: &mut SectionCx) {
    egui::ScrollArea::vertical()
        .id_salt("rmap_browser_scroll")
        .auto_shrink([false, false])
        .show(ui, |ui| {
            let mut sections = registry();
            for section in sections.iter_mut() {
                let (id, title, open) = (
                    section.id(),
                    section.title().to_string(),
                    section.default_open(),
                );
                primitives::section_card(ui, id, &title, open, |ui| section.show(ui, cx));
            }
        });
}

/// Empty-state copy for a browser section. Spec §8: "Empty states carry the
/// next action in copy" — never a bare "No items".
pub fn empty_state(ui: &mut egui::Ui, copy: &str) {
    ui.add_space(theme::SP_1);
    ui.label(
        egui::RichText::new(copy)
            .small()
            .color(theme::TEXT_TERTIARY),
    );
    ui.add_space(theme::SP_1);
}
