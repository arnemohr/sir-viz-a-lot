//! 007-T0.5 / 007-T1.3 — **the** inspector registry. One line per section.
//!
//! Order here is render order in the panel, and the order is a layout
//! decision: it is the order an operator answers questions about a surface.
//!
//! ```text
//! Source · Look · Geometry · Mask · Bindings   → Layer / EffectNode / sub-objects
//! Cue                                          → Cue
//! Output                                       → Output
//! Show                                         → None
//! ```
//!
//! Still to land: `Fixture` + `Content` (→ `Fixture`) and `Universe`
//! (→ `Universe`) in 007-T2.6. Both are one file plus one line here.

use super::{
    InspectorSection, bindings::BindingsSection, cue::CueSection, geometry::GeometrySection,
    look::LookSection, mask::MaskSection, output::OutputSection, show::ShowSection,
    source::SourceSection,
};

/// Construct the registered sections, in render order.
///
/// Rebuilt every frame: sections are zero-sized and any state worth keeping
/// lives in egui memory or `UiState`, keyed off `InspectorSection::id`, so
/// this is a handful of `Box::new`s and not a cache to invalidate.
pub fn sections() -> Vec<Box<dyn InspectorSection>> {
    vec![
        Box::new(SourceSection),
        Box::new(LookSection),
        Box::new(GeometrySection),
        Box::new(MaskSection),
        Box::new(BindingsSection),
        Box::new(CueSection),
        Box::new(OutputSection),
        Box::new(ShowSection),
    ]
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::project::schema::{
        BezierHandleDir, BlendMode, LayerConfig, LayerKind, Project, WarpMesh,
    };
    use crate::rig::schema::RigFixtureId;
    use crate::ui::Selection;

    fn project_with(layers: usize, cues: usize) -> Project {
        let mut p = Project::default();
        for i in 0..layers {
            p.layers.push(LayerConfig {
                id: format!("layer_{i}"),
                name: None,
                kind: LayerKind::Ndi {
                    source_name: "cam".to_string(),
                },
                enabled: true,
                transform: Default::default(),
                effects: Vec::new(),
                blend_mode: BlendMode::Normal,
                opacity: 1.0,
                warp: WarpMesh::identity(),
                muted: false,
                bezier_mesh: None,
                mask_graph: None,
            });
        }
        for i in 0..cues {
            p.cues.push(crate::project::schema::Cue::new(
                format!("Cue {i}"),
                serde_json::Value::Null,
                None,
            ));
        }
        p
    }

    #[test]
    fn section_ids_are_unique() {
        let sections = sections();
        let mut ids: Vec<&str> = sections.iter().map(|s| s.id()).collect();
        ids.sort_unstable();
        let before = ids.len();
        ids.dedup();
        assert_eq!(before, ids.len(), "duplicate inspector section id: {ids:?}");
    }

    #[test]
    fn section_glyphs_are_unique() {
        // The collapsed rail is *only* glyphs; two sections sharing one makes
        // the rail unreadable.
        let sections = sections();
        let mut glyphs: Vec<&str> = sections.iter().map(|s| s.glyph()).collect();
        glyphs.sort_unstable();
        let before = glyphs.len();
        glyphs.dedup();
        assert_eq!(before, glyphs.len(), "duplicate section glyph: {glyphs:?}");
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

    /// The `applies()` matrix, spelled out. Spec §4's table is the contract;
    /// this is that table as an assertion, so a section that quietly widens
    /// or narrows its filter fails here rather than in a driven capture.
    #[test]
    fn applies_matrix_matches_spec_4() {
        let p = project_with(1, 1);
        let selections: [(Selection, &[&str]); 10] = [
            (Selection::None, &["show"]),
            (
                Selection::Layer(0),
                &["source", "look", "geometry", "mask", "bindings"],
            ),
            (
                Selection::WarpCorner {
                    layer: 0,
                    corner: (0, 0),
                },
                &["geometry"],
            ),
            (
                Selection::BezierHandle {
                    layer: 0,
                    anchor: (0, 0),
                    dir: BezierHandleDir::Horizontal,
                },
                &["geometry"],
            ),
            (
                Selection::MaskVertex {
                    layer: 0,
                    vertex: 0,
                },
                &["mask"],
            ),
            (
                Selection::EffectNode { layer: 0, node: 0 },
                &["look", "bindings"],
            ),
            (Selection::Cue(0), &["cue"]),
            (Selection::Output(0), &["output"]),
            // Fixture / Universe are 007-T2.6; nothing applies yet, and the
            // panel's empty state says so rather than showing layer controls.
            (Selection::Fixture(RigFixtureId(1)), &[]),
            (Selection::Universe(1), &[]),
        ];

        for (sel, expected) in selections {
            let got: Vec<&str> = sections()
                .iter()
                .filter(|s| s.applies(&sel, &p))
                .map(|s| s.id())
                .collect();
            assert_eq!(
                got, expected,
                "applies() mismatch for {sel:?}: got {got:?}, expected {expected:?}",
            );
        }
    }

    /// Out-of-range indices must filter *everything* out. A stale selection
    /// (layer deleted, cue removed) would otherwise index-panic inside a
    /// section body.
    #[test]
    fn out_of_range_selections_apply_to_nothing() {
        let p = project_with(1, 1);
        for sel in [
            Selection::Layer(9),
            Selection::MaskVertex {
                layer: 9,
                vertex: 0,
            },
            Selection::EffectNode { layer: 9, node: 0 },
            Selection::WarpCorner {
                layer: 9,
                corner: (0, 0),
            },
            Selection::Cue(9),
            Selection::Output(9),
        ] {
            let got: Vec<&str> = sections()
                .iter()
                .filter(|s| s.applies(&sel, &p))
                .map(|s| s.id())
                .collect();
            assert!(got.is_empty(), "{sel:?} still matched {got:?}");
        }
    }
}
