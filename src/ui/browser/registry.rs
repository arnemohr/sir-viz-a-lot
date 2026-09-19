//! 007-T0.5 — **the** browser registry. One line per section.
//!
//! Target shape (spec §3.2): `Layers · Rig · Cues`. The Rig section lands
//! with 007-T2.6; until then the tree is two sections deep.

use super::{BrowserSection, layers, legacy};

/// Construct the registered browser sections, top to bottom.
pub fn sections() -> Vec<Box<dyn BrowserSection>> {
    vec![
        Box::new(layers::LayersSection),
        Box::new(legacy::LegacyCues),
    ]
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn section_ids_are_unique() {
        let sections = sections();
        let mut ids: Vec<&str> = sections.iter().map(|s| s.id()).collect();
        ids.sort_unstable();
        let before = ids.len();
        ids.dedup();
        assert_eq!(before, ids.len(), "duplicate browser section id: {ids:?}");
    }
}
