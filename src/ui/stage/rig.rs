//! 007-T2.5 — the rig stage overlay (spec `007-ui-overhaul.md` §5.3): live
//! pixels, placement handles, snap, add-from-stage.
//!
//! Paint is unconditional (every mode paints *something*, see
//! [`RigOverlay::paint`]'s dim/full split driven by `UiState::show_rig_in_build`
//! and the selection); input only does anything in [`EditMode::Rig`] (plus
//! `Delete`/`⌫` on a selected fixture, which works from wherever the
//! selection survives). Registered last in `stage::overlays()` so a Rig-mode
//! fixture hit-test wins over `SceneInput`'s layer-body drag, and pixels
//! paint on top of the scene.
//!
//! The placement math ([`point_in_rotated_rect`], [`placement_from_drag`])
//! is pure and deliberately mirrors `rig::mapper`'s rotation convention
//! (rotate directly in stage-normalised `[0, 1]` space, *before* the
//! non-uniform width/height scale to screen — see `placement_corners`'s doc
//! comment) so a fixture drawn here lines up with where the simulator (and
//! eventually the GPU tap) actually puts its pixels.

use egui::{Color32, CornerRadius, Painter, Pos2, Rect, Response, Shape, Stroke, Vec2};

use crate::project::schema::Project;
use crate::rig::schema::{
    FixtureContent, FixtureKind, Patch, Placement, RigFixture, RigFixtureId, Wiring,
};
use crate::ui::browser::rig::first_free_channel;
use crate::ui::stage::overlay::{StageCx, StageOverlay};
use crate::ui::{SectionCx, Selection};
use crate::windows::scene_editor::{self, EditMode};
use crate::windows::theme;

// ---------------------------------------------------------------------------
// Pure geometry — testable without an egui context
// ---------------------------------------------------------------------------

/// The four corners of `placement`'s rectangle, in stage-normalised `[0, 1]`
/// space, order `[top-left, top-right, bottom-right, bottom-left]` in the
/// fixture's own (unrotated) local frame.
///
/// Rotation is applied *directly* in normalised space with the standard
/// `[cos -sin; sin cos]` matrix — the same convention
/// `rig::mapper::rotate_cw` and `scene_editor::paint_layer_outlines` use —
/// rather than correcting for the stage frame's real aspect ratio first.
/// That matches how the simulator (and, eventually, the GPU) place a
/// fixture's pixels, so a rotated placement drawn here lines up with where
/// its pixels actually land.
pub fn placement_corners(p: &Placement) -> [[f32; 2]; 4] {
    let hw = p.size[0] / 2.0;
    let hh = p.size[1] / 2.0;
    let local = [[-hw, -hh], [hw, -hh], [hw, hh], [-hw, hh]];
    let (sin, cos) = p.rotation_deg.to_radians().sin_cos();
    local.map(|[lx, ly]| {
        let dx = lx * cos - ly * sin;
        let dy = lx * sin + ly * cos;
        [p.pos[0] + dx, p.pos[1] + dy]
    })
}

/// `true` when `point` (stage-normalised) falls inside `placement`'s
/// (possibly rotated) rectangle. Inverts [`placement_corners`]'s rotation
/// (a rotation matrix's inverse is its transpose) to test against the
/// fixture's local, axis-aligned half-extents.
pub fn point_in_rotated_rect(point: [f32; 2], placement: &Placement) -> bool {
    let (sin, cos) = placement.rotation_deg.to_radians().sin_cos();
    let dx = point[0] - placement.pos[0];
    let dy = point[1] - placement.pos[1];
    let local_x = dx * cos + dy * sin;
    let local_y = -dx * sin + dy * cos;
    local_x.abs() <= placement.size[0] / 2.0 && local_y.abs() <= placement.size[1] / 2.0
}

/// One grabbable point of a fixture's placement rectangle, resolved by
/// [`hit_fixture_for_drag`] at drag-start and carried for the drag's
/// duration by [`FixtureDragSession`].
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum FixtureHandle {
    /// Anywhere inside the rect: translate.
    Body,
    /// Corner index into [`placement_corners`]'s `[TL, TR, BR, BL]` order:
    /// scale, keeping the *opposite* corner fixed.
    Corner(u8),
    /// The handle above the top edge: rotate about `placement.pos`.
    Rotate,
}

/// Wrap an angle into `[-180, 180)` degrees. Rotation is periodic, so this
/// changes no geometry; it keeps the stored value inside the inspector's
/// `-180..=180` Rotation range.
fn wrap_degrees(deg: f32) -> f32 {
    (deg + 180.0).rem_euclid(360.0) - 180.0
}

/// One frame of a fixture drag: `start`/`start_pointer`/`current_pointer`
/// are all stage-normalised. `shift` requests the per-handle constraint
/// (Corner → keep aspect ratio, Rotate → snap to 15°; `Body` ignores it —
/// snapping to the frame/other fixtures is a separate pass, since it needs
/// the whole rig, not just one placement).
///
/// Mirrors the "start + cumulative delta" drag pattern the warp-corner and
/// layer-transform drags use (`scene_editor::handle_scene_input`'s doc
/// comment): every frame recomputes from `start`, so there is no
/// per-frame float drift.
pub fn placement_from_drag(
    start: &Placement,
    start_pointer: [f32; 2],
    current_pointer: [f32; 2],
    handle: FixtureHandle,
    shift: bool,
) -> Placement {
    let dx = current_pointer[0] - start_pointer[0];
    let dy = current_pointer[1] - start_pointer[1];
    match handle {
        FixtureHandle::Body => Placement {
            pos: [start.pos[0] + dx, start.pos[1] + dy],
            ..start.clone()
        },
        FixtureHandle::Rotate => {
            let center = start.pos;
            let angle_of = |p: [f32; 2]| (p[1] - center[1]).atan2(p[0] - center[0]);
            // `atan2` in this y-down space increases in the same sense as
            // `rig::mapper::rotate_cw`'s "clockwise on screen" `rotation_deg`
            // (see that function's doc comment), so the delta needs no sign
            // flip.
            let delta_deg = (angle_of(current_pointer) - angle_of(start_pointer)).to_degrees();
            let mut rotation_deg = start.rotation_deg + delta_deg;
            if shift {
                rotation_deg = (rotation_deg / 15.0).round() * 15.0;
            }
            Placement {
                // Wrap into [-180, 180) — the Fixture inspector's Rotation
                // row range. Unwrapped, a few turns of the handle stored
                // 274° and the inspector row saw an out-of-range value.
                rotation_deg: wrap_degrees(rotation_deg),
                ..start.clone()
            }
        }
        FixtureHandle::Corner(idx) => {
            // Rotate the screen-space delta into the fixture's own
            // (unrotated) local axes — the inverse rotation, same as
            // `point_in_rotated_rect` — so dragging a corner scales along
            // the fixture's own edges even when it's rotated.
            let (sin, cos) = start.rotation_deg.to_radians().sin_cos();
            let local_dx = dx * cos + dy * sin;
            let local_dy = -dx * sin + dy * cos;
            // Which local-axis direction this corner moves along, per
            // `placement_corners`'s `[TL, TR, BR, BL]` order.
            let (sx, sy): (f32, f32) = match idx {
                0 => (-1.0, -1.0),
                1 => (1.0, -1.0),
                2 => (1.0, 1.0),
                _ => (-1.0, 1.0),
            };
            let mut w = (start.size[0] + sx * local_dx * 2.0).max(0.01);
            let mut h = (start.size[1] + sy * local_dy * 2.0).max(0.01);
            if shift {
                let aspect = if start.size[1].abs() > f32::EPSILON {
                    start.size[0] / start.size[1]
                } else {
                    1.0
                };
                if (w - start.size[0]).abs() >= (h - start.size[1]).abs() {
                    h = (w / aspect.max(1e-4)).max(0.01);
                } else {
                    w = (h * aspect).max(0.01);
                }
            }
            Placement {
                size: [w, h],
                ..start.clone()
            }
        }
    }
}

/// Screen-px diameter of one drawn pixel: strip thickness, panel cell size
/// or `Rows` row pitch, clamped to `[3, 14]` px (spec §5.3's "small rounded
/// rects").
pub fn pixel_screen_size(kind: &FixtureKind, placement_size: [f32; 2], frame_size: Vec2) -> f32 {
    match kind {
        FixtureKind::Strip { .. } => (placement_size[1] * frame_size.y).clamp(3.0, 14.0),
        FixtureKind::Panel { cols, rows, .. } => {
            let cols = f32::from(*cols).max(1.0);
            let rows = f32::from(*rows).max(1.0);
            let w = placement_size[0] * frame_size.x / cols;
            let h = placement_size[1] * frame_size.y / rows;
            w.min(h).clamp(3.0, 14.0)
        }
        // 010-T0.3 — like a panel, but the horizontal extent is the shared
        // pixel pitch (from the longest row) rather than a regular grid,
        // and the vertical one is the row spacing.
        FixtureKind::Rows { rows } => {
            let count = rows.len().max(1) as f32;
            let max_len = rows.iter().map(|r| r.len).max().unwrap_or(1).max(1);
            let pitch_px =
                placement_size[0] * frame_size.x / f32::from(max_len.saturating_sub(1)).max(1.0);
            let h = placement_size[1] * frame_size.y / count;
            pitch_px.min(h).clamp(3.0, 14.0)
        }
        FixtureKind::Group { .. } => 6.0,
    }
}

// ---------------------------------------------------------------------------
// The overlay
// ---------------------------------------------------------------------------

pub struct RigOverlay;

/// Screen-px hit/draw radius for a fixture's corner and rotation handles —
/// same Fitts's-law intent as `scene_editor`'s warp-handle constants.
const FIXTURE_HANDLE_HIT_PX: f32 = 10.0;
const FIXTURE_HANDLE_DRAW_PX: f32 = 5.0;
/// Screen-px the rotation handle sits above the top edge's midpoint.
const ROTATE_HANDLE_OFFSET_PX: f32 = 20.0;
/// Screen-px margin added to a fixture's body hit-test on every edge. A
/// strip's placement is often just 1-2% of the frame's height — a couple of
/// screen px — so an exact `point_in_rotated_rect` test against the bare
/// placement would make grabbing the body nearly impossible. Same
/// Fitts's-law reasoning as `MASK_HANDLE_HIT_PX`/`WARP_HANDLE_HIT_PX`.
const FIXTURE_BODY_HIT_MARGIN_PX: f32 = 6.0;

/// [`point_in_rotated_rect`] against `placement` inflated by
/// [`FIXTURE_BODY_HIT_MARGIN_PX`] screen px on every edge (converted to
/// stage-normalised units via `frame`'s width/height, independently per
/// axis — an approximation that ignores rotation the same way
/// `pixel_screen_size` does, which is fine for a hit-test margin).
fn hit_test_body(point: [f32; 2], placement: &Placement, frame: Rect) -> bool {
    let inflated = Placement {
        size: [
            placement.size[0] + 2.0 * FIXTURE_BODY_HIT_MARGIN_PX / frame.width().max(1.0),
            placement.size[1] + 2.0 * FIXTURE_BODY_HIT_MARGIN_PX / frame.height().max(1.0),
        ],
        ..placement.clone()
    };
    point_in_rotated_rect(point, &inflated)
}
/// Screen-px snap threshold for a fixture body drag (spec §5.3: "Snap to
/// other fixtures' edges") — matches `scene_editor::WARP_LIVE_SNAP_PX`'s
/// tightness.
const FIXTURE_SNAP_PX: f32 = 6.0;

impl StageOverlay for RigOverlay {
    fn id(&self) -> &'static str {
        "rig"
    }

    /// Always active: paint runs in every mode (dimmed outside Rig / a
    /// fixture selection, see `paint`'s `visible`/`alpha` split), and input
    /// self-gates on `EditMode::Rig` (plus the `Delete` fast path, which
    /// works from wherever the selection survives).
    fn active(&self, _mode: EditMode, _sel: &Selection) -> bool {
        true
    }

    fn paint(&self, painter: &Painter, frame: Rect, cx: &StageCx) {
        let in_rig_mode = cx.mode == EditMode::Rig;
        let fixture_selected = matches!(cx.selection, Selection::Fixture(_));
        let emphasized = in_rig_mode || fixture_selected;
        if !emphasized && !cx.show_rig_in_build {
            return;
        }
        let alpha = if emphasized { 1.0 } else { 0.4 };

        let to_screen = |n: [f32; 2]| -> Pos2 {
            Pos2::new(
                frame.left() + n[0] * frame.width(),
                frame.top() + n[1] * frame.height(),
            )
        };

        // Placement outlines (every fixture, enabled or not — a disabled
        // fixture is outline-only since it never appears in `rig_frame`)
        // plus handles/label for the selection and a wiring-start marker
        // for panels.
        for fixture in cx.project.rig.fixtures.iter() {
            let selected = cx.selection == Selection::Fixture(fixture.id);
            let corners = placement_corners(&fixture.placement).map(to_screen);
            let (outline_color, width) = if selected {
                (theme::ACCENT, 2.0)
            } else {
                (theme::TEXT_TERTIARY.linear_multiply(0.35 * alpha), 1.0)
            };
            let stroke = Stroke::new(width, outline_color);
            for i in 0..4 {
                painter.line_segment([corners[i], corners[(i + 1) % 4]], stroke);
            }

            if let FixtureKind::Panel { origin, .. } = &fixture.kind {
                let idx = panel_origin_corner_index(*origin);
                let marker_pos = corners[idx as usize];
                painter.text(
                    marker_pos,
                    egui::Align2::CENTER_CENTER,
                    "\u{25B8}",
                    egui::FontId::proportional(10.0),
                    outline_color,
                );
            }

            if selected {
                for c in corners {
                    painter.circle(
                        c,
                        FIXTURE_HANDLE_DRAW_PX,
                        Color32::WHITE,
                        Stroke::new(1.5, theme::ACCENT),
                    );
                }
                let rotate_pos = rotate_handle_screen_pos(&fixture.placement, frame);
                let top_mid = Pos2::new(
                    (corners[0].x + corners[1].x) / 2.0,
                    (corners[0].y + corners[1].y) / 2.0,
                );
                painter.line_segment([top_mid, rotate_pos], Stroke::new(1.0, theme::ACCENT));
                painter.circle(
                    rotate_pos,
                    FIXTURE_HANDLE_DRAW_PX,
                    Color32::WHITE,
                    Stroke::new(1.5, theme::ACCENT),
                );

                paint_label_chip(painter, corners[0], &fixture_display_name(fixture));
            }
        }

        // Rig-mode-only: the continuous snap guide from the last frame's
        // body drag (`cx.scene.active_snap_guide` — shared with the warp
        // drag, but only one of the two ever runs at a time since Warp and
        // Rig are mutually exclusive `EditMode`s).
        if in_rig_mode {
            scene_editor::paint_warp_snap_indicator(cx.project, cx.scene, painter, frame);
        }

        // Live pixels, batched into one `Vec<Shape>` so a 1000-px rig costs
        // one `painter.extend` rather than 1000 individual draw calls.
        let Some(rig_frame) = cx.rig_frame.as_ref() else {
            return;
        };
        let mut shapes: Vec<Shape> =
            Vec::with_capacity(rig_frame.fixtures.iter().map(|f| f.positions.len()).sum());
        for fp in rig_frame.fixtures.iter() {
            let Some(fixture) = cx.project.rig_fixture(fp.id) else {
                continue;
            };
            let blacked_out = cx.universe_blackout.contains(&fixture.patch.universe);
            let is_identify = cx.identify == Some(fp.id);
            let size = pixel_screen_size(&fixture.kind, fixture.placement.size, frame.size());
            let corner_radius = CornerRadius::same(((size * 0.3) as u8).max(1));
            for (pos, color) in fp.positions.iter().zip(fp.colors.iter()) {
                let center = to_screen(pos.xy);
                let base = if is_identify {
                    Color32::WHITE
                } else if blacked_out {
                    Color32::BLACK
                } else {
                    Color32::from_rgb(color.0, color.1, color.2)
                };
                let rect = Rect::from_center_size(center, Vec2::splat(size));
                shapes.push(Shape::rect_filled(
                    rect,
                    corner_radius,
                    base.linear_multiply(alpha),
                ));
            }
        }
        painter.extend(shapes);
    }

    fn input(&mut self, resp: &Response, frame: Rect, cx: &mut SectionCx) -> bool {
        // 007-T1.10 — `Delete`/`⌫` on a selected fixture used to be read
        // here directly. It's now `ui::keymap::KeyAction::DeleteSelection`
        // (gated on `When::Deletable`, which a `Selection::Fixture` satisfies
        // regardless of `EditMode` — same "works wherever the selection
        // survives" rule this used to implement locally), resolved and
        // applied once, centrally, in `ui::shell::apply_key_action` before
        // any overlay's `input` runs this frame.

        if cx.scene.mode != EditMode::Rig {
            return false;
        }

        if handle_add_from_stage(resp, frame, cx) {
            return true;
        }

        let drag_id = egui::Id::new("rig_stage_drag_session");

        if resp.drag_started() {
            if let Some(pos) = resp.interact_pointer_pos() {
                if let Some(norm) = scene_editor::screen_to_normalized(pos, frame) {
                    if let Some((id, handle)) =
                        hit_fixture_for_drag(cx.project, cx.scene.selected, pos, norm, frame)
                    {
                        if let Some(start_placement) =
                            cx.project.rig_fixture(id).map(|f| f.placement.clone())
                        {
                            resp.ctx.memory_mut(|m| {
                                m.data.insert_temp(
                                    drag_id,
                                    FixtureDragSession {
                                        id,
                                        handle,
                                        start_pointer: norm,
                                        start_placement,
                                    },
                                )
                            });
                            cx.select(Selection::Fixture(id));
                        }
                    }
                }
            }
        }

        let session: Option<FixtureDragSession> = resp.ctx.memory(|m| m.data.get_temp(drag_id));

        if resp.dragged() {
            if let Some(session) = session.as_ref() {
                if let Some(pos) = resp.interact_pointer_pos() {
                    if let Some(norm) = scene_editor::screen_to_normalized(pos, frame) {
                        let shift = resp.ctx.input(|i| i.modifiers.shift);
                        let mut new_placement = placement_from_drag(
                            &session.start_placement,
                            session.start_pointer,
                            norm,
                            session.handle,
                            shift,
                        );
                        if session.handle == FixtureHandle::Body {
                            let (snapped, guide) =
                                snap_fixture_pos(cx.project, session.id, new_placement.pos, frame);
                            new_placement.pos = snapped;
                            cx.scene.active_snap_guide = guide;
                        }
                        if let Some(fx) = cx.project.rig_fixture_mut(session.id) {
                            fx.placement = new_placement;
                        }
                        return true;
                    }
                }
            }
        }

        if resp.drag_stopped() {
            if let Some(session) = session {
                resp.ctx
                    .memory_mut(|m| m.data.remove::<FixtureDragSession>(drag_id));
                cx.scene.active_snap_guide = None;
                if let Some(fx) = cx.project.rig_fixture_mut(session.id) {
                    let new_placement = fx.placement.clone();
                    fx.placement = session.start_placement.clone();
                    if let Some(m) = cx
                        .project
                        .set_fixture_placement_mutation(session.id, new_placement)
                    {
                        cx.push_mutation(m);
                    }
                }
                return true;
            }
        }

        if resp.clicked() {
            if let Some(pos) = resp.interact_pointer_pos() {
                if let Some(norm) = scene_editor::screen_to_normalized(pos, frame) {
                    let hit = cx
                        .project
                        .rig
                        .fixtures
                        .iter()
                        .rev()
                        .find(|f| hit_test_body(norm, &f.placement, frame))
                        .map(|f| f.id);
                    match hit {
                        Some(id) => cx.select(Selection::Fixture(id)),
                        None => cx.select(Selection::None),
                    }
                    return true;
                }
            }
        }

        // Rig mode owns the whole stage response from here down — an
        // empty-space drag that missed every fixture must not fall through
        // to `SceneInput`'s layer-body drag (spec §5.3: "Click empty stage
        // in Rig mode → `Selection::None`, stay in Rig mode"; the same
        // reasoning extends to drag, which `hit_layer` doesn't gate by
        // mode). Every branch above already returns `true` on a consumed
        // gesture, so reaching here means Rig mode saw *no* gesture this
        // frame (e.g. a hover) — still safe to claim, since a no-op input
        // pass has nothing for a lower overlay to usefully do either.
        true
    }
}

/// In-flight fixture drag, stored in egui's per-frame memory
/// (`ui::CLAUDE.md`: "per-widget state belongs in egui memory keyed off
/// `id()`, never in `self`" — `StageOverlay`s are zero-sized).
#[derive(Debug, Clone)]
struct FixtureDragSession {
    id: RigFixtureId,
    handle: FixtureHandle,
    /// Stage-normalised pointer position at drag-start.
    start_pointer: [f32; 2],
    /// Placement snapshotted at drag-start — the Reverse-storage `old`.
    start_placement: Placement,
}

/// Corner index (into [`placement_corners`]'s `[TL, TR, BR, BL]` order) a
/// panel's `origin` corner names — where the "▸ wiring start" marker goes.
fn panel_origin_corner_index(origin: crate::rig::schema::PanelOrigin) -> u8 {
    use crate::rig::schema::PanelOrigin;
    match origin {
        PanelOrigin::TopLeft => 0,
        PanelOrigin::TopRight => 1,
        PanelOrigin::BottomRight => 2,
        PanelOrigin::BottomLeft => 3,
    }
}

fn fixture_display_name(fixture: &RigFixture) -> String {
    if fixture.name.is_empty() {
        format!("Fixture {}", fixture.id.0)
    } else {
        fixture.name.clone()
    }
}

fn rotate_handle_screen_pos(placement: &Placement, frame: Rect) -> Pos2 {
    let to_screen = |n: [f32; 2]| -> Pos2 {
        Pos2::new(
            frame.left() + n[0] * frame.width(),
            frame.top() + n[1] * frame.height(),
        )
    };
    let corners = placement_corners(placement).map(to_screen);
    let top_mid = Pos2::new(
        (corners[0].x + corners[1].x) / 2.0,
        (corners[0].y + corners[1].y) / 2.0,
    );
    let center = to_screen(placement.pos);
    let dir = top_mid - center;
    let dir = if dir.length() > 1e-3 {
        dir.normalized()
    } else {
        Vec2::new(0.0, -1.0)
    };
    top_mid + dir * ROTATE_HANDLE_OFFSET_PX
}

fn paint_label_chip(painter: &Painter, anchor: Pos2, text: &str) {
    let galley = painter.layout_no_wrap(
        text.to_string(),
        egui::FontId::proportional(10.0),
        theme::ACCENT,
    );
    let pad = egui::vec2(3.0, 1.0);
    let pos = anchor + egui::vec2(0.0, -(galley.size().y + pad.y * 2.0 + 4.0));
    let bg = Rect::from_min_size(pos, galley.size() + pad * 2.0);
    painter.rect_filled(bg, CornerRadius::same(2), theme::HANDLE_OUTLINE);
    painter.galley(bg.min + pad, galley, theme::ACCENT);
}

/// Resolve what a drag-start grabs: the selected fixture's rotate/corner
/// handles first (screen-px hit radius, since handles are drawn at a
/// constant screen size), then any fixture's body (stage-normalised,
/// topmost/last-in-list wins — same convention as `scene_editor::hit_layer`).
fn hit_fixture_for_drag(
    project: &Project,
    selected: Selection,
    pointer_screen: Pos2,
    pointer_norm: [f32; 2],
    frame: Rect,
) -> Option<(RigFixtureId, FixtureHandle)> {
    let to_screen = |n: [f32; 2]| -> Pos2 {
        Pos2::new(
            frame.left() + n[0] * frame.width(),
            frame.top() + n[1] * frame.height(),
        )
    };
    if let Selection::Fixture(id) = selected {
        if let Some(fx) = project.rig_fixture(id) {
            let rotate_pos = rotate_handle_screen_pos(&fx.placement, frame);
            if pointer_screen.distance(rotate_pos) <= FIXTURE_HANDLE_HIT_PX {
                return Some((id, FixtureHandle::Rotate));
            }
            let corners = placement_corners(&fx.placement).map(to_screen);
            for (i, c) in corners.iter().enumerate() {
                if pointer_screen.distance(*c) <= FIXTURE_HANDLE_HIT_PX {
                    return Some((id, FixtureHandle::Corner(i as u8)));
                }
            }
            if hit_test_body(pointer_norm, &fx.placement, frame) {
                return Some((id, FixtureHandle::Body));
            }
        }
    }
    project
        .rig
        .fixtures
        .iter()
        .rev()
        .find(|f| hit_test_body(pointer_norm, &f.placement, frame))
        .map(|f| (f.id, FixtureHandle::Body))
}

/// Snap a dragged fixture's centre to the frame's edges/centre and to other
/// fixtures' (axis-aligned) edges/centres, independently per axis — reuses
/// `scene_editor::snap_corner`'s per-axis-nearest-candidate algorithm and
/// its `SnapGuide` so the rig drag paints the same guide line the warp drag
/// does.
fn snap_fixture_pos(
    project: &Project,
    moving: RigFixtureId,
    pos: [f32; 2],
    frame: Rect,
) -> ([f32; 2], Option<scene_editor::SnapGuide>) {
    let threshold = FIXTURE_SNAP_PX / frame.width().min(frame.height()).max(1.0);
    let mut candidates: Vec<[f32; 2]> = vec![[0.0, 0.0], [1.0, 0.0], [0.0, 1.0], [1.0, 1.0]];
    for other in project.rig.fixtures.iter().filter(|f| f.id != moving) {
        let hw = other.placement.size[0] / 2.0;
        let hh = other.placement.size[1] / 2.0;
        let [cx, cy] = other.placement.pos;
        candidates.push([cx - hw, cy]);
        candidates.push([cx + hw, cy]);
        candidates.push([cx, cy - hh]);
        candidates.push([cx, cy + hh]);
        candidates.push(other.placement.pos);
    }
    scene_editor::snap_corner(pos, &candidates, threshold)
}

/// Right-click in Rig mode: `Add strip here` / `Add panel here`, spawning a
/// fixture centred on the click. Captures the click's screen position when
/// the secondary click fires (before `Response::context_menu` opens the
/// popup, which would otherwise leave the pointer over the menu, not the
/// click site) into egui memory, same storage pattern as
/// [`FixtureDragSession`].
///
/// Returns `true` when a fixture was spawned this frame (so the caller
/// treats the gesture as consumed).
fn handle_add_from_stage(resp: &Response, frame: Rect, cx: &mut SectionCx) -> bool {
    let click_id = egui::Id::new("rig_stage_add_click_pos");
    if resp.secondary_clicked() {
        if let Some(pos) = resp.interact_pointer_pos() {
            resp.ctx.memory_mut(|m| m.data.insert_temp(click_id, pos));
        }
    }

    let mut spawn: Option<FixtureKind> = None;
    resp.context_menu(|ui| {
        if ui.button("Add strip here").clicked() {
            spawn = Some(FixtureKind::Strip {
                count: 60,
                reverse: false,
            });
            ui.close();
        }
        if ui.button("Add panel here").clicked() {
            spawn = Some(FixtureKind::Panel {
                cols: 16,
                rows: 16,
                wiring: Wiring::default(),
                origin: crate::rig::schema::PanelOrigin::default(),
            });
            ui.close();
        }
    });

    let Some(kind) = spawn else {
        return false;
    };
    let click_pos: Option<Pos2> = resp.ctx.memory(|m| m.data.get_temp(click_id));
    let norm = click_pos
        .and_then(|p| scene_editor::screen_to_normalized(p, frame))
        .unwrap_or([0.5, 0.5]);
    spawn_fixture_at(cx, kind, norm);
    true
}

/// Spawn a fixture centred at `center` (stage-normalised), patched onto the
/// first universe at its first free channel run — same defaults
/// `ui::browser::rig::add_fixture`'s `+` menu uses, minus that function's
/// "target the selected object's universe" heuristic (a stage right-click
/// has no such context) and its stacking offset (the click position already
/// disambiguates successive adds).
fn spawn_fixture_at(cx: &mut SectionCx, kind: FixtureKind, center: [f32; 2]) {
    let id = cx.project.rig.next_fixture_id();
    let placement = Placement {
        pos: [center[0].clamp(0.02, 0.98), center[1].clamp(0.02, 0.98)],
        ..Placement::default()
    };
    let mut fixture = RigFixture {
        id,
        name: String::new(),
        kind,
        patch: Patch::default(),
        placement,
        content: FixtureContent::default(),
        enabled: true,
    };
    if let Some(uid) = cx.project.rig.universes.first().map(|u| u.id) {
        fixture.patch.universe = uid;
        let per_pixel = u32::from(fixture.patch.color_order.channels_per_pixel());
        let span = (fixture.pixel_count() * per_pixel).min(u32::from(u16::MAX)) as u16;
        if let Some(ch) = first_free_channel(&cx.project.rig, uid, span) {
            fixture.patch.start_channel = ch;
        }
    }
    let m = cx.project.add_rig_fixture_mutation(fixture);
    cx.push_mutation(m);
    cx.select(Selection::Fixture(id));
}

#[cfg(test)]
mod tests {
    use super::*;

    fn placement(pos: [f32; 2], size: [f32; 2], rotation_deg: f32) -> Placement {
        Placement {
            pos,
            size,
            rotation_deg,
        }
    }

    // ── point_in_rotated_rect ────────────────────────────────────────────

    #[test]
    fn point_in_rotated_rect_axis_aligned() {
        let p = placement([0.5, 0.5], [0.2, 0.1], 0.0);
        assert!(point_in_rotated_rect([0.5, 0.5], &p));
        assert!(point_in_rotated_rect([0.59, 0.54], &p));
        assert!(!point_in_rotated_rect([0.61, 0.5], &p));
        assert!(!point_in_rotated_rect([0.5, 0.56], &p));
    }

    #[test]
    fn point_in_rotated_rect_90_degrees_swaps_axes() {
        // A 0.4 x 0.1 rect rotated 90° occupies the same footprint as an
        // unrotated 0.1 x 0.4 rect.
        let p = placement([0.5, 0.5], [0.4, 0.1], 90.0);
        assert!(point_in_rotated_rect([0.5, 0.69], &p));
        assert!(!point_in_rotated_rect([0.69, 0.5], &p));
    }

    #[test]
    fn point_in_rotated_rect_outside_is_false_everywhere() {
        let p = placement([0.5, 0.5], [0.2, 0.2], 33.0);
        assert!(!point_in_rotated_rect([0.0, 0.0], &p));
        assert!(!point_in_rotated_rect([1.0, 1.0], &p));
    }

    // ── placement_from_drag: move ───────────────────────────────────────

    #[test]
    fn placement_from_drag_body_translates_by_the_pointer_delta() {
        let start = placement([0.5, 0.5], [0.2, 0.1], 0.0);
        let out = placement_from_drag(&start, [0.5, 0.5], [0.6, 0.55], FixtureHandle::Body, false);
        assert!((out.pos[0] - 0.6).abs() < 1e-6);
        assert!((out.pos[1] - 0.55).abs() < 1e-6);
        assert_eq!(out.size, start.size);
        assert_eq!(out.rotation_deg, start.rotation_deg);
    }

    // ── placement_from_drag: scale ──────────────────────────────────────

    #[test]
    fn placement_from_drag_corner_grows_the_dragged_axis() {
        let start = placement([0.5, 0.5], [0.2, 0.1], 0.0);
        // Bottom-right corner (idx 2) dragged outward on both axes.
        let out = placement_from_drag(
            &start,
            [0.6, 0.55],
            [0.7, 0.65],
            FixtureHandle::Corner(2),
            false,
        );
        assert!(out.size[0] > start.size[0]);
        assert!(out.size[1] > start.size[1]);
        assert_eq!(out.pos, start.pos, "scale keeps the centre fixed");
    }

    #[test]
    fn placement_from_drag_corner_clamps_to_a_minimum_size() {
        let start = placement([0.5, 0.5], [0.2, 0.1], 0.0);
        let out = placement_from_drag(
            &start,
            [0.6, 0.55],
            [-1.0, -1.0],
            FixtureHandle::Corner(2),
            false,
        );
        assert!(out.size[0] >= 0.01);
        assert!(out.size[1] >= 0.01);
    }

    #[test]
    fn placement_from_drag_corner_shift_keeps_aspect_ratio() {
        let start = placement([0.5, 0.5], [0.2, 0.1], 0.0);
        let aspect = start.size[0] / start.size[1];
        let out = placement_from_drag(
            &start,
            [0.6, 0.55],
            [0.75, 0.58],
            FixtureHandle::Corner(2),
            true,
        );
        let out_aspect = out.size[0] / out.size[1];
        assert!((out_aspect - aspect).abs() < 1e-4);
    }

    // ── placement_from_drag: rotate ──────────────────────────────────────

    #[test]
    fn placement_from_drag_rotate_quarter_turn() {
        let start = placement([0.5, 0.5], [0.2, 0.1], 0.0);
        // Pointer starts to the right of centre, ends below centre — a
        // clockwise quarter turn in this y-down space.
        let out = placement_from_drag(&start, [0.6, 0.5], [0.5, 0.6], FixtureHandle::Rotate, false);
        assert!((out.rotation_deg - 90.0).abs() < 1e-3);
    }

    /// Regression: rotating past 180° used to store the unwrapped angle
    /// (274°), outside the inspector's −180..180 row, which then emitted a
    /// phantom edit that crashed the undo stack (`SetFixturePlacement stale
    /// Reverse`). The handle now always stores a wrapped angle.
    #[test]
    fn placement_from_drag_rotate_wraps_past_180() {
        let start = placement([0.5, 0.5], [0.2, 0.1], 170.0);
        // Pointer right of centre → below centre: +90° on top of 170°.
        let out = placement_from_drag(&start, [0.6, 0.5], [0.5, 0.6], FixtureHandle::Rotate, false);
        assert!(
            (out.rotation_deg - (-100.0)).abs() < 1e-3,
            "{}",
            out.rotation_deg
        );
        assert!((-180.0..180.0).contains(&out.rotation_deg));
    }

    #[test]
    fn wrap_degrees_keeps_angles_in_range() {
        for (input, want) in [
            (0.0, 0.0),
            (180.0, -180.0),
            (274.70853, -85.29147),
            (-190.0, 170.0),
            (720.0 + 45.0, 45.0),
        ] {
            let got = wrap_degrees(input);
            assert!((got - want).abs() < 1e-3, "{input} → {got}, want {want}");
            assert!((-180.0..180.0).contains(&got));
        }
    }

    #[test]
    fn placement_from_drag_rotate_shift_snaps_to_15_degrees() {
        let start = placement([0.5, 0.5], [0.2, 0.1], 0.0);
        let out = placement_from_drag(
            &start,
            [0.6, 0.5],
            [0.557, 0.542], // an angle just off a 15° multiple
            FixtureHandle::Rotate,
            true,
        );
        let remainder = out.rotation_deg.rem_euclid(15.0);
        assert!(remainder < 1e-3 || (15.0 - remainder) < 1e-3);
    }

    // ── pixel_screen_size ────────────────────────────────────────────────

    #[test]
    fn pixel_screen_size_strip_clamps_to_the_min() {
        let kind = FixtureKind::Strip {
            count: 60,
            reverse: false,
        };
        let size = pixel_screen_size(&kind, [0.6, 0.001], Vec2::new(1000.0, 500.0));
        assert_eq!(size, 3.0);
    }

    #[test]
    fn pixel_screen_size_strip_clamps_to_the_max() {
        let kind = FixtureKind::Strip {
            count: 60,
            reverse: false,
        };
        let size = pixel_screen_size(&kind, [0.6, 0.5], Vec2::new(1000.0, 500.0));
        assert_eq!(size, 14.0);
    }

    #[test]
    fn pixel_screen_size_strip_between_bounds_tracks_frame_height() {
        let kind = FixtureKind::Strip {
            count: 60,
            reverse: false,
        };
        let size = pixel_screen_size(&kind, [0.6, 0.01], Vec2::new(1000.0, 500.0));
        assert!((size - 5.0).abs() < 1e-4);
    }

    #[test]
    fn pixel_screen_size_panel_uses_the_smaller_cell_axis() {
        let kind = FixtureKind::Panel {
            cols: 10,
            rows: 5,
            wiring: Wiring::default(),
            origin: crate::rig::schema::PanelOrigin::default(),
        };
        // cell width = 0.5*1000/10 = 50, cell height = 0.5*500/5 = 50 —
        // equal, so both clamp to the max.
        let size = pixel_screen_size(&kind, [0.5, 0.5], Vec2::new(1000.0, 500.0));
        assert_eq!(size, 14.0);
    }

    // ── panel_origin_corner_index ────────────────────────────────────────

    #[test]
    fn panel_origin_corner_index_matches_placement_corners_order() {
        use crate::rig::schema::PanelOrigin;
        assert_eq!(panel_origin_corner_index(PanelOrigin::TopLeft), 0);
        assert_eq!(panel_origin_corner_index(PanelOrigin::TopRight), 1);
        assert_eq!(panel_origin_corner_index(PanelOrigin::BottomRight), 2);
        assert_eq!(panel_origin_corner_index(PanelOrigin::BottomLeft), 3);
    }

    // ── fixture_display_name ─────────────────────────────────────────────

    #[test]
    fn fixture_display_name_falls_back_to_id() {
        let fixture = RigFixture {
            id: RigFixtureId(4),
            name: String::new(),
            kind: FixtureKind::default(),
            patch: Patch::default(),
            placement: Placement::default(),
            content: FixtureContent::default(),
            enabled: true,
        };
        assert_eq!(fixture_display_name(&fixture), "Fixture 4");
    }

    #[test]
    fn fixture_display_name_prefers_the_operator_name() {
        let fixture = RigFixture {
            id: RigFixtureId(4),
            name: "Truss L".to_string(),
            kind: FixtureKind::default(),
            patch: Patch::default(),
            placement: Placement::default(),
            content: FixtureContent::default(),
            enabled: true,
        };
        assert_eq!(fixture_display_name(&fixture), "Truss L");
    }
}
