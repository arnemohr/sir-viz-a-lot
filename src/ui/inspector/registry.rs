//! 007-T0.5 — **the** inspector registry. One line per section.
//!
//! Order here is render order in the panel. Keep the most specific section
//! first: when a mask vertex is selected, its read-out should sit above the
//! owning layer's controls, not below them.
//!
//! The target shape (spec §4) is:
//!
//! ```text
//! Source · Look · Geometry · Mask · Bindings   → Layer / EffectNode
//! Fixture · Content                            → Fixture
//! Universe                                     → Universe
//! Cue                                          → Cue
//! Output                                       → Output
//! Show                                         → None
//! ```
//!
//! Wave 1 (T1.3) and Wave 2 (T2.6) land those one at a time, each replacing a
//! slice of the `Legacy*` placeholders below.

use super::{InspectorSection, legacy};

/// Construct the registered sections, in render order.
///
/// Rebuilt every frame: sections are zero-sized placeholders and any state
/// worth keeping lives in egui memory keyed off `InspectorSection::id`, so
/// this is three `Box::new`s, not a cache to invalidate.
pub fn sections() -> Vec<Box<dyn InspectorSection>> {
    vec![
        Box::new(legacy::LegacySelectionDetails),
        Box::new(legacy::LegacyLayerControls),
        Box::new(legacy::LegacyOutput),
        Box::new(legacy::LegacyShow),
    ]
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::project::schema::Project;
    use crate::ui::Selection;

    #[test]
    fn section_ids_are_unique() {
        let sections = sections();
        let mut ids: Vec<&str> = sections.iter().map(|s| s.id()).collect();
        ids.sort_unstable();
        let before = ids.len();
        ids.dedup();
        assert_eq!(before, ids.len(), "duplicate inspector section id: {ids:?}");
    }

    /// The inspector is never empty: an empty `Selection` must still produce
    /// the Show state, or the operator gets a blank right-hand panel.
    #[test]
    fn empty_selection_still_has_a_section() {
        let project = Project::default();
        let sections = sections();
        assert!(
            sections
                .iter()
                .any(|s| s.applies(&Selection::None, &project)),
            "no section applies to Selection::None",
        );
    }
}
