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
    ColorOrder, FixtureKind, PanelOrigin, Placement, Rig, RigFixture, RigFixtureId, Wiring,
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
    let (flip_col, flip_row) = match origin {
        PanelOrigin::TopLeft => (false, false),
        PanelOrigin::TopRight => (true, false),
        PanelOrigin::BottomLeft => (false, true),
        PanelOrigin::BottomRight => (true, true),
    };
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
/// - **Panel**: the unit vector from the panel's centre toward
///   `stage_centre`; zero if the panel already sits at `stage_centre` (no
///   direction is more "inward" than another).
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
        FixtureKind::Panel { .. } => {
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
    let mut universes: BTreeMap<u16, [u8; 512]> = BTreeMap::new();
    let mut owner: HashMap<(u16, u16), RigFixtureId> = HashMap::new();
    let mut conflicts = Vec::new();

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
            },
        ); // channels 1-6
        let b = strip_fixture_with_patch(
            2,
            2,
            Patch {
                universe: 1,
                start_channel: 4,
                color_order: ColorOrder::Rgb,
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
            },
        ); // 6 channels on universe 1
        let b = strip_fixture_with_patch(
            2,
            1,
            Patch {
                universe: 2,
                start_channel: 10,
                color_order: ColorOrder::Rgbw,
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
}
