//! 008-T1.1 — the rig-side half of the canvas-sample seam (spec 008
//! "Seam type" + "Rig half"). Pure, GPU-free, allocation-free in the
//! steady-state sampling path: [`CanvasTap`] is a plain RGBA8 buffer handed
//! in by the render thread (`src/render/canvas_tap.rs`, T1.3/T1.4); this
//! module only reads it.
//!
//! Never imports `crate::lighting` (see `src/rig/CLAUDE.md`).

use crate::rig::color::Rgb;
use crate::rig::effects::{ParamDesc, Params};
use crate::rig::mapper::PixelPos;

/// Stage-normalised stage centre (`Placement`'s `0..1`, y down) — the pivot
/// [`crate::rig::mapper::inward_direction`]'s panel case and
/// [`region_point`]'s `scale` use by default.
pub const STAGE_CENTRE: [f32; 2] = [0.5, 0.5];

/// A snapshot of the composited canvas: tight RGBA8, top-left origin,
/// display bytes (post master-tone, pre-warp — spec's Architecture
/// diagram). Producer contract: `None` until the first rendered frame;
/// after that, always the newest tap (`src/render/canvas_tap.rs` owns
/// production, T1.3/T1.4). Consumers never cache a stale tap.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct CanvasTap {
    pub width: u32,
    pub height: u32,
    /// Tight RGBA8, `width * height * 4` bytes, top-left origin, row-major.
    pub rgba: Vec<u8>,
    pub seq: u64,
}

impl CanvasTap {
    /// Thumbnail resolution the GPU half renders at (`THUMB_W`/`THUMB_H`).
    pub const WIDTH: u32 = 192;
    pub const HEIGHT: u32 = 108;

    /// An all-black, fully-opaque tap of the given size.
    pub fn new_black(w: u32, h: u32) -> Self {
        Self::solid(w, h, Rgb::default())
    }

    /// A solid-colour, fully-opaque tap of the given size.
    pub fn solid(w: u32, h: u32, rgb: Rgb) -> Self {
        let n = (w as usize) * (h as usize);
        let mut rgba = Vec::with_capacity(n * 4);
        for _ in 0..n {
            rgba.extend_from_slice(&[rgb.0, rgb.1, rgb.2, 255]);
        }
        Self {
            width: w,
            height: h,
            rgba,
            seq: 0,
        }
    }

    /// No pixels to sample (default / pre-first-frame state).
    pub fn is_empty(&self) -> bool {
        self.width == 0 || self.height == 0 || self.rgba.is_empty()
    }

    /// Clamped nearest-pixel fetch, unrounded (internal composition path —
    /// callers that need a display colour use [`pixel`](Self::pixel)).
    #[inline]
    fn pixel_f32(&self, x: i32, y: i32) -> [f32; 3] {
        if self.is_empty() {
            return [0.0, 0.0, 0.0];
        }
        let cx = x.clamp(0, self.width as i32 - 1) as u32;
        let cy = y.clamp(0, self.height as i32 - 1) as u32;
        let idx = ((cy * self.width + cx) * 4) as usize;
        [
            self.rgba[idx] as f32,
            self.rgba[idx + 1] as f32,
            self.rgba[idx + 2] as f32,
        ]
    }

    /// Clamped nearest-pixel fetch; black on an empty tap.
    #[inline]
    pub fn pixel(&self, x: i32, y: i32) -> Rgb {
        let c = self.pixel_f32(x, y);
        Rgb(c[0] as u8, c[1] as u8, c[2] as u8)
    }

    fn sample_bilinear_f32(&self, uv: [f32; 2]) -> [f32; 3] {
        if self.is_empty() {
            return [0.0, 0.0, 0.0];
        }
        let u = uv[0].clamp(0.0, 1.0);
        let v = uv[1].clamp(0.0, 1.0);
        let x = u * (self.width as f32 - 1.0);
        let y = v * (self.height as f32 - 1.0);
        let x0 = x.floor() as i32;
        let y0 = y.floor() as i32;
        let fx = x - x0 as f32;
        let fy = y - y0 as f32;
        let c00 = self.pixel_f32(x0, y0);
        let c10 = self.pixel_f32(x0 + 1, y0);
        let c01 = self.pixel_f32(x0, y0 + 1);
        let c11 = self.pixel_f32(x0 + 1, y0 + 1);
        let mut out = [0.0f32; 3];
        for k in 0..3 {
            let top = c00[k] + (c10[k] - c00[k]) * fx;
            let bot = c01[k] + (c11[k] - c01[k]) * fx;
            out[k] = top + (bot - top) * fy;
        }
        out
    }

    /// `uv` clamped into `[0,1]^2`; texel convention `x = u*(W-1)`.
    pub fn sample_bilinear(&self, uv: [f32; 2]) -> Rgb {
        let c = self.sample_bilinear_f32(uv);
        Rgb(
            c[0].round().clamp(0.0, 255.0) as u8,
            c[1].round().clamp(0.0, 255.0) as u8,
            c[2].round().clamp(0.0, 255.0) as u8,
        )
    }

    fn sample_box_f32(&self, uv: [f32; 2], radius: u8) -> [f32; 3] {
        if radius == 0 {
            return self.sample_bilinear_f32(uv);
        }
        let u = uv[0].clamp(0.0, 1.0);
        let v = uv[1].clamp(0.0, 1.0);
        let cx = (u * (self.width as f32 - 1.0)).round() as i32;
        let cy = (v * (self.height as f32 - 1.0)).round() as i32;
        let r = i32::from(radius);
        let mut sum = [0.0f32; 3];
        let mut n = 0.0f32;
        for dy in -r..=r {
            for dx in -r..=r {
                let c = self.pixel_f32(cx + dx, cy + dy);
                sum[0] += c[0];
                sum[1] += c[1];
                sum[2] += c[2];
                n += 1.0;
            }
        }
        [sum[0] / n, sum[1] / n, sum[2] / n]
    }

    /// `radius == 0` is exactly [`sample_bilinear`](Self::sample_bilinear);
    /// otherwise the mean of the `(2r+1)^2` texels around
    /// `round(u*(W-1)), round(v*(H-1))`, each fetch clamped.
    pub fn sample_box(&self, uv: [f32; 2], radius: u8) -> Rgb {
        let c = self.sample_box_f32(uv, radius);
        Rgb(
            c[0].round().clamp(0.0, 255.0) as u8,
            c[1].round().clamp(0.0, 255.0) as u8,
            c[2].round().clamp(0.0, 255.0) as u8,
        )
    }
}

/// Outside-frame behaviour for a fixture whose (inset-shifted) sample point
/// falls outside `[0,1]^2`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum EdgeMode {
    /// Clamp UV to the nearest edge texel.
    #[default]
    Extend,
    /// Render black when the point itself is outside the frame.
    Black,
}

impl EdgeMode {
    /// `< 0.5 -> Extend`, else `Black` (mirrors `breathe.rs`'s `shape`
    /// float-encoded-enum precedent).
    pub fn from_param(v: f32) -> Self {
        if v < 0.5 {
            EdgeMode::Extend
        } else {
            EdgeMode::Black
        }
    }

    pub fn as_param(self) -> f32 {
        match self {
            EdgeMode::Extend => 0.0,
            EdgeMode::Black => 1.0,
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            EdgeMode::Extend => "Extend",
            EdgeMode::Black => "Black",
        }
    }
}

// ---------------------------------------------------------------------------
// Params
// ---------------------------------------------------------------------------

pub const PARAM_INSET: ParamDesc = ParamDesc {
    key: "inset",
    label: "Inset",
    min: -0.5,
    max: 0.5,
    default: 0.0,
    unit: "frame",
    ..ParamDesc::BASE
};
pub const PARAM_EDGE: ParamDesc = ParamDesc {
    key: "edge",
    label: "Edge",
    min: 0.0,
    max: 1.0,
    default: 0.0,
    unit: "",
    choices: &["Extend", "Black"],
};
pub const PARAM_OFFSET_X: ParamDesc = ParamDesc {
    key: "offset_x",
    label: "Offset X",
    min: -1.0,
    max: 1.0,
    default: 0.0,
    unit: "frame",
    ..ParamDesc::BASE
};
pub const PARAM_OFFSET_Y: ParamDesc = ParamDesc {
    key: "offset_y",
    label: "Offset Y",
    min: -1.0,
    max: 1.0,
    default: 0.0,
    unit: "frame",
    ..ParamDesc::BASE
};
pub const PARAM_SCALE: ParamDesc = ParamDesc {
    key: "scale",
    label: "Scale",
    min: 0.1,
    max: 3.0,
    default: 1.0,
    unit: "\u{d7}",
    ..ParamDesc::BASE
};
pub const PARAM_SPREAD: ParamDesc = ParamDesc {
    key: "spread",
    label: "Spread",
    min: 0.0,
    max: 3.0,
    default: 0.0,
    unit: "px",
    ..ParamDesc::BASE
};
pub const PARAM_SATURATION: ParamDesc = ParamDesc {
    key: "saturation",
    label: "Saturation",
    min: 0.0,
    max: 2.0,
    default: 1.0,
    unit: "\u{d7}",
    ..ParamDesc::BASE
};
pub const PARAM_GAIN: ParamDesc = ParamDesc {
    key: "gain",
    label: "Gain",
    min: 0.0,
    max: 4.0,
    default: 1.0,
    unit: "\u{d7}",
    ..ParamDesc::BASE
};
/// Artistic tone curve, applied as `^(1/gamma)` — so values **above 1
/// brighten** mid-tones, the reverse of the usual gamma convention. The
/// label says so (009-T1.7); LED linearisation is the fixture's separate
/// pack-time `Patch.transfer`, not this.
pub const PARAM_GAMMA: ParamDesc = ParamDesc {
    key: "gamma",
    label: "Curve (\u{2191} brighter)",
    min: 0.3,
    max: 3.0,
    default: 1.0,
    unit: "",
    ..ParamDesc::BASE
};
pub const PARAM_SMOOTHING: ParamDesc = ParamDesc {
    key: "smoothing",
    label: "Smoothing",
    min: 0.0,
    max: 1.0,
    default: 0.0,
    unit: "",
    ..ParamDesc::BASE
};

/// In picker/order-per-pixel order; the inspector's slider loop renders
/// these directly (spec's "Params" table).
pub const CANVAS_SAMPLE_PARAMS: &[ParamDesc] = &[
    PARAM_INSET,
    PARAM_EDGE,
    PARAM_OFFSET_X,
    PARAM_OFFSET_Y,
    PARAM_SCALE,
    PARAM_SPREAD,
    PARAM_SATURATION,
    PARAM_GAIN,
    PARAM_GAMMA,
    PARAM_SMOOTHING,
];

/// Resolved, clamped params for one fixture's sampling this frame.
/// `smoothing` is deliberately excluded — it drives [`smoothing_alpha`]
/// (frame-global `dt`), not the per-pixel spatial pipeline.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct SampleParams {
    pub inset: f32,
    pub edge: EdgeMode,
    pub offset: [f32; 2],
    pub scale: f32,
    pub spread: u8,
    pub saturation: f32,
    pub gain: f32,
    pub gamma: f32,
}

impl SampleParams {
    pub fn from_params(p: &Params) -> Self {
        Self {
            inset: p.get(&PARAM_INSET),
            edge: EdgeMode::from_param(p.get(&PARAM_EDGE)),
            offset: [p.get(&PARAM_OFFSET_X), p.get(&PARAM_OFFSET_Y)],
            scale: p.get(&PARAM_SCALE),
            spread: p.get(&PARAM_SPREAD).round().clamp(0.0, 255.0) as u8,
            saturation: p.get(&PARAM_SATURATION),
            gain: p.get(&PARAM_GAIN),
            gamma: p.get(&PARAM_GAMMA),
        }
    }
}

// ---------------------------------------------------------------------------
// Pure per-pixel math
// ---------------------------------------------------------------------------

/// Rigid shift of `p` along `inward` by `inset` (frame units).
pub fn inset_point(p: [f32; 2], inward: [f32; 2], inset: f32) -> [f32; 2] {
    [p[0] + inward[0] * inset, p[1] + inward[1] * inset]
}

/// Scale `p` about `centre` then translate by `offset`
/// (`p' = centre + (p - centre) * scale + offset`).
pub fn region_point(p: [f32; 2], centre: [f32; 2], scale: f32, offset: [f32; 2]) -> [f32; 2] {
    [
        centre[0] + (p[0] - centre[0]) * scale + offset[0],
        centre[1] + (p[1] - centre[1]) * scale + offset[1],
    ]
}

/// Luma-preserving saturation (Rec.709 weights): `Y + (c - Y) * s`,
/// extrapolates above `s = 1`, clamps to byte range.
pub fn saturate(c: [f32; 3], s: f32) -> [f32; 3] {
    let y = 0.2126 * c[0] + 0.7152 * c[1] + 0.0722 * c[2];
    [
        (y + (c[0] - y) * s).clamp(0.0, 255.0),
        (y + (c[1] - y) * s).clamp(0.0, 255.0),
        (y + (c[2] - y) * s).clamp(0.0, 255.0),
    ]
}

/// Byte-space gain (clamped), then a `1/gamma` curve:
/// `255 * (clamp(c*gain) / 255) ^ (1/gamma)`.
pub fn apply_gain_gamma(c: [f32; 3], gain: f32, gamma: f32) -> [f32; 3] {
    // Defensive floor only: `ParamDesc`'s range (0.3..3) never lets
    // `Params::get` produce a value this low; guards a hand-built
    // `SampleParams` from a div-by-zero-shaped exponent.
    let g = gamma.max(1e-3);
    let mut out = [0.0f32; 3];
    for (k, v) in c.iter().enumerate() {
        let gained = (v * gain).clamp(0.0, 255.0);
        out[k] = (255.0 * (gained / 255.0).powf(1.0 / g)).clamp(0.0, 255.0);
    }
    out
}

/// Per-pixel exponential smoothing coefficient. `smoothing <= 0` is
/// instant (`1.0`) regardless of `dt`; otherwise `dt <= 0` yields `0.0`
/// (no movement — e.g. a repeated/duplicate frame).
pub fn smoothing_alpha(smoothing: f32, dt: f32) -> f32 {
    if smoothing <= 0.0 {
        return 1.0;
    }
    if dt <= 0.0 {
        return 0.0;
    }
    let tau = 2.0 * smoothing * smoothing;
    1.0 - (-dt / tau).exp()
}

/// Edge decision on the raw point `p` (not the box-sampling extent), then
/// bilinear/box fetch. `None` only for `Black` outside `[0,1]^2`.
pub fn sample_point(tap: &CanvasTap, p: [f32; 2], sp: &SampleParams) -> Option<[f32; 3]> {
    if sp.edge == EdgeMode::Black && (p[0] < 0.0 || p[0] > 1.0 || p[1] < 0.0 || p[1] > 1.0) {
        return None;
    }
    let uv = [p[0].clamp(0.0, 1.0), p[1].clamp(0.0, 1.0)];
    Some(if sp.spread == 0 {
        tap.sample_bilinear_f32(uv)
    } else {
        tap.sample_box_f32(uv, sp.spread)
    })
}

/// Per-pixel order (spec 008 "Params" table): region transform -> inset ->
/// [`sample_point`] (`None` -> black) -> saturate -> gain/gamma ->
/// exponential smoothing into `state` -> quantise into `out`.
///
/// No allocation. `positions`, `state`, and `out` must be equal length.
#[allow(clippy::too_many_arguments)] // spec 008's mandated seam signature
pub fn sample_fixture(
    tap: &CanvasTap,
    positions: &[PixelPos],
    centre: [f32; 2],
    inward: [f32; 2],
    sp: &SampleParams,
    alpha: f32,
    state: &mut [[f32; 3]],
    out: &mut [Rgb],
) {
    debug_assert_eq!(positions.len(), state.len());
    debug_assert_eq!(positions.len(), out.len());
    for i in 0..positions.len() {
        let p = positions[i].xy;
        let regioned = region_point(p, centre, sp.scale, sp.offset);
        let inset = inset_point(regioned, inward, sp.inset);
        let target = match sample_point(tap, inset, sp) {
            Some(c) => apply_gain_gamma(saturate(c, sp.saturation), sp.gain, sp.gamma),
            None => [0.0, 0.0, 0.0],
        };
        for k in 0..3 {
            state[i][k] += (target[k] - state[i][k]) * alpha;
        }
        out[i] = Rgb(
            state[i][0].round().clamp(0.0, 255.0) as u8,
            state[i][1].round().clamp(0.0, 255.0) as u8,
            state[i][2].round().clamp(0.0, 255.0) as u8,
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::{HashMap, HashSet};

    fn params_from(pairs: &[(&str, f32)]) -> HashMap<String, f32> {
        pairs.iter().map(|(k, v)| (k.to_string(), *v)).collect()
    }

    fn checker_tap() -> CanvasTap {
        // 4x4, alternating black/white checker, fully opaque.
        let mut rgba = Vec::with_capacity(4 * 4 * 4);
        for y in 0..4u32 {
            for x in 0..4u32 {
                let v = if (x + y) % 2 == 0 { 255 } else { 0 };
                rgba.extend_from_slice(&[v, v, v, 255]);
            }
        }
        CanvasTap {
            width: 4,
            height: 4,
            rgba,
            seq: 1,
        }
    }

    // -- pixel / empty --------------------------------------------------

    #[test]
    fn pixel_clamps_indices() {
        let tap = checker_tap();
        // (0,0) is white (255) per the checker pattern above.
        assert_eq!(tap.pixel(0, 0), Rgb(255, 255, 255));
        assert_eq!(tap.pixel(-5, -5), tap.pixel(0, 0));
        assert_eq!(tap.pixel(999, 999), tap.pixel(3, 3));
    }

    #[test]
    fn empty_tap_samples_black() {
        let tap = CanvasTap::default();
        assert!(tap.is_empty());
        assert_eq!(tap.pixel(0, 0), Rgb(0, 0, 0));
        assert_eq!(tap.sample_bilinear([0.5, 0.5]), Rgb(0, 0, 0));
        assert_eq!(tap.sample_box([0.5, 0.5], 2), Rgb(0, 0, 0));
    }

    // -- bilinear ---------------------------------------------------------

    #[test]
    fn bilinear_midpoint_is_average() {
        let tap = CanvasTap {
            width: 2,
            height: 1,
            rgba: vec![0, 0, 0, 255, 255, 255, 255, 255],
            seq: 0,
        };
        let c = tap.sample_bilinear([0.5, 0.0]);
        assert!(
            c.0 == 127 || c.0 == 128,
            "midpoint of 0/255 should be ~127.5, got {}",
            c.0
        );
        assert_eq!(c.0, c.1);
        assert_eq!(c.1, c.2);
    }

    #[test]
    fn bilinear_at_corners_hits_exact_texels() {
        let tap = checker_tap();
        assert_eq!(tap.sample_bilinear([0.0, 0.0]), tap.pixel(0, 0));
        assert_eq!(tap.sample_bilinear([1.0, 1.0]), tap.pixel(3, 3));
        assert_eq!(tap.sample_bilinear([1.0, 0.0]), tap.pixel(3, 0));
    }

    // -- box ----------------------------------------------------------------

    #[test]
    fn box_radius_zero_equals_bilinear() {
        let tap = checker_tap();
        for uv in [[0.1, 0.2], [0.5, 0.5], [0.9, 0.75]] {
            assert_eq!(tap.sample_box(uv, 0), tap.sample_bilinear(uv));
        }
    }

    #[test]
    fn box_averages_neighbourhood() {
        // All-black 5x5 tap except one white texel at (2,2).
        let mut rgba = vec![0u8; 5 * 5 * 4];
        let idx = (2 * 5 + 2) * 4;
        rgba[idx] = 255;
        rgba[idx + 1] = 255;
        rgba[idx + 2] = 255;
        for p in rgba.chunks_mut(4) {
            p[3] = 255;
        }
        let tap = CanvasTap {
            width: 5,
            height: 5,
            rgba,
            seq: 0,
        };
        // uv landing exactly on texel (2,2): u = 2/(5-1) = 0.5.
        let c = tap.sample_box([0.5, 0.5], 1);
        // Mean of a 3x3 neighbourhood with one 255 texel: 255/9 ~= 28.3.
        assert!(
            (25..=31).contains(&c.0),
            "expected ~28, got {} (c={:?})",
            c.0,
            c
        );
        assert_eq!(c.0, c.1);
        assert_eq!(c.1, c.2);
    }

    #[test]
    fn box_clamps_at_edges() {
        let tap = checker_tap();
        // Should not panic, and should match a manually clamped average.
        let c = tap.sample_box([0.0, 0.0], 2);
        let mut sum = 0i32;
        let mut n = 0i32;
        for dy in -2..=2 {
            for dx in -2..=2 {
                sum += i32::from(tap.pixel(dx, dy).0);
                n += 1;
            }
        }
        let expected = (sum as f32 / n as f32).round() as u8;
        assert_eq!(c.0, expected);
    }

    // -- edge modes -----------------------------------------------------

    #[test]
    fn edge_extend_clamps_outside_points() {
        let tap = checker_tap();
        let sp = SampleParams {
            inset: 0.0,
            edge: EdgeMode::Extend,
            offset: [0.0, 0.0],
            scale: 1.0,
            spread: 0,
            saturation: 1.0,
            gain: 1.0,
            gamma: 1.0,
        };
        let outside = sample_point(&tap, [1.5, 0.0], &sp);
        let clamped = sample_point(&tap, [1.0, 0.0], &sp);
        assert_eq!(outside, clamped);
        assert!(outside.is_some());
    }

    #[test]
    fn edge_black_outside_is_none_inside_unchanged() {
        let tap = checker_tap();
        let sp = SampleParams {
            inset: 0.0,
            edge: EdgeMode::Black,
            offset: [0.0, 0.0],
            scale: 1.0,
            spread: 0,
            saturation: 1.0,
            gain: 1.0,
            gamma: 1.0,
        };
        assert_eq!(sample_point(&tap, [1.5, 0.0], &sp), None);
        assert_eq!(sample_point(&tap, [-0.1, 0.5], &sp), None);

        let sp_extend = SampleParams {
            edge: EdgeMode::Extend,
            ..sp
        };
        let inside = [0.5, 0.5];
        assert_eq!(
            sample_point(&tap, inside, &sp),
            sample_point(&tap, inside, &sp_extend),
            "inside the frame, Black and Extend agree"
        );
    }

    #[test]
    fn edge_black_decided_on_centre_only() {
        let tap = checker_tap();
        let sp = SampleParams {
            inset: 0.0,
            edge: EdgeMode::Black,
            offset: [0.0, 0.0],
            scale: 1.0,
            spread: 2,
            saturation: 1.0,
            gain: 1.0,
            gamma: 1.0,
        };
        // p itself is inside [0,1]^2 even though a radius-2 box would read
        // texels past the edge; decision is on p, not the box extent.
        assert!(sample_point(&tap, [0.999, 0.5], &sp).is_some());
    }

    #[test]
    fn edge_mode_param_round_trip() {
        assert_eq!(EdgeMode::from_param(0.0), EdgeMode::Extend);
        assert_eq!(EdgeMode::from_param(0.49), EdgeMode::Extend);
        assert_eq!(EdgeMode::from_param(0.5), EdgeMode::Black);
        assert_eq!(EdgeMode::from_param(1.0), EdgeMode::Black);
        assert_eq!(
            EdgeMode::from_param(EdgeMode::Extend.as_param()),
            EdgeMode::Extend
        );
        assert_eq!(
            EdgeMode::from_param(EdgeMode::Black.as_param()),
            EdgeMode::Black
        );
    }

    // -- inset / region ---------------------------------------------------

    #[test]
    fn inset_bottom_strip_example() {
        let p = inset_point([0.5, 0.97], [0.0, -1.0], 0.05);
        assert!((p[1] - 0.92).abs() < 1e-5, "p={p:?}");
    }

    #[test]
    fn inset_panel_moves_toward_centre() {
        let p = inset_point([0.9, 0.5], [-1.0, 0.0], 0.05);
        assert!((p[0] - 0.85).abs() < 1e-5, "p={p:?}");
    }

    #[test]
    fn region_scale_about_centre_and_offset() {
        let centre = [0.5, 0.5];
        // p == centre: scale is irrelevant, only offset moves it.
        let at_centre = region_point(centre, centre, 2.0, [0.1, -0.1]);
        assert!((at_centre[0] - 0.6).abs() < 1e-5);
        assert!((at_centre[1] - 0.4).abs() < 1e-5);

        // scale-only.
        let p = [0.6, 0.5];
        let scaled = region_point(p, centre, 2.0, [0.0, 0.0]);
        assert!((scaled[0] - 0.7).abs() < 1e-5, "scaled={scaled:?}");
    }

    // -- saturation / gain / gamma ----------------------------------------

    #[test]
    fn saturation_zero_is_luma_grey() {
        let c = [200.0, 100.0, 50.0];
        let out = saturate(c, 0.0);
        assert!((out[0] - out[1]).abs() < 1e-4);
        assert!((out[1] - out[2]).abs() < 1e-4);
    }

    #[test]
    fn saturation_one_identity() {
        let c = [200.0, 100.0, 50.0];
        let out = saturate(c, 1.0);
        for i in 0..3 {
            assert!((out[i] - c[i]).abs() < 1e-3, "out={out:?}");
        }
    }

    #[test]
    fn saturation_two_extrapolates_and_clamps() {
        let out = saturate([200.0, 100.0, 100.0], 2.0);
        assert!((out[0] - 255.0).abs() < 1.0, "r={}", out[0]);
        assert!((out[1] - 79.0).abs() < 1.0, "g={}", out[1]);
        assert!((out[2] - 79.0).abs() < 1.0, "b={}", out[2]);
    }

    #[test]
    fn gain_multiplies_and_clamps() {
        let out = apply_gain_gamma([100.0, 100.0, 100.0], 4.0, 1.0);
        // 100*4 = 400, clamped to 255 before the (identity) gamma curve.
        assert!((out[0] - 255.0).abs() < 1e-3, "out={out:?}");
    }

    #[test]
    fn gamma_curve_lifts_midtones() {
        let out = apply_gain_gamma([128.0, 128.0, 128.0], 1.0, 2.2);
        assert!((out[0] - 186.0).abs() < 1.5, "out={out:?}");
    }

    // -- smoothing --------------------------------------------------------

    #[test]
    fn smoothing_alpha_zero_instant() {
        assert_eq!(smoothing_alpha(0.0, 0.016), 1.0);
        assert_eq!(smoothing_alpha(0.0, 0.0), 1.0);
        assert_eq!(smoothing_alpha(0.0, -1.0), 1.0);
    }

    #[test]
    fn smoothing_alpha_formula() {
        let s = 0.5_f32;
        let dt = 0.1_f32;
        let expected = 1.0 - (-dt / (2.0 * s * s)).exp();
        assert!((smoothing_alpha(s, dt) - expected).abs() < 1e-6);
    }

    #[test]
    fn smoothing_alpha_dt_zero_is_zero() {
        assert_eq!(smoothing_alpha(0.5, 0.0), 0.0);
        assert_eq!(smoothing_alpha(0.5, -0.01), 0.0);
    }

    // -- sample_fixture ---------------------------------------------------

    #[test]
    fn sample_fixture_alpha_one_writes_target() {
        let tap = CanvasTap::solid(4, 4, Rgb(200, 100, 50));
        let positions = vec![PixelPos { xy: [0.5, 0.5] }, PixelPos { xy: [0.1, 0.1] }];
        let sp = SampleParams::from_params(&Params::new(&params_from(&[])));
        let mut state = [[10.0, 10.0, 10.0], [10.0, 10.0, 10.0]];
        let mut out = [Rgb::default(); 2];
        sample_fixture(
            &tap,
            &positions,
            STAGE_CENTRE,
            [0.0, 0.0],
            &sp,
            1.0,
            &mut state,
            &mut out,
        );
        for c in out {
            assert_eq!(c, Rgb(200, 100, 50));
        }
    }

    #[test]
    #[should_panic]
    #[cfg(debug_assertions)]
    fn sample_fixture_len_mismatch_debug_asserts() {
        let tap = CanvasTap::solid(2, 2, Rgb(1, 2, 3));
        let positions = vec![PixelPos { xy: [0.5, 0.5] }];
        let sp = SampleParams::from_params(&Params::new(&params_from(&[])));
        let mut state = [[0.0, 0.0, 0.0], [0.0, 0.0, 0.0]]; // length mismatch
        let mut out = [Rgb::default()];
        sample_fixture(
            &tap,
            &positions,
            STAGE_CENTRE,
            [0.0, 0.0],
            &sp,
            1.0,
            &mut state,
            &mut out,
        );
    }

    // -- params -------------------------------------------------------------

    #[test]
    fn canvas_sample_param_keys_unique_and_ranges_sane() {
        let mut seen = HashSet::new();
        for p in CANVAS_SAMPLE_PARAMS {
            assert!(seen.insert(p.key), "duplicate param key {:?}", p.key);
            assert!(
                p.min <= p.default && p.default <= p.max,
                "param {:?}: min {} <= default {} <= max {} violated",
                p.key,
                p.min,
                p.default,
                p.max
            );
        }
    }
}
