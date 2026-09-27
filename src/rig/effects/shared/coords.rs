//! Coordinate helpers: stage-normalised pixel positions → pattern space.
//!
//! Stage space is `0..1` on both axes, y down (`rig::mapper::PixelPos`). The
//! mapper places a fixture's pixels by rotating a local offset with the
//! textbook matrix in *stage-normalised* units (`mapper::rotate_cw`), so the
//! inverse here un-rotates in the same units before any aspect correction —
//! that keeps [`local_box`] an exact inverse of the placement.

use crate::rig::effects::{EffectInput, FixtureFrame};

/// Which field a pattern samples. `Fixture` = each fixture is its own
/// self-contained picture; `Stage` = one shared field across the plan, so
/// several fixtures form one image.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Space {
    Fixture,
    Stage,
}

impl Space {
    /// Decode a `0..1` float param (`< 0.5` → `Fixture`).
    pub fn from_param(v: f32) -> Self {
        if v < 0.5 {
            Space::Fixture
        } else {
            Space::Stage
        }
    }
}

/// Fixture-local position of `pos`: `(0, 0)` at the fixture centre,
/// `(±0.5, ±0.5)` at the corners of its (unrotated) bounding box. A zero
/// extent on an axis (a strip's thickness is visual only; its pixels all sit
/// on `y = 0`) maps to `0` rather than dividing by zero.
#[inline]
pub fn local_box(pos: [f32; 2], frame: &FixtureFrame) -> [f32; 2] {
    let dx = pos[0] - frame.centre[0];
    let dy = pos[1] - frame.centre[1];
    // Inverse of `mapper::rotate_cw`: rotate by −θ.
    let (sin, cos) = (-frame.rotation_deg).to_radians().sin_cos();
    let lx = dx * cos - dy * sin;
    let ly = dx * sin + dy * cos;
    let div = |v: f32, s: f32| if s.abs() < 1e-6 { 0.0 } else { v / s };
    [div(lx, frame.size[0]), div(ly, frame.size[1])]
}

/// Aspect-correct fixture-local coordinates: [`local_box`] scaled so the
/// fixture's longest *physical* side spans `−0.5..0.5` and a circle drawn in
/// this space is a circle on the wall. `stage_aspect` = stage width / height.
#[inline]
pub fn local_uv(pos: [f32; 2], frame: &FixtureFrame, stage_aspect: f32) -> [f32; 2] {
    let b = local_box(pos, frame);
    let ex = frame.size[0].abs() * stage_aspect.max(1e-6);
    let ey = frame.size[1].abs();
    let m = ex.max(ey).max(1e-6);
    [b[0] * ex / m, b[1] * ey / m]
}

/// Centred, aspect-correct stage coordinates: `(0, 0)` at the stage centre,
/// the stage's longer axis spanning `−0.5..0.5`.
#[inline]
pub fn stage_uv(pos: [f32; 2], stage_aspect: f32) -> [f32; 2] {
    let a = stage_aspect.max(1e-6);
    let m = a.max(1.0);
    [(pos[0] - 0.5) * a / m, (pos[1] - 0.5) / m]
}

/// The pattern-space coordinate of pixel `i` of `n`, honouring the pattern
/// contract's degrade rule: when the input carries no geometry for this
/// fixture (`positions.len() != n` — the inspector preview, unit tests, a
/// `Group`), fall back to a 1D centred line `(pixel_pos − 0.5, 0)`.
#[inline]
pub fn pattern_uv(input: &EffectInput, space: Space, i: usize, n: usize) -> [f32; 2] {
    if input.positions.len() != n {
        return [super::pixel_pos(i, n) - 0.5, 0.0];
    }
    let p = input.positions[i].xy;
    match space {
        Space::Fixture => local_uv(p, &input.frame, input.stage_aspect),
        Space::Stage => stage_uv(p, input.stage_aspect),
    }
}

/// `(r, theta)` of `uv`; `theta` in `(−π, π]`, measured on screen (y down).
#[inline]
pub fn polar(uv: [f32; 2]) -> (f32, f32) {
    (uv[0].hypot(uv[1]), uv[1].atan2(uv[0]))
}

/// Fold an angle into one mirrored wedge of an `n`-fold kaleidoscope:
/// result in `[0, π/n]`. `n == 0` is treated as `1`.
#[inline]
pub fn kaleido(theta: f32, n: u32) -> f32 {
    let wedge = std::f32::consts::TAU / n.max(1) as f32;
    let t = theta.rem_euclid(wedge);
    t.min(wedge - t)
}

/// Soften a `0..1` ramp around its midpoint: `width` near 0 → hard bands,
/// `width` 1 → a gentle full-range smoothstep. Exactly `0` for
/// `x ≤ 0.5 − width/2` (the pattern contract's "true black" guarantee).
#[inline]
pub fn soft_edge(x: f32, width: f32) -> f32 {
    let w = width.clamp(1e-3, 1.0) * 0.5;
    super::smoothstep(0.5 - w, 0.5 + w, x)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn frame(centre: [f32; 2], size: [f32; 2], rot: f32) -> FixtureFrame {
        FixtureFrame {
            centre,
            size,
            rotation_deg: rot,
        }
    }

    fn close(a: [f32; 2], b: [f32; 2]) -> bool {
        (a[0] - b[0]).abs() < 1e-5 && (a[1] - b[1]).abs() < 1e-5
    }

    #[test]
    fn local_box_corners_are_half() {
        let f = frame([0.3, 0.6], [0.2, 0.1], 0.0);
        assert!(close(local_box([0.4, 0.65], &f), [0.5, 0.5]));
        assert!(close(local_box([0.2, 0.55], &f), [-0.5, -0.5]));
        assert!(close(local_box([0.3, 0.6], &f), [0.0, 0.0]));
    }

    #[test]
    fn local_box_inverts_mapper_rotation_for_a_90_degree_strip() {
        use crate::rig::mapper::pixel_positions;
        use crate::rig::schema::{FixtureKind, Placement, RigFixture, RigFixtureId};
        let fx = RigFixture {
            id: RigFixtureId(1),
            name: String::new(),
            kind: FixtureKind::Strip {
                count: 3,
                reverse: false,
            },
            patch: Default::default(),
            placement: Placement {
                pos: [0.5, 0.5],
                size: [0.4, 0.02],
                rotation_deg: 90.0,
            },
            content: Default::default(),
            enabled: true,
        };
        let f = FixtureFrame::from(&fx.placement);
        let pos = pixel_positions(&fx);
        // Pixel 0 is the strip's left end, last pixel its right end, in
        // local space regardless of the 90° on-stage rotation.
        assert!(close(local_box(pos[0].xy, &f), [-0.5, 0.0]));
        assert!(close(local_box(pos[1].xy, &f), [0.0, 0.0]));
        assert!(close(local_box(pos[2].xy, &f), [0.5, 0.0]));
    }

    #[test]
    fn zero_extent_axis_maps_to_zero() {
        let f = frame([0.5, 0.5], [0.4, 0.0], 0.0);
        assert_eq!(local_box([0.6, 0.7], &f)[1], 0.0);
    }

    #[test]
    fn local_uv_is_aspect_correct() {
        // A square-on-stage-units box on a 16:9 stage is 16:9 wide physically.
        let f = frame([0.5, 0.5], [1.0, 1.0], 0.0);
        let uv = local_uv([1.0, 1.0], &f, 16.0 / 9.0);
        assert!((uv[0] - 0.5).abs() < 1e-5);
        assert!((uv[1] - 0.5 * 9.0 / 16.0).abs() < 1e-5);
    }

    #[test]
    fn stage_uv_centres_and_keeps_long_axis_half() {
        assert!(close(stage_uv([0.5, 0.5], 16.0 / 9.0), [0.0, 0.0]));
        assert!(close(stage_uv([1.0, 0.5], 16.0 / 9.0), [0.5, 0.0]));
        assert!(close(stage_uv([0.5, 1.0], 1.0), [0.0, 0.5]));
    }

    #[test]
    fn polar_and_kaleido() {
        let (r, t) = polar([0.0, 0.5]);
        assert!((r - 0.5).abs() < 1e-6);
        assert!((t - std::f32::consts::FRAC_PI_2).abs() < 1e-6);
        let k = kaleido(0.1, 4);
        assert!((k - 0.1).abs() < 1e-6);
        let wedge = std::f32::consts::TAU / 4.0;
        assert!((kaleido(wedge - 0.1, 4) - 0.1).abs() < 1e-5, "mirrored");
        assert!(kaleido(123.4, 0) >= 0.0);
    }

    #[test]
    fn soft_edge_is_exactly_zero_below_the_band() {
        assert_eq!(soft_edge(0.0, 0.5), 0.0);
        assert_eq!(soft_edge(0.2, 0.5), 0.0);
        assert_eq!(soft_edge(1.0, 0.5), 1.0);
        assert!((soft_edge(0.5, 0.5) - 0.5).abs() < 1e-6);
    }
}
