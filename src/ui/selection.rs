//! 007-T0.5 — the unified [`Selection`] (spec `007-ui-overhaul.md` §3.3).
//!
//! **One value, three readers.** The browser, the stage and the inspector all
//! read and write this single enum; none of them keeps a private "what is
//! highlighted" field. Anything that looks like a second selection (a
//! `selected_layer: usize`, a `highlighted_cue`, a per-panel `active_row`) is a
//! bug waiting to desync — derive it from here instead
//! ([`Selection::layer_index`] exists for exactly that reason).
//!
//! Its storage today is [`crate::windows::scene_editor::SceneEditorState::selected`];
//! `SectionCx` hands sections a `Copy` snapshot plus `SectionCx::select` to
//! write it. Wave 1 may move the field onto `UiState` — every reader already
//! goes through the type, so that move is mechanical.

use crate::project::schema::BezierHandleDir;
use crate::rig::schema::RigFixtureId;
use crate::windows::scene_editor::EditMode;

/// What the operator currently has selected, anywhere in the workspace.
///
/// Single-select by design; multi-select is out of scope for 007. Every
/// variant that lives *inside* a layer carries the layer index first, so
/// [`Selection::layer_index`] can answer "which layer is the operator working
/// on?" without the caller enumerating variants.
// `BezierHandle` (007-T3.1), `EffectNode` (T1.3), `Cue` (T1.6), `Fixture` and
// `Universe` (T2.5 / T2.6) are matched everywhere but constructed by surfaces
// that have not landed. Declaring the whole enum up front is the point: the
// shell, the registries and every `match` are written against the final shape
// once, so those tasks add a constructor and nothing else.
#[allow(dead_code)]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Selection {
    /// Nothing selected — the inspector shows the **Show** state
    /// (master trims, outputs, Art-Net, project, diagnostics).
    #[default]
    None,
    /// A layer, by index into `Project.layers`.
    Layer(usize),
    /// One warp-grid control point. `corner` is `(row, col)` into
    /// `LayerConfig.warp.grid` — the mesh is `rows × cols` (up to 8 × 8),
    /// so a corner needs both indices, not a single 0–3 ordinal.
    WarpCorner {
        layer: usize,
        corner: (usize, usize),
    },
    /// One bezier tangent handle. `anchor` is `(row, col)` into
    /// `BezierMesh.anchors`; `dir` picks the horizontal or vertical slot.
    BezierHandle {
        layer: usize,
        anchor: (usize, usize),
        dir: BezierHandleDir,
    },
    /// One vertex of a layer's **legacy** mask polygon
    /// (`WarpMesh.mask_polygon` — `LayerConfig.mask_graph` is `None`).
    MaskVertex { layer: usize, vertex: usize },
    /// One vertex of a polygon node inside a layer's `MaskGraph`
    /// (007-T3.2). Kept as a separate variant from [`Selection::MaskVertex`]
    /// rather than adding a `node` field to it: `MaskVertex` is constructed
    /// by name in files outside this task's scope (`ui/topbar.rs`,
    /// `windows/control_panel.rs`), and giving it a new mandatory field
    /// would break every one of those call sites in the same diff. A
    /// parallel variant is the smaller, safer change.
    MaskGraphVertex {
        layer: usize,
        node: crate::project::schema::NodeId,
        vertex: usize,
    },
    /// One node of a layer's Look chain (`LayerConfig.effects`).
    EffectNode { layer: usize, node: usize },
    /// A cue, by index into `Project.cues`.
    Cue(usize),
    /// An output target, by index into `Project.output_targets`.
    Output(usize),
    /// A rig fixture, by its stable id.
    Fixture(RigFixtureId),
    /// A DMX universe, by its universe number.
    Universe(u16),
}

impl Selection {
    /// `true` when nothing is selected. Prefer this over `== Selection::None`
    /// at call sites so the intent reads.
    pub fn is_none(self) -> bool {
        matches!(self, Selection::None)
    }

    /// `true` when *something* is selected.
    pub fn is_some(self) -> bool {
        !self.is_none()
    }

    /// The layer this selection belongs to, if any.
    ///
    /// Every intra-layer variant (warp corner, bezier handle, mask vertex,
    /// effect node) answers with its owning layer, so a section that edits
    /// "the current layer" does not need to know which sub-object put it
    /// there. Cue / Output / Fixture / Universe / None answer `None`.
    pub fn layer_index(self) -> Option<usize> {
        match self {
            Selection::Layer(i)
            | Selection::WarpCorner { layer: i, .. }
            | Selection::BezierHandle { layer: i, .. }
            | Selection::MaskVertex { layer: i, .. }
            | Selection::MaskGraphVertex { layer: i, .. }
            | Selection::EffectNode { layer: i, .. } => Some(i),
            Selection::None
            | Selection::Cue(_)
            | Selection::Output(_)
            | Selection::Fixture(_)
            | Selection::Universe(_) => None,
        }
    }

    /// The [`EditMode`] this selection implies, if selecting it should switch
    /// the stage into a different mode (spec §3.3: "Selecting a fixture
    /// switches to Rig mode; selecting a mask vertex switches to Mask mode").
    ///
    /// Returns `None` when the selection is mode-agnostic — the caller then
    /// leaves the current mode alone rather than snapping back to `Layer`.
    pub fn implies_mode(self) -> Option<EditMode> {
        match self {
            Selection::MaskVertex { .. } | Selection::MaskGraphVertex { .. } => {
                Some(EditMode::Mask)
            }
            Selection::WarpCorner { .. } | Selection::BezierHandle { .. } => Some(EditMode::Warp),
            Selection::Fixture(_) | Selection::Universe(_) => Some(EditMode::Rig),
            Selection::None
            | Selection::Layer(_)
            | Selection::EffectNode { .. }
            | Selection::Cue(_)
            | Selection::Output(_) => None,
        }
    }

    /// Short kind label for the inspector header ("Layer", "Mask vertex", …).
    pub fn kind_label(self) -> &'static str {
        match self {
            Selection::None => "Show",
            Selection::Layer(_) => "Layer",
            Selection::WarpCorner { .. } => "Warp corner",
            Selection::BezierHandle { .. } => "Bezier handle",
            Selection::MaskVertex { .. } | Selection::MaskGraphVertex { .. } => "Mask vertex",
            Selection::EffectNode { .. } => "Effect",
            Selection::Cue(_) => "Cue",
            Selection::Output(_) => "Output",
            Selection::Fixture(_) => "Fixture",
            Selection::Universe(_) => "Universe",
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn layer_index_covers_every_intra_layer_variant() {
        assert_eq!(Selection::Layer(3).layer_index(), Some(3));
        assert_eq!(
            Selection::WarpCorner {
                layer: 2,
                corner: (1, 0)
            }
            .layer_index(),
            Some(2)
        );
        assert_eq!(
            Selection::BezierHandle {
                layer: 5,
                anchor: (0, 1),
                dir: BezierHandleDir::Horizontal,
            }
            .layer_index(),
            Some(5)
        );
        assert_eq!(
            Selection::MaskVertex {
                layer: 1,
                vertex: 7
            }
            .layer_index(),
            Some(1)
        );
        assert_eq!(
            Selection::EffectNode { layer: 4, node: 2 }.layer_index(),
            Some(4)
        );
    }

    #[test]
    fn layer_index_and_implies_mode_cover_mask_graph_vertex() {
        let sel = Selection::MaskGraphVertex {
            layer: 2,
            node: 3,
            vertex: 1,
        };
        assert_eq!(sel.layer_index(), Some(2));
        assert_eq!(sel.implies_mode(), Some(EditMode::Mask));
        assert_eq!(sel.kind_label(), "Mask vertex");
    }

    #[test]
    fn layer_index_is_none_for_non_layer_selections() {
        assert_eq!(Selection::None.layer_index(), None);
        assert_eq!(Selection::Cue(0).layer_index(), None);
        assert_eq!(Selection::Output(1).layer_index(), None);
        assert_eq!(Selection::Fixture(RigFixtureId(9)).layer_index(), None);
        assert_eq!(Selection::Universe(1).layer_index(), None);
    }

    #[test]
    fn implies_mode_matches_spec_3_3() {
        assert_eq!(
            Selection::MaskVertex {
                layer: 0,
                vertex: 0
            }
            .implies_mode(),
            Some(EditMode::Mask)
        );
        assert_eq!(
            Selection::WarpCorner {
                layer: 0,
                corner: (0, 0)
            }
            .implies_mode(),
            Some(EditMode::Warp)
        );
        assert_eq!(
            Selection::BezierHandle {
                layer: 0,
                anchor: (0, 0),
                dir: BezierHandleDir::Vertical,
            }
            .implies_mode(),
            Some(EditMode::Warp)
        );
        assert_eq!(
            Selection::Fixture(RigFixtureId(1)).implies_mode(),
            Some(EditMode::Rig)
        );
        assert_eq!(Selection::Universe(0).implies_mode(), Some(EditMode::Rig));
    }

    #[test]
    fn implies_mode_leaves_mode_agnostic_selections_alone() {
        // A layer / effect / cue / output selection must NOT snap the stage
        // out of whatever mode the operator is in.
        assert_eq!(Selection::None.implies_mode(), None);
        assert_eq!(Selection::Layer(0).implies_mode(), None);
        assert_eq!(
            Selection::EffectNode { layer: 0, node: 0 }.implies_mode(),
            None
        );
        assert_eq!(Selection::Cue(0).implies_mode(), None);
        assert_eq!(Selection::Output(0).implies_mode(), None);
    }

    #[test]
    fn default_is_none() {
        assert!(Selection::default().is_none());
        assert!(!Selection::default().is_some());
        assert!(Selection::Layer(0).is_some());
    }
}
