//! 007-T2.3 — pixel mapper + universe packer (spec §5.1).
//!
//! Two pure, GPU-free responsibilities:
//!
//! - **Geometry**: [`pixel_positions`] turns a [`RigFixture`]'s placement
//!   (`schema::Placement`) plus its kind (strip / panel / group) into
//!   stage-normalised pixel centres, in *wiring order* — the order the
//!   simulator colours them and the order [`build_rig_frames`] addresses
//!   them on the wire. [`panel_index_for_cell`] / [`panel_cell_for_index`]
//!   expose the panel index math directly, for the future patch-table UI.
//! - **Packing**: [`channel_layout`] and [`build_rig_frames`] turn a
//!   fixture's per-pixel colours into DMX bytes, handling multi-universe
//!   rollover (a pixel never straddles a universe boundary — Decision 2 of
//!   `specs/004-phase-5-pixel-strip-transport-decision.md`), colour-order
//!   remapping, and overlapping-patch conflict reporting.
//!
//! ## `lighting`-feature gating (Gates note in `specs/007-ui-overhaul-tasks.md`
//! T2.3)
//!
//! `src/lighting` (and its `UniverseFrame`/`DmxUniverse`/`UniverseId`
//! types) is gated behind `#[cfg(feature = "lighting")]`, but `src/rig` is
//! plain data + pure functions loaded unconditionally (`Project.rig` must
//! deserialise regardless of which cargo features are on). To keep
//! `cargo build --no-default-features` compiling, this module does **not**
//! import any `crate::lighting` type in its public API. Instead it defines
//! its own [`PackedUniverse`] (a bare `{ universe: u16, data: [u8; 512] }`)
//! and provides a `#[cfg(feature = "lighting")] impl From<&PackedUniverse>
//! for UniverseFrame` at the bottom of this file — the one place that
//! bridges the two. Callers on the `lighting`-enabled path (007-T2.4's
//! `app.rs` runtime) convert with `.into()` before handing frames to
//! `LightingThread`.
//!
//! ## Colour order / RGBW note
//!
//! [`ColorOrder`] reorders the three sampled bytes per pixel; `Rgbw`
//! additionally appends a fourth byte. That fourth byte here is a
//! placeholder — `min(r, g, b)` — not real white-point extraction. Real
//! RGBW conversion (`crate::lighting::rgbw::apply_rgbw`, CCT-aware) is a
//! `lighting`-feature-gated follow-up; wiring it into the Rig path means
//! either duplicating that logic here (bad: two implementations to keep in
//! sync) or feature-gating this whole module (rejected above), so P5's
//! `apply_rgbw` stays the one true RGBW implementation and the Rig's RGBW
//! strips get the simulator-good-enough placeholder until a later task
//! threads it through behind the same `lighting` gate this module already
//! avoids depending on.

use std::collections::{BTreeMap, HashMap};

use crate::rig::color::Rgb;
use crate::rig::schema::{
    ColorOrder, FixtureKind, PanelOrigin, Placement, Rig, RigFixture, RigFixtureId, RowSpan, Wiring,
};

// ---------------------------------------------------------------------------
// Geometry: pixel positions
// ---------------------------------------------------------------------------

/// One pixel's stage-normalised position (same space as `Placement.pos`:
/// 0..1 across the stage, y down).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct PixelPos {
    pub xy: [f32; 2],
}

/// Rotate the offset vector `(dx, dy)` by `rotation_deg`, clockwise on
/// screen. Because the stage's y axis points down, the ordinary
/// counter-clockwise rotation matrix (`x' = x cosθ - y sinθ`, `y' = x sinθ +
/// y cosθ`) reads as *clockwise* once y is flipped — so no sign flip is
/// needed here; applying the textbook matrix directly to y-down coordinates
/// already produces the on-screen-clockwise behaviour spec §5.1 asks for.
fn rotate_cw(dx: f32, dy: f32, rotation_deg: f32) -> (f32, f32) {
    let (sin, cos) = rotation_deg.to_radians().sin_cos();
    (dx * cos - dy * sin, dx * sin + dy * cos)
}

/// Strip pixel positions: `count` points evenly spaced along the segment of
/// length `placement.size[0]` centred at `placement.pos`, rotated about
/// `placement.pos`. Pixel 0 sits at the left (unrotated) end unless
/// `reverse`. `placement.size[1]` (thickness) is purely visual and ignored
/// for positioning.
fn strip_positions(count: u16, reverse: bool, placement: &Placement) -> Vec<PixelPos> {
    let n = usize::from(count);
    if n == 0 {
        return Vec::new();
    }
    (0..n)
        .map(|i| {
            let idx = if reverse { n - 1 - i } else { i };
            let t = if n == 1 {
                0.5
            } else {
                idx as f32 / (n - 1) as f32
            };
            let local_x = -placement.size[0] / 2.0 + t * placement.size[0];
            let (dx, dy) = rotate_cw(local_x, 0.0, placement.rotation_deg);
            PixelPos {
                xy: [placement.pos[0] + dx, placement.pos[1] + dy],
            }
        })
        .collect()
}

/// `(cols, wiring)` for a `FixtureKind::Panel`, or `(0, Wiring::default())`
/// for any other kind (defensive default; callers only ever pass a
/// `Panel` kind in practice).
fn panel_cols_wiring(kind: &FixtureKind) -> (u16, Wiring) {
    match kind {
        FixtureKind::Panel { cols, wiring, .. } => (*cols, *wiring),
        _ => (0, Wiring::default()),
    }
}

/// The wiring index (0-based, the order pixels are addressed on the wire)
/// for the cell at origin-relative `(col, row)` — `row` 0 is whichever row
/// is nearest the panel's `origin` corner, `col` 0 the column nearest it
/// within that row; both increase moving away from the origin. This is the
/// inverse of [`panel_cell_for_index`].
pub fn panel_index_for_cell(kind: &FixtureKind, col: u16, row: u16) -> usize {
    let (cols, wiring) = panel_cols_wiring(kind);
    if cols == 0 {
        return 0;
    }
    let col_in_row = match wiring {
        Wiring::Progressive => col,
        Wiring::Serpentine => {
            if row % 2 == 0 {
                col
            } else {
                cols - 1 - col
            }
        }
    };
    usize::from(row) * usize::from(cols) + usize::from(col_in_row)
}

/// The origin-relative `(col, row)` for wiring index `i` — see
/// [`panel_index_for_cell`] for what "origin-relative" means. Inverse of
/// that function.
pub fn panel_cell_for_index(kind: &FixtureKind, index: usize) -> (u16, u16) {
    let (cols, wiring) = panel_cols_wiring(kind);
    if cols == 0 {
        return (0, 0);
    }
    let cols_usize = usize::from(cols);
    let row = (index / cols_usize) as u16;
    let rem = (index % cols_usize) as u16;
    let col = match wiring {
        Wiring::Progressive => rem,
        Wiring::Serpentine => {
            if row % 2 == 0 {
                rem
            } else {
                cols - 1 - rem
            }
        }
    };
    (col, row)
}

/// Which axes the panel's `origin` corner flips when turning an
/// origin-relative cell into a physical (top-left-is-0) grid cell.
///
/// The one copy of this table: [`panel_positions`] places pixels with it
/// and [`panel_row_reversed`] answers which way a row runs with it, and the
/// two must never disagree about which end of a row is on the left.
fn panel_origin_flips(origin: PanelOrigin) -> (bool, bool) {
    match origin {
        PanelOrigin::TopLeft => (false, false),
        PanelOrigin::TopRight => (true, false),
        PanelOrigin::BottomLeft => (false, true),
        PanelOrigin::BottomRight => (true, true),
    }
}

/// 010-T0.3 — does physical row `row` of a panel run **right-to-left** on
/// the wire? (`RowView::reversed`, spec 010 §A2.)
///
/// Derived from [`panel_cell_for_index`] rather than from a second reading
/// of the serpentine rule: the first two wiring indices of the row say
/// which way its origin-relative column moves, and
/// [`panel_origin_flips`] says whether the origin corner mirrors that into
/// physical space. A one-column panel is never reversed (there is no
/// direction to reverse), and a non-`Panel` kind answers `false`.
pub fn panel_row_reversed(kind: &FixtureKind, row: u16) -> bool {
    let FixtureKind::Panel { cols, origin, .. } = kind else {
        return false;
    };
    if *cols < 2 {
        return false;
    }
    let base = usize::from(row) * usize::from(*cols);
    let (first, _) = panel_cell_for_index(kind, base);
    let (second, _) = panel_cell_for_index(kind, base + 1);
    let rel_descends = second < first;
    let (flip_col, _) = panel_origin_flips(*origin);
    rel_descends != flip_col
}

/// Panel pixel positions, in wiring order (index `i` is
/// [`panel_cell_for_index`]'s origin-relative cell, converted to a physical
/// grid cell via the panel's `origin` corner, then to a stage position).
fn panel_positions(
    cols: u16,
    rows: u16,
    wiring: Wiring,
    origin: PanelOrigin,
    placement: &Placement,
) -> Vec<PixelPos> {
    let total = usize::from(cols) * usize::from(rows);
    if total == 0 {
        return Vec::new();
    }
    // `origin` says which physical corner index 0 sits in. Row/col 0 in the
    // origin-relative scheme above is always "nearest the origin"; convert
    // to a physical (top-left-is-0) grid coordinate by flipping whichever
    // axis the origin sits on the far side of.
    let (flip_col, flip_row) = panel_origin_flips(origin);
    let kind = FixtureKind::Panel {
        cols,
        rows,
        wiring,
        origin,
    };
    let cell_w = placement.size[0] / f32::from(cols);
    let cell_h = placement.size[1] / f32::from(rows);
    (0..total)
        .map(|index| {
            let (rel_col, rel_row) = panel_cell_for_index(&kind, index);
            let phys_col = if flip_col {
                cols - 1 - rel_col
            } else {
                rel_col
            };
            let phys_row = if flip_row {
                rows - 1 - rel_row
            } else {
                rel_row
            };
            let local_x = -placement.size[0] / 2.0 + (f32::from(phys_col) + 0.5) * cell_w;
            let local_y = -placement.size[1] / 2.0 + (f32::from(phys_row) + 0.5) * cell_h;
            let (dx, dy) = rotate_cw(local_x, local_y, placement.rotation_deg);
            PixelPos {
                xy: [placement.pos[0] + dx, placement.pos[1] + dy],
            }
        })
        .collect()
}

/// 010-T0.3 — which row a `FixtureKind::Rows` wiring index falls in, and
/// where inside that row it sits **spatially** (`0` is the row's visual
/// left end, so a `reverse`d row counts down from its far end).
///
/// The `Rows` twin of [`panel_cell_for_index`]. `None` when `i` is past
/// the last pixel. The *buffer* offset — what `RowView::global` and
/// `shared::row_x` take — is `i` minus the row's start, which is the same
/// number only for a row that is not reversed.
pub fn rows_cell_for_index(rows: &[RowSpan], i: usize) -> Option<(usize, usize)> {
    let mut start = 0usize;
    for (r, row) in rows.iter().enumerate() {
        let len = usize::from(row.len);
        if i < start + len {
            let offset = i - start;
            let local = if row.reverse {
                len - 1 - offset
            } else {
                offset
            };
            return Some((r, local));
        }
        start += len;
    }
    None
}

/// The local (unrotated, placement-centred) y of row `r` of `rows`.
///
/// **All `None` → spread evenly by index**, first row at the top
/// (`((r + 0.5)/R − 0.5) · height`, y down). **Any `Some` → authored**:
/// every `Some` row sits at `y · height` and a `None` row sits at `0.0`.
/// One regime for the whole fixture, so a half-authored list reads as
/// "these rows are placed, the rest are centred" instead of silently
/// re-spacing the placed ones.
fn rows_local_y(rows: &[RowSpan], r: usize, height: f32) -> f32 {
    let any_authored = rows.iter().any(|row| row.y.is_some());
    if any_authored {
        rows[r].y.unwrap_or(0.0) * height
    } else {
        let count = rows.len().max(1) as f32;
        ((r as f32 + 0.5) / count - 0.5) * height
    }
}

/// `FixtureKind::Rows` pixel positions, in wiring order: row 0's pixels
/// first, then row 1's, and so on (spec 010 §A2).
///
/// **One pitch for the whole fixture**, `size[0] / (max_len − 1)`, taken
/// from the longest row — a shorter row is narrower, not stretched, which
/// is what a physically shorter LED run on the same strip material is. A
/// row is centred on `x · size[0]` and `reverse` mirrors it about that
/// centre. Rows are placed vertically by [`rows_local_y`], then the whole
/// local point is rotated with [`rotate_cw`] about `placement.pos`.
fn rows_positions(rows: &[RowSpan], placement: &Placement) -> Vec<PixelPos> {
    let total: usize = rows.iter().map(|r| usize::from(r.len)).sum();
    if total == 0 {
        return Vec::new();
    }
    let max_len = rows.iter().map(|r| usize::from(r.len)).max().unwrap_or(0);
    // A single-pixel-wide fixture has no span to divide; the `.max(1)`
    // keeps the pitch finite and the lone pixel lands on its row centre.
    let pitch = placement.size[0] / (max_len.saturating_sub(1)).max(1) as f32;
    let mut out = Vec::with_capacity(total);
    for (r, row) in rows.iter().enumerate() {
        let len = usize::from(row.len);
        if len == 0 {
            continue;
        }
        let centre_x = row.x * placement.size[0];
        let local_y = rows_local_y(rows, r, placement.size[1]);
        let half = (len as f32 - 1.0) / 2.0;
        for offset in 0..len {
            let i = if row.reverse {
                len - 1 - offset
            } else {
                offset
            };
            let local_x = centre_x + (i as f32 - half) * pitch;
            let (dx, dy) = rotate_cw(local_x, local_y, placement.rotation_deg);
            out.push(PixelPos {
                xy: [placement.pos[0] + dx, placement.pos[1] + dy],
            });
        }
    }
    out
}

/// Pixel positions for a fixture, in wiring order.
///
/// `FixtureKind::Group` returns an empty `Vec`: legacy Phase-5 fixture
/// groups (`crate::lighting::fixture::FixtureGroup`, `lighting`-feature
/// gated) keep their own single-colour-per-group path
/// (`build_universe_frame`) rather than per-pixel placement — a `Group`
/// fixture has no per-pixel stage geometry from the Rig's point of view.
pub fn pixel_positions(fixture: &RigFixture) -> Vec<PixelPos> {
    match &fixture.kind {
        FixtureKind::Strip { count, reverse } => {
            strip_positions(*count, *reverse, &fixture.placement)
        }
        FixtureKind::Panel {
            cols,
            rows,
            wiring,
            origin,
        } => panel_positions(*cols, *rows, *wiring, *origin, &fixture.placement),
        FixtureKind::Rows { rows } => rows_positions(rows, &fixture.placement),
        FixtureKind::Group { .. } => Vec::new(),
    }
}

/// The unit vector a fixture's `inset` param (spec 008) shifts *along*,
/// pointing toward `stage_centre`.
///
/// - **Strip**: the unit normal of the strip
///   (`rotate_cw(0, -1, rotation_deg)`), flipped if it points away from
///   `stage_centre` (`dot(normal, stage_centre - pos) < 0`) — so a strip
///   rotated 180° still insets toward the stage rather than off it.
/// - **Panel / Rows**: the unit vector from the fixture's centre toward
///   `stage_centre`; zero if it already sits at `stage_centre` (no
///   direction is more "inward" than another). `Rows` is two-dimensional
///   like a panel — its rows have a real vertical extent — so a strip
///   normal would be the wrong answer for it.
/// - **Group**: zero — no stage geometry (see [`pixel_positions`]).
pub fn inward_direction(fixture: &RigFixture, stage_centre: [f32; 2]) -> [f32; 2] {
    let pos = fixture.placement.pos;
    match &fixture.kind {
        FixtureKind::Strip { .. } => {
            let (nx, ny) = rotate_cw(0.0, -1.0, fixture.placement.rotation_deg);
            let to_centre = [stage_centre[0] - pos[0], stage_centre[1] - pos[1]];
            let dot = nx * to_centre[0] + ny * to_centre[1];
            if dot < 0.0 { [-nx, -ny] } else { [nx, ny] }
        }
        FixtureKind::Panel { .. } | FixtureKind::Rows { .. } => {
            let dx = stage_centre[0] - pos[0];
            let dy = stage_centre[1] - pos[1];
            let len = (dx * dx + dy * dy).sqrt();
            if len < 1e-6 {
                [0.0, 0.0]
            } else {
                [dx / len, dy / len]
            }
        }
        FixtureKind::Group { .. } => [0.0, 0.0],
    }
}

// ---------------------------------------------------------------------------
// Packing: colours -> DMX universes
// ---------------------------------------------------------------------------

/// One universe's worth of packed DMX bytes. See the module doc comment
/// for why this is a bare struct rather than `crate::lighting::universe::
/// UniverseFrame` directly.
#[derive(Debug, Clone, PartialEq)]
pub struct PackedUniverse {
    pub universe: u16,
    pub data: [u8; 512],
}

#[cfg(feature = "lighting")]
impl From<&PackedUniverse> for crate::lighting::universe::UniverseFrame {
    fn from(pu: &PackedUniverse) -> Self {
        crate::lighting::universe::UniverseFrame {
            id: crate::lighting::universe::UniverseId(pu.universe),
            data: crate::lighting::universe::DmxUniverse(pu.data),
        }
    }
}

/// Two fixtures patched to overlapping DMX channels. One entry per
/// overlapping channel (not deduplicated further) — `fixtures.0` is
/// whichever fixture owned the channel first (in `Rig::fixtures` order),
/// `fixtures.1` the later fixture that overwrote it (the one that wins).
#[derive(Debug, Clone, PartialEq)]
pub struct PatchConflict {
    pub universe: u16,
    pub channel: u16,
    pub fixtures: (RigFixtureId, RigFixtureId),
}

/// Result of [`build_rig_frames`].
#[derive(Debug, Clone, PartialEq)]
pub struct PackReport {
    pub frames: Vec<PackedUniverse>,
    pub conflicts: Vec<PatchConflict>,
    /// `(fixture, pixels dropped)` — only populated when a fixture's
    /// rollover would need a universe beyond Art-Net's 15-bit ceiling
    /// (32767). A `colors` entry shorter than `fixture.pixel_count()` is
    /// *not* reported here: those pixels are simply padded black (see
    /// module doc comment / task note "keep simple").
    pub truncated: Vec<(RigFixtureId, u16)>,
}

/// The Art-Net 15-bit universe ceiling. Universes above this are valid
/// `u16`s but not valid Art-Net addresses; `channel_layout` stops rolling
/// over here rather than producing addresses nothing can send to.
const MAX_UNIVERSE: u32 = 32_767;

/// The DMX chunks a fixture's pixels occupy: `(universe, start channel
/// (1-based), pixel count in this universe)`, in wire order. A pixel never
/// straddles a universe boundary — once a universe can't fit a whole
/// further pixel, the rest roll over to the next universe at channel 1
/// (`specs/004-phase-5-pixel-strip-transport-decision.md`, Decision 2).
///
/// Stops emitting further chunks once the next universe would exceed
/// [`MAX_UNIVERSE`]; any pixels left unassigned at that point are the ones
/// [`build_rig_frames`] reports in `PackReport::truncated`.
pub fn channel_layout(fixture: &RigFixture) -> Vec<(u16, u16, u16)> {
    let per_pixel = u32::from(fixture.patch.color_order.channels_per_pixel());
    let mut remaining = fixture.pixel_count();
    let mut universe = u32::from(fixture.patch.universe);
    let mut start_channel = fixture.patch.start_channel.max(1);
    let mut out = Vec::new();

    while remaining > 0 && universe <= MAX_UNIVERSE {
        if start_channel > 512 {
            // Not a valid start within this universe at all — roll over.
            universe += 1;
            start_channel = 1;
            continue;
        }
        let channels_left = 512 - u32::from(start_channel - 1);
        let pixels_fit = channels_left / per_pixel;
        if pixels_fit == 0 {
            // No whole pixel fits in what's left of this universe.
            universe += 1;
            start_channel = 1;
            continue;
        }
        let take = pixels_fit.min(remaining) as u16;
        out.push((universe as u16, start_channel, take));
        remaining -= u32::from(take);
        universe += 1;
        start_channel = 1;
    }

    out
}

/// Reorder `rgb`'s bytes per `order`, returning up to 4 bytes (unused
/// trailing slots are `0`). `Rgbw`'s 4th byte is a placeholder — see the
/// module doc comment.
/// 009-T1.6 — the 256-entry transfer table for `gamma`:
/// `lut[v] = round(255 · (v/255)^gamma)`. Exact at both ends for every gamma
/// (`0 → 0`, `255 → 255`) and monotonic, so blackout stays black and full
/// white stays full.
pub fn transfer_lut(gamma: f32) -> [u8; 256] {
    let mut lut = [0u8; 256];
    for (v, out) in lut.iter_mut().enumerate() {
        *out = (255.0 * (v as f32 / 255.0).powf(gamma))
            .round()
            .clamp(0.0, 255.0) as u8;
    }
    lut[0] = 0;
    lut[255] = 255;
    lut
}

/// Per-`build_rig_frames`-call memo of [`transfer_lut`]s, keyed by the
/// clamped gamma's bits. A show has a handful of distinct gammas at most,
/// so a linear `Vec` beats a map; identity (`1.0`) never builds a table.
#[derive(Default)]
struct LutCache {
    luts: Vec<(u32, [u8; 256])>,
    /// 009-T5.3 — quarter-step tables for dithered fixtures.
    quarter_luts: Vec<(u32, [u16; 256])>,
    builds: usize,
}

/// 009-T5.3 — the transfer curve in quarter steps:
/// `lut[v] = round(4 · 255 · (v/255)^gamma)`, `0..=1020`. Exact at both ends
/// (`0 → 0`, `255 → 1020`), monotonic. `(lut[v] + d) >> 2` over the four
/// offsets `d ∈ 0..4` averages to exactly `lut[v] / 4`.
pub fn transfer_lut_quarter(gamma: f32) -> [u16; 256] {
    let mut lut = [0u16; 256];
    for (v, out) in lut.iter_mut().enumerate() {
        *out = (1020.0 * (v as f32 / 255.0).powf(gamma))
            .round()
            .clamp(0.0, 1020.0) as u16;
    }
    lut[0] = 0;
    lut[255] = 1020;
    lut
}

/// 009-T5.3 — the ordered 2-bit dither offset for pixel `pixel_index` on
/// pack `seq`: a 1D Bayer sequence (`0, 2, 1, 3`) advanced by one step per
/// frame and per pixel, so every pixel visits all four offsets in any four
/// consecutive frames and neighbours are out of phase (no strip-wide
/// shimmer).
#[inline]
pub fn dither_offset(seq: u64, pixel_index: usize) -> u16 {
    const BAYER: [u16; 4] = [0, 2, 1, 3];
    BAYER[((seq as usize).wrapping_add(pixel_index)) & 3]
}

impl LutCache {
    /// `offset` is [`dither_offset`]'s value; ignored unless
    /// `transfer.dither` is on.
    fn apply(&mut self, rgb: Rgb, transfer: &crate::rig::schema::Transfer, offset: u16) -> Rgb {
        let gamma = transfer.gamma_clamped();
        if gamma == 1.0 {
            return rgb;
        }
        if transfer.dither {
            return self.apply_dithered(rgb, gamma, offset);
        }
        let key = gamma.to_bits();
        let idx = match self.luts.iter().position(|(k, _)| *k == key) {
            Some(i) => i,
            None => {
                self.luts.push((key, transfer_lut(gamma)));
                self.builds += 1;
                self.luts.len() - 1
            }
        };
        let lut = &self.luts[idx].1;
        Rgb(
            lut[usize::from(rgb.0)],
            lut[usize::from(rgb.1)],
            lut[usize::from(rgb.2)],
        )
    }

    fn apply_dithered(&mut self, rgb: Rgb, gamma: f32, offset: u16) -> Rgb {
        let key = gamma.to_bits();
        let idx = match self.quarter_luts.iter().position(|(k, _)| *k == key) {
            Some(i) => i,
            None => {
                self.quarter_luts.push((key, transfer_lut_quarter(gamma)));
                self.builds += 1;
                self.quarter_luts.len() - 1
            }
        };
        let lut = &self.quarter_luts[idx].1;
        let d = offset & 3;
        // `q ≤ 1020` so `(q + 3) >> 2 ≤ 255`; `q = 0` stays `0` for every
        // offset (never lifts black).
        let px = |v: u8| ((lut[usize::from(v)] + d) >> 2) as u8;
        Rgb(px(rgb.0), px(rgb.1), px(rgb.2))
    }
}

fn color_bytes(rgb: Rgb, order: ColorOrder) -> [u8; 4] {
    let Rgb(r, g, b) = rgb;
    match order {
        ColorOrder::Rgb => [r, g, b, 0],
        ColorOrder::Grb => [g, r, b, 0],
        ColorOrder::Brg => [b, r, g, 0],
        ColorOrder::Rgbw => {
            let w = r.min(g).min(b);
            [r, g, b, w]
        }
    }
}

/// Visit every DMX channel every enabled fixture in `rig` is patched to, in
/// `rig.fixtures` order (the order that decides last-writer-wins), then
/// pixel order, then colour-channel-within-pixel order (`k`).
///
/// `f(fixture_id, universe, channel /* 1-based */, pixel_index /* 0-based,
/// within this fixture */, k /* 0-based byte-within-pixel */)`.
fn for_each_channel(rig: &Rig, mut f: impl FnMut(RigFixtureId, u16, u16, usize, u16)) {
    for fixture in rig.fixtures.iter().filter(|fx| fx.enabled) {
        let per_pixel = u16::from(fixture.patch.color_order.channels_per_pixel());
        let mut pixel_cursor: usize = 0;
        for (universe, start_channel, count) in channel_layout(fixture) {
            for offset in 0..count {
                let pixel_index = pixel_cursor + usize::from(offset);
                let base_ch = start_channel + offset * per_pixel;
                for k in 0..per_pixel {
                    f(fixture.id, universe, base_ch + k, pixel_index, k);
                }
            }
            pixel_cursor += usize::from(count);
        }
    }
}

/// Overlapping-patch conflicts across `rig`, without needing any colour
/// data — the same detection [`build_rig_frames`] does internally, exposed
/// standalone for the patch-table UI (spec §4's Universe inspector
/// section). Disabled fixtures are skipped (they neither transmit nor
/// conflict).
pub fn conflicts(rig: &Rig) -> Vec<PatchConflict> {
    let mut owner: HashMap<(u16, u16), RigFixtureId> = HashMap::new();
    let mut out = Vec::new();
    for_each_channel(rig, |fixture_id, universe, channel, _pixel_index, _k| {
        if let Some(&prev) = owner.get(&(universe, channel)) {
            if prev != fixture_id {
                out.push(PatchConflict {
                    universe,
                    channel,
                    fixtures: (prev, fixture_id),
                });
            }
        }
        owner.insert((universe, channel), fixture_id);
    });
    out
}

/// Total distinct DMX channels currently patched per universe, across all
/// enabled fixtures (overlapping channels counted once) — for the Universe
/// inspector's patch table (spec §4).
pub fn universe_usage(rig: &Rig) -> BTreeMap<u16, u16> {
    let mut used: HashMap<(u16, u16), ()> = HashMap::new();
    for_each_channel(rig, |_fixture_id, universe, channel, _pixel_index, _k| {
        used.insert((universe, channel), ());
    });
    let mut counts: BTreeMap<u16, u16> = BTreeMap::new();
    for (universe, _channel) in used.keys() {
        *counts.entry(*universe).or_insert(0) += 1;
    }
    counts
}

/// Pack every enabled fixture's colours into DMX universe frames.
///
/// `colors` gives each fixture's pixel colours by [`RigFixtureId`]; a
/// fixture missing from `colors`, or whose `Vec<Rgb>` is shorter than its
/// `pixel_count()`, is padded black for the missing pixels (never
/// truncated or reported — see `PackReport::truncated`'s doc comment).
/// Disabled fixtures are skipped entirely: no frame contribution, no
/// conflicts. Universes reached only via rollover (not present in
/// `rig.universes`) still get a frame here — the caller/UI is responsible
/// for warning that such a universe has no configured Art-Net destination;
/// packing itself never fails.
pub fn build_rig_frames(rig: &Rig, colors: &[(RigFixtureId, Vec<Rgb>)]) -> PackReport {
    build_rig_frames_at(rig, colors, 0)
}

/// [`build_rig_frames`] for pack number `seq` — the frame counter the
/// temporal dither (009-T5.3, `Transfer.dither`) steps with. Identical to
/// `build_rig_frames` for every fixture without dither.
pub fn build_rig_frames_at(rig: &Rig, colors: &[(RigFixtureId, Vec<Rgb>)], seq: u64) -> PackReport {
    let mut universes: BTreeMap<u16, [u8; 512]> = BTreeMap::new();
    let mut owner: HashMap<(u16, u16), RigFixtureId> = HashMap::new();
    let mut conflicts = Vec::new();
    let mut luts = LutCache::default();

    for_each_channel(rig, |fixture_id, universe, channel, pixel_index, k| {
        if let Some(&prev) = owner.get(&(universe, channel)) {
            if prev != fixture_id {
                conflicts.push(PatchConflict {
                    universe,
                    channel,
                    fixtures: (prev, fixture_id),
                });
            }
        }
        owner.insert((universe, channel), fixture_id);

        // Fixture list is small (Rig::fixtures, spec-bounded to a live
        // show's fixture count) — a linear find per channel is simple and
        // fast enough; this is a pure/offline path, not the T2.4 hot loop.
        let Some(fixture) = rig.fixtures.iter().find(|fx| fx.id == fixture_id) else {
            return;
        };
        let rgb = colors
            .iter()
            .find(|(id, _)| *id == fixture_id)
            .and_then(|(_, pixels)| pixels.get(pixel_index))
            .copied()
            .unwrap_or_default();
        // Transfer first (display → LED drive), then byte order — both are
        // pack-time concerns, never baked into content (src/rig/CLAUDE.md).
        let rgb = luts.apply(
            rgb,
            &fixture.patch.transfer,
            dither_offset(seq, pixel_index),
        );
        let bytes = color_bytes(rgb, fixture.patch.color_order);
        let buf = universes.entry(universe).or_insert([0u8; 512]);
        buf[usize::from(channel - 1)] = bytes[usize::from(k)];
    });

    let mut truncated = Vec::new();
    for fixture in rig.fixtures.iter().filter(|fx| fx.enabled) {
        let total = fixture.pixel_count();
        let written: u32 = channel_layout(fixture)
            .iter()
            .map(|&(_, _, count)| u32::from(count))
            .sum();
        if written < total {
            let dropped = (total - written).min(u32::from(u16::MAX)) as u16;
            truncated.push((fixture.id, dropped));
        }
    }

    let frames = universes
        .into_iter()
        .map(|(universe, data)| PackedUniverse { universe, data })
        .collect();

    PackReport {
        frames,
        conflicts,
        truncated,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::rig::schema::{FixtureContent, Patch};

    fn strip_fixture(id: u64, count: u16, reverse: bool, placement: Placement) -> RigFixture {
        RigFixture {
            id: RigFixtureId(id),
            name: String::new(),
            kind: FixtureKind::Strip { count, reverse },
            patch: Patch::default(),
            placement,
            content: FixtureContent::default(),
            enabled: true,
        }
    }

    fn strip_fixture_with_patch(id: u64, count: u16, patch: Patch) -> RigFixture {
        RigFixture {
            patch,
            ..strip_fixture(id, count, false, Placement::default())
        }
    }

    fn panel_fixture(
        id: u64,
        cols: u16,
        rows: u16,
        wiring: Wiring,
        origin: PanelOrigin,
        placement: Placement,
    ) -> RigFixture {
        RigFixture {
            id: RigFixtureId(id),
            name: String::new(),
            kind: FixtureKind::Panel {
                cols,
                rows,
                wiring,
                origin,
            },
            patch: Patch::default(),
            placement,
            content: FixtureContent::default(),
            enabled: true,
        }
    }

    // -- Geometry: strip -----------------------------------------------

    #[test]
    fn strip_positions_evenly_spaced() {
        let placement = Placement {
            pos: [0.5, 0.5],
            size: [0.6, 0.02],
            rotation_deg: 0.0,
        };
        let fixture = strip_fixture(1, 3, false, placement);
        let xs: Vec<f32> = pixel_positions(&fixture).iter().map(|p| p.xy[0]).collect();
        assert!((xs[0] - 0.2).abs() < 1e-5, "xs={xs:?}");
        assert!((xs[1] - 0.5).abs() < 1e-5, "xs={xs:?}");
        assert!((xs[2] - 0.8).abs() < 1e-5, "xs={xs:?}");
        // y unchanged (unrotated horizontal strip).
        for p in pixel_positions(&fixture) {
            assert!((p.xy[1] - 0.5).abs() < 1e-5);
        }
    }

    #[test]
    fn strip_reverse_flips_order() {
        let placement = Placement {
            pos: [0.5, 0.5],
            size: [0.6, 0.02],
            rotation_deg: 0.0,
        };
        let fixture = strip_fixture(1, 3, true, placement);
        let xs: Vec<f32> = pixel_positions(&fixture).iter().map(|p| p.xy[0]).collect();
        assert!((xs[0] - 0.8).abs() < 1e-5, "xs={xs:?}");
        assert!((xs[1] - 0.5).abs() < 1e-5, "xs={xs:?}");
        assert!((xs[2] - 0.2).abs() < 1e-5, "xs={xs:?}");
    }

    #[test]
    fn strip_90_degree_rotation_swaps_axis_of_variation() {
        let placement = Placement {
            pos: [0.5, 0.5],
            size: [0.6, 0.02],
            rotation_deg: 90.0,
        };
        let fixture = strip_fixture(1, 3, false, placement);
        let positions = pixel_positions(&fixture);
        // x constant across all pixels.
        assert!((positions[0].xy[0] - positions[1].xy[0]).abs() < 1e-5);
        assert!((positions[1].xy[0] - positions[2].xy[0]).abs() < 1e-5);
        // y varies monotonically.
        assert!(positions[0].xy[1] < positions[1].xy[1]);
        assert!(positions[1].xy[1] < positions[2].xy[1]);
    }

    // -- Geometry: panel wiring index math -------------------------------

    #[test]
    fn serpentine_top_left_16x16_row1_starts_at_col15() {
        let kind = FixtureKind::Panel {
            cols: 16,
            rows: 16,
            wiring: Wiring::Serpentine,
            origin: PanelOrigin::TopLeft,
        };
        assert_eq!(panel_cell_for_index(&kind, 16), (15, 1));
    }

    #[test]
    fn panel_index_and_cell_are_inverses_all_origins_and_wirings() {
        let cols = 4u16;
        let rows = 3u16;
        for origin in [
            PanelOrigin::TopLeft,
            PanelOrigin::TopRight,
            PanelOrigin::BottomLeft,
            PanelOrigin::BottomRight,
        ] {
            for wiring in [Wiring::Serpentine, Wiring::Progressive] {
                let kind = FixtureKind::Panel {
                    cols,
                    rows,
                    wiring,
                    origin,
                };
                for index in 0..usize::from(cols) * usize::from(rows) {
                    let (col, row) = panel_cell_for_index(&kind, index);
                    assert_eq!(
                        panel_index_for_cell(&kind, col, row),
                        index,
                        "origin={origin:?} wiring={wiring:?} index={index} -> ({col},{row})"
                    );
                }
            }
        }
    }

    #[test]
    fn bottom_left_origin_places_relative_row_zero_at_the_bottom() {
        let placement = Placement {
            pos: [0.5, 0.5],
            size: [0.4, 0.3],
            rotation_deg: 0.0,
        };
        let fixture = panel_fixture(
            1,
            4,
            3,
            Wiring::Progressive,
            PanelOrigin::BottomLeft,
            placement,
        );
        let positions = pixel_positions(&fixture);
        // Progressive, relative row 0 = indices 0..cols; relative row 2
        // (last) = indices 2*cols..3*cols.
        let y_relative_row0 = positions[0].xy[1];
        let y_relative_row_last = positions[2 * 4].xy[1];
        assert!(
            y_relative_row0 > y_relative_row_last,
            "BottomLeft origin: relative row 0 ({y_relative_row0}) should be physically \
             below (larger y, y is down) relative row 2 ({y_relative_row_last})"
        );
    }

    // -- Geometry: inward_direction --------------------------------------

    #[test]
    fn inward_direction_bottom_strip_points_up() {
        let placement = Placement {
            pos: [0.5, 0.9],
            size: [0.6, 0.02],
            rotation_deg: 0.0,
        };
        let fixture = strip_fixture(1, 10, false, placement);
        let dir = inward_direction(&fixture, [0.5, 0.5]);
        assert!((dir[0] - 0.0).abs() < 1e-5, "dir={dir:?}");
        assert!((dir[1] - -1.0).abs() < 1e-5, "dir={dir:?}");
    }

    #[test]
    fn inward_direction_left_strip_rot90_points_right() {
        let placement = Placement {
            pos: [0.1, 0.5],
            size: [0.6, 0.02],
            rotation_deg: 90.0,
        };
        let fixture = strip_fixture(1, 10, false, placement);
        let dir = inward_direction(&fixture, [0.5, 0.5]);
        assert!((dir[0] - 1.0).abs() < 1e-5, "dir={dir:?}");
        assert!((dir[1] - 0.0).abs() < 1e-5, "dir={dir:?}");
    }

    #[test]
    fn inward_direction_180_rotation_stays_inward() {
        let placement = Placement {
            pos: [0.5, 0.9],
            size: [0.6, 0.02],
            rotation_deg: 180.0,
        };
        let fixture = strip_fixture(1, 10, false, placement);
        let dir = inward_direction(&fixture, [0.5, 0.5]);
        assert!((dir[0] - 0.0).abs() < 1e-5, "dir={dir:?}");
        assert!(
            (dir[1] - -1.0).abs() < 1e-5,
            "dir={dir:?}, should still point up (inward)"
        );
    }

    #[test]
    fn inward_direction_panel_toward_centre_normalised() {
        let placement = Placement {
            pos: [0.9, 0.5],
            size: [0.4, 0.3],
            rotation_deg: 0.0,
        };
        let fixture = panel_fixture(
            1,
            4,
            3,
            Wiring::default(),
            PanelOrigin::default(),
            placement,
        );
        let dir = inward_direction(&fixture, [0.5, 0.5]);
        assert!((dir[0] - -1.0).abs() < 1e-5, "dir={dir:?}");
        assert!((dir[1] - 0.0).abs() < 1e-5, "dir={dir:?}");
        let len = (dir[0] * dir[0] + dir[1] * dir[1]).sqrt();
        assert!((len - 1.0).abs() < 1e-5, "not unit length: {len}");
    }

    #[test]
    fn inward_direction_centred_panel_is_zero() {
        let placement = Placement {
            pos: [0.5, 0.5],
            size: [0.4, 0.3],
            rotation_deg: 0.0,
        };
        let fixture = panel_fixture(
            1,
            4,
            3,
            Wiring::default(),
            PanelOrigin::default(),
            placement,
        );
        let dir = inward_direction(&fixture, [0.5, 0.5]);
        assert_eq!(dir, [0.0, 0.0]);
    }

    #[test]
    fn inward_direction_group_is_zero() {
        let fixture = RigFixture {
            id: RigFixtureId(1),
            name: String::new(),
            kind: FixtureKind::Group { group_id: 1 },
            patch: Patch::default(),
            placement: Placement {
                pos: [0.1, 0.1],
                ..Placement::default()
            },
            content: FixtureContent::default(),
            enabled: true,
        };
        let dir = inward_direction(&fixture, [0.5, 0.5]);
        assert_eq!(dir, [0.0, 0.0]);
    }

    // -- Geometry: rows (010-T0.3) -------------------------------------

    fn rows_fixture(rows: Vec<RowSpan>, placement: Placement) -> RigFixture {
        RigFixture {
            id: RigFixtureId(1),
            name: String::new(),
            kind: FixtureKind::Rows { rows },
            patch: Patch::default(),
            placement,
            content: FixtureContent::default(),
            enabled: true,
        }
    }

    fn span(len: u16) -> RowSpan {
        RowSpan {
            len,
            reverse: false,
            x: 0.0,
            y: None,
        }
    }

    /// A unit-square placement at the origin keeps every expectation in
    /// plain local coordinates (`pos` is added, `size` multiplies).
    fn unit_placement() -> Placement {
        Placement {
            pos: [0.0, 0.0],
            size: [1.0, 1.0],
            rotation_deg: 0.0,
        }
    }

    /// The booth: 272 px in three rows sharing one pitch, so the long row
    /// spans the full placement width and the 34-px row is narrower by
    /// exactly `33/149`.
    #[test]
    fn rows_booth_layout_shares_one_pitch() {
        let fixture = rows_fixture(
            match FixtureKind::booth_rows() {
                FixtureKind::Rows { rows } => rows,
                _ => unreachable!(),
            },
            unit_placement(),
        );
        let pos = pixel_positions(&fixture);
        assert_eq!(pos.len(), 272);

        // Row 0 (150 px, y = 0.0) spans the full width, centred.
        assert!((pos[0].xy[0] - -0.5).abs() < 1e-5);
        assert!((pos[149].xy[0] - 0.5).abs() < 1e-5);
        assert!(pos[0].xy[1].abs() < 1e-6 && pos[149].xy[1].abs() < 1e-6);

        // Row 2 (34 px, y = −0.5) is centred and narrower by 33/149.
        let width_2 = pos[271].xy[0] - pos[238].xy[0];
        assert!((width_2 - 33.0 / 149.0).abs() < 1e-5, "width_2 = {width_2}");
        assert!((pos[238].xy[0] + pos[271].xy[0]).abs() < 1e-6, "centred");
        assert!((pos[238].xy[1] - -0.5).abs() < 1e-6);

        // Row 1 (88 px) sits at +0.5, below the centre row (y down).
        assert!((pos[150].xy[1] - 0.5).abs() < 1e-6);
        let pitch = 1.0 / 149.0;
        assert!(((pos[151].xy[0] - pos[150].xy[0]) - pitch).abs() < 1e-6);
    }

    #[test]
    fn rows_reverse_mirrors_the_row_about_its_centre() {
        let fwd = rows_fixture(vec![span(5)], unit_placement());
        let rev = rows_fixture(
            vec![RowSpan {
                reverse: true,
                ..span(5)
            }],
            unit_placement(),
        );
        let (a, b) = (pixel_positions(&fwd), pixel_positions(&rev));
        for i in 0..5 {
            assert!(
                (a[i].xy[0] - b[4 - i].xy[0]).abs() < 1e-6,
                "wired index {i} mirrors"
            );
        }
        assert!(
            (b[0].xy[0] - 0.5).abs() < 1e-6,
            "first wired pixel is right"
        );
    }

    #[test]
    fn rows_x_shifts_the_row_centre() {
        let fixture = rows_fixture(
            vec![span(3), RowSpan { x: 0.25, ..span(3) }],
            unit_placement(),
        );
        let pos = pixel_positions(&fixture);
        for i in 0..3 {
            assert!(
                (pos[3 + i].xy[0] - (pos[i].xy[0] + 0.25)).abs() < 1e-6,
                "row 1 is shifted by x · width"
            );
        }
    }

    /// All `None` spreads by index (first row at the top, y down); any
    /// `Some` switches the fixture to authored placement and a remaining
    /// `None` row sits at `0.0`.
    #[test]
    fn rows_y_none_spreads_and_some_authors() {
        let auto = rows_fixture(vec![span(1), span(1), span(1), span(1)], unit_placement());
        let ys: Vec<f32> = pixel_positions(&auto).iter().map(|p| p.xy[1]).collect();
        assert_eq!(ys, vec![-0.375, -0.125, 0.125, 0.375]);

        let authored = rows_fixture(
            vec![
                span(1),
                RowSpan {
                    y: Some(-0.4),
                    ..span(1)
                },
            ],
            unit_placement(),
        );
        let ys: Vec<f32> = pixel_positions(&authored).iter().map(|p| p.xy[1]).collect();
        assert_eq!(ys, vec![0.0, -0.4], "the un-authored row sits at 0.0");
    }

    #[test]
    fn rows_rotation_matches_rotate_cw() {
        let placement = Placement {
            pos: [0.3, 0.7],
            size: [0.8, 0.4],
            rotation_deg: 37.0,
        };
        let rows = vec![
            span(4),
            RowSpan {
                y: Some(0.5),
                ..span(2)
            },
        ];
        let fixture = rows_fixture(rows.clone(), placement.clone());
        let pos = pixel_positions(&fixture);
        // Row 1's first pixel: local x = −pitch/2, local y = 0.5 · height.
        let pitch = placement.size[0] / 3.0;
        let (dx, dy) = rotate_cw(-pitch / 2.0, 0.5 * placement.size[1], 37.0);
        assert!((pos[4].xy[0] - (placement.pos[0] + dx)).abs() < 1e-6);
        assert!((pos[4].xy[1] - (placement.pos[1] + dy)).abs() < 1e-6);
    }

    #[test]
    fn rows_single_pixel_row_sits_at_its_centre() {
        let fixture = rows_fixture(vec![RowSpan { x: 0.1, ..span(1) }], unit_placement());
        let pos = pixel_positions(&fixture);
        assert_eq!(pos.len(), 1);
        assert!((pos[0].xy[0] - 0.1).abs() < 1e-6);
        assert!(pos[0].xy[1].abs() < 1e-6);

        // Zero-length rows contribute nothing and never divide by zero.
        let empty = rows_fixture(vec![span(0), span(0)], unit_placement());
        assert!(pixel_positions(&empty).is_empty());
        assert!(pixel_positions(&rows_fixture(Vec::new(), unit_placement())).is_empty());
    }

    #[test]
    fn rows_cell_for_index_honours_reverse_and_row_starts() {
        let rows = vec![
            span(3),
            RowSpan {
                reverse: true,
                ..span(2)
            },
        ];
        assert_eq!(rows_cell_for_index(&rows, 0), Some((0, 0)));
        assert_eq!(rows_cell_for_index(&rows, 2), Some((0, 2)));
        // Row 1 is wired right-to-left, so its first wired pixel is the
        // row's spatial *last*.
        assert_eq!(rows_cell_for_index(&rows, 3), Some((1, 1)));
        assert_eq!(rows_cell_for_index(&rows, 4), Some((1, 0)));
        assert_eq!(rows_cell_for_index(&rows, 5), None);
        assert_eq!(rows_cell_for_index(&[], 0), None);
        // Zero-length rows are skipped rather than claiming an index.
        assert_eq!(rows_cell_for_index(&[span(0), span(2)], 0), Some((1, 0)));
    }

    #[test]
    fn rows_inward_direction_points_at_the_stage_centre() {
        let fixture = rows_fixture(
            vec![span(4)],
            Placement {
                pos: [0.5, 0.9],
                ..unit_placement()
            },
        );
        let dir = inward_direction(&fixture, [0.5, 0.5]);
        assert!((dir[0]).abs() < 1e-6);
        assert!((dir[1] - -1.0).abs() < 1e-6, "up, like a panel would");
    }

    /// The `RowView::reversed` flag the runtime caches comes from
    /// [`panel_row_reversed`], and must agree with where
    /// [`panel_positions`] actually puts the pixels.
    #[test]
    fn panel_row_reversed_matches_the_drawn_positions() {
        for wiring in [Wiring::Serpentine, Wiring::Progressive] {
            for origin in [
                PanelOrigin::TopLeft,
                PanelOrigin::TopRight,
                PanelOrigin::BottomLeft,
                PanelOrigin::BottomRight,
            ] {
                let fixture = panel_fixture(1, 4, 3, wiring, origin, unit_placement());
                let pos = pixel_positions(&fixture);
                for row in 0..3u16 {
                    let base = usize::from(row) * 4;
                    let drawn_reversed = pos[base + 3].xy[0] < pos[base].xy[0];
                    assert_eq!(
                        panel_row_reversed(&fixture.kind, row),
                        drawn_reversed,
                        "{wiring:?} {origin:?} row {row}"
                    );
                }
            }
        }
        // A one-column panel has no direction to reverse.
        let one = panel_fixture(
            1,
            1,
            3,
            Wiring::Serpentine,
            PanelOrigin::TopLeft,
            unit_placement(),
        );
        assert!(!panel_row_reversed(&one.kind, 1));
        assert!(!panel_row_reversed(
            &FixtureKind::Strip {
                count: 4,
                reverse: true
            },
            0
        ));
    }

    #[test]
    fn group_kind_has_no_pixel_positions() {
        let fixture = RigFixture {
            id: RigFixtureId(1),
            name: String::new(),
            kind: FixtureKind::Group { group_id: 1 },
            patch: Patch::default(),
            placement: Placement::default(),
            content: FixtureContent::default(),
            enabled: true,
        };
        assert!(pixel_positions(&fixture).is_empty());
    }

    // -- Packing: channel_layout / rollover ------------------------------

    #[test]
    fn channel_layout_rolls_over_at_170_px_rgb() {
        let fixture = strip_fixture_with_patch(
            1,
            200,
            Patch {
                universe: 1,
                start_channel: 1,
                color_order: ColorOrder::Rgb,
                transfer: crate::rig::schema::Transfer::LEGACY,
            },
        );
        assert_eq!(channel_layout(&fixture), vec![(1, 1, 170), (2, 1, 30)]);
    }

    #[test]
    fn channel_layout_rolls_over_mid_universe() {
        let fixture = strip_fixture_with_patch(
            1,
            60,
            Patch {
                universe: 1,
                start_channel: 400,
                color_order: ColorOrder::Rgb,
                transfer: crate::rig::schema::Transfer::LEGACY,
            },
        );
        assert_eq!(channel_layout(&fixture), vec![(1, 400, 37), (2, 1, 23)]);
    }

    #[test]
    fn channel_layout_rgbw_128_px_per_universe() {
        let fixture = strip_fixture_with_patch(
            1,
            200,
            Patch {
                universe: 1,
                start_channel: 1,
                color_order: ColorOrder::Rgbw,
                transfer: crate::rig::schema::Transfer::LEGACY,
            },
        );
        assert_eq!(channel_layout(&fixture), vec![(1, 1, 128), (2, 1, 72)]);
    }

    #[test]
    fn channel_layout_truncates_beyond_universe_32767() {
        let fixture = strip_fixture_with_patch(
            1,
            400,
            Patch {
                universe: 32_767,
                start_channel: 1,
                color_order: ColorOrder::Rgb,
                transfer: crate::rig::schema::Transfer::LEGACY,
            },
        );
        // Universe 32767 holds 170 px; the remaining 230 would need
        // universe 32768, past the Art-Net ceiling, so they're dropped.
        assert_eq!(channel_layout(&fixture), vec![(32_767, 1, 170)]);
    }

    // -- Packing: colour order --------------------------------------------

    #[test]
    fn grb_order_swaps_bytes() {
        let fixture = strip_fixture_with_patch(
            1,
            1,
            Patch {
                universe: 1,
                start_channel: 1,
                color_order: ColorOrder::Grb,
                transfer: crate::rig::schema::Transfer::LEGACY,
            },
        );
        let rig = Rig {
            universes: vec![],
            fixtures: vec![fixture],
        };
        let colors = vec![(RigFixtureId(1), vec![Rgb(255, 0, 0)])];
        let report = build_rig_frames(&rig, &colors);
        let frame = report.frames.iter().find(|f| f.universe == 1).unwrap();
        assert_eq!(&frame.data[0..3], &[0, 255, 0]);
    }

    // -- Packing: conflicts + last-writer-wins ----------------------------

    #[test]
    fn overlapping_strips_yield_one_conflict_per_channel_last_writer_wins() {
        let a = strip_fixture_with_patch(
            1,
            2,
            Patch {
                universe: 1,
                start_channel: 1,
                color_order: ColorOrder::Rgb,
                transfer: crate::rig::schema::Transfer::LEGACY,
            },
        ); // channels 1-6
        let b = strip_fixture_with_patch(
            2,
            2,
            Patch {
                universe: 1,
                start_channel: 4,
                color_order: ColorOrder::Rgb,
                transfer: crate::rig::schema::Transfer::LEGACY,
            },
        ); // channels 4-9, overlapping 4,5,6
        let rig = Rig {
            universes: vec![],
            fixtures: vec![a, b],
        };

        let confs = conflicts(&rig);
        assert_eq!(confs.len(), 3, "confs={confs:?}");
        for c in &confs {
            assert_eq!(c.fixtures, (RigFixtureId(1), RigFixtureId(2)));
            assert!(matches!(c.channel, 4..=6), "confs={confs:?}");
        }

        // Last writer (fixture 2) wins on the overlap.
        let colors = vec![
            (RigFixtureId(1), vec![Rgb(10, 10, 10); 2]),
            (RigFixtureId(2), vec![Rgb(200, 201, 202); 2]),
        ];
        let report = build_rig_frames(&rig, &colors);
        assert_eq!(report.conflicts.len(), 3);
        let frame = report.frames.iter().find(|f| f.universe == 1).unwrap();
        // Channel 4 (0-based index 3) is fixture 2's first pixel, red byte.
        assert_eq!(frame.data[3], 200);
        assert_eq!(frame.data[4], 201);
        assert_eq!(frame.data[5], 202);
        // Channel 1-3 (fixture 1's first pixel, untouched by the overlap).
        assert_eq!(frame.data[0], 10);
    }

    #[test]
    fn disabled_fixture_produces_no_frame_contribution_or_conflict() {
        let mut a = strip_fixture_with_patch(
            1,
            2,
            Patch {
                universe: 1,
                start_channel: 1,
                color_order: ColorOrder::Rgb,
                transfer: crate::rig::schema::Transfer::LEGACY,
            },
        );
        a.enabled = false;
        let b = strip_fixture_with_patch(
            2,
            2,
            Patch {
                universe: 1,
                start_channel: 1,
                color_order: ColorOrder::Rgb,
                transfer: crate::rig::schema::Transfer::LEGACY,
            },
        );
        let rig = Rig {
            universes: vec![],
            fixtures: vec![a, b],
        };

        assert!(conflicts(&rig).is_empty());

        let colors = vec![(RigFixtureId(2), vec![Rgb(5, 6, 7); 2])];
        let report = build_rig_frames(&rig, &colors);
        assert!(report.conflicts.is_empty());
        assert_eq!(report.frames.len(), 1);
        assert_eq!(report.frames[0].data[0], 5);
    }

    #[test]
    fn fully_disabled_rig_produces_no_frames() {
        let mut fixture = strip_fixture_with_patch(1, 2, Patch::default());
        fixture.enabled = false;
        let rig = Rig {
            universes: vec![],
            fixtures: vec![fixture],
        };
        let report = build_rig_frames(&rig, &[]);
        assert!(report.frames.is_empty());
        assert!(report.truncated.is_empty());
    }

    // -- Packing: truncated -------------------------------------------------

    #[test]
    fn truncated_records_universe_32767_overflow() {
        let fixture = strip_fixture_with_patch(
            1,
            400,
            Patch {
                universe: 32_767,
                start_channel: 1,
                color_order: ColorOrder::Rgb,
                transfer: crate::rig::schema::Transfer::LEGACY,
            },
        );
        let rig = Rig {
            universes: vec![],
            fixtures: vec![fixture],
        };
        let report = build_rig_frames(&rig, &[]);
        assert_eq!(report.truncated, vec![(RigFixtureId(1), 400 - 170)]);
    }

    #[test]
    fn short_colors_pad_black_without_truncation_report() {
        let fixture = strip_fixture_with_patch(
            1,
            3,
            Patch {
                universe: 1,
                start_channel: 1,
                color_order: ColorOrder::Rgb,
                transfer: crate::rig::schema::Transfer::LEGACY,
            },
        );
        let rig = Rig {
            universes: vec![],
            fixtures: vec![fixture],
        };
        // Only one colour given for a 3-pixel strip.
        let colors = vec![(RigFixtureId(1), vec![Rgb(9, 9, 9)])];
        let report = build_rig_frames(&rig, &colors);
        assert!(report.truncated.is_empty());
        let frame = &report.frames[0];
        assert_eq!(&frame.data[0..3], &[9, 9, 9]);
        // Missing pixels padded black.
        assert_eq!(&frame.data[3..9], &[0, 0, 0, 0, 0, 0]);
    }

    // -- Packing: universe_usage ---------------------------------------------

    #[test]
    fn universe_usage_totals_channels_per_universe() {
        let a = strip_fixture_with_patch(
            1,
            2,
            Patch {
                universe: 1,
                start_channel: 1,
                color_order: ColorOrder::Rgb,
                transfer: crate::rig::schema::Transfer::LEGACY,
            },
        ); // 6 channels on universe 1
        let b = strip_fixture_with_patch(
            2,
            1,
            Patch {
                universe: 2,
                start_channel: 10,
                color_order: ColorOrder::Rgbw,
                transfer: crate::rig::schema::Transfer::LEGACY,
            },
        ); // 4 channels on universe 2
        let rig = Rig {
            universes: vec![],
            fixtures: vec![a, b],
        };
        let usage = universe_usage(&rig);
        assert_eq!(usage.get(&1), Some(&6));
        assert_eq!(usage.get(&2), Some(&4));
    }

    // ── 009-T1.6 — transfer LUT ──────────────────────────────────────────

    #[test]
    fn transfer_lut_identity_ends_and_midpoint() {
        let id = transfer_lut(1.0);
        assert!(id.iter().enumerate().all(|(i, &v)| v as usize == i));
        let led = transfer_lut(2.2);
        assert_eq!(led[0], 0);
        assert_eq!(led[255], 255);
        assert_eq!(led[128], 56);
        assert!(led.windows(2).all(|w| w[0] <= w[1]), "monotonic");
        let steep = transfer_lut(3.0);
        assert_eq!((steep[0], steep[255]), (0, 255));
    }

    #[test]
    fn lut_cache_builds_once_per_distinct_gamma() {
        use crate::rig::schema::Transfer;
        let mut c = LutCache::default();
        for _ in 0..100 {
            c.apply(Rgb(128, 64, 32), &Transfer::LED, 0);
            c.apply(
                Rgb(1, 2, 3),
                &Transfer {
                    gamma: 2.4,
                    dither: false,
                },
                0,
            );
            c.apply(Rgb(9, 9, 9), &Transfer::LEGACY, 0);
        }
        assert_eq!(c.builds, 2, "identity never builds; each other gamma once");
        assert_eq!(
            c.apply(Rgb(128, 128, 128), &Transfer::LEGACY, 0),
            Rgb(128, 128, 128)
        );
        assert_eq!(
            c.apply(Rgb(128, 0, 255), &Transfer::LED, 0),
            Rgb(56, 0, 255)
        );
    }

    #[test]
    fn build_rig_frames_applies_transfer_before_colour_order() {
        use crate::rig::schema::Transfer;
        let mut fx = strip_fixture(1, 1, false, Placement::default());
        fx.patch = Patch {
            universe: 0,
            start_channel: 1,
            color_order: ColorOrder::Grb,
            transfer: Transfer::LED,
        };
        let rig = Rig {
            universes: vec![],
            fixtures: vec![fx],
        };
        let report = build_rig_frames(&rig, &[(RigFixtureId(1), vec![Rgb(128, 255, 0)])]);
        // Rgb(128,255,0) → transfer (56,255,0) → GRB bytes [255,56,0].
        assert_eq!(&report.frames[0].data[0..3], &[255, 56, 0]);
        // Black stays black at any gamma.
        let report = build_rig_frames(&rig, &[(RigFixtureId(1), vec![Rgb(0, 0, 0)])]);
        assert_eq!(&report.frames[0].data[0..3], &[0, 0, 0]);
    }

    // ── 009-T5.3 — temporal dither ───────────────────────────────────────

    fn dithered(gamma: f32) -> crate::rig::schema::Transfer {
        crate::rig::schema::Transfer {
            gamma,
            dither: true,
        }
    }

    #[test]
    fn dither_never_lifts_zero_and_never_exceeds_255() {
        let mut c = LutCache::default();
        for gamma in [1.2_f32, 2.2, 3.0] {
            for d in 0..4 {
                assert_eq!(c.apply(Rgb(0, 0, 0), &dithered(gamma), d), Rgb(0, 0, 0));
                assert_eq!(
                    c.apply(Rgb(255, 255, 255), &dithered(gamma), d),
                    Rgb(255, 255, 255)
                );
                for v in 0..=255u8 {
                    let out = c.apply(Rgb(v, 0, 0), &dithered(gamma), d).0;
                    // Within one step of the undithered curve, never below
                    // its floor.
                    let exact = 255.0 * (v as f32 / 255.0).powf(gamma);
                    assert!((out as f32 - exact).abs() <= 1.0, "g{gamma} v{v} d{d}");
                }
            }
        }
    }

    #[test]
    fn dither_four_frame_average_is_the_exact_curve() {
        // The low-end steps: at gamma 2.2 inputs 1..=40 round onto 0..=4
        // without dither; the four-frame mean follows the curve within
        // the quarter-step LUT's rounding.
        let mut c = LutCache::default();
        let mut plain_levels = std::collections::BTreeSet::new();
        let mut dithered_means = Vec::new();
        for v in 1..=40u8 {
            plain_levels.insert(
                c.apply(Rgb(v, 0, 0), &crate::rig::schema::Transfer::LED, 0)
                    .0,
            );
            let sum: u32 = (0..4u64)
                .map(|seq| {
                    let d = dither_offset(seq, 0);
                    u32::from(c.apply(Rgb(v, 0, 0), &dithered(2.2), d).0)
                })
                .sum();
            let mean = sum as f32 / 4.0;
            let exact = 255.0 * (v as f32 / 255.0).powf(2.2);
            assert!(
                (mean - exact).abs() <= 0.125 + 1e-4,
                "v{v}: {mean} vs {exact}"
            );
            dithered_means.push(mean);
        }
        let quarter_levels: std::collections::BTreeSet<u32> = dithered_means
            .iter()
            .map(|m| (m * 4.0).round() as u32)
            .collect();
        assert!(plain_levels.len() <= 6, "undithered low end is stepped");
        assert!(
            quarter_levels.len() >= 3 * plain_levels.len(),
            "dither resolves the steps: {} plain vs {} dithered levels",
            plain_levels.len(),
            quarter_levels.len()
        );
    }

    #[test]
    fn dither_offsets_cycle_all_four_per_pixel_and_neighbours_differ() {
        for px in 0..8usize {
            let mut seen: Vec<u16> = (0..4u64).map(|s| dither_offset(s, px)).collect();
            seen.sort_unstable();
            assert_eq!(seen, [0, 1, 2, 3]);
            assert_ne!(dither_offset(7, px), dither_offset(7, px + 1));
        }
    }

    #[test]
    fn dither_off_or_identity_is_byte_identical_to_the_plain_pack() {
        use crate::rig::schema::Transfer;
        let colors_for =
            |n: u16| -> Vec<Rgb> { (0..n).map(|i| Rgb(i as u8 * 7, 3, 250)).collect() };
        for transfer in [Transfer::LED, Transfer::LEGACY, dithered(1.0)] {
            let mut fx = strip_fixture(1, 30, false, Placement::default());
            fx.patch.transfer = transfer;
            let rig = Rig {
                universes: vec![],
                fixtures: vec![fx],
            };
            let colors = vec![(RigFixtureId(1), colors_for(30))];
            let base = build_rig_frames(&rig, &colors);
            for seq in 0..6 {
                let r = build_rig_frames_at(&rig, &colors, seq);
                assert_eq!(
                    r.frames[0].data, base.frames[0].data,
                    "{transfer:?} seq {seq}"
                );
            }
        }
        // …and with dither on at 2.2 the pack changes with `seq`.
        let mut fx = strip_fixture(1, 30, false, Placement::default());
        fx.patch.transfer = dithered(2.2);
        let rig = Rig {
            universes: vec![],
            fixtures: vec![fx],
        };
        let colors = vec![(RigFixtureId(1), colors_for(30))];
        let a = build_rig_frames_at(&rig, &colors, 0);
        let b = build_rig_frames_at(&rig, &colors, 1);
        assert_ne!(a.frames[0].data, b.frames[0].data);
    }

    #[test]
    fn transfer_dither_serde_is_identity_when_off() {
        use crate::rig::schema::Transfer;
        let off = serde_json::to_string(&Transfer::LED).unwrap();
        assert!(!off.contains("dither"), "{off}");
        let on = serde_json::to_string(&dithered(2.2)).unwrap();
        assert!(on.contains("\"dither\":true"), "{on}");
        let back: Transfer = serde_json::from_str(r#"{"gamma":2.2}"#).unwrap();
        assert!(!back.dither);
    }
}
