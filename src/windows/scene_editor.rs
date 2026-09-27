//! Direct-manipulation scene editor (M10–M11) — the live preview's
//! click/drag handling.
//!
//! v2's headline operator move: click a layer in the Scene tab to select
//! it, drag to translate, modifier-drag to scale / rotate. The preview
//! itself is the input surface; the underlying `warp_rt` egui texture
//! is the visual.
//!
//! Hit-test priority (M11 will fill in the higher-priority entries):
//! 1. Warp corners   (small, precise — pick first)
//! 2. Mask vertices
//! 3. Source-rect corners
//! 4. Layer body     (largest hit area, picked last)
//!
//! Drag math uses the snapshot pattern: `DragSession.start_value` records
//! the project's state at drag-start, every frame computes "start +
//! cumulative delta" rather than accumulating per-frame deltas. Avoids the
//! float-drift bugs that haunt interactive editors.

use egui::Pos2;

use crate::effects::Effect;
use crate::modulators::Modulator;
use crate::project::schema::{LayerConfig, Project};
use crate::windows::theme::{
    ACCENT, ACCENT_DIM, GHOST_ALPHA, HANDLE_ACTIVE, HANDLE_DEFAULT, HANDLE_OUTLINE, MASK_EDGE,
    MESH_LINE, TEXT_SECONDARY,
};

/// Pixel radius for mask-vertex hit-testing in preview space (M11).
///
/// P1.UX: bumped 9 → 14. The painted handle is 5.5 px so the original
/// 9 px hit radius gave only 3.5 px of slop around the visible dot —
/// too tight to grab reliably on HiDPI, and the operator reported
/// off-by-a-pixel clicks falling through to the layer-body drag
/// (translating the image instead of moving the vertex). 14 px matches
/// the warp-corner hit radius's Fitts's-law intent — still well clear
/// of any neighbouring vertex in a typical polygon mask.
const MASK_HANDLE_HIT_PX: f32 = 14.0;
/// Pixel radius for the painted mask handle.
const MASK_HANDLE_DRAW_PX: f32 = 5.5;
/// Hit-test radius for warp grid corners. Same intent as
/// `MASK_HANDLE_HIT_PX` — Fitts's law on a HiDPI display. Stays well
/// under `WARP_SNAP_RADIUS_PX` so the magnetic-corner snap behaviour
/// at drag-end is unaffected.
const WARP_HANDLE_HIT_PX: f32 = 16.0;
/// Painted radius for warp grid handles. Slightly larger than the
/// mask-handle radius so the grippable target reads as a handle, not
/// a decoration.
const WARP_HANDLE_DRAW_PX: f32 = 7.0;
/// Distance to a mask edge that counts as "double-click on this edge"
/// for the insert-vertex gesture (M11).
const MASK_EDGE_HIT_PX: f32 = 7.0;
/// 003-T3.10 — pixel radius (in canvas-screen space) for the warp-
/// corner snap to one of the four framebuffer corners. Holding Shift
/// at drag-end bypasses the snap.
const WARP_SNAP_RADIUS_PX: f32 = 10.0;
/// 007-T3.3 — pixel threshold (screen-space) for the *continuous* drag-time
/// snap to the output frame edges and to the warp's other corners' x/y.
/// Deliberately smaller than `WARP_SNAP_RADIUS_PX` (the release-time
/// framebuffer-corner-only snap from T3.10, which is unchanged and coexists
/// with this one): this fires on every dragged frame, not just at release,
/// so a looser radius would make dragging near *any* other corner feel like
/// wading through mud. Holding `⌘` while dragging bypasses it.
const WARP_LIVE_SNAP_PX: f32 = 6.0;
/// The four framebuffer corners a warp grid vertex can snap to.
const FRAMEBUFFER_CORNERS: [[f32; 2]; 4] = [[0.0, 0.0], [1.0, 0.0], [1.0, 1.0], [0.0, 1.0]];

/// 007-T1.4 — hit-test radius for a stage handle, in **screen pixels**,
/// independent of stage zoom.
///
/// `MASK_HANDLE_HIT_PX` / `WARP_HANDLE_HIT_PX` are already screen-space
/// constants, not something to divide by `zoom`: `fit_rect`'s `zoom` scales
/// the *frame* (and everything painted in it, `to_screen`-mapped against
/// that same frame), and the pointer position handed to `hit_mask_vertex` /
/// `hit_warp_corner` is a real screen coordinate in that same post-zoom
/// space. So a fixed screen-px radius already tracks zoom correctly — a
/// handle painted at a constant screen size (`MASK_HANDLE_DRAW_PX`,
/// `WARP_HANDLE_DRAW_PX`) keeps a constant screen-px hit target. Shrinking
/// the radius by `zoom` would be backwards: it would make a zoomed-in handle
/// *harder* to grab exactly when the operator zoomed in to make it easier.
/// This function is the identity — its job is to give that invariant a name
/// and a test, not to change behaviour.
fn handle_hit_radius_px(base_px: f32) -> f32 {
    base_px
}

/// 003-T3.10 — return the closest framebuffer corner if `pos` is
/// within `WARP_SNAP_RADIUS_PX` (measured in screen pixels). `None`
/// otherwise. Used by the drag-end branch to decide whether to snap
/// the corner to integer coordinates.
pub fn snap_corner_target(pos: [f32; 2], preview_rect: egui::Rect) -> Option<[f32; 2]> {
    let r2 = WARP_SNAP_RADIUS_PX * WARP_SNAP_RADIUS_PX;
    let mut best: Option<(f32, [f32; 2])> = None;
    for corner in FRAMEBUFFER_CORNERS.iter() {
        let dx = (pos[0] - corner[0]) * preview_rect.width();
        let dy = (pos[1] - corner[1]) * preview_rect.height();
        let d2 = dx * dx + dy * dy;
        if d2 <= r2 && best.as_ref().map(|(b, _)| d2 < *b).unwrap_or(true) {
            best = Some((d2, *corner));
        }
    }
    best.map(|(_, c)| c)
}

// 007-T0.5 — the scene editor no longer owns a `Selection` type. The unified
// enum (spec §3.3) lives in `crate::ui::selection` and is shared by the
// browser, the stage and the inspector; the pre-007 `SourceRect` variant was
// never constructed (schema v4 removed source rects) and is gone with it.
pub use crate::ui::Selection;

/// Drag-time snapshot. Different selection types snapshot different
/// fields; one struct + one enum covers them so `handle_scene_input`
/// stays a single match.
#[derive(Debug, Clone)]
pub struct DragSession {
    pub start_screen: Pos2,
    pub kind: DragKind,
}

#[derive(Debug, Clone)]
pub enum DragKind {
    LayerTransform {
        mode: DragMode,
        /// 007-T3.4 — pre-drag whole-mesh snapshot (`warp` + `bezier_mesh`),
        /// captured at drag_started for the `TransformLayerMesh` Reverse
        /// storage (rule 3 — whole-snapshot). Placement is the mesh:
        /// `WarpRenderer::sync_from_layer` renders `bezier_mesh` whenever
        /// it is `Some` (always true post-v10-migration), so Layer-mode
        /// Translate / Scale / Rotate drags must move both mesh
        /// representations together or the render-authoritative one
        /// silently stops matching the legacy one dragged on screen.
        ///
        /// Replaces the pre-007-T3.4 `start_warp: WarpMesh` field, which
        /// only moved `warp.grid` — dead once `bezier_mesh` became the
        /// render-authoritative mesh (T4.2's report; see `LayerConfig::
        /// transform`'s doc comment in `schema.rs`). Also replaces the
        /// unused `start_translate` / `start_scale` / `start_rotate_deg`
        /// fields, remnants of the pre-003-T3.29 `Effect::Transform`
        /// placement model that the drag math already discarded.
        start_snapshot: crate::project::command::MeshSnapshot,
    },
    /// Mask polygon vertex move (M11). Captures the original normalized
    /// position so live drag is `start + delta_normalized`.
    MaskVertex {
        warp: usize,
        idx: usize,
        start_pos: [f32; 2],
    },
    /// 007-T3.2 — a vertex of a `MaskGraph` polygon node move. Same
    /// snapshot pattern as `MaskVertex`; the drag-stop mutation is a
    /// whole-graph `SetLayerMaskGraph` (rule 3) rather than
    /// `SetLayerMaskVertex`, since the vertex lives inside `Vec<MaskNode>`
    /// rather than a top-level `Vec<[f32; 2]>`.
    MaskGraphVertex {
        layer: usize,
        node: crate::project::schema::NodeId,
        idx: usize,
        start_pos: [f32; 2],
    },
    /// 003-T3.5 — warp corner move. `layer_idx` indexes
    /// `Project.layers`; `r`/`c` index `LayerConfig.warp.grid`.
    /// `start_pos` is the pre-drag normalized output-space position so
    /// the live drag is `start + delta_normalized`.
    WarpCorner {
        layer_idx: usize,
        r: usize,
        c: usize,
        start_pos: [f32; 2],
        /// 007-T3.1 — `true` when the drag started with Bezier editing
        /// active for this layer. Decides the drag-stop mutation:
        /// `MoveBezierAnchor` (propagates the anchor's tangent handles
        /// rigidly, so authored curvature survives the move) versus
        /// `SetLayerWarpCorner`. Both write `warp.grid` **and**
        /// `bezier_mesh.anchors`; the flag only picks which one owns the
        /// handles.
        bezier: bool,
        /// 007-T3.1 — the anchor's `(horizontal, vertical)` tangent
        /// slots as they were before the drag. The live preview offsets
        /// them by the running delta so the curve keeps its shape while
        /// the operator drags (matching what `MoveBezierAnchor` commits
        /// on release), and drag-stop restores them from here before
        /// emitting — otherwise the mutation would re-apply the delta on
        /// top of the already-moved preview values.
        start_handles: (
            crate::project::schema::BezierHandle,
            crate::project::schema::BezierHandle,
        ),
    },
    /// 007-T3.1 — one cubic tangent handle. `r`/`c` index the owning
    /// anchor, `dir` picks `handles_h` or `handles_v`. `start_pos` is
    /// the pre-drag slot value — `None` when the handle had never been
    /// set (the overlay paints it at its straight position), so undo
    /// returns it to "straight", not to a synthesised coordinate.
    BezierHandle {
        layer_idx: usize,
        r: usize,
        c: usize,
        dir: crate::project::schema::BezierHandleDir,
        start_pos: crate::project::schema::BezierHandle,
    },
}

/// 003-T3.7: canvas interaction mode. Each non-`Inspect` mode is
/// implicitly scoped to the selected layer — there is no global
/// warp or mask under v4 (T3.0a).
#[allow(dead_code)] // T3.4 wires Warp button; T3.5 reads Warp in corner-drag; T3.8 reads all for banner.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum EditMode {
    /// Default: drag/scale/rotate the selected layer's body.
    #[default]
    Layer,
    /// Edit the selected layer's warp grid corners. T3.5 wires the
    /// drag handler.
    Warp,
    /// Edit the selected layer's mask polygon. The existing mask-
    /// vertex drag in `handle_scene_input` already targets the
    /// selected layer's mask; T3.7 just gates the visual on this
    /// mode.
    Mask,
    /// 007-T0.5 — place and patch LED fixtures on the stage plan
    /// (spec §5.3). Declared now so the `V W M R` mode pills (007-T1.1)
    /// and `Selection::implies_mode` have a target; the overlay that
    /// makes it do anything lands in 007-T2.5.
    Rig,
    /// Selection only, no drag.
    Inspect,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DragMode {
    Translate,
    Scale,
    Rotate,
}

#[derive(Default)]
pub struct SceneEditorState {
    /// 007-T0.5 — the single source of truth for what the operator is
    /// working on, shared with the browser and the inspector. `Selection::None`
    /// is "nothing selected", not a missing value, so it is not an `Option`.
    pub selected: Selection,
    pub drag: Option<DragSession>,
    pub mode: EditMode,
    /// Last mode rendered — used by [`mode_banner`] to drive the cross-fade
    /// animation when the mode changes. Read by the banner-render path
    /// (T4.15 follow-up); the field stays in the struct because
    /// `SceneEditorState` is constructed by the launcher and the
    /// banner reads it transitively. Allow dead_code under
    /// `--all-features` until the read site is wired.
    #[allow(dead_code)]
    pub previous_mode: Option<EditMode>,
    /// 007-T3.3 — which axis-snap guide (if any) to paint this frame, set by
    /// the live warp-corner drag in [`handle_scene_input`] and read by
    /// [`paint_warp_snap_indicator`]. `None` outside an active, snapped
    /// corner drag.
    pub active_snap_guide: Option<SnapGuide>,
    /// 007-T3.1 — Bezier editing is armed: the Warp overlay paints tangent
    /// handles and the tessellated boundary curve, and handle drags are
    /// hit-testable.
    ///
    /// **Session state, not project state.** The warp *kind* is derived
    /// from the geometry ([`crate::project::schema::BezierMesh::is_straight`]),
    /// so there is nothing to persist: a mesh with authored curvature
    /// always shows its handles regardless of this flag (see
    /// [`bezier_editing_active`]). The flag exists only so the operator
    /// can arm handle editing on a mesh that is still straight — the
    /// Geometry section's `Corner-pin ↔ Bezier` toggle writes it.
    pub bezier_edit: bool,
}

/// 007-T3.1 — is the Bezier handle UI live for `layer_idx`?
///
/// True when the operator armed it (`scene.bezier_edit`) **or** the
/// layer's mesh already carries authored curvature — a curved mesh must
/// always show the handles that produced the curve, or the operator has
/// no way to undo the bow without resetting the whole corner.
pub fn bezier_editing_active(
    project: &Project,
    scene: &SceneEditorState,
    layer_idx: usize,
) -> bool {
    let Some(bm) = project
        .layers
        .get(layer_idx)
        .and_then(|l| l.bezier_mesh.as_ref())
    else {
        return false;
    };
    scene.bezier_edit || !bm.is_straight()
}

/// 007-T3.1 — write a tangent-handle slot without going through a
/// `Mutation`. Used for the live drag (which paints every frame) and for
/// the revert-before-emit step on drag-stop; the committed change always
/// travels as `Mutation::SetBezierHandle`.
pub fn set_bezier_handle_raw(
    project: &mut Project,
    layer_idx: usize,
    r: usize,
    c: usize,
    dir: crate::project::schema::BezierHandleDir,
    value: crate::project::schema::BezierHandle,
) {
    use crate::project::schema::BezierHandleDir;
    let Some(bm) = project
        .layers
        .get_mut(layer_idx)
        .and_then(|l| l.bezier_mesh.as_mut())
    else {
        return;
    };
    let slot = match dir {
        BezierHandleDir::Horizontal => bm.handles_h.get_mut(r).and_then(|row| row.get_mut(c)),
        BezierHandleDir::Vertical => bm.handles_v.get_mut(r).and_then(|row| row.get_mut(c)),
    };
    if let Some(slot) = slot {
        *slot = value;
    }
}

/// 007-T3.1 — hit-test screen-space `pos` against the selected layer's
/// tangent handles. Returns the owning anchor and which slot.
///
/// Handles use the same `handle_hit_radius_px(WARP_HANDLE_HIT_PX)` radius
/// as anchors, and the caller tests **anchors first** — an anchor and its
/// handle can overlap on a nearly-straight edge, and the anchor is the
/// coarser, more-often-wanted target (spec §6 / the N1 follow-on's
/// two-tier policy).
pub fn hit_bezier_handle(
    project: &Project,
    layer_idx: usize,
    pos_screen: Pos2,
    preview_rect: egui::Rect,
) -> Option<(usize, usize, crate::project::schema::BezierHandleDir)> {
    use crate::project::schema::BezierHandleDir;
    if !preview_rect.contains(pos_screen) {
        return None;
    }
    let bm = project.layers.get(layer_idx)?.bezier_mesh.as_ref()?;
    let to_screen = |n: [f32; 2]| -> Pos2 {
        egui::pos2(
            preview_rect.left() + n[0] * preview_rect.width(),
            preview_rect.top() + n[1] * preview_rect.height(),
        )
    };
    let radius = handle_hit_radius_px(WARP_HANDLE_HIT_PX);
    let r2 = radius * radius;
    let mut best: Option<(f32, usize, usize, BezierHandleDir)> = None;
    for (r, row) in bm.anchors.iter().enumerate() {
        for c in 0..row.len() {
            for (dir, p) in [
                (BezierHandleDir::Horizontal, bm.resolved_h(r, c)),
                (BezierHandleDir::Vertical, bm.resolved_v(r, c)),
            ] {
                let Some(p) = p else { continue };
                let s = to_screen(p);
                let dx = pos_screen.x - s.x;
                let dy = pos_screen.y - s.y;
                let d = dx * dx + dy * dy;
                if d <= r2 && best.as_ref().map(|(bd, ..)| d < *bd).unwrap_or(true) {
                    best = Some((d, r, c, dir));
                }
            }
        }
    }
    best.map(|(_, r, c, dir)| (r, c, dir))
}

/// 007-T3.3 — in-flight arrow-nudge burst, coalescing consecutive presses on
/// the same warp corner / mask vertex into one undo step.
///
/// Lives on `UiState` (session-only, never serialized) rather than here:
/// `stage::handle_stage_view_input` — the sole reader/writer — already holds
/// a `&mut SectionCx` each frame, and no other surface needs it.
#[derive(Debug, Clone)]
pub struct NudgeSession {
    /// Which corner/vertex the burst is nudging. A keypress against a
    /// *different* selection commits this session first rather than
    /// silently merging two objects' deltas into one mutation.
    pub selection: Selection,
    /// Wall-clock time of the most recent nudge in this burst. Compared
    /// against [`should_coalesce_nudge`] every frame; once it's stale the
    /// burst is committed as a single `SetLayerWarpCorner` /
    /// `SetLayerMaskVertex` mutation covering the whole cumulative delta.
    pub last_nudge: std::time::Instant,
    /// The corner/vertex's normalized position *before* the burst's first
    /// nudge — the Reverse-storage `old` (rule 3: full-value snapshot, same
    /// pattern [`DragSession`] uses for drag).
    pub old: [f32; 2],
}

/// Coalescing window for arrow-key nudge bursts (007-T3.3): consecutive
/// nudges within this window collapse into one undo step.
pub const NUDGE_COALESCE_MS: u64 = 500;

/// Pure predicate behind the nudge-coalescing decision: `true` when
/// `elapsed` (time since the burst's last nudge) is still inside the
/// window, so the next nudge should extend the current burst rather than
/// start a new one. Takes a `Duration` rather than two `Instant`s so it's
/// testable without a real clock.
pub fn should_coalesce_nudge(elapsed: std::time::Duration) -> bool {
    elapsed < std::time::Duration::from_millis(NUDGE_COALESCE_MS)
}

/// 007-T3.3 — normalized delta for one arrow-key nudge: 1 output px, or 10
/// with Shift, converted to `[0, 1]` output-space via `output_size`. Pure so
/// it's unit-testable without an egui context: a nudge should feel like
/// "move exactly N projector pixels" regardless of the output's aspect, not
/// an arbitrary fraction that drifts between a 16:9 and a portrait rig.
///
/// A degenerate `output_size` (either axis `0`, pre-bring-up) treats that
/// axis as 1 px wide rather than dividing by zero.
pub fn nudge_delta(key: egui::Key, shift: bool, output_size: (u32, u32)) -> [f32; 2] {
    let step_px = if shift { 10.0 } else { 1.0 };
    let w = output_size.0.max(1) as f32;
    let h = output_size.1.max(1) as f32;
    match key {
        egui::Key::ArrowLeft => [-step_px / w, 0.0],
        egui::Key::ArrowRight => [step_px / w, 0.0],
        egui::Key::ArrowUp => [0.0, -step_px / h],
        egui::Key::ArrowDown => [0.0, step_px / h],
        _ => [0.0, 0.0],
    }
}

/// 007-T3.3 — human label for a warp-grid vertex, painted next to the
/// selected handle. `rows`/`cols` are *cell* counts, matching
/// `ui::inspector::geometry::outer_corners`'s convention (a warp mesh is
/// `(rows+1) x (cols+1)` vertices) — the default single-cell warp
/// (`rows == cols == 1`, a 2x2 vertex grid) gets the familiar TL/TR/BL/BR
/// names; a finer grid names a vertex by its raw `(row, col)` indices since
/// "TL" stops meaning anything once there are interior points.
pub fn corner_name(rows: usize, cols: usize, r: usize, c: usize) -> String {
    if rows == 1 && cols == 1 {
        match (r, c) {
            (0, 0) => "TL".to_string(),
            (0, 1) => "TR".to_string(),
            (1, 0) => "BL".to_string(),
            (1, 1) => "BR".to_string(),
            _ => format!("{r},{c}"),
        }
    } else {
        format!("{r},{c}")
    }
}

/// 007-T3.3 — painted radius for a warp handle, compensating for stage zoom.
/// Hit radius stays the screen-px constant `WARP_HANDLE_HIT_PX` at every
/// zoom (`handle_hit_radius_px` is unchanged) — only the *dot* grows once
/// the operator zooms below 1x, so it stays readable as the whole frame
/// (and everything painted on it) shrinks together. Clamped to
/// `[5.5, 14.0]`: never smaller than the mask handle's floor
/// (`MASK_HANDLE_DRAW_PX`), never unboundedly large at the 0.25x zoom limit.
pub fn warp_handle_draw_radius_px(zoom: f32) -> f32 {
    if zoom >= 1.0 {
        WARP_HANDLE_DRAW_PX
    } else {
        (WARP_HANDLE_DRAW_PX / zoom.max(0.25)).clamp(5.5, 14.0)
    }
}

/// 007-T3.3 — which axis (or axes) [`snap_corner`] locked onto, in
/// normalized output space, for painting a thin guide line.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct SnapGuide {
    /// Normalized x the corner's x snapped to, if any.
    pub x: Option<f32>,
    /// Normalized y the corner's y snapped to, if any.
    pub y: Option<f32>,
}

/// 007-T3.3 — snap `pos` (normalized output-space) to the nearest of
/// `candidates` on each axis *independently*, when within `threshold`
/// (also normalized — callers convert a screen-px radius via the preview
/// rect, same pattern `snap_corner_target` uses). A corner can lock its x
/// to one candidate and its y to a different one in the same call — e.g.
/// snapping to another corner's x while also snapping to the frame's top
/// edge. `candidates` may include the point being dragged; comparing a
/// point to itself costs a redundant check but never fires (zero distance
/// always finds a "closer" real candidate first only if one exists — passing
/// the dragged point's own start position in is otherwise harmless).
pub fn snap_corner(
    pos: [f32; 2],
    candidates: &[[f32; 2]],
    threshold: f32,
) -> ([f32; 2], Option<SnapGuide>) {
    let mut best_x: Option<(f32, f32)> = None;
    let mut best_y: Option<(f32, f32)> = None;
    for c in candidates {
        let dx = (pos[0] - c[0]).abs();
        if dx <= threshold && best_x.is_none_or(|(bd, _)| dx < bd) {
            best_x = Some((dx, c[0]));
        }
        let dy = (pos[1] - c[1]).abs();
        if dy <= threshold && best_y.is_none_or(|(bd, _)| dy < bd) {
            best_y = Some((dy, c[1]));
        }
    }
    let mut out = pos;
    let guide = SnapGuide {
        x: best_x.map(|(_, x)| x),
        y: best_y.map(|(_, y)| y),
    };
    if let Some(x) = guide.x {
        out[0] = x;
    }
    if let Some(y) = guide.y {
        out[1] = y;
    }
    let guide = if guide.x.is_some() || guide.y.is_some() {
        Some(guide)
    } else {
        None
    };
    (out, guide)
}

/// Read the layer's effective static `(translate, scale, rotate_deg)` from
/// the first `Effect::Transform` in its effect chain. Modulator-driven
/// values are *not* sampled — selection is operator-edit-time, not
/// animation-time, so we use the `Modulator::Static(v)` arms and fall
/// back to identity when other variants are present (a sine-modulated
/// scale uses 1.0 here so the hit-rect doesn't pulse with the audio).
///
/// Returns identity (translate 0, scale 1, rotate 0) when the chain has
/// no Transform effect — matches what the renderer would do.
pub fn effective_static_transform(layer: &LayerConfig) -> ([f32; 2], [f32; 2], f32) {
    // 004-T1.14 — iterate EffectNode, match on .effect
    for node in layer.effects.iter() {
        if let Effect::Transform {
            translate,
            scale_x,
            scale_y,
            rotate_deg,
        } = &node.effect
        {
            let s_x = match scale_x {
                Modulator::Static(v) => *v,
                _ => 1.0,
            };
            let s_y = match scale_y {
                Modulator::Static(v) => *v,
                _ => 1.0,
            };
            let rot = match rotate_deg {
                Modulator::Static(v) => *v,
                _ => 0.0,
            };
            return (*translate, [s_x, s_y], rot);
        }
    }
    ([0.0, 0.0], [1.0, 1.0], 0.0)
}

/// Mutate the layer's first `Effect::Transform` via the given closure.
/// If the chain doesn't yet contain a Transform effect, append one with
/// identity defaults first — so `mutate_transform_effect` is always safe
/// to call from a drag handler.
///
/// 007-T3.4 — no longer called from production code: its one call site,
/// the Geometry section's old Transform rows, was removed (placement is
/// the mesh, not `Effect::Transform` — see `LayerConfig.transform`'s doc
/// comment in `schema.rs`; the Look chain / Effects panel edits
/// `Effect::Transform` directly, see `windows/look_chain.rs`). Kept
/// `#[allow(dead_code)]` rather than deleted: `project/CLAUDE.md`'s
/// Effects-Vec Reverse rule (rule 2) names this exact function as the
/// reason the rule exists, and `mutate_transform_effect_appends_when_missing`
/// below is the regression test other proptest coverage (`command.rs`'s
/// `LayerEffectsDragTranslate` / `LayerEffectsDragRotate`) cites by name
/// as "mirrors this append-then-mutate pattern".
#[allow(dead_code)]
pub fn mutate_transform_effect<F>(layer: &mut LayerConfig, mutate: F)
where
    F: FnOnce(&mut [f32; 2], &mut Modulator, &mut Modulator, &mut Modulator),
{
    // 004-T1.14 — match on EffectNode.effect; push EffectNode { enabled: true, effect: ... }
    if !layer
        .effects
        .iter()
        .any(|n| matches!(n.effect, Effect::Transform { .. }))
    {
        layer.effects.push(crate::effects::EffectNode {
            enabled: true,
            effect: Effect::Transform {
                translate: [0.0, 0.0],
                rotate_deg: Modulator::Static(0.0),
                scale_x: Modulator::Static(1.0),
                scale_y: Modulator::Static(1.0),
            },
        });
    }
    for node in layer.effects.iter_mut() {
        if let Effect::Transform {
            translate,
            rotate_deg,
            scale_x,
            scale_y,
        } = &mut node.effect
        {
            mutate(translate, rotate_deg, scale_x, scale_y);
            return;
        }
    }
}

/// 003-T3.29 — centroid (mean position) of all warp grid points.
///
/// 007-T3.4 — production code now goes through `MeshSnapshot::centroid`
/// (`project::command`), which covers `bezier_mesh` too; these five
/// grid-only helpers are kept `#[cfg(test)]` as focused unit-test
/// fixtures for the underlying point-transform math.
#[cfg(test)]
fn warp_grid_centroid(grid: &[Vec<[f32; 2]>]) -> [f32; 2] {
    let mut n = 0u32;
    let mut sx = 0.0f32;
    let mut sy = 0.0f32;
    for row in grid {
        for p in row {
            sx += p[0];
            sy += p[1];
            n += 1;
        }
    }
    if n == 0 {
        [0.5, 0.5]
    } else {
        [sx / n as f32, sy / n as f32]
    }
}

/// 003-T3.29 — bit-exact grid comparison used by the drag-stop path
/// to skip the mutation entirely on a zero-delta drag (operator
/// clicked without moving — no work to undo).
#[cfg(test)]
fn grids_byte_equal(a: &[Vec<[f32; 2]>], b: &[Vec<[f32; 2]>]) -> bool {
    if a.len() != b.len() {
        return false;
    }
    for (ar, br) in a.iter().zip(b.iter()) {
        if ar.len() != br.len() {
            return false;
        }
        for (ap, bp) in ar.iter().zip(br.iter()) {
            if ap[0].to_bits() != bp[0].to_bits() || ap[1].to_bits() != bp[1].to_bits() {
                return false;
            }
        }
    }
    true
}

/// 003-T3.29 — return a translated copy of `grid`. Each point shifts
/// by `(dx, dy)` in projector [0, 1]² space.
#[cfg(test)]
fn translated_grid(grid: &[Vec<[f32; 2]>], dx: f32, dy: f32) -> Vec<Vec<[f32; 2]>> {
    grid.iter()
        .map(|row| row.iter().map(|p| [p[0] + dx, p[1] + dy]).collect())
        .collect()
}

/// 003-T3.29 — return a copy of `grid` scaled about its centroid by
/// `factor`. `factor < 1` shrinks; `factor > 1` enlarges. The centroid
/// is unchanged.
#[cfg(test)]
fn scaled_grid(grid: &[Vec<[f32; 2]>], factor: f32) -> Vec<Vec<[f32; 2]>> {
    let [cx, cy] = warp_grid_centroid(grid);
    grid.iter()
        .map(|row| {
            row.iter()
                .map(|p| [cx + (p[0] - cx) * factor, cy + (p[1] - cy) * factor])
                .collect()
        })
        .collect()
}

/// 003-T3.29 — return a copy of `grid` rotated about its centroid by
/// `theta_rad`. Positive theta rotates clockwise in the canvas
/// y-down coordinate system (matches egui's mouse delta convention).
#[cfg(test)]
fn rotated_grid(grid: &[Vec<[f32; 2]>], theta_rad: f32) -> Vec<Vec<[f32; 2]>> {
    let [cx, cy] = warp_grid_centroid(grid);
    let (s, c) = theta_rad.sin_cos();
    grid.iter()
        .map(|row| {
            row.iter()
                .map(|p| {
                    let dx = p[0] - cx;
                    let dy = p[1] - cy;
                    [cx + dx * c - dy * s, cy + dx * s + dy * c]
                })
                .collect()
        })
        .collect()
}

/// The layer's on-screen quad for hit-testing: the warp mesh's four outer
/// corners (`(0,0)`, `(0,cols)`, `(rows,0)`, `(rows,cols)`), wound
/// clockwise/y-down (TL → TR → BR → BL) to match
/// `zone_templates::window_rectangle`'s convention.
///
/// 007-T4.3 — `hit_layer` used to test the *inert* `Effect::Transform`
/// translate/scale instead of this (006/007-T3.4 moved placement authority
/// to the warp mesh; `LayerConfig.transform` is no longer editable UI, see
/// `src/ui/CLAUDE.md`). Since every layer's `Effect::Transform` sits at its
/// identity default, that hit rect was the *full output frame* for every
/// layer regardless of where its warp mesh actually placed it on stage —
/// so a plain click anywhere in frame always matched the topmost enabled
/// layer, and only a click genuinely outside the frame (rare) matched
/// nothing. Using the mesh's corners instead of a Transform-derived box
/// makes the clickable region track what's actually drawn. This ignores
/// bezier bulge on a `BezierMesh`-edited layer (the straight-edge quad
/// through the same four corners is a close enough approximation for
/// picking; exact curve hit-testing is out of scope here).
fn layer_hit_quad(layer: &LayerConfig) -> [[f32; 2]; 4] {
    let warp = &layer.warp;
    let rows = warp.rows as usize;
    let cols = warp.cols as usize;
    let corner = |r: usize, c: usize| {
        warp.grid
            .get(r)
            .and_then(|row| row.get(c))
            .copied()
            .unwrap_or([c as f32 / cols.max(1) as f32, r as f32 / rows.max(1) as f32])
    };
    [
        corner(0, 0),
        corner(0, cols),
        corner(rows, cols),
        corner(rows, 0),
    ]
}

/// Hit-test screen-space `pos` against every layer in `project`, walking
/// reverse draw order so the topmost layer wins. Returns the layer index
/// of the topmost match — the topmost layer whose warp-mesh quad
/// ([`layer_hit_quad`]) actually contains the point, not just "the topmost
/// layer, full stop" (007-T4.3 fix; see that function's doc for why the
/// previous transform-based box always degenerated to the full frame).
pub fn hit_layer(project: &Project, pos_screen: Pos2, preview_rect: egui::Rect) -> Option<usize> {
    let pos_norm = screen_to_normalized(pos_screen, preview_rect)?;
    for (idx, layer) in project.layers.iter().enumerate().rev() {
        if !layer.enabled {
            continue;
        }
        let quad = layer_hit_quad(layer);
        if crate::render::sdf::point_in_polygon(pos_norm[0], pos_norm[1], &quad) {
            return Some(idx);
        }
    }
    None
}

/// Hit-test screen-space `pos` against every mask-polygon vertex of every
/// layer — the legacy `warp.mask_polygon` when a layer has no `MaskGraph`,
/// or every polygon node's vertices in the graph when it does (007-T3.2).
/// Returns `(layer, node, vertex)`; `node` is `None` for the legacy path,
/// `Some(id)` for a `MaskGraph` polygon. First match within
/// `MASK_HANDLE_HIT_PX`. Walked in (layer, node, idx) order; ties at the
/// same screen point pick the earliest walked (deterministic, predictable
/// for undo-style tooling).
pub fn hit_mask_vertex(
    project: &Project,
    pos_screen: Pos2,
    preview_rect: egui::Rect,
) -> Option<(usize, Option<crate::project::schema::NodeId>, usize)> {
    if !preview_rect.contains(pos_screen) {
        return None;
    }
    let to_screen = |n: [f32; 2]| -> Pos2 {
        egui::pos2(
            preview_rect.left() + n[0] * preview_rect.width(),
            preview_rect.top() + n[1] * preview_rect.height(),
        )
    };
    let radius = handle_hit_radius_px(MASK_HANDLE_HIT_PX);
    let r2 = radius * radius;
    // P1.UX: pick the *closest* vertex within the hit radius, not the
    // first one walked. With the new 14-px hit radius two adjacent
    // vertices on a tight polygon edge can both be in range; first-
    // match would silently bind the click to whichever vertex appeared
    // earlier in iteration order even when the operator clearly
    // targeted the other one. `hit_warp_corner` already uses this
    // closest-wins policy — bringing the two in line.
    let mut best: Option<(f32, usize, Option<crate::project::schema::NodeId>, usize)> = None;
    let consider =
        |d2: f32,
         w_idx: usize,
         node: Option<crate::project::schema::NodeId>,
         v_idx: usize,
         best: &mut Option<(f32, usize, Option<crate::project::schema::NodeId>, usize)>| {
            if d2 <= r2 && best.as_ref().map(|(bd, ..)| d2 < *bd).unwrap_or(true) {
                *best = Some((d2, w_idx, node, v_idx));
            }
        };
    for (w_idx, layer) in project.layers.iter().enumerate() {
        if let Some(graph) = &layer.mask_graph {
            for (node_id, points, _feather) in graph.polygons() {
                for (v_idx, p) in points.iter().enumerate() {
                    let s = to_screen(*p);
                    let dx = pos_screen.x - s.x;
                    let dy = pos_screen.y - s.y;
                    consider(dx * dx + dy * dy, w_idx, Some(node_id), v_idx, &mut best);
                }
            }
        } else {
            for (v_idx, p) in layer.warp.mask_polygon.iter().enumerate() {
                let s = to_screen(*p);
                let dx = pos_screen.x - s.x;
                let dy = pos_screen.y - s.y;
                consider(dx * dx + dy * dy, w_idx, None, v_idx, &mut best);
            }
        }
    }
    best.map(|(_, w, n, v)| (w, n, v))
}

/// Distance from `p` to segment `(a, b)` in 2D.
fn point_segment_distance(p: Pos2, a: Pos2, b: Pos2) -> f32 {
    let abx = b.x - a.x;
    let aby = b.y - a.y;
    let apx = p.x - a.x;
    let apy = p.y - a.y;
    let ab2 = abx * abx + aby * aby;
    if ab2 < 1e-6 {
        return (apx * apx + apy * apy).sqrt();
    }
    let t = ((apx * abx + apy * aby) / ab2).clamp(0.0, 1.0);
    let cx = a.x + t * abx;
    let cy = a.y + t * aby;
    let dx = p.x - cx;
    let dy = p.y - cy;
    (dx * dx + dy * dy).sqrt()
}

/// Hit-test screen-space `pos` against every mask polygon edge — the legacy
/// `warp.mask_polygon` when a layer has no `MaskGraph`, or every polygon
/// node's edges in the graph when it does (007-T3.2). Returns
/// `(layer, node, vertex_idx_after_which_to_insert, normalized_xy)` for the
/// closest edge within `MASK_EDGE_HIT_PX`; `node` is `None` for the legacy
/// path. The returned index is the *after* index — the insert call should
/// do `points.insert(idx + 1, pt)` so the new vertex sits between the old
/// endpoints in list order. Used by the insert-vertex double-click gesture
/// (M11).
pub fn hit_mask_edge(
    project: &Project,
    pos_screen: Pos2,
    preview_rect: egui::Rect,
) -> Option<(
    usize,
    Option<crate::project::schema::NodeId>,
    usize,
    [f32; 2],
)> {
    if !preview_rect.contains(pos_screen) {
        return None;
    }
    let to_screen = |n: [f32; 2]| -> Pos2 {
        egui::pos2(
            preview_rect.left() + n[0] * preview_rect.width(),
            preview_rect.top() + n[1] * preview_rect.height(),
        )
    };
    let to_norm = |s: Pos2| -> [f32; 2] {
        [
            (s.x - preview_rect.left()) / preview_rect.width().max(1.0),
            (s.y - preview_rect.top()) / preview_rect.height().max(1.0),
        ]
    };
    let mut best: Option<(f32, usize, Option<crate::project::schema::NodeId>, usize)> = None;
    let consider_polygon =
        |w_idx: usize,
         node: Option<crate::project::schema::NodeId>,
         points: &[[f32; 2]],
         best: &mut Option<(f32, usize, Option<crate::project::schema::NodeId>, usize)>| {
            let n = points.len();
            if n < 2 {
                return;
            }
            for i in 0..n {
                let a = to_screen(points[i]);
                let b = to_screen(points[(i + 1) % n]);
                let d = point_segment_distance(pos_screen, a, b);
                if d <= MASK_EDGE_HIT_PX && best.as_ref().map(|(bd, ..)| d < *bd).unwrap_or(true) {
                    *best = Some((d, w_idx, node, i));
                }
            }
        };
    for (w_idx, layer) in project.layers.iter().enumerate() {
        if let Some(graph) = &layer.mask_graph {
            for (node_id, points, _feather) in graph.polygons() {
                consider_polygon(w_idx, Some(node_id), points, &mut best);
            }
        } else {
            consider_polygon(w_idx, None, &layer.warp.mask_polygon, &mut best);
        }
    }
    let (_, w_idx, node, after) = best?;
    Some((w_idx, node, after, to_norm(pos_screen)))
}

/// 003-T3.5 — hit-test screen-space `pos` against the warp grid
/// vertices of `layer_idx`'s warp. Returns `(r, c)` of the closest
/// vertex within `WARP_HANDLE_HIT_PX`. Caller should only invoke when
/// `EditMode::Warp` is active and a layer is selected — this is the
/// per-layer-clarity contract from T3.5's spec.
pub fn hit_warp_corner(
    project: &Project,
    layer_idx: usize,
    pos_screen: Pos2,
    preview_rect: egui::Rect,
) -> Option<(usize, usize)> {
    if !preview_rect.contains(pos_screen) {
        return None;
    }
    let layer = project.layers.get(layer_idx)?;
    let warp = &layer.warp;
    let to_screen = |n: [f32; 2]| -> Pos2 {
        egui::pos2(
            preview_rect.left() + n[0] * preview_rect.width(),
            preview_rect.top() + n[1] * preview_rect.height(),
        )
    };
    let radius = handle_hit_radius_px(WARP_HANDLE_HIT_PX);
    let r2 = radius * radius;
    let mut best: Option<(f32, usize, usize)> = None;
    for (r, row) in warp.grid.iter().enumerate() {
        for (c, p) in row.iter().enumerate() {
            let s = to_screen(*p);
            let dx = pos_screen.x - s.x;
            let dy = pos_screen.y - s.y;
            let d = dx * dx + dy * dy;
            if d <= r2 && best.as_ref().map(|(bd, ..)| d < *bd).unwrap_or(true) {
                best = Some((d, r, c));
            }
        }
    }
    best.map(|(_, r, c)| (r, c))
}

/// Convert a screen pos inside `preview_rect` to normalized [0, 1]
/// output-space. Returns `None` when `pos` is outside the rect.
pub fn screen_to_normalized(pos: Pos2, preview_rect: egui::Rect) -> Option<[f32; 2]> {
    if !preview_rect.contains(pos) {
        return None;
    }
    let w = preview_rect.width().max(1.0);
    let h = preview_rect.height().max(1.0);
    Some([
        (pos.x - preview_rect.left()) / w,
        (pos.y - preview_rect.top()) / h,
    ])
}

/// Apply one frame of click / drag input from the scene preview to the
/// project. Called from `show_scene_tab` after egui's response is in
/// hand. `preview_rect` is the actual on-screen rect the texture was
/// painted into (which may be smaller than the allocated panel due to
/// aspect letterboxing).
///
/// Behavior:
/// - Mouse-down inside the preview: hit-test layers; set selection +
///   start a `DragSession` snapshot.
/// - Drag while a layer is selected: set `transform.translate` =
///   `start_translate + (cursor_delta_normalized)`.
/// - Mouse-up: clear `drag` (selection persists). Emits a
///   `Mutation::SetLayerEffects` for Translate drags covering the full
///   cumulative delta (T-003-T1.24).
/// - Click outside any layer: clear selection.
///
/// Returns `Some(Mutation)` when a translate drag ends and a
/// mutation should be pushed to the undo stack. Returns `None` in all
/// other cases; in v2 builds (no undo machinery) always returns `None`.
pub fn handle_scene_input(
    response: &egui::Response,
    project: &mut Project,
    scene: &mut SceneEditorState,
    preview_rect: egui::Rect,
    pointer: Option<Pos2>,
    modifiers: egui::Modifiers,
) -> Option<crate::project::command::Mutation> {
    let mut emitted: Option<crate::project::command::Mutation> = None;
    // 007-T3.3 — the snap guide to paint this frame. Local (not written
    // straight into `scene.active_snap_guide`) because the WarpCorner
    // dragged-arm below runs while `scene.drag.as_ref()` holds an immutable
    // borrow of `scene`; written back to `scene` once that borrow ends,
    // just before returning. Defaults every frame that isn't an active,
    // snapped corner drag, so the guide never lingers after a release.
    let mut new_snap_guide: Option<SnapGuide> = None;

    // P1.UX — cursor feedback. The operator reported that "iffy" mask-
    // vertex hits felt random; surfacing a Grab cursor when the
    // pointer is inside a handle's hit radius gives clear affordance
    // before the click. Priority mirrors the drag-started priority
    // (warp corner → mask vertex → layer body) so what the cursor
    // promises is what the click delivers.
    //
    // While actively dragging, the cursor is Grabbing — egui's
    // standard direct-manipulation pair.
    if response.hovered() {
        let cursor = if scene.drag.is_some() {
            Some(egui::CursorIcon::Grabbing)
        } else if let Some(pos) = pointer {
            let warp_layer_idx = if scene.mode == EditMode::Warp {
                scene.selected.layer_index()
            } else {
                None
            };
            let warp_hover =
                warp_layer_idx.and_then(|idx| hit_warp_corner(project, idx, pos, preview_rect));
            let handle_hover =
                warp_hover.is_some() || hit_mask_vertex(project, pos, preview_rect).is_some();
            if handle_hover {
                Some(egui::CursorIcon::Grab)
            } else if hit_layer(project, pos, preview_rect).is_some() {
                // Layer body — translate / scale / rotate is a "move"
                // gesture, not a "grab a handle" gesture.
                Some(egui::CursorIcon::Move)
            } else {
                None
            }
        } else {
            None
        };
        if let Some(c) = cursor {
            response.ctx.set_cursor_icon(c);
        }
    }

    // 007-T1.4 — a plain click (press+release with no movement) never fires
    // `drag_started()`: egui only sets that once the pointer crosses its
    // drag threshold (see `Response::drag_started_by`'s doc — "this will
    // only become true if the pointer has moved a bit" for a
    // click-and-drag-sensing widget). Before this, only the browser rows
    // could change `Selection`; a click on the stage that didn't turn into
    // a drag did nothing (006 §B3 / 007-T1.3 report). `clicked()` and
    // `dragged()` are mutually exclusive for the same gesture, so this
    // never double-fires against the drag-start branch below.
    //
    // Skip the gesture entirely on a double-click (mask edge insert,
    // `handle_mask_gestures`) or a shift-click (mask vertex delete, same
    // function) — both already resolved this click; re-running the hit
    // test here would re-select whatever the deleted/inserted vertex used
    // to be, since the pushed `Mutation` hasn't touched `project` yet this
    // frame.
    if response.clicked() && !response.double_clicked() && !modifiers.shift {
        if let Some(pos) = pointer {
            // Mirrors the drag-start hit-test priority: warp corner (Warp
            // mode, only the already-selected layer's corners) → mask
            // vertex (any mode — clicking one always jumps into Mask mode,
            // spec §3.3) → layer body → empty stage clears the selection.
            let warp_layer_idx = if scene.mode == EditMode::Warp {
                scene.selected.layer_index()
            } else {
                None
            };
            let warp_hit = warp_layer_idx.and_then(|idx| {
                hit_warp_corner(project, idx, pos, preview_rect).map(|rc| (idx, rc))
            });

            let handle_hit = warp_layer_idx
                .filter(|idx| bezier_editing_active(project, scene, *idx))
                .and_then(|idx| {
                    hit_bezier_handle(project, idx, pos, preview_rect).map(|h| (idx, h))
                });

            if let Some((layer_idx, corner)) = warp_hit {
                scene.selected = Selection::WarpCorner {
                    layer: layer_idx,
                    corner,
                };
            } else if let Some((layer_idx, (r, c, dir))) = handle_hit {
                // 007-T3.1 — anchors take priority over handles (see
                // `hit_bezier_handle`); a handle click selects the handle
                // so the Geometry section can show its read-out and
                // `Reset handle`.
                scene.selected = Selection::BezierHandle {
                    layer: layer_idx,
                    anchor: (r, c),
                    dir,
                };
            } else if let Some((w_idx, node, v_idx)) = hit_mask_vertex(project, pos, preview_rect) {
                scene.mode = EditMode::Mask;
                scene.selected = match node {
                    Some(node) => Selection::MaskGraphVertex {
                        layer: w_idx,
                        node,
                        vertex: v_idx,
                    },
                    None => Selection::MaskVertex {
                        layer: w_idx,
                        vertex: v_idx,
                    },
                };
            } else if let Some(idx) = hit_layer(project, pos, preview_rect) {
                scene.selected = Selection::Layer(idx);
            } else {
                scene.selected = Selection::None;
            }
        }
    }

    if response.drag_started() {
        if let Some(pos) = pointer {
            scene.drag = None;
            // 007-T3.3 — a fresh drag starts with no snap guide painted;
            // the WarpCorner branch below sets one live each frame it snaps.
            scene.active_snap_guide = None;
            // 003-T3.5 — Warp mode: only the *selected layer's* corners
            // are hit-testable. The N-other-layers' grids are not
            // painted and not interactive while in Warp mode (per-layer-
            // clarity goal). Layer-body / mask hit tests still fire as
            // a fallback when no corner is hit, so the operator can
            // re-select another layer mid-Warp.
            let warp_layer_idx = if scene.mode == EditMode::Warp {
                scene.selected.layer_index()
            } else {
                None
            };
            let warp_hit = warp_layer_idx.and_then(|idx| {
                hit_warp_corner(project, idx, pos, preview_rect).map(|rc| (idx, rc))
            });

            // Hit-test priority: warp corners (Warp mode + selected
            // layer) → mask vertices → layer body.
            let handle_hit = warp_layer_idx
                .filter(|idx| bezier_editing_active(project, scene, *idx))
                .and_then(|idx| {
                    hit_bezier_handle(project, idx, pos, preview_rect).map(|h| (idx, h))
                });

            if let Some((layer_idx, (r, c))) = warp_hit {
                let start_pos = project.layers[layer_idx]
                    .mesh_corner(r, c)
                    .unwrap_or([0.0, 0.0]);
                let bezier = bezier_editing_active(project, scene, layer_idx);
                let start_handles = project.layers[layer_idx]
                    .bezier_mesh
                    .as_ref()
                    .map(|bm| {
                        (
                            bm.handles_h
                                .get(r)
                                .and_then(|row| row.get(c))
                                .copied()
                                .flatten(),
                            bm.handles_v
                                .get(r)
                                .and_then(|row| row.get(c))
                                .copied()
                                .flatten(),
                        )
                    })
                    .unwrap_or((None, None));
                scene.selected = Selection::WarpCorner {
                    layer: layer_idx,
                    corner: (r, c),
                };
                scene.drag = Some(DragSession {
                    start_screen: pos,
                    kind: DragKind::WarpCorner {
                        layer_idx,
                        r,
                        c,
                        start_pos,
                        bezier,
                        start_handles,
                    },
                });
            } else if let Some((layer_idx, (r, c, dir))) = handle_hit {
                // 007-T3.1 — tangent-handle drag. `start_pos` is the raw
                // slot (possibly `None` for a handle that has never been
                // set), so undo returns the edge to straight rather than
                // to the synthesised straight coordinate.
                let start_pos = project.layers[layer_idx]
                    .bezier_mesh
                    .as_ref()
                    .and_then(|bm| match dir {
                        crate::project::schema::BezierHandleDir::Horizontal => {
                            bm.handles_h.get(r)?.get(c).copied()
                        }
                        crate::project::schema::BezierHandleDir::Vertical => {
                            bm.handles_v.get(r)?.get(c).copied()
                        }
                    })
                    .flatten();
                scene.selected = Selection::BezierHandle {
                    layer: layer_idx,
                    anchor: (r, c),
                    dir,
                };
                scene.drag = Some(DragSession {
                    start_screen: pos,
                    kind: DragKind::BezierHandle {
                        layer_idx,
                        r,
                        c,
                        dir,
                        start_pos,
                    },
                });
            } else if let Some((w_idx, node, v_idx)) = hit_mask_vertex(project, pos, preview_rect) {
                scene.mode = EditMode::Mask;
                match node {
                    Some(node_id) => {
                        let Some(start_pos) = project.layers[w_idx]
                            .mask_graph
                            .as_ref()
                            .and_then(|g| g.points(node_id))
                            .and_then(|pts| pts.get(v_idx))
                            .copied()
                        else {
                            return emitted;
                        };
                        scene.selected = Selection::MaskGraphVertex {
                            layer: w_idx,
                            node: node_id,
                            vertex: v_idx,
                        };
                        scene.drag = Some(DragSession {
                            start_screen: pos,
                            kind: DragKind::MaskGraphVertex {
                                layer: w_idx,
                                node: node_id,
                                idx: v_idx,
                                start_pos,
                            },
                        });
                    }
                    None => {
                        let start_pos = project.layers[w_idx].warp.mask_polygon[v_idx];
                        scene.selected = Selection::MaskVertex {
                            layer: w_idx,
                            vertex: v_idx,
                        };
                        scene.drag = Some(DragSession {
                            start_screen: pos,
                            kind: DragKind::MaskVertex {
                                warp: w_idx,
                                idx: v_idx,
                                start_pos,
                            },
                        });
                    }
                }
            } else if let Some(idx) = hit_layer(project, pos, preview_rect) {
                // 003-T3.5 follow-up + P1.UX — in Warp **or Mask** mode a
                // layer-body click selects the layer (so its grid /
                // mask edges become visible and its handles are hit-
                // testable) but does NOT start a translate/scale/
                // rotate drag. Otherwise an operator who clicks
                // slightly off a small handle accidentally moves the
                // whole layer instead of missing the handle and
                // leaving state untouched. The Mask-mode half closes
                // a specific bug report: clicking near (but not on) a
                // mask vertex was translating the underlying image.
                if matches!(scene.mode, EditMode::Warp | EditMode::Mask) {
                    scene.selected = Selection::Layer(idx);
                } else {
                    let mode = if modifiers.shift {
                        DragMode::Scale
                    } else if modifiers.alt {
                        DragMode::Rotate
                    } else {
                        DragMode::Translate
                    };
                    let start_snapshot =
                        crate::project::command::MeshSnapshot::from_layer(&project.layers[idx]);
                    scene.selected = Selection::Layer(idx);
                    scene.drag = Some(DragSession {
                        start_screen: pos,
                        kind: DragKind::LayerTransform {
                            mode,
                            start_snapshot,
                        },
                    });
                }
            } else {
                scene.selected = Selection::None;
            }
        }
    }

    if response.dragged() {
        if let (Some(pos), Some(drag)) = (pointer, scene.drag.as_ref()) {
            let dx = (pos.x - drag.start_screen.x) / preview_rect.width().max(1.0);
            let dy = (pos.y - drag.start_screen.y) / preview_rect.height().max(1.0);
            match &drag.kind {
                DragKind::LayerTransform {
                    mode,
                    start_snapshot,
                } => {
                    if let Selection::Layer(idx) = scene.selected {
                        if let Some(layer) = project.layers.get_mut(idx) {
                            // 007-T3.4 — placement is the mesh: Layer-mode
                            // drags transform the *whole* mesh (`warp.grid`
                            // + `warp.mask_polygon` and, when present,
                            // `bezier_mesh.anchors` / handles / mask
                            // polygon — see `MeshSnapshot::translated`'s
                            // doc comment) about the mesh's centroid for
                            // Scale / Rotate, rather than mutating
                            // `Effect::Transform` or moving only one mesh
                            // representation. `start_snapshot` is frozen at
                            // drag-start so the cumulative transform is
                            // re-applied each frame from a stable origin —
                            // not delta-on-current, which would compound.
                            let centroid = start_snapshot.centroid();
                            let new_snapshot = match mode {
                                DragMode::Translate => start_snapshot.translated(dx, dy),
                                DragMode::Scale => {
                                    // Same gesture math as the pre-existing
                                    // warp-grid-only path: cumulative drag
                                    // delta along x+y, floored at 0.05 so
                                    // the mesh can't collapse.
                                    let factor = (1.0 + (dx + dy)).max(0.05);
                                    start_snapshot.scaled_about(centroid, [factor, factor])
                                }
                                DragMode::Rotate => {
                                    // Cumulative drag along x → 360° spin.
                                    let theta_rad = (dx * 360.0).to_radians();
                                    start_snapshot.rotated_about(centroid, theta_rad)
                                }
                            };
                            new_snapshot.apply_to(layer);
                        }
                    }
                }
                DragKind::MaskVertex {
                    warp,
                    idx,
                    start_pos,
                } => {
                    if let Some(layer) = project.layers.get_mut(*warp) {
                        if let Some(p) = layer.warp.mask_polygon.get_mut(*idx) {
                            p[0] = (start_pos[0] + dx).clamp(0.0, 1.0);
                            p[1] = (start_pos[1] + dy).clamp(0.0, 1.0);
                        }
                    }
                }
                DragKind::MaskGraphVertex {
                    layer,
                    node,
                    idx,
                    start_pos,
                } => {
                    if let Some(graph) = project
                        .layers
                        .get_mut(*layer)
                        .and_then(|l| l.mask_graph.as_mut())
                    {
                        if let Some(points) = graph.points(*node) {
                            let mut points = points.to_vec();
                            if let Some(p) = points.get_mut(*idx) {
                                p[0] = (start_pos[0] + dx).clamp(0.0, 1.0);
                                p[1] = (start_pos[1] + dy).clamp(0.0, 1.0);
                                graph.set_polygon_points(*node, points);
                            }
                        }
                    }
                }
                DragKind::WarpCorner {
                    layer_idx,
                    r,
                    c,
                    start_pos,
                    bezier,
                    start_handles,
                } => {
                    if let Some(layer) = project.layers.get_mut(*layer_idx) {
                        // Warp corners may sit outside [0, 1] intentionally
                        // (oversized projection surfaces); leave the raw
                        // drag delta unclamped either way.
                        let raw = [start_pos[0] + dx, start_pos[1] + dy];
                        // 007-T3.3 — continuous drag-time snap to the frame
                        // edges and the warp's *other* corners' x/y,
                        // independent of T3.10's release-only framebuffer-
                        // corner snap below. `⌘`-drag disables it (mirrors
                        // the `⌘0`/`⌘=` stage chords living on the same
                        // modifier so an operator who wants pixel-exact
                        // placement near another handle isn't fighting the
                        // magnet).
                        let (new_pos, guide) = if modifiers.mac_cmd {
                            (raw, None)
                        } else {
                            let mut candidates: Vec<[f32; 2]> =
                                vec![[0.0, 0.0], [1.0, 0.0], [0.0, 1.0], [1.0, 1.0]];
                            for (rr, row) in layer.warp.grid.iter().enumerate() {
                                for (cc, p) in row.iter().enumerate() {
                                    if rr == *r && cc == *c {
                                        continue;
                                    }
                                    candidates.push(*p);
                                }
                            }
                            let threshold = WARP_LIVE_SNAP_PX
                                / preview_rect.width().min(preview_rect.height()).max(1.0);
                            snap_corner(raw, &candidates, threshold)
                        };
                        new_snap_guide = guide;
                        // 007-T3.1 — write BOTH mesh representations. The
                        // live drag used to move `warp.grid` only, while
                        // `WarpRenderer::sync_from_layer` renders
                        // `bezier_mesh` whenever it is `Some` (always,
                        // post-v10-migration) — so the handle moved and the
                        // image did not. `set_mesh_corner` is the single
                        // writer for both; `SetLayerWarpCorner` (emitted on
                        // drag-stop) mirrors the same way.
                        layer.set_mesh_corner(*r, *c, new_pos);
                        // 007-T3.1 — in Bezier mode the anchor's tangents
                        // ride along, so the curve keeps its shape while
                        // dragging — the same rigid propagation
                        // `MoveBezierAnchor` commits on release. Always
                        // computed from `start_handles + (new - start)`,
                        // never accumulated frame-to-frame.
                        if *bezier {
                            let d = [new_pos[0] - start_pos[0], new_pos[1] - start_pos[1]];
                            let shift = |h: crate::project::schema::BezierHandle| {
                                h.map(|p| [p[0] + d[0], p[1] + d[1]])
                            };
                            if let Some(bm) = layer.bezier_mesh.as_mut() {
                                if let Some(slot) =
                                    bm.handles_h.get_mut(*r).and_then(|row| row.get_mut(*c))
                                {
                                    *slot = shift(start_handles.0);
                                }
                                if let Some(slot) =
                                    bm.handles_v.get_mut(*r).and_then(|row| row.get_mut(*c))
                                {
                                    *slot = shift(start_handles.1);
                                }
                            }
                        }
                    }
                }
                // 007-T3.1 — live tangent-handle drag. The handle is an
                // absolute control point in the same normalised projector
                // space as the anchors (see
                // `render::warp::build_bezier_vertices`), so the drag is
                // just `start + delta`. Unclamped, like warp corners: a
                // handle may legitimately bow an edge off-frame.
                //
                // No ⌥ break-symmetry gesture: this model stores **one**
                // handle per anchor per axis (`handles_h[r][c]` is both the
                // outbound control point of the edge to its right and the
                // inbound one of the edge to its left — see
                // `build_bezier_vertices`), so there is no opposite handle
                // to link or unlink. Straightening a single tangent is the
                // Geometry section's `Reset handle`.
                DragKind::BezierHandle {
                    layer_idx,
                    r,
                    c,
                    dir,
                    start_pos,
                } => {
                    let base = start_pos.or_else(|| {
                        project.layers.get(*layer_idx).and_then(|l| {
                            let bm = l.bezier_mesh.as_ref()?;
                            match dir {
                                crate::project::schema::BezierHandleDir::Horizontal => {
                                    bm.straight_h(*r, *c)
                                }
                                crate::project::schema::BezierHandleDir::Vertical => {
                                    bm.straight_v(*r, *c)
                                }
                            }
                        })
                    });
                    if let Some(base) = base {
                        set_bezier_handle_raw(
                            project,
                            *layer_idx,
                            *r,
                            *c,
                            *dir,
                            Some([base[0] + dx, base[1] + dy]),
                        );
                    }
                }
            }
        }
    }

    if response.drag_stopped() {
        // 007-T3.4 — Layer-mode Translate / Scale / Rotate drags emit a
        // single `TransformLayerMesh` covering the full cumulative delta
        // as a whole-mesh snapshot Reverse (rule 3): `warp` AND
        // `bezier_mesh` together, so undo can never leave the two mesh
        // representations out of sync (see `MeshSnapshot`'s doc comment).
        // The live drag has already mutated the layer's mesh in place; we
        // revert before emit so `apply` sees project state == old at
        // apply time. The drain re-applies `new` in the same frame — no
        // flash.
        //
        // Before 007-T3.4 this emitted `ResetLayerWarpMesh`, which only
        // moved `warp.grid` — dead once `bezier_mesh` became the
        // render-authoritative mesh (`WarpRenderer::sync_from_layer`
        // prefers it whenever `Some`, always true post-v10-migration), so
        // a Layer-mode drag visibly did nothing (T4.2's report). Before
        // 003-T3.29 this branch emitted `SetLayerEffects` against
        // `effects_snapshot` (T1.24/25/26's effects-Vec Reverse pattern
        // for `Effect::Transform` mutations); modulator pickers and the
        // Effects panel still emit `SetLayerEffects` through their own
        // paths for that (distinct, still render-active) field, so the
        // canonical effects-Vec Reverse test in command.rs
        // (`effects_vec_reverse_no_stray_transform`) stays load-bearing —
        // just exercises a different code path.
        if let Some(drag) = scene.drag.as_ref() {
            match &drag.kind {
                DragKind::LayerTransform {
                    mode,
                    start_snapshot,
                } => {
                    if matches!(
                        mode,
                        DragMode::Translate | DragMode::Scale | DragMode::Rotate
                    ) {
                        if let Selection::Layer(layer_idx) = scene.selected {
                            if let Some(layer) = project.layers.get_mut(layer_idx) {
                                let old = start_snapshot.clone();
                                let new = crate::project::command::MeshSnapshot::from_layer(layer);
                                // Skip the mutation entirely on a zero-delta
                                // drag (operator clicked without moving) —
                                // TransformLayerMesh's debug_assert only
                                // permits same-state apply when new != old
                                // would also be a no-op. Cleaner to drop it.
                                let same = old.geometry_byte_equal(&new);
                                // Revert live-drag mutation so `apply` sees
                                // project state == old (Reverse-storage rule 3).
                                old.apply_to(layer);
                                if !same {
                                    emitted = Some(
                                        crate::project::command::Mutation::TransformLayerMesh(
                                            crate::project::command::TransformLayerMesh {
                                                layer_idx,
                                                new,
                                                old,
                                            },
                                        ),
                                    );
                                }
                            }
                        }
                    }
                }
                // 003-T1.27 — emit SetMaskVertex for the cumulative drag delta.
                // Revert the live mutation before emission so `apply` sees
                // project state == old (same Reverse-storage pattern as T1.24).
                DragKind::MaskVertex {
                    warp,
                    idx,
                    start_pos,
                } => {
                    if let Some(layer) = project.layers.get_mut(*warp) {
                        if let Some(p) = layer.warp.mask_polygon.get_mut(*idx) {
                            let new = *p;
                            let old = *start_pos;
                            if (new[0] - old[0]).abs() > 1e-6 || (new[1] - old[1]).abs() > 1e-6 {
                                // Revert live mutation; the drain re-applies `new`.
                                *p = old;
                                emitted =
                                    Some(crate::project::command::Mutation::SetLayerMaskVertex(
                                        crate::project::command::SetLayerMaskVertex {
                                            layer_idx: *warp,
                                            idx: *idx,
                                            new,
                                            old,
                                        },
                                    ));
                            }
                        }
                    }
                }
                // 007-T3.2 — same cumulative-delta pattern as `MaskVertex`
                // above, but the Reverse is a whole-graph `SetLayerMaskGraph`
                // (rule 3) rather than a per-vertex mutation: the vertex
                // lives inside `Vec<MaskNode>`, not a top-level
                // `Vec<[f32; 2]>`, so there is no smaller Reverse to store.
                DragKind::MaskGraphVertex {
                    layer,
                    node,
                    idx,
                    start_pos,
                } => {
                    let found = project
                        .layers
                        .get(*layer)
                        .and_then(|l| l.mask_graph.as_ref()?.points(*node)?.get(*idx).copied());
                    if let Some(new) = found {
                        let old = *start_pos;
                        if (new[0] - old[0]).abs() > 1e-6 || (new[1] - old[1]).abs() > 1e-6 {
                            // Revert the live vertex to `old` so the "old"
                            // snapshot captured just below matches project
                            // state at the moment of capture (same convention
                            // `MaskVertex`/`WarpCorner` use, even though
                            // `SetLayerMaskGraph::apply` carries no debug_assert
                            // to enforce it).
                            if let Some(layer_cfg) = project.layers.get_mut(*layer) {
                                if let Some(graph) = layer_cfg.mask_graph.as_mut() {
                                    if let Some(points) = graph.points(*node) {
                                        let mut points = points.to_vec();
                                        if let Some(p) = points.get_mut(*idx) {
                                            *p = old;
                                        }
                                        graph.set_polygon_points(*node, points);
                                    }
                                }
                            }
                            if let Some(old_graph) = project.layers[*layer].mask_graph.clone() {
                                let mut new_graph = old_graph.clone();
                                if let Some(pts) = new_graph.points(*node) {
                                    let mut pts = pts.to_vec();
                                    if let Some(p) = pts.get_mut(*idx) {
                                        *p = new;
                                    }
                                    new_graph.set_polygon_points(*node, pts);
                                }
                                emitted =
                                    Some(crate::project::command::Mutation::SetLayerMaskGraph(
                                        crate::project::command::SetLayerMaskGraph {
                                            layer_idx: *layer,
                                            new: Some(new_graph),
                                            old: Some(old_graph),
                                        },
                                    ));
                            }
                        }
                    }
                }
                // 003-T3.5 — emit SetLayerWarpCorner for the cumulative
                // corner-drag delta. Same Reverse-storage pattern as
                // MaskVertex above (rule-3 snapshot Reverse): revert
                // the live mutation, then return the Mutation so the
                // app's drain re-applies it via undo_stack.push.
                //
                // 003-T3.10 — when the released position is within
                // WARP_SNAP_RADIUS_PX of a framebuffer corner, snap to
                // integer coords. Holding Shift bypasses the snap (the
                // operator wants pixel-precise placement).
                DragKind::WarpCorner {
                    layer_idx,
                    r,
                    c,
                    start_pos,
                    bezier,
                    start_handles,
                } => {
                    if let Some(layer) = project.layers.get_mut(*layer_idx) {
                        if let Some(mut new) = layer.mesh_corner(*r, *c) {
                            if !modifiers.shift {
                                if let Some(snap) = snap_corner_target(new, preview_rect) {
                                    new = snap;
                                }
                            }
                            let old = *start_pos;
                            if (new[0] - old[0]).abs() > 1e-6 || (new[1] - old[1]).abs() > 1e-6 {
                                // 007-T3.1 — revert BOTH representations so
                                // `apply` sees project state == old, then
                                // emit. In Bezier mode the mutation is
                                // `MoveBezierAnchor` (it propagates the
                                // anchor's tangent handles rigidly, so the
                                // curve keeps its shape) and in corner-pin
                                // mode `SetLayerWarpCorner`; both now write
                                // `warp.grid` and `bezier_mesh.anchors`
                                // together.
                                layer.set_mesh_corner(*r, *c, old);
                                if let Some(bm) = layer.bezier_mesh.as_mut() {
                                    if let Some(slot) =
                                        bm.handles_h.get_mut(*r).and_then(|row| row.get_mut(*c))
                                    {
                                        *slot = start_handles.0;
                                    }
                                    if let Some(slot) =
                                        bm.handles_v.get_mut(*r).and_then(|row| row.get_mut(*c))
                                    {
                                        *slot = start_handles.1;
                                    }
                                }
                                emitted = Some(if *bezier {
                                    project.move_bezier_anchor_mutation(*layer_idx, *r, *c, new)
                                } else {
                                    project.set_layer_warp_corner_mutation(*layer_idx, *r, *c, new)
                                });
                            }
                        }
                    }
                }
                // 007-T3.1 — a tangent-handle drag. Same revert-then-emit
                // convention as the corner arm; `SetBezierHandle` carries a
                // whole-`Option` Reverse, so clearing a handle (⌥-click →
                // straight) undoes back to the authored position exactly.
                DragKind::BezierHandle {
                    layer_idx,
                    r,
                    c,
                    dir,
                    start_pos,
                } => {
                    let live = project.layers.get(*layer_idx).and_then(|l| {
                        let bm = l.bezier_mesh.as_ref()?;
                        match dir {
                            crate::project::schema::BezierHandleDir::Horizontal => {
                                bm.handles_h.get(*r)?.get(*c).copied()
                            }
                            crate::project::schema::BezierHandleDir::Vertical => {
                                bm.handles_v.get(*r)?.get(*c).copied()
                            }
                        }
                    });
                    if let Some(new) = live.flatten() {
                        let moved = match start_pos {
                            Some(old) => {
                                (new[0] - old[0]).abs() > 1e-6 || (new[1] - old[1]).abs() > 1e-6
                            }
                            None => true,
                        };
                        if moved {
                            set_bezier_handle_raw(project, *layer_idx, *r, *c, *dir, *start_pos);
                            emitted = Some(project.set_bezier_handle_mutation(
                                *layer_idx,
                                *r,
                                *c,
                                *dir,
                                Some(new),
                            ));
                        }
                    }
                }
            }
        }
        scene.drag = None;
        // 007-T3.3 — a released drag paints no guide; the WarpCorner arm
        // above only fires on `response.dragged()`, so it's already `None`
        // here on every drag-stop frame.
    }

    scene.active_snap_guide = new_snap_guide;
    emitted
}

// ── T3.8 / T3.9 ─────────────────────────────────────────────────────────────

/// 003-T3.8 — pure text helper for the mode banner. Extracted so it is
/// unit-testable without an egui context.
///
/// `has_layer_selected` is `true` when any `Selection` variant is set
/// (every variant carries a layer index, so `is_some()` is the correct
/// test — see `paint_warp_grid_overlay`'s gate logic).
pub fn mode_banner_copy(mode: EditMode, has_layer_selected: bool) -> &'static str {
    match mode {
        EditMode::Layer => "Drag to move. Shift-drag to scale. Alt-drag to rotate.",
        EditMode::Warp => {
            // 003-T3.29 — copy reflects the warp-as-placement model:
            // each corner is a point in projector space, and dragging
            // moves the layer on the wall directly (not a fine-tune
            // layered on top of a separate transform).
            if has_layer_selected {
                "Drag the corners to position the layer on the wall."
            } else {
                "Select a layer first."
            }
        }
        EditMode::Mask => {
            if has_layer_selected {
                "Drag a vertex. Double-click an edge to insert. Shift-click to delete."
            } else {
                "Select a layer first."
            }
        }
        // 007-T2.5 — extended with the stage overlay's drag/scale/rotate
        // grammar (spec §5.3): drag body to move, a corner handle to
        // scale, ⌥-drag or the rotation handle to rotate; Shift constrains
        // each (keep-aspect on scale, 15° snap on rotate) the same way it
        // does everywhere else in the workspace.
        EditMode::Rig => {
            // 007-T4.3: ⌥ is tofu at UI text size; spelled out like the mask
            // template labels (`inspector/mask.rs::template_label`) are.
            "Rig mode \u{2014} drag to move \u{00B7} corner to scale \u{00B7} Opt-drag to rotate \u{00B7} \u{21e7} constrains \u{00B7} arrows nudge \u{00B7} right-click to add"
        }
        EditMode::Inspect => "Click anything to inspect.",
    }
}

// ---------------------------------------------------------------------------
// 007-T0.2 — Escape never quits
// ---------------------------------------------------------------------------

/// What pressing Escape should do, in priority order. Quit is never one of
/// the options here — Escape is an in-editor "back off" gesture only; the
/// app quits solely via the native `⌘Q` menu item (`specs/007-ui-overhaul.md`
/// §7, §11.3).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EscapeAction {
    /// 007-T3.2 — a mask-draw session (`UiState::mask_draw`) is in
    /// progress; cancel it before anything else. The operator is mid-click
    /// sequence on the stage — leaving that session live while also
    /// clearing the selection or cancelling MIDI-learn would strand it.
    CancelDraw,
    /// A MIDI-learn target is armed; cancel it.
    CancelLearn,
    /// No learn in progress, but something is selected in the scene editor;
    /// clear the selection (and any in-flight drag).
    ClearSelection,
    /// Nothing armed or selected, but we're not in the default `Layer`
    /// mode; back out to `Layer`.
    LeaveMode,
    /// Already at rest (no learn, no selection, already in `Layer` mode);
    /// do nothing.
    Nothing,
}

/// Pure decision function for the Escape-key escalation ladder. Kept free of
/// winit/egui types so it's unit-testable without a running event loop; the
/// caller (`app.rs`'s output-window key handler) reads the three inputs from
/// live state, applies the returned action, and never calls
/// `event_loop.exit()` from this path.
///
/// Priority: cancel mask-draw > cancel MIDI-learn > clear selection > leave
/// non-Layer mode > no-op. Each step only fires when everything above it
/// doesn't apply, so a single Escape press does exactly one thing.
pub fn escape_action(
    draw_active: bool,
    learn_active: bool,
    has_selection: bool,
    mode: EditMode,
) -> EscapeAction {
    if draw_active {
        EscapeAction::CancelDraw
    } else if learn_active {
        EscapeAction::CancelLearn
    } else if has_selection {
        EscapeAction::ClearSelection
    } else if mode != EditMode::Layer {
        EscapeAction::LeaveMode
    } else {
        EscapeAction::Nothing
    }
}

// ---------------------------------------------------------------------------
// P4.7.1 — Capability-availability hints
// ---------------------------------------------------------------------------

/// Contextual state passed to [`capability_hint`] to decide which hint (if any)
/// to show in the mode banner.
///
/// P4.7.1: hints are static copy, not runtime feature detection.
pub struct HintContext {
    /// Current edit mode.
    pub mode: EditMode,
    /// `true` when a layer or mask vertex is selected.
    pub has_selection: bool,
    /// `true` when `AppState` is `SceneWizard` (the wizard is open).
    pub in_wizard: bool,
}

/// Return an optional static capability-availability hint for the current
/// context.
///
/// Hints educate the operator about capabilities that are either coming in a
/// future phase or already available but non-obvious. They appear below the
/// existing `mode_banner_copy` label as italic grey text.
///
/// Conditions (P4.7.1 spec):
/// - Mask mode + mask selected → "Bezier handles — Phase 7"
/// - Mask mode + no mask → "Fluid sim — Phase 2 preset in the FX layer menu"
/// - Scene Wizard (TemplateSelect step) → "AI scene generation — not planned
///   (pick a template instead)"
pub fn capability_hint(ctx: &HintContext) -> Option<&'static str> {
    if ctx.in_wizard {
        return Some("AI scene generation — not planned (pick a template instead)");
    }
    match ctx.mode {
        EditMode::Mask if ctx.has_selection => Some("Bezier handles — Phase 7"),
        EditMode::Mask => Some("Fluid sim — Phase 2 preset in the FX layer menu"),
        _ => None,
    }
}

/// 003-T3.8 — thin instruction strip at the top of the canvas.
///
/// Renders a single low-contrast label with guidance text that varies by
/// `scene.mode`. T4.15: fades the text in over `TRANSITION_MS` when the mode
/// changes. No border; small font; grey text so it doesn't compete with the
/// canvas content.
///
/// P4.7.1: also renders a capability-availability hint below the primary copy
/// when the current context matches one of the hint conditions.
///
/// 007-T1.4: no longer called from the stage — `ui::stage::paint_stage_banner`
/// renders the persistent banner *under* the frame instead (spec §3.2), from
/// the same `mode_banner_copy` / `capability_hint` this wraps. Kept, like
/// [`mode_banner_wizard`], for the `SceneWizard` context this two-line stacked
/// form still suits.
#[allow(dead_code)] // no call site until the wizard context wires it back up
pub fn mode_banner(ui: &mut egui::Ui, scene: &mut SceneEditorState) {
    mode_banner_with_hint(ui, scene, false);
}

/// Extended variant called from the `SceneWizard` context where `in_wizard`
/// is `true`. Wired from `handle_wizard_window_event` in P4.3.1.
#[allow(dead_code)] // wired by wizard rendering in app.rs
pub fn mode_banner_wizard(ui: &mut egui::Ui, scene: &mut SceneEditorState) {
    mode_banner_with_hint(ui, scene, true);
}

fn mode_banner_with_hint(ui: &mut egui::Ui, scene: &mut SceneEditorState, in_wizard: bool) {
    use crate::windows::anim::{TRANSITION_MS, animate_bool_to};

    let has_selection = scene.selected.is_some();
    let copy = mode_banner_copy(scene.mode, has_selection);

    // Each mode gets its own animation id so switching modes starts a fresh
    // 0→1 fade automatically — no manual reset needed.
    let anim_id = ui.id().with(("mode_banner_alpha", scene.mode as u8));
    let alpha = animate_bool_to(ui, anim_id, true, TRANSITION_MS);

    let color = TEXT_SECONDARY.linear_multiply(alpha);
    ui.label(egui::RichText::new(copy).small().color(color));

    // P4.7.1: capability-availability hint below the primary copy.
    let ctx = HintContext {
        mode: scene.mode,
        has_selection,
        in_wizard,
    };
    if let Some(hint) = capability_hint(&ctx) {
        ui.label(
            egui::RichText::new(hint)
                .small()
                .italics()
                .color(TEXT_SECONDARY.linear_multiply(alpha * 0.7)),
        );
    }
}

/// 003-T3.9 — map the current `EditMode` to the cursor icon that reflects
/// the user's pending action. Pure helper — easy to test without a GPU.
pub fn cursor_for_mode(mode: EditMode) -> egui::CursorIcon {
    match mode {
        EditMode::Layer => egui::CursorIcon::Default,
        EditMode::Warp => egui::CursorIcon::Crosshair,
        EditMode::Mask => egui::CursorIcon::Cell,
        // 007-T0.5 — Rig placement drags read as ordinary object handling;
        // the default arrow is right until T2.5 adds move/scale/rotate
        // affordances of its own.
        EditMode::Rig => egui::CursorIcon::Default,
        EditMode::Inspect => egui::CursorIcon::Default,
    }
}

/// 007-T1.4 — how prominently a layer's *mode-specific* stage geometry
/// (today: the mask polygon + its vertex handles) should render.
///
/// Spec §8's "accent = selection only" replaces 006 §B3's "polygon soup" —
/// every layer's mask painted in one purple, every frame, regardless of
/// mode or selection. Mask geometry only exists to look at while editing
/// masks: outside Mask mode every layer's mask is [`Emphasis::Hidden`],
/// selected or not (this also covers "in Layer mode draw no mask
/// vertices" — Layer mode hides masks entirely, vertices included). Inside
/// Mask mode the selected layer is [`Emphasis::Selected`] (full accent,
/// vertex handles visible); every other layer is [`Emphasis::Ghost`] (25%
/// alpha per [`crate::windows::theme::GHOST_ALPHA`], edges only, no
/// handles) so the operator still sees where other masks sit without
/// mistaking one for the one being edited.
///
/// Layer *outlines* don't use this — they have no mode-gated "hidden"
/// state (every enabled layer's bounding box is always visible, selected or
/// ghosted); see the inline selected/ghost split in
/// [`paint_layer_outlines`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Emphasis {
    /// The thing the operator is working on — full accent, handles visible.
    Selected,
    /// Present for context, not the focus — dimmed, no interactive handles.
    Ghost,
    /// Not drawn at all in this mode.
    Hidden,
}

/// Pure decision function behind [`Emphasis`] — see its docs for the rules.
/// Free of egui/painter types so it's unit-testable without a GPU.
pub fn emphasis_for(layer_idx: usize, selection: Selection, mode: EditMode) -> Emphasis {
    if mode != EditMode::Mask {
        return Emphasis::Hidden;
    }
    if selection.layer_index() == Some(layer_idx) {
        Emphasis::Selected
    } else {
        Emphasis::Ghost
    }
}

/// Paint a rotation-aware outline for every enabled layer. The selected
/// layer (spec §3.3: any `Selection` variant whose `layer_index()` names it,
/// not just `Selection::Layer`) is drawn in `ACCENT`; every other layer is
/// ghosted — a neutral outline at [`GHOST_ALPHA`] (007-T1.4 replaces the
/// per-layer `LAYER_PALETTE` colouring 006 §B3 flagged as "three unrelated
/// visual languages" with the one selection-emphasis scheme).
///
/// The rect math mirrors what the shader does: the unit quad in NDC
/// spans (-1, 1), is scaled by `(scale_x, scale_y)`, rotated around the
/// origin (anchor=0), then translated. Mapped into normalized output-
/// space ([0, 1] with y-down to match egui), the visible center is
/// `0.5 + translate` and each half-extent is `scale/2`.
pub fn paint_layer_outlines(
    project: &Project,
    scene: &SceneEditorState,
    painter: &egui::Painter,
    inner: egui::Rect,
) {
    let to_screen = |n: [f32; 2]| {
        egui::pos2(
            inner.left() + n[0] * inner.width(),
            inner.top() + n[1] * inner.height(),
        )
    };
    for (idx, layer) in project.layers.iter().enumerate() {
        if !layer.enabled {
            continue;
        }
        let (translate, scale, rotate_deg) = effective_static_transform(layer);
        let center = [0.5 + translate[0], 0.5 + translate[1]];
        let half = [scale[0].abs() * 0.5, scale[1].abs() * 0.5];
        // Renderer rotates math-positive (CCW in NDC, y-up). egui screen-y
        // is down, so to draw the same on-screen rotation we flip the
        // sin-axis term — visually a CCW shader rotation appears CCW in
        // the preview as well.
        let rad = rotate_deg.to_radians();
        let cos_r = rad.cos();
        let sin_r = -rad.sin();
        let signs = [(-1.0_f32, -1.0_f32), (1.0, -1.0), (1.0, 1.0), (-1.0, 1.0)];
        let corners: [egui::Pos2; 4] = std::array::from_fn(|i| {
            let (sx, sy) = signs[i];
            let lx = sx * half[0];
            let ly = sy * half[1];
            let rx = lx * cos_r - ly * sin_r;
            let ry = lx * sin_r + ly * cos_r;
            to_screen([center[0] + rx, center[1] + ry])
        });
        let selected = scene.selected.layer_index() == Some(idx);
        let color = if selected {
            ACCENT
        } else {
            TEXT_SECONDARY.linear_multiply(GHOST_ALPHA)
        };
        let stroke_w = if selected { 2.5 } else { 1.25 };
        let stroke = egui::Stroke::new(stroke_w, color);
        for i in 0..4 {
            painter.line_segment([corners[i], corners[(i + 1) % 4]], stroke);
        }
        // Label sits just above the top-left corner so it never overlaps
        // the rect interior.
        let label_pos = corners[0] - egui::vec2(0.0, 2.0);
        painter.text(
            label_pos,
            egui::Align2::LEFT_BOTTOM,
            // 007-T4.5g — the operator's name for the layer, the same
            // string the browser row and the inspector header show.
            // `layer.id` is the immutable key mutations and cues address
            // it by; it is not what the layer is *called*.
            layer.display_name(),
            egui::FontId::proportional(11.0),
            color,
        );
    }
}

/// 003-T3.5 — paint the *selected layer's* warp grid as a faint mesh
/// with a handle dot at every grid intersection. Other layers'
/// grids are intentionally not drawn so the canvas stays scoped to
/// the layer the operator is editing.
///
/// Caller wires this **only** when `scene.mode == EditMode::Warp`
/// and `scene.selected` is `Selection::Layer(idx)` or
/// `Selection::WarpCorner { warp: idx, .. }`.
///
/// `zoom` is the stage's current zoom factor (`UiState::zoom` /
/// `StageCx::zoom`) — 007-T3.3 uses it to grow the painted handle a little
/// below 1x (see `warp_handle_draw_radius_px`); it never affects the hit
/// radius (`handle_hit_radius_px` is deliberately zoom-independent).
pub fn paint_warp_grid_overlay(
    project: &Project,
    layer_idx: usize,
    scene: &SceneEditorState,
    painter: &egui::Painter,
    inner: egui::Rect,
    zoom: f32,
) {
    let Some(layer) = project.layers.get(layer_idx) else {
        return;
    };
    let warp = &layer.warp;
    let to_screen = |n: [f32; 2]| {
        egui::pos2(
            inner.left() + n[0] * inner.width(),
            inner.top() + n[1] * inner.height(),
        )
    };
    let mesh_stroke = egui::Stroke::new(1.0, MESH_LINE);
    // 007-T3.1 — when Bezier editing is live, draw the *rendered* outline
    // first: the Coons patch's boundary sampled at 16 steps per cell edge
    // (`BezierMesh::boundary_polyline`), which bows with the tangent
    // handles. The straight anchor-to-anchor grid below still paints, so
    // the operator can see how far the curve departs from the corner-pin
    // quad it started as.
    let bezier = bezier_editing_active(project, scene, layer_idx);
    if bezier {
        if let Some(bm) = layer.bezier_mesh.as_ref() {
            let pts = bm.boundary_polyline(BEZIER_OUTLINE_STEPS);
            if pts.len() >= 2 {
                let mut path: Vec<egui::Pos2> = pts.iter().map(|p| to_screen(*p)).collect();
                path.push(path[0]);
                painter.add(egui::Shape::line(
                    path,
                    egui::Stroke::new(1.5, ACCENT.linear_multiply(0.85)),
                ));
            }
        }
    }
    // Horizontal grid lines: one per vertex row.
    for row in warp.grid.iter() {
        for pair in row.windows(2) {
            let a = to_screen(pair[0]);
            let b = to_screen(pair[1]);
            painter.line_segment([a, b], mesh_stroke);
        }
    }
    // Vertical grid lines: walk columns.
    let cols = warp.grid.first().map(|r| r.len()).unwrap_or(0);
    for c in 0..cols {
        for r in 0..warp.grid.len().saturating_sub(1) {
            if warp.grid[r].len() <= c || warp.grid[r + 1].len() <= c {
                continue;
            }
            let a = to_screen(warp.grid[r][c]);
            let b = to_screen(warp.grid[r + 1][c]);
            painter.line_segment([a, b], mesh_stroke);
        }
    }
    // Handle dots at every intersection. 007-T3.3: the draw radius grows a
    // little below 1x zoom (`warp_handle_draw_radius_px`); the selected
    // handle gets an accent ring + white centre (roadmap M4) plus its
    // corner-name label (`corner_name`) so the operator can tell which
    // vertex is armed without hunting for the highlighted dot.
    let draw_radius = warp_handle_draw_radius_px(zoom);
    let cell_rows = warp.grid.len().saturating_sub(1).max(1);
    let cell_cols = warp
        .grid
        .first()
        .map(|r| r.len())
        .unwrap_or(2)
        .saturating_sub(1)
        .max(1);
    for (r, row) in warp.grid.iter().enumerate() {
        for (c, p) in row.iter().enumerate() {
            let center = to_screen(*p);
            let is_selected = matches!(
                scene.selected,
                Selection::WarpCorner { layer, corner: (sr, sc) }
                    if layer == layer_idx && sr == r && sc == c
            );
            let (fill, stroke) = if is_selected {
                (egui::Color32::WHITE, egui::Stroke::new(2.0, ACCENT))
            } else {
                (HANDLE_DEFAULT, egui::Stroke::new(1.0, HANDLE_OUTLINE))
            };
            painter.circle(center, draw_radius, fill, stroke);
            if bezier {
                // 007-T3.1 — anchors read as accent squares in Bezier
                // mode so they are distinguishable at a glance from the
                // round tangent handles painted below (spec §6).
                let half = draw_radius;
                painter.rect_stroke(
                    egui::Rect::from_center_size(center, egui::vec2(half * 2.0, half * 2.0)),
                    egui::CornerRadius::same(1),
                    egui::Stroke::new(1.5, if is_selected { ACCENT } else { MESH_LINE }),
                    egui::StrokeKind::Middle,
                );
            }
            if is_selected {
                // Below-right of the dot (not above-right): the TL corner
                // sits right under the frame's "<output> · WxH" tab
                // (`paint_frame_label`) and the layer-name label
                // (`paint_layer_outlines`), both anchored at the same
                // corner — a label placed above would render underneath /
                // merge into that text. Below-right stays clear of both for
                // every corner, at the cost of sitting over the live image
                // instead, so a small panel-colour backing chip keeps it
                // legible against bright footage.
                let label = corner_name(cell_rows, cell_cols, r, c);
                let pos = center + egui::vec2(draw_radius + 4.0, draw_radius + 4.0);
                let galley =
                    painter.layout_no_wrap(label, egui::FontId::proportional(10.0), ACCENT);
                let pad = egui::vec2(3.0, 1.0);
                let bg = egui::Rect::from_min_size(pos, galley.size() + pad * 2.0);
                painter.rect_filled(bg, egui::CornerRadius::same(2), HANDLE_OUTLINE);
                painter.galley(bg.min + pad, galley, ACCENT);
            }
        }
    }

    // 007-T3.1 — tangent handles: a small circle on a thin MESH line back
    // to its anchor. Painted last so they sit above the grid, and only in
    // Bezier mode — in corner-pin mode there is nothing to grab and the
    // extra dots would double the clutter of the T3.3 handle field.
    if !bezier {
        return;
    }
    let Some(bm) = layer.bezier_mesh.as_ref() else {
        return;
    };
    let handle_radius = (draw_radius * 0.7).max(3.5);
    for (r, row) in bm.anchors.iter().enumerate() {
        for (c, anchor) in row.iter().enumerate() {
            let a = to_screen(*anchor);
            for (dir, p) in [
                (
                    crate::project::schema::BezierHandleDir::Horizontal,
                    bm.resolved_h(r, c),
                ),
                (
                    crate::project::schema::BezierHandleDir::Vertical,
                    bm.resolved_v(r, c),
                ),
            ] {
                let Some(p) = p else { continue };
                let h = to_screen(p);
                let selected = matches!(
                    scene.selected,
                    Selection::BezierHandle { layer, anchor: (sr, sc), dir: sd }
                        if layer == layer_idx && sr == r && sc == c && sd == dir
                );
                painter.line_segment([a, h], egui::Stroke::new(1.0, MESH_LINE));
                let (fill, stroke) = if selected {
                    (egui::Color32::WHITE, egui::Stroke::new(2.0, ACCENT))
                } else {
                    (MESH_LINE, egui::Stroke::new(1.0, HANDLE_OUTLINE))
                };
                painter.circle(h, handle_radius, fill, stroke);
            }
        }
    }
}

/// 007-T3.1 — samples per cell edge when drawing the Bezier boundary.
/// 16 is the spec's figure: smooth at any practical stage zoom, and one
/// order of magnitude cheaper than the renderer's `sub = 12` per-cell
/// tessellation it is approximating.
pub const BEZIER_OUTLINE_STEPS: usize = 16;

/// 003-T3.10 / 007-T3.3 — paint the warp-corner-drag snap feedback: a faint
/// magnetic-zone indicator at each framebuffer corner (T3.10, unchanged —
/// release-time-only, `WARP_SNAP_RADIUS_PX`) plus a thin guide line for
/// T3.3's continuous drag-time edge/other-corner snap
/// (`scene.active_snap_guide`, set live by `handle_scene_input`). The two
/// checks are independent: a drag can show a guide line without being near
/// a framebuffer corner, or vice versa.
pub fn paint_warp_snap_indicator(
    project: &Project,
    scene: &SceneEditorState,
    painter: &egui::Painter,
    inner: egui::Rect,
) {
    let to_screen = |n: [f32; 2]| {
        egui::pos2(
            inner.left() + n[0] * inner.width(),
            inner.top() + n[1] * inner.height(),
        )
    };

    // T3.10 — framebuffer-corner magnetic zone.
    'corner_zone: {
        let Some(drag) = scene.drag.as_ref() else {
            break 'corner_zone;
        };
        let DragKind::WarpCorner {
            layer_idx, r, c, ..
        } = &drag.kind
        else {
            break 'corner_zone;
        };
        let Some(layer) = project.layers.get(*layer_idx) else {
            break 'corner_zone;
        };
        let Some(row) = layer.warp.grid.get(*r) else {
            break 'corner_zone;
        };
        let Some(p) = row.get(*c) else {
            break 'corner_zone;
        };
        let Some(target) = snap_corner_target(*p, inner) else {
            break 'corner_zone;
        };
        let center = to_screen(target);
        painter.circle(
            center,
            WARP_SNAP_RADIUS_PX,
            ACCENT_DIM.linear_multiply(0.3),
            egui::Stroke::new(1.5, ACCENT),
        );
    }

    // 007-T3.3 — continuous edge / other-corner snap guide line(s).
    if let Some(guide) = scene.active_snap_guide {
        let stroke = egui::Stroke::new(1.0, ACCENT.linear_multiply(0.8));
        if let Some(x) = guide.x {
            let sx = inner.left() + x * inner.width();
            painter.line_segment(
                [egui::pos2(sx, inner.top()), egui::pos2(sx, inner.bottom())],
                stroke,
            );
        }
        if let Some(y) = guide.y {
            let sy = inner.top() + y * inner.height();
            painter.line_segment(
                [egui::pos2(inner.left(), sy), egui::pos2(inner.right(), sy)],
                stroke,
            );
        }
    }
}

/// Paint mask polygon overlays for every warp inside `inner` (the
/// preview rect). Edges + vertex handles are drawn after the texture
/// so they sit on top of the live image.
///
/// `selected_mask_node` is `UiState::selected_mask_node` — which node the
/// Mask section's node list has selected (007-T3.2), independent of any
/// vertex-level `Selection::MaskGraphVertex`. Either one marks a graph
/// polygon `ACCENT` instead of its resting `MASK` colour.
pub fn paint_mask_overlays(
    project: &Project,
    scene: &SceneEditorState,
    mode: EditMode,
    painter: &egui::Painter,
    inner: egui::Rect,
    selected_mask_node: Option<crate::project::schema::NodeId>,
) {
    let to_screen = |n: [f32; 2]| {
        egui::pos2(
            inner.left() + n[0] * inner.width(),
            inner.top() + n[1] * inner.height(),
        )
    };
    for (w_idx, layer) in project.layers.iter().enumerate() {
        let emphasis = emphasis_for(w_idx, scene.selected, mode);
        if emphasis == Emphasis::Hidden {
            continue;
        }

        if let Some(graph) = &layer.mask_graph {
            paint_mask_graph_overlay(
                graph,
                w_idx,
                emphasis,
                scene.selected,
                selected_mask_node,
                painter,
                to_screen,
            );
            continue;
        }

        let warp = &layer.warp;
        let n = warp.mask_polygon.len();
        if n < 2 {
            continue;
        }
        // Selected layer's mask reads as "yours" — full-alpha ACCENT, same
        // as the outline. Every other layer visible in Mask mode is a
        // dimmed, violet (§8: mask = violet) hint of where it sits, never
        // mistakable for the one being edited.
        let edge_color = if emphasis == Emphasis::Selected {
            ACCENT
        } else {
            MASK_EDGE.linear_multiply(GHOST_ALPHA)
        };
        let edge_stroke = egui::Stroke::new(1.5, edge_color);
        for i in 0..n {
            let a = to_screen(warp.mask_polygon[i]);
            let b = to_screen(warp.mask_polygon[(i + 1) % n]);
            painter.line_segment([a, b], edge_stroke);
        }
        // Ghosted layers get edges only — no vertex handles to grab.
        if emphasis != Emphasis::Selected {
            continue;
        }
        for (v_idx, p) in warp.mask_polygon.iter().enumerate() {
            let center = to_screen(*p);
            let is_selected_vertex = matches!(
                scene.selected,
                Selection::MaskVertex { layer, vertex }
                    if layer == w_idx && vertex == v_idx
            );
            let (fill, stroke) = if is_selected_vertex {
                (HANDLE_ACTIVE, egui::Stroke::new(2.0, egui::Color32::WHITE))
            } else {
                (HANDLE_DEFAULT, egui::Stroke::new(1.0, HANDLE_OUTLINE))
            };
            painter.circle(center, MASK_HANDLE_DRAW_PX, fill, stroke);
        }
    }
}

/// Edge-stroke style for a `MaskGraph` node row — spec bullet 4: "base =
/// solid MASK, subtract = dashed MASK, union = dotted".
#[derive(Clone, Copy, PartialEq, Eq)]
enum GraphEdgeStyle {
    Solid,
    Dashed,
    Dotted,
}

fn paint_polygon_outline(
    painter: &egui::Painter,
    screen_points: &[Pos2],
    stroke: egui::Stroke,
    style: GraphEdgeStyle,
) {
    let n = screen_points.len();
    if n < 2 {
        return;
    }
    for i in 0..n {
        let a = screen_points[i];
        let b = screen_points[(i + 1) % n];
        match style {
            GraphEdgeStyle::Solid => {
                painter.line_segment([a, b], stroke);
            }
            GraphEdgeStyle::Dashed => paint_dashed_segment(painter, a, b, stroke, 7.0, 5.0),
            GraphEdgeStyle::Dotted => paint_dotted_segment(painter, a, b, stroke, 6.0),
        }
    }
}

fn paint_dashed_segment(
    painter: &egui::Painter,
    a: Pos2,
    b: Pos2,
    stroke: egui::Stroke,
    dash_len: f32,
    gap_len: f32,
) {
    let delta = b - a;
    let len = delta.length();
    if len < 1e-3 {
        return;
    }
    let dir = delta / len;
    let mut t = 0.0_f32;
    while t < len {
        let end = (t + dash_len).min(len);
        painter.line_segment([a + dir * t, a + dir * end], stroke);
        t += dash_len + gap_len;
    }
}

fn paint_dotted_segment(
    painter: &egui::Painter,
    a: Pos2,
    b: Pos2,
    stroke: egui::Stroke,
    spacing: f32,
) {
    let delta = b - a;
    let len = delta.length();
    if len < 1e-3 {
        painter.circle_filled(a, stroke.width.max(1.5), stroke.color);
        return;
    }
    let dir = delta / len;
    let mut t = 0.0_f32;
    while t <= len {
        painter.circle_filled(a + dir * t, stroke.width.max(1.5), stroke.color);
        t += spacing;
    }
}

/// Paint every polygon node of a `MaskGraph`, plus a small corner label for
/// any Luma/Chroma key node (which has no polygon to draw). Vertex handles
/// are painted only on the selected node — either the node-list selection
/// (`selected_mask_node`) or whichever node a `Selection::MaskGraphVertex`
/// names — and only when the owning layer itself is `Emphasis::Selected`.
#[allow(clippy::too_many_arguments)]
fn paint_mask_graph_overlay(
    graph: &crate::project::schema::MaskGraph,
    w_idx: usize,
    emphasis: Emphasis,
    selection: Selection,
    selected_mask_node: Option<crate::project::schema::NodeId>,
    painter: &egui::Painter,
    to_screen: impl Fn([f32; 2]) -> Pos2,
) {
    use crate::project::mask_graph::MaskGraphRowKind;

    let vertex_selected_node = match selection {
        Selection::MaskGraphVertex { layer, node, .. } if layer == w_idx => Some(node),
        _ => None,
    };

    for row in graph.display_rows() {
        let node_selected = emphasis == Emphasis::Selected
            && (Some(row.id) == selected_mask_node || Some(row.id) == vertex_selected_node);

        match row.kind {
            MaskGraphRowKind::LumaKey | MaskGraphRowKind::ChromaKey => {
                // No polygon to draw — a corner label is enough to say
                // "a key node is part of this mask" (spec bullet 4).
                if emphasis != Emphasis::Selected {
                    continue;
                }
                let label = match row.kind {
                    MaskGraphRowKind::LumaKey => "\u{2600} Luma key",
                    MaskGraphRowKind::ChromaKey => "\u{25C8} Chroma key",
                    _ => unreachable!(),
                };
                let color = if node_selected { ACCENT } else { MASK_EDGE };
                painter.text(
                    to_screen([0.0, 0.0]) + egui::vec2(4.0, 4.0),
                    egui::Align2::LEFT_TOP,
                    label,
                    egui::FontId::proportional(11.0),
                    color,
                );
            }
            MaskGraphRowKind::Inverse => {} // no polygon of its own
            MaskGraphRowKind::Base | MaskGraphRowKind::Subtract | MaskGraphRowKind::Union => {
                let Some((poly_id, count, _feather)) = row.polygon else {
                    continue;
                };
                if count < 2 {
                    continue;
                }
                let Some(points) = graph.points(poly_id) else {
                    continue;
                };
                let screen_points: Vec<Pos2> = points.iter().map(|p| to_screen(*p)).collect();
                let style = match row.kind {
                    MaskGraphRowKind::Base => GraphEdgeStyle::Solid,
                    MaskGraphRowKind::Subtract => GraphEdgeStyle::Dashed,
                    MaskGraphRowKind::Union => GraphEdgeStyle::Dotted,
                    _ => unreachable!(),
                };
                let color = if node_selected {
                    ACCENT
                } else if emphasis == Emphasis::Selected {
                    MASK_EDGE
                } else {
                    MASK_EDGE.linear_multiply(GHOST_ALPHA)
                };
                paint_polygon_outline(
                    painter,
                    &screen_points,
                    egui::Stroke::new(1.5, color),
                    style,
                );

                if emphasis != Emphasis::Selected {
                    continue;
                }
                let show_handles = Some(poly_id) == selected_mask_node.or(vertex_selected_node);
                if !show_handles {
                    continue;
                }
                for (v_idx, center) in screen_points.iter().enumerate() {
                    let is_selected_vertex = matches!(
                        selection,
                        Selection::MaskGraphVertex { layer, node, vertex }
                            if layer == w_idx && node == poly_id && vertex == v_idx
                    );
                    let (fill, stroke) = if is_selected_vertex {
                        (HANDLE_ACTIVE, egui::Stroke::new(2.0, egui::Color32::WHITE))
                    } else {
                        (HANDLE_DEFAULT, egui::Stroke::new(1.0, HANDLE_OUTLINE))
                    };
                    painter.circle(*center, MASK_HANDLE_DRAW_PX, fill, stroke);
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::project::schema::{BlendMode, LayerConfig, LayerKind, Transform2D, WarpMesh};
    use std::path::PathBuf;

    /// Build a layer whose Effect::Transform produces the given static
    /// translate / scale. Hit-testing reads the chain, so the static
    /// `LayerConfig.transform` field is left at its (unused) default.
    /// Builds a layer whose `Effect::Transform` *and* warp-mesh quad both
    /// reflect `translate`/`scale` — `hit_layer` (007-T4.3) reads the warp
    /// mesh, not the (inert) Transform, so a test layer needs both in
    /// agreement or it hit-tests as a full-frame quad regardless of `scale`.
    fn dummy_layer(id: &str, translate: [f32; 2], scale: [f32; 2]) -> LayerConfig {
        let center = [0.5 + translate[0], 0.5 + translate[1]];
        let half = [scale[0].abs() * 0.5, scale[1].abs() * 0.5];
        let mut warp = WarpMesh::identity();
        warp.grid = vec![
            vec![
                [center[0] - half[0], center[1] - half[1]],
                [center[0] + half[0], center[1] - half[1]],
            ],
            vec![
                [center[0] - half[0], center[1] + half[1]],
                [center[0] + half[0], center[1] + half[1]],
            ],
        ];
        LayerConfig {
            id: id.into(),
            name: None,
            kind: LayerKind::Svg {
                svg_path: PathBuf::from("/tmp/x.svg"),
            },
            enabled: true,
            transform: Transform2D::default(),
            // 004-T1.15 — wrap Effect in EffectNode.
            effects: vec![crate::effects::EffectNode {
                enabled: true,
                effect: Effect::Transform {
                    translate,
                    rotate_deg: Modulator::Static(0.0),
                    scale_x: Modulator::Static(scale[0]),
                    scale_y: Modulator::Static(scale[1]),
                },
            }],
            blend_mode: BlendMode::Normal,
            opacity: 1.0,
            warp,
            muted: false,
            bezier_mesh: None,
            mask_graph: None,
            outputs: Default::default(),
        }
    }

    /// Click at the center of the preview hits a layer that covers the
    /// whole frame (translate=0, scale=1).
    #[test]
    fn hit_layer_center_full_frame() {
        let mut project = Project::default();
        project
            .layers
            .push(dummy_layer("a", [0.0, 0.0], [1.0, 1.0]));
        let rect = egui::Rect::from_min_max(egui::pos2(0.0, 0.0), egui::pos2(100.0, 100.0));
        let pos = egui::pos2(50.0, 50.0);
        assert_eq!(hit_layer(&project, pos, rect), Some(0));
    }

    /// Topmost (last) of two stacked layers wins.
    #[test]
    fn hit_layer_top_of_stack_wins() {
        let mut project = Project::default();
        project
            .layers
            .push(dummy_layer("bottom", [0.0, 0.0], [1.0, 1.0]));
        project
            .layers
            .push(dummy_layer("top", [0.0, 0.0], [0.5, 0.5]));
        let rect = egui::Rect::from_min_max(egui::pos2(0.0, 0.0), egui::pos2(100.0, 100.0));
        // Center hits both; we should select the top layer.
        let pos = egui::pos2(50.0, 50.0);
        assert_eq!(hit_layer(&project, pos, rect), Some(1));
        // Edge hits only bottom (top is half-size).
        let pos_edge = egui::pos2(10.0, 50.0);
        assert_eq!(hit_layer(&project, pos_edge, rect), Some(0));
    }

    /// 007-T4.3 regression: `hit_layer` used to test the (inert)
    /// `Effect::Transform` box, which sits at its identity default for
    /// every layer once placement moved to the warp mesh — so *any* click
    /// in frame matched "the topmost layer", full stop, never mind where
    /// its mesh actually put it. Two layers here share the exact same
    /// (full-frame, identity) `Effect::Transform`; only their warp meshes
    /// differ. If `hit_layer` were still reading Transform, both assertions
    /// below would resolve to the topmost layer.
    #[test]
    fn hit_layer_follows_the_warp_mesh_not_the_inert_transform() {
        let mut project = Project::default();
        project
            .layers
            .push(dummy_layer("bottom", [0.0, 0.0], [1.0, 1.0]));
        let mut top = dummy_layer("top", [0.0, 0.0], [1.0, 1.0]);
        // Right half of the frame only.
        top.warp.grid = vec![vec![[0.5, 0.0], [1.0, 0.0]], vec![[0.5, 1.0], [1.0, 1.0]]];
        project.layers.push(top);
        let rect = egui::Rect::from_min_max(egui::pos2(0.0, 0.0), egui::pos2(100.0, 100.0));
        // Left half: only bottom's mesh covers it.
        assert_eq!(hit_layer(&project, egui::pos2(25.0, 50.0), rect), Some(0));
        // Right half: both meshes cover it; top (drawn later) wins.
        assert_eq!(hit_layer(&project, egui::pos2(75.0, 50.0), rect), Some(1));
    }

    #[test]
    fn hit_layer_skips_disabled() {
        let mut project = Project::default();
        let mut top = dummy_layer("top", [0.0, 0.0], [1.0, 1.0]);
        top.enabled = false;
        project
            .layers
            .push(dummy_layer("bottom", [0.0, 0.0], [1.0, 1.0]));
        project.layers.push(top);
        let rect = egui::Rect::from_min_max(egui::pos2(0.0, 0.0), egui::pos2(100.0, 100.0));
        assert_eq!(hit_layer(&project, egui::pos2(50.0, 50.0), rect), Some(0));
    }

    // ── 007-T1.4: emphasis_for ───────────────────────────────────────────

    /// Outside Mask mode every layer's mask is `Hidden`, selected or not —
    /// this is "masks not drawn at all unless in Mask mode" *and* "in Layer
    /// mode draw no mask vertices" in one rule.
    #[test]
    fn emphasis_for_hides_masks_outside_mask_mode() {
        let selected = Selection::Layer(1);
        for mode in [EditMode::Layer, EditMode::Warp, EditMode::Rig] {
            assert_eq!(emphasis_for(0, selected, mode), Emphasis::Hidden);
            assert_eq!(emphasis_for(1, selected, mode), Emphasis::Hidden);
        }
    }

    /// In Mask mode, the selected layer pops; every other layer is ghosted,
    /// never hidden — the operator can still see where other masks sit.
    #[test]
    fn emphasis_for_marks_only_the_selected_layer_in_mask_mode() {
        let selected = Selection::Layer(2);
        assert_eq!(
            emphasis_for(2, selected, EditMode::Mask),
            Emphasis::Selected
        );
        assert_eq!(emphasis_for(0, selected, EditMode::Mask), Emphasis::Ghost);
        assert_eq!(emphasis_for(5, selected, EditMode::Mask), Emphasis::Ghost);
    }

    /// A `MaskVertex` selection (not `Selection::Layer`) still names its
    /// owning layer as "selected" — `layer_index()` covers every intra-layer
    /// variant, and `emphasis_for` must use it, not match on `Layer` alone.
    #[test]
    fn emphasis_for_reads_layer_index_not_just_selection_layer() {
        let selected = Selection::MaskVertex {
            layer: 3,
            vertex: 1,
        };
        assert_eq!(
            emphasis_for(3, selected, EditMode::Mask),
            Emphasis::Selected
        );
        assert_eq!(emphasis_for(0, selected, EditMode::Mask), Emphasis::Ghost);
    }

    /// Nothing selected in Mask mode ghosts every layer — there is no
    /// "selected" without a selection.
    #[test]
    fn emphasis_for_no_selection_ghosts_every_layer_in_mask_mode() {
        assert_eq!(
            emphasis_for(0, Selection::None, EditMode::Mask),
            Emphasis::Ghost
        );
        assert_eq!(
            emphasis_for(4, Selection::None, EditMode::Mask),
            Emphasis::Ghost
        );
    }

    // ── 007-T1.4: hit radius is screen-px, not zoom-scaled ──────────────

    #[test]
    fn handle_hit_radius_px_does_not_shrink_with_zoom() {
        // The radius is a screen-px constant; "zoom" lives entirely in how
        // big `preview_rect` is, never as a parameter here. An earlier draft
        // considered dividing by zoom — this pins the correct (identity)
        // behaviour so that regresses loudly.
        assert_eq!(handle_hit_radius_px(MASK_HANDLE_HIT_PX), MASK_HANDLE_HIT_PX);
        assert_eq!(handle_hit_radius_px(WARP_HANDLE_HIT_PX), WARP_HANDLE_HIT_PX);
    }

    /// End-to-end: a click `MASK_HANDLE_HIT_PX - 4` screen px from a vertex
    /// hits it whether the preview rect is small ("zoomed out") or large
    /// ("zoomed in") — the same *screen* offset, not the same *normalized*
    /// offset, must decide the hit in both cases.
    #[test]
    fn hit_mask_vertex_radius_is_constant_in_screen_px_across_preview_rect_sizes() {
        let mut project = Project::default();
        let mut layer = dummy_layer("a", [0.0, 0.0], [1.0, 1.0]);
        layer.warp.mask_polygon = vec![[0.5, 0.5]];
        project.layers.push(layer);

        let offset = MASK_HANDLE_HIT_PX - 4.0;

        // "Zoomed out": a 100×100 preview puts the vertex at screen (50,50).
        let small_rect = egui::Rect::from_min_max(egui::pos2(0.0, 0.0), egui::pos2(100.0, 100.0));
        let near_small = egui::pos2(50.0 + offset, 50.0);
        assert_eq!(
            hit_mask_vertex(&project, near_small, small_rect),
            Some((0, None, 0))
        );

        // "Zoomed in": a 2000×2000 preview puts the same vertex at screen
        // (1000,1000). The *same* screen-px offset must still hit — a
        // radius that shrank with the bigger rect would miss here.
        let big_rect = egui::Rect::from_min_max(egui::pos2(0.0, 0.0), egui::pos2(2000.0, 2000.0));
        let near_big = egui::pos2(1000.0 + offset, 1000.0);
        assert_eq!(
            hit_mask_vertex(&project, near_big, big_rect),
            Some((0, None, 0))
        );

        // Just outside the radius misses in both cases.
        let just_outside = MASK_HANDLE_HIT_PX + 4.0;
        assert_eq!(
            hit_mask_vertex(&project, egui::pos2(50.0 + just_outside, 50.0), small_rect),
            None
        );
        assert_eq!(
            hit_mask_vertex(
                &project,
                egui::pos2(1000.0 + just_outside, 1000.0),
                big_rect
            ),
            None
        );
    }

    /// `mutate_transform_effect` appends a default Transform effect when the
    /// chain has none, so a fresh hand-edited project where the operator
    /// removed the default Transform still works for drag.
    #[test]
    fn mutate_transform_effect_appends_when_missing() {
        let mut layer = LayerConfig {
            id: "a".into(),
            name: None,
            kind: LayerKind::Svg {
                svg_path: PathBuf::from("/tmp/x.svg"),
            },
            enabled: true,
            transform: Transform2D::default(),
            effects: Vec::new(), // No Transform effect.
            blend_mode: BlendMode::Normal,
            opacity: 1.0,
            warp: WarpMesh::identity(),
            muted: false,
            bezier_mesh: None,
            mask_graph: None,
            outputs: Default::default(),
        };
        mutate_transform_effect(&mut layer, |t, _r, _sx, _sy| {
            *t = [0.25, 0.0];
        });
        assert_eq!(layer.effects.len(), 1);
        // 004-T1.14 — match on EffectNode.effect
        match &layer.effects[0].effect {
            Effect::Transform { translate, .. } => assert_eq!(*translate, [0.25, 0.0]),
            other => panic!("expected Transform, got {other:?}"),
        }
    }

    #[test]
    fn effective_static_transform_reads_chain() {
        let layer = dummy_layer("a", [0.1, 0.2], [0.5, 0.5]);
        let (t, s, r) = effective_static_transform(&layer);
        assert_eq!(t, [0.1, 0.2]);
        assert_eq!(s, [0.5, 0.5]);
        assert_eq!(r, 0.0);
    }

    #[test]
    fn screen_to_normalized_round_trip() {
        let rect = egui::Rect::from_min_max(egui::pos2(10.0, 20.0), egui::pos2(110.0, 220.0));
        let n = screen_to_normalized(egui::pos2(60.0, 120.0), rect).expect("inside");
        assert!((n[0] - 0.5).abs() < 1e-4);
        assert!((n[1] - 0.5).abs() < 1e-4);
        // Outside the rect returns None.
        assert!(screen_to_normalized(egui::pos2(0.0, 0.0), rect).is_none());
    }

    // --- 003-T3.8: mode_banner_copy tests ---

    /// Warp mode with no layer selected must return "Select a layer first."
    #[test]
    fn mode_banner_copy_warp_no_layer_returns_select_first() {
        assert_eq!(
            super::mode_banner_copy(EditMode::Warp, false),
            "Select a layer first."
        );
    }

    /// Warp mode with a layer selected must return the drag instruction.
    /// 003-T3.29 — copy updated for the warp-as-placement model.
    #[test]
    fn mode_banner_copy_warp_with_layer_returns_drag_instruction() {
        assert_eq!(
            super::mode_banner_copy(EditMode::Warp, true),
            "Drag the corners to position the layer on the wall."
        );
    }

    /// Mask mode with no layer selected must also return "Select a layer first."
    #[test]
    fn mode_banner_copy_mask_no_layer_returns_select_first() {
        assert_eq!(
            super::mode_banner_copy(EditMode::Mask, false),
            "Select a layer first."
        );
    }

    // --- 007-T0.2: escape_action tests ---

    /// 007-T3.2 — an in-progress mask-draw session wins over everything
    /// else, including MIDI-learn: the operator is mid-click-sequence on
    /// the stage and Esc must cancel the draw, not strand it.
    #[test]
    fn escape_action_cancels_draw_before_anything_else() {
        assert_eq!(
            super::escape_action(true, true, true, EditMode::Warp),
            super::EscapeAction::CancelDraw
        );
    }

    /// MIDI-learn armed wins over selection/mode once no draw is active.
    #[test]
    fn escape_action_cancels_learn_when_active() {
        assert_eq!(
            super::escape_action(false, true, true, EditMode::Warp),
            super::EscapeAction::CancelLearn
        );
    }

    /// No draw, no learn in progress, but a layer is selected: clear the
    /// selection.
    #[test]
    fn escape_action_clears_selection_when_selected() {
        assert_eq!(
            super::escape_action(false, false, true, EditMode::Layer),
            super::EscapeAction::ClearSelection
        );
    }

    /// No draw, no learn, no selection, but not in the default Layer mode:
    /// back out to Layer.
    #[test]
    fn escape_action_leaves_mode_when_no_selection() {
        assert_eq!(
            super::escape_action(false, false, false, EditMode::Mask),
            super::EscapeAction::LeaveMode
        );
    }

    /// At rest — nothing drawing, no learn, no selection, already in Layer
    /// mode: no-op. Escape must never map to quitting the app.
    #[test]
    fn escape_action_nothing_when_at_rest() {
        assert_eq!(
            super::escape_action(false, false, false, EditMode::Layer),
            super::EscapeAction::Nothing
        );
    }

    // --- P4.7.1: capability_hint tests ---

    /// In wizard: hint mentions "AI scene generation".
    #[test]
    fn capability_hint_in_wizard_returns_ai_hint() {
        let ctx = super::HintContext {
            mode: EditMode::Layer,
            has_selection: false,
            in_wizard: true,
        };
        let hint = super::capability_hint(&ctx);
        assert!(hint.is_some(), "expected Some hint in wizard mode");
        assert!(
            hint.unwrap().contains("AI scene generation"),
            "wizard hint must mention AI scene generation"
        );
    }

    /// Mask mode + mask selected → "Bezier handles" hint.
    #[test]
    fn capability_hint_mask_with_selection_returns_bezier() {
        let ctx = super::HintContext {
            mode: EditMode::Mask,
            has_selection: true,
            in_wizard: false,
        };
        let hint = super::capability_hint(&ctx);
        assert!(hint.is_some(), "expected hint in Mask mode with selection");
        assert!(
            hint.unwrap().contains("Bezier"),
            "mask-with-selection hint must mention Bezier"
        );
    }

    /// Mask mode + no mask → "Fluid sim" hint.
    #[test]
    fn capability_hint_mask_no_selection_returns_fluid_sim() {
        let ctx = super::HintContext {
            mode: EditMode::Mask,
            has_selection: false,
            in_wizard: false,
        };
        let hint = super::capability_hint(&ctx);
        assert!(
            hint.is_some(),
            "expected hint in Mask mode without selection"
        );
        assert!(
            hint.unwrap().contains("Fluid sim"),
            "mask-no-selection hint must mention Fluid sim"
        );
    }

    /// Default Editing mode with no selection → no hint.
    #[test]
    fn capability_hint_layer_mode_no_hint() {
        let ctx = super::HintContext {
            mode: EditMode::Layer,
            has_selection: false,
            in_wizard: false,
        };
        assert_eq!(
            super::capability_hint(&ctx),
            None,
            "Layer mode with no selection must return no hint"
        );
    }

    // --- 003-T3.9: cursor_for_mode tests ---

    /// 003-T3.10 — releasing a corner at one of the four framebuffer
    /// corners snaps; releasing far away does not. The snap radius is
    /// in screen pixels, so the same normalized delta snaps on a small
    /// preview but not on a large one (or vice versa).
    #[test]
    fn snap_corner_target_picks_nearest_framebuffer_corner() {
        let rect = egui::Rect::from_min_size(egui::pos2(0.0, 0.0), egui::vec2(1000.0, 1000.0));
        // 0.005 normalized × 1000 px = 5 px, well within 10 px radius.
        assert_eq!(
            super::snap_corner_target([0.005, 0.005], rect),
            Some([0.0, 0.0]),
            "near top-left should snap to (0, 0)"
        );
        assert_eq!(
            super::snap_corner_target([0.995, 0.005], rect),
            Some([1.0, 0.0]),
            "near top-right should snap to (1, 0)"
        );
        assert_eq!(
            super::snap_corner_target([0.5, 0.5], rect),
            None,
            "centre is far from every corner"
        );
        // 0.05 normalized × 1000 px = 50 px, outside the 10 px radius.
        assert_eq!(
            super::snap_corner_target([0.05, 0.05], rect),
            None,
            "50 px from top-left is outside the snap radius"
        );
    }

    /// Exhaustive 4-arm check of the EditMode → CursorIcon mapping.
    #[test]
    fn cursor_for_mode_maps_correctly() {
        use egui::CursorIcon;
        let cases = [
            (EditMode::Layer, CursorIcon::Default),
            (EditMode::Warp, CursorIcon::Crosshair),
            (EditMode::Mask, CursorIcon::Cell),
            (EditMode::Inspect, CursorIcon::Default),
        ];
        for (mode, expected) in cases {
            assert_eq!(
                super::cursor_for_mode(mode),
                expected,
                "cursor_for_mode({mode:?}) should be {expected:?}"
            );
        }
    }

    // --- 003-T3.7: EditMode tests ---

    /// `EditMode::default()` must be `Layer` (the operator starts in layer-
    /// drag mode and only enters Mask/Warp/Inspect explicitly).
    #[test]
    fn edit_mode_default_is_layer() {
        assert_eq!(EditMode::default(), EditMode::Layer);
    }

    /// All four variants must be pairwise distinct so downstream code that
    /// matches on mode cannot silently conflate two states.
    #[test]
    fn edit_mode_variants_are_distinct() {
        let all = [
            EditMode::Layer,
            EditMode::Warp,
            EditMode::Mask,
            EditMode::Inspect,
        ];
        for (i, a) in all.iter().enumerate() {
            for (j, b) in all.iter().enumerate() {
                if i == j {
                    assert_eq!(a, b, "same variant must equal itself");
                } else {
                    assert_ne!(a, b, "distinct variants must not be equal");
                }
            }
        }
    }

    /// Touching a mask vertex in `hit_mask_vertex` must auto-switch
    /// `SceneEditorState::mode` to `EditMode::Mask`.
    ///
    /// We drive `hit_mask_vertex` + the mode-switch logic directly rather
    /// than synthesising a full `egui::Response` (which requires a live
    /// egui context). The integration-level smoke test that calls
    /// `handle_scene_input` end-to-end is tracked as T3.26.
    #[test]
    fn selecting_mask_vertex_switches_to_mask_mode() {
        // Build a project with one layer that has a 4-vertex mask polygon
        // in the top-left quadrant of normalized space.
        let mut layer = dummy_layer("a", [0.0, 0.0], [1.0, 1.0]);
        layer.warp.mask_polygon = vec![[0.1, 0.1], [0.4, 0.1], [0.4, 0.4], [0.1, 0.4]];
        let mut project = Project::default();
        project.layers.push(layer);

        let preview_rect = egui::Rect::from_min_max(egui::pos2(0.0, 0.0), egui::pos2(200.0, 200.0));

        // Screen position of the first vertex ([0.1, 0.1] → (20, 20) in the
        // 200×200 preview rect) — well within MASK_HANDLE_HIT_PX.
        let pos = egui::pos2(20.0, 20.0);

        // Confirm hit_mask_vertex finds it.
        let hit = hit_mask_vertex(&project, pos, preview_rect);
        assert_eq!(hit, Some((0, None, 0)), "expected vertex hit at (0, 0)");

        // Simulate the drag_started branch that sets mode + selected.
        let (w_idx, node, v_idx) = hit.unwrap();
        assert_eq!(node, None, "legacy polygon path — no mask graph");
        let start_pos = project.layers[w_idx].warp.mask_polygon[v_idx];
        let mut scene = SceneEditorState::default();
        assert_eq!(scene.mode, EditMode::Layer, "starts in Layer mode");

        scene.mode = EditMode::Mask;
        scene.selected = Selection::MaskVertex {
            layer: w_idx,
            vertex: v_idx,
        };
        scene.drag = Some(DragSession {
            start_screen: pos,
            kind: DragKind::MaskVertex {
                warp: w_idx,
                idx: v_idx,
                start_pos,
            },
        });

        assert_eq!(
            scene.mode,
            EditMode::Mask,
            "mode must be Mask after vertex hit"
        );
        assert_eq!(
            scene.selected,
            Selection::MaskVertex {
                layer: 0,
                vertex: 0
            }
        );
    }

    // 003-T3.29 — Layer-mode drag math now operates on the warp grid.
    // Centroid + translate + scale + rotate helpers each get a tight
    // unit test so the math is pinned independent of the egui layer.
    fn placement_grid() -> Vec<Vec<[f32; 2]>> {
        vec![
            vec![[0.25, 0.25], [0.75, 0.25]],
            vec![[0.25, 0.75], [0.75, 0.75]],
        ]
    }

    fn approx2(a: [f32; 2], b: [f32; 2]) -> bool {
        (a[0] - b[0]).abs() < 1e-5 && (a[1] - b[1]).abs() < 1e-5
    }

    #[test]
    fn warp_grid_centroid_of_default_placement_is_screen_center() {
        let g = placement_grid();
        let c = super::warp_grid_centroid(&g);
        assert!(approx2(c, [0.5, 0.5]));
    }

    #[test]
    fn translated_grid_shifts_every_point() {
        let g = placement_grid();
        let out = super::translated_grid(&g, 0.1, -0.05);
        assert!(approx2(out[0][0], [0.35, 0.20]));
        assert!(approx2(out[1][1], [0.85, 0.70]));
    }

    /// Scale × 2 about (0.5, 0.5) sends (0.25, 0.25) → (0.0, 0.0)
    /// and (0.75, 0.75) → (1.0, 1.0). Centroid unchanged.
    #[test]
    fn scaled_grid_doubles_about_centroid() {
        let g = placement_grid();
        let out = super::scaled_grid(&g, 2.0);
        assert!(approx2(out[0][0], [0.0, 0.0]));
        assert!(approx2(out[1][1], [1.0, 1.0]));
        let c = super::warp_grid_centroid(&out);
        assert!(approx2(c, [0.5, 0.5]));
    }

    /// 90° rotation about the centroid swaps the corners cyclically.
    /// In y-down screen space, +90° sends top-left (0.25, 0.25) →
    /// top-right (0.75, 0.25) → bottom-right (0.75, 0.75) → ...
    #[test]
    fn rotated_grid_quarter_turn_cycles_corners() {
        let g = placement_grid();
        let theta = std::f32::consts::FRAC_PI_2; // 90° (y-down)
        let out = super::rotated_grid(&g, theta);
        // Top-left of the new quad should be at the OLD bottom-left.
        // Top-left is out[0][0] (the cell at row 0, col 0).
        assert!(approx2(out[0][0], [0.75, 0.25]));
        assert!(approx2(out[1][1], [0.25, 0.75]));
        let c = super::warp_grid_centroid(&out);
        assert!(approx2(c, [0.5, 0.5]));
    }

    /// 003-T3.29 — zero-delta drag is a byte-equal grid; the drag-stop
    /// path uses `grids_byte_equal` to skip emitting a no-op mutation.
    #[test]
    fn grids_byte_equal_skips_zero_delta_drags() {
        let a = placement_grid();
        let b = placement_grid();
        assert!(super::grids_byte_equal(&a, &b));
        let c = super::translated_grid(&a, 1e-3, 0.0);
        assert!(!super::grids_byte_equal(&a, &c));
    }

    // ── 007-T3.3: nudge_delta ────────────────────────────────────────────

    #[test]
    fn nudge_delta_moves_one_output_px_normally() {
        let d = super::nudge_delta(egui::Key::ArrowRight, false, (1920, 1080));
        assert!((d[0] - 1.0 / 1920.0).abs() < 1e-9);
        assert_eq!(d[1], 0.0);
    }

    #[test]
    fn nudge_delta_shift_moves_ten_output_px() {
        let d = super::nudge_delta(egui::Key::ArrowDown, true, (1920, 1080));
        assert_eq!(d[0], 0.0);
        assert!((d[1] - 10.0 / 1080.0).abs() < 1e-9);
    }

    #[test]
    fn nudge_delta_directions_have_correct_sign() {
        let (w, h) = (1000, 1000);
        assert!(super::nudge_delta(egui::Key::ArrowLeft, false, (w, h))[0] < 0.0);
        assert!(super::nudge_delta(egui::Key::ArrowRight, false, (w, h))[0] > 0.0);
        assert!(super::nudge_delta(egui::Key::ArrowUp, false, (w, h))[1] < 0.0);
        assert!(super::nudge_delta(egui::Key::ArrowDown, false, (w, h))[1] > 0.0);
    }

    #[test]
    fn nudge_delta_ignores_non_arrow_keys() {
        assert_eq!(
            super::nudge_delta(egui::Key::A, false, (1920, 1080)),
            [0.0, 0.0]
        );
    }

    #[test]
    fn nudge_delta_survives_a_degenerate_output_size() {
        let d = super::nudge_delta(egui::Key::ArrowRight, false, (0, 0));
        assert!(d[0].is_finite() && d[1].is_finite());
        assert_eq!(d[0], 1.0); // treated as a 1px-wide output, not NaN
    }

    // ── 007-T3.3: should_coalesce_nudge ──────────────────────────────────

    #[test]
    fn should_coalesce_nudge_within_window() {
        assert!(super::should_coalesce_nudge(
            std::time::Duration::from_millis(100)
        ));
        assert!(super::should_coalesce_nudge(
            std::time::Duration::from_millis(499)
        ));
    }

    #[test]
    fn should_coalesce_nudge_after_window_elapsed() {
        assert!(!super::should_coalesce_nudge(
            std::time::Duration::from_millis(500)
        ));
        assert!(!super::should_coalesce_nudge(
            std::time::Duration::from_secs(2)
        ));
    }

    // ── 007-T3.3: corner_name ─────────────────────────────────────────────

    #[test]
    fn corner_name_2x2_grid_uses_letters() {
        assert_eq!(super::corner_name(1, 1, 0, 0), "TL");
        assert_eq!(super::corner_name(1, 1, 0, 1), "TR");
        assert_eq!(super::corner_name(1, 1, 1, 0), "BL");
        assert_eq!(super::corner_name(1, 1, 1, 1), "BR");
    }

    #[test]
    fn corner_name_4x4_grid_uses_raw_indices() {
        // A 4x4 vertex grid is 3 cells per axis.
        assert_eq!(super::corner_name(3, 3, 0, 0), "0,0");
        assert_eq!(super::corner_name(3, 3, 1, 2), "1,2");
        assert_eq!(super::corner_name(3, 3, 3, 3), "3,3");
    }

    // ── 007-T3.3: warp_handle_draw_radius_px ──────────────────────────────

    #[test]
    fn warp_handle_draw_radius_unchanged_at_or_above_1x() {
        assert_eq!(
            super::warp_handle_draw_radius_px(1.0),
            super::WARP_HANDLE_DRAW_PX
        );
        assert_eq!(
            super::warp_handle_draw_radius_px(4.0),
            super::WARP_HANDLE_DRAW_PX
        );
    }

    #[test]
    fn warp_handle_draw_radius_grows_below_1x_but_floors_and_caps() {
        let r = super::warp_handle_draw_radius_px(0.5);
        assert!(r > super::WARP_HANDLE_DRAW_PX);
        assert!((5.5..=14.0).contains(&r));
        // At the stage's minimum zoom, the radius must still be finite and
        // within the documented clamp — never smaller than 5.5.
        let at_min = super::warp_handle_draw_radius_px(0.25);
        assert!((5.5..=14.0).contains(&at_min));
    }

    // ── 007-T3.3: snap_corner ─────────────────────────────────────────────

    #[test]
    fn snap_corner_snaps_within_threshold() {
        let candidates = [[0.0, 0.0], [1.0, 1.0]];
        let (pos, guide) = super::snap_corner([0.01, 0.5], &candidates, 0.02);
        assert_eq!(pos[0], 0.0, "x snapped to the nearby candidate");
        assert_eq!(pos[1], 0.5, "y untouched — no candidate close enough");
        let guide = guide.expect("expected a guide when a snap fired");
        assert_eq!(guide.x, Some(0.0));
        assert_eq!(guide.y, None);
    }

    #[test]
    fn snap_corner_leaves_pos_unchanged_outside_threshold() {
        let candidates = [[0.0, 0.0], [1.0, 1.0]];
        let (pos, guide) = super::snap_corner([0.3, 0.3], &candidates, 0.02);
        assert_eq!(pos, [0.3, 0.3]);
        assert!(guide.is_none());
    }

    #[test]
    fn snap_corner_axes_snap_independently_to_different_candidates() {
        // x should snap to the first candidate's x (0.0); y should snap to
        // the second candidate's y (1.0) — a corner can lock onto two
        // different reference points at once (e.g. the left edge and
        // another corner's y).
        let candidates = [[0.0, 0.5], [0.5, 1.0]];
        let (pos, guide) = super::snap_corner([0.01, 0.99], &candidates, 0.02);
        assert_eq!(pos, [0.0, 1.0]);
        let guide = guide.unwrap();
        assert_eq!(guide.x, Some(0.0));
        assert_eq!(guide.y, Some(1.0));
    }

    #[test]
    fn snap_corner_prefers_the_closest_candidate_within_threshold() {
        let candidates = [[0.05, 0.0], [0.01, 0.0]];
        let (pos, _) = super::snap_corner([0.0, 0.0], &candidates, 0.1);
        assert_eq!(pos[0], 0.01, "closer candidate wins over a farther one");
    }
}
