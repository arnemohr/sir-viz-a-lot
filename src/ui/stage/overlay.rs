//! 007-T0.5 — [`StageOverlay`]: everything drawn on, or grabbed inside, the
//! output frame.
//!
//! An overlay is the stage's plug-in point. It gets the frame rect and the
//! read-only [`StageCx`] for painting, and the full [`SectionCx`] for input so
//! it can push mutations and change the selection. Two rules make them
//! composable:
//!
//! * **Paint is read-only.** `paint` takes `&self` and `&StageCx`; an overlay
//!   that needs to change something does it in `input`, next frame's paint
//!   reflects it. Painting and mutating in one pass is how the v3 canvas ended
//!   up drawing every layer's mask every frame regardless of mode (006 §B3).
//! * **Input is first-come.** Overlays are offered input in reverse
//!   registration order and the first one returning `true` consumes the
//!   gesture. Register specific grabs (a warp handle, a fixture corner) after
//!   general ones (layer body drag).

use egui::{Painter, Rect, Response};

use crate::project::schema::Project;
use crate::ui::{SectionCx, Selection};
use crate::windows::scene_editor::{self, EditMode, SceneEditorState};

/// Read-only view of the stage, for the paint pass.
pub struct StageCx<'a> {
    pub project: &'a Project,
    /// Session state the pre-007 painters read (drag in flight, previous mode).
    pub scene: &'a SceneEditorState,
    pub selection: Selection,
    pub mode: EditMode,
    /// Stage zoom / pan, for overlays that need to scale their hit radius or
    /// handle size with the view. 007-T3.3's `WarpGrid` overlay reads `zoom`
    /// to grow the painted (not hit-tested) handle radius below 1x.
    pub zoom: f32,
    #[allow(dead_code)]
    pub pan: egui::Vec2,
    /// 007-T2.5 — this frame's live rig simulation (`ControlPanelInputs::rig_frame`),
    /// cloned once per frame (a refcount bump) so the rig overlay's paint
    /// pass can read it without threading `ControlPanelInputs` through
    /// `StageCx` wholesale. `None` before the first `RigRuntime::tick` or
    /// with an empty rig.
    pub rig_frame: Option<std::sync::Arc<crate::rig::runtime::RigFrame>>,
    /// 007-T2.6/T2.5 — the fixture mid-"Identify"-flash this frame, if any
    /// (already resolved through [`crate::ui::identify_active`] so the
    /// overlay doesn't need a wall-clock read of its own).
    pub identify: Option<crate::rig::schema::RigFixtureId>,
    /// 007-T2.6/T2.5 — universes the operator has toggled to blackout from
    /// the Universe inspector section; the rig overlay paints their
    /// fixtures' pixels black regardless of the simulated colour.
    pub universe_blackout: &'a std::collections::HashSet<u16>,
    /// 007-T2.5 — "show rig pixels in Build" toggle (`UiState::show_rig_in_build`).
    /// When `false`, the rig overlay paints nothing outside Rig mode /
    /// a fixture selection.
    pub show_rig_in_build: bool,
    /// 007-T3.2 — the in-progress mask-draw session (`UiState::mask_draw`),
    /// if any. Read by `stage::mask_draw::MaskDrawOverlay`'s paint pass.
    pub mask_draw: Option<&'a crate::ui::stage::mask_draw::MaskDraw>,
    /// 007-T3.2 — `UiState::selected_mask_node`: which `MaskGraph` node the
    /// Mask section's node list has selected, if any. Read by `MaskOverlay`
    /// to mark that node `ACCENT` and show its vertex handles.
    pub selected_mask_node: Option<crate::project::schema::NodeId>,
}

/// One drawable / grabbable layer of the stage.
pub trait StageOverlay {
    /// Stable identifier (egui id-salts, logs).
    #[allow(dead_code)] // read once overlays own egui widgets / get logged (T1.4+)
    fn id(&self) -> &'static str;

    /// Whether this overlay participates at all, given the mode and selection.
    /// Returning `false` skips both paint and input.
    fn active(&self, mode: EditMode, sel: &Selection) -> bool;

    /// Draw. Must not mutate anything.
    fn paint(&self, painter: &Painter, frame: Rect, cx: &StageCx);

    /// Handle pointer input. Return `true` to consume the gesture and stop
    /// overlays below from seeing it.
    fn input(&mut self, resp: &Response, frame: Rect, cx: &mut SectionCx) -> bool;
}

// ---------------------------------------------------------------------------
// Placeholder overlays — thin wrappers over the pre-007 painters.
// ---------------------------------------------------------------------------

/// Every enabled layer's bounding-box outline. 007-T1.4 replaced the
/// per-layer `LAYER_PALETTE` colouring with spec §3.2's "selected in accent,
/// everything else ghosted at 25%" — see `scene_editor::paint_layer_outlines`.
pub struct LayerOutlines;

impl StageOverlay for LayerOutlines {
    fn id(&self) -> &'static str {
        "layer_outlines"
    }
    fn active(&self, _mode: EditMode, _sel: &Selection) -> bool {
        true
    }
    fn paint(&self, painter: &Painter, frame: Rect, cx: &StageCx) {
        scene_editor::paint_layer_outlines(cx.project, cx.scene, painter, frame);
    }
    fn input(&mut self, _resp: &Response, _frame: Rect, _cx: &mut SectionCx) -> bool {
        false
    }
}

/// Mask polygons + vertices. 007-T1.4 fixed 006 §B3's "polygon soup" (every
/// layer's mask, one purple, every frame) via
/// `scene_editor::emphasis_for`: outside Mask mode nothing is drawn; inside
/// it the selected layer is full-accent with handles, everything else is a
/// dimmed violet hint with no handles.
///
/// `active` stays `true` in every mode (not gated on `EditMode::Mask`) so
/// `SceneInput`'s click-to-select still finds a mask vertex from Layer mode
/// and jumps into Mask mode for it (spec §3.3) — that hit-test lives in
/// `handle_scene_input`, independent of whether this overlay paints
/// anything this frame.
pub struct MaskOverlay;

impl StageOverlay for MaskOverlay {
    fn id(&self) -> &'static str {
        "mask"
    }
    fn active(&self, _mode: EditMode, _sel: &Selection) -> bool {
        true
    }
    fn paint(&self, painter: &Painter, frame: Rect, cx: &StageCx) {
        scene_editor::paint_mask_overlays(
            cx.project,
            cx.scene,
            cx.mode,
            painter,
            frame,
            cx.selected_mask_node,
        );
    }
    fn input(&mut self, _resp: &Response, _frame: Rect, _cx: &mut SectionCx) -> bool {
        false
    }
}

/// Warp grid + corner handles + the magnetic-snap indicator, for the selected
/// layer. Warp mode only, so other layers' grids never clutter the frame.
pub struct WarpGrid;

impl StageOverlay for WarpGrid {
    fn id(&self) -> &'static str {
        "warp_grid"
    }
    fn active(&self, mode: EditMode, _sel: &Selection) -> bool {
        mode == EditMode::Warp
    }
    fn paint(&self, painter: &Painter, frame: Rect, cx: &StageCx) {
        if let Some(idx) = cx.selection.layer_index() {
            scene_editor::paint_warp_grid_overlay(
                cx.project, idx, cx.scene, painter, frame, cx.zoom,
            );
        }
        scene_editor::paint_warp_snap_indicator(cx.project, cx.scene, painter, frame);
    }
    fn input(&mut self, _resp: &Response, _frame: Rect, _cx: &mut SectionCx) -> bool {
        false
    }
}

/// Direct manipulation: click to select, drag to move / scale / rotate, drag a
/// warp corner or mask vertex. Wraps `scene_editor::handle_scene_input`, which
/// owns the drag-session state machine and emits a mutation on drag-stop.
///
/// Registered last so it is offered input *first* — it is the overlay that
/// knows which sub-object the pointer is over.
pub struct SceneInput;

impl StageOverlay for SceneInput {
    fn id(&self) -> &'static str {
        "scene_input"
    }
    fn active(&self, _mode: EditMode, _sel: &Selection) -> bool {
        true
    }
    fn paint(&self, _painter: &Painter, _frame: Rect, _cx: &StageCx) {}
    fn input(&mut self, resp: &Response, frame: Rect, cx: &mut SectionCx) -> bool {
        let (pointer, modifiers) = resp.ctx.input(|i| (i.pointer.hover_pos(), i.modifiers));
        let emitted =
            scene_editor::handle_scene_input(resp, cx.project, cx.scene, frame, pointer, modifiers);
        // Keep the frame-local snapshot in step with what the drag just did,
        // so the inspector rendered later this frame sees the same selection.
        cx.selection = cx.scene.selected;
        if let Some(m) = emitted {
            cx.push_mutation(m);
        }
        false
    }
}
