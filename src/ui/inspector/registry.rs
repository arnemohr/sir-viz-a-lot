//! 007-T0.5 / 007-T1.3 — **the** inspector registry. One line per section.
//!
//! Order here is render order in the panel, and the order is a layout
//! decision: it is the order an operator answers questions about a surface.
//!
//! ```text
//! Source · Look · Geometry · Mask · Bindings   → Layer / EffectNode / sub-objects
//! Fixture · Content · Bindings                 → Fixture (Bindings: 009-T5.4b)
//! Universe                                     → Universe
//! Cue                                          → Cue
//! Output                                       → Output
//! Show                                         → None
//! ```
//!
//! `Fixture`/`Content`/`Universe` landed in 007-T2.6.

use super::{
    InspectorSection, bindings::BindingsSection, content::ContentSection, cue::CueSection,
    fixture::FixtureSection, geometry::GeometrySection, look::LookSection, mask::MaskSection,
    output::OutputSection, show::ShowSection, source::SourceSection, universe::UniverseSection,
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
        Box::new(FixtureSection),
        Box::new(ContentSection),
        // After Content so a fixture reads Fixture · Content · Bindings;
        // no layer selection matches Fixture/Content, so a layer still
        // reads Source · Look · Geometry · Mask · Bindings (009-T5.4b).
        Box::new(BindingsSection),
        Box::new(UniverseSection),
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
                outputs: Default::default(),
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

    /// [`project_with`] plus one patched fixture (id 1) and one universe
    /// (id 1), for exercising `Selection::Fixture`/`Selection::Universe`.
    fn project_with_rig(layers: usize, cues: usize) -> Project {
        use crate::rig::schema::{
            FixtureContent, FixtureKind, Patch, Placement, RigFixture, UniverseConfig,
        };

        let mut p = project_with(layers, cues);
        p.rig.universes.push(UniverseConfig {
            id: 1,
            ..Default::default()
        });
        p.rig.fixtures.push(RigFixture {
            id: RigFixtureId(1),
            name: "Strip 1".to_string(),
            kind: FixtureKind::Strip {
                count: 60,
                reverse: false,
            },
            patch: Patch {
                universe: 1,
                ..Default::default()
            },
            placement: Placement::default(),
            content: FixtureContent::default(),
            enabled: true,
        });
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
        let p = project_with_rig(1, 1);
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
            // 007-T2.6 — a fixture/universe that actually exists in the rig.
            // 009-T5.4b — strip-effect params are bindable.
            (
                Selection::Fixture(RigFixtureId(1)),
                &["fixture", "content", "bindings"],
            ),
            (Selection::Universe(1), &["universe"]),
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
            // A fixture/universe id that doesn't exist in an empty rig.
            Selection::Fixture(RigFixtureId(1)),
            Selection::Universe(1),
        ] {
            let got: Vec<&str> = sections()
                .iter()
                .filter(|s| s.applies(&sel, &p))
                .map(|s| s.id())
                .collect();
            assert!(got.is_empty(), "{sel:?} still matched {got:?}");
        }
    }

    /// A fixture/universe id that exists in the rig, but isn't the one
    /// being selected, must still filter out (stale selection after a
    /// remove — same guard as `out_of_range_selections_apply_to_nothing`).
    #[test]
    fn unknown_fixture_and_universe_ids_apply_to_nothing() {
        let p = project_with_rig(1, 1);
        for sel in [
            Selection::Fixture(RigFixtureId(99)),
            Selection::Universe(99),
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
