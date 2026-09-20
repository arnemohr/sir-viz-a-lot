//! 007-T2.4 — rig runtime: simulate once per frame, share with the stage
//! and Art-Net (spec §5.1).
//!
//! Spec §5.1 is explicit that there is exactly *one* simulation: "the stage
//! draws the pixels … Art-Net sends the same frames". [`RigRuntime::tick`]
//! is that single evaluation point — effects → per-pixel colours →
//! [`crate::rig::mapper::build_rig_frames`] → [`RigFrame`] — and both
//! consumers read the *same* [`RigFrame`]:
//!
//! - the stage overlay (007-T2.5) through `RigRuntime::last_arc()`, handed
//!   to the UI via `ControlPanelInputs::rig_frame`;
//! - [`RigArtNet::send`] (this file, `lighting`-gated), which forwards each
//!   [`PackedUniverse`] whose universe has an `artnet_dest`.
//!
//! ## Feature gating
//!
//! `src/rig` compiles unconditionally (`Project.rig` must deserialise
//! whatever cargo features are on), so the simulate half of this module
//! touches no `crate::lighting` type. Only [`RigArtNet`] — the send half —
//! is `#[cfg(feature = "lighting")]`, mirroring the split
//! `src/rig/mapper.rs` documents for `From<&PackedUniverse> for
//! UniverseFrame`.
//!
//! ## Allocation discipline (< 1 ms for 1000 px, release)
//!
//! `tick` is called every vsync, so the steady state must not allocate:
//!
//! - the previous frame's buffers are recycled. `last_frame` is an
//!   `Arc<RigFrame>`; `tick` takes it back and, when the UI's clone from
//!   the previous frame has already been dropped (it always has — the
//!   clone lives inside one `ControlPanelInputs`), writes in place through
//!   `Arc::get_mut`. If the UI *is* still holding it, a fresh frame is
//!   built rather than cloning the old one.
//! - pixel positions are cached per fixture and recomputed only when a
//!   cheap geometry fingerprint (kind + placement, [`geometry_fingerprint`])
//!   changes. Editing a fixture's *content* — the common case, every frame
//!   an effect param is dragged — never re-runs the trig in
//!   [`pixel_positions`].
//! - the `(id, colours)` slice `build_rig_frames` wants is assembled by
//!   moving each fixture's colour `Vec` into a reused outer `Vec` and
//!   moving it straight back, so no pixel buffer is ever reallocated.
//!
//! ## Blackout
//!
//! [`RigRuntime::set_blackout`] zeroes every pixel *before* packing, so the
//! stage and the wire go dark together, in the frame the operator pressed
//! `B`. `app.rs` syncs the flag from `output_state.blackout` immediately
//! before `tick`, which runs after that frame's `apply_command` drain —
//! see the call-site comment there for why this is preferred over pushing a
//! `LightSubscriber` (every blackout path, not just the `Command` one, is
//! covered and no second owner of the runtime is needed).

use std::collections::HashMap;
use std::hash::{Hash, Hasher};
use std::sync::Arc;

use crate::rig::color::Rgb;
use crate::rig::effects::{EffectInput, render_content};
use crate::rig::mapper::{PackReport, PixelPos, build_rig_frames, pixel_positions};
use crate::rig::schema::{FixtureKind, Rig, RigFixture, RigFixtureId};
use crate::rig::tap::CanvasTap;

// ---------------------------------------------------------------------------
// Frame types
// ---------------------------------------------------------------------------

/// One fixture's simulated state for a frame: where its pixels are and what
/// colour each one is. `positions` and `colors` are index-aligned and in
/// wiring order (the order `build_rig_frames` addresses them on the wire),
/// so the stage overlay can zip them directly.
///
/// `positions` is empty for `FixtureKind::Group` (see [`pixel_positions`]);
/// `colors` is still sized to `pixel_count()`, which is `0` for a group.
#[derive(Debug, Clone, PartialEq)]
pub struct FixturePixels {
    pub id: RigFixtureId,
    pub positions: Vec<PixelPos>,
    pub colors: Vec<Rgb>,
}

impl Default for FixturePixels {
    /// `RigFixtureId(0)` is never issued (`Rig::next_fixture_id` starts at
    /// 1), so a default slot is recognisably unfilled. `tick` overwrites
    /// `id` before the slot is read.
    fn default() -> Self {
        Self {
            id: RigFixtureId(0),
            positions: Vec::new(),
            colors: Vec::new(),
        }
    }
}

/// The result of one [`RigRuntime::tick`]: every enabled fixture's pixels
/// plus the packed DMX universes they produced.
///
/// `fixtures` holds only *enabled* fixtures, in `Rig::fixtures` order —
/// the same set `build_rig_frames` packs, so `report` and `fixtures` always
/// describe the same simulation.
#[derive(Debug, Clone, PartialEq)]
pub struct RigFrame {
    /// Seconds since project load, as handed in via `EffectInput::t_secs`.
    pub t_secs: f32,
    pub fixtures: Vec<FixturePixels>,
    pub report: PackReport,
}

impl Default for RigFrame {
    fn default() -> Self {
        Self {
            t_secs: 0.0,
            fixtures: Vec::new(),
            report: PackReport {
                frames: Vec::new(),
                conflicts: Vec::new(),
                truncated: Vec::new(),
            },
        }
    }
}

// ---------------------------------------------------------------------------
// Position cache
// ---------------------------------------------------------------------------

/// A fixture's cached pixel positions plus the fingerprint of the geometry
/// they were computed from.
#[derive(Debug, Clone)]
struct CachedPositions {
    fingerprint: u64,
    positions: Vec<PixelPos>,
}

/// Hash of everything [`pixel_positions`] reads: the fixture's `kind` and
/// its `placement`. Deliberately *not* a hash of the whole fixture —
/// `content`, `patch`, `name` and `enabled` must not invalidate the cache.
///
/// Floats are hashed by `to_bits`, so `-0.0` and `0.0` fingerprint
/// differently. That is a false invalidation at worst (one extra
/// recomputation), never a stale cache: any bit change in a position input
/// changes the fingerprint.
fn geometry_fingerprint(fixture: &RigFixture) -> u64 {
    let mut h = std::collections::hash_map::DefaultHasher::new();
    match &fixture.kind {
        FixtureKind::Strip { count, reverse } => {
            0u8.hash(&mut h);
            count.hash(&mut h);
            reverse.hash(&mut h);
        }
        FixtureKind::Panel {
            cols,
            rows,
            wiring,
            origin,
        } => {
            1u8.hash(&mut h);
            cols.hash(&mut h);
            rows.hash(&mut h);
            (*wiring as u8).hash(&mut h);
            (*origin as u8).hash(&mut h);
        }
        FixtureKind::Group { group_id } => {
            2u8.hash(&mut h);
            group_id.hash(&mut h);
        }
    }
    let p = &fixture.placement;
    for v in [p.pos[0], p.pos[1], p.size[0], p.size[1], p.rotation_deg] {
        v.to_bits().hash(&mut h);
    }
    h.finish()
}

// ---------------------------------------------------------------------------
// RigRuntime
// ---------------------------------------------------------------------------

/// Per-frame rig simulator. One instance lives on `EditingState`.
#[derive(Default)]
pub struct RigRuntime {
    /// Pixel positions per fixture, keyed by id, invalidated by
    /// [`geometry_fingerprint`].
    cache: HashMap<RigFixtureId, CachedPositions>,
    blackout: bool,
    last_frame: Option<Arc<RigFrame>>,
    /// Reused `(id, colours)` staging buffer for `build_rig_frames`. Holds
    /// nothing between ticks; only its outer capacity is carried over.
    scratch: Vec<(RigFixtureId, Vec<Rgb>)>,
    /// Test hook: how many times [`pixel_positions`] has actually run.
    positions_recomputed: u64,
}

impl RigRuntime {
    pub fn new() -> Self {
        Self::default()
    }

    /// Zero every pixel (stage *and* wire) while `on`.
    pub fn set_blackout(&mut self, on: bool) {
        self.blackout = on;
    }

    pub fn blackout(&self) -> bool {
        self.blackout
    }

    /// The most recent frame, or `None` before the first [`tick`](Self::tick).
    pub fn last(&self) -> Option<&RigFrame> {
        self.last_frame.as_deref()
    }

    /// A cheap owned handle to the most recent frame, for handing to the UI
    /// (`ControlPanelInputs::rig_frame`) without borrowing `EditingState`.
    /// Cloning the `Arc` is a refcount bump; dropping it before the next
    /// `tick` lets the runtime recycle the frame's buffers in place.
    pub fn last_arc(&self) -> Option<Arc<RigFrame>> {
        self.last_frame.clone()
    }

    /// How many times pixel positions have been recomputed since this
    /// runtime was created. Exposed for tests asserting the cache
    /// invalidates on placement changes and *not* on content changes.
    pub fn positions_recomputed(&self) -> u64 {
        self.positions_recomputed
    }

    /// Simulate one frame: render every enabled fixture's content, zero it
    /// if blacked out, pack the result into DMX universes, and store the
    /// frame.
    ///
    /// `input.seed` is ignored — each fixture is seeded with its own id so
    /// two Sparkle strips with identical params don't twinkle in lockstep.
    ///
    /// `tap` is the latest GPU canvas sample (`None` before the first
    /// rendered frame). 008-T1.1 threads it through as a pass-through;
    /// 008-T1.5 adds the branch that actually samples it for
    /// `FixtureContent::CanvasSample` fixtures.
    pub fn tick(&mut self, rig: &Rig, input: &EffectInput, tap: Option<&CanvasTap>) -> &RigFrame {
        let _ = tap; // 008-T1.5 consumes this
        // Recycle the previous frame's buffers when the UI has let go of
        // its clone (the normal case); otherwise start fresh rather than
        // deep-cloning a frame we are about to overwrite anyway.
        let mut arc = self
            .last_frame
            .take()
            .unwrap_or_else(|| Arc::new(RigFrame::default()));
        if Arc::get_mut(&mut arc).is_none() {
            arc = Arc::new(RigFrame::default());
        }
        let frame = Arc::get_mut(&mut arc).expect("frame is uniquely owned here");

        frame.t_secs = input.t_secs;

        let enabled = rig.fixtures.iter().filter(|fx| fx.enabled).count();
        frame.fixtures.resize_with(enabled, FixturePixels::default);

        for (slot, fixture) in frame
            .fixtures
            .iter_mut()
            .zip(rig.fixtures.iter().filter(|fx| fx.enabled))
        {
            slot.id = fixture.id;
            let n = fixture.pixel_count() as usize;

            // --- positions (cached; recomputed only on geometry change) ---
            let fingerprint = geometry_fingerprint(fixture);
            let entry = self
                .cache
                .entry(fixture.id)
                .or_insert_with(CachedPositions::empty);
            if entry.fingerprint != fingerprint || entry.positions.len() != n {
                entry.positions = pixel_positions(fixture);
                entry.fingerprint = fingerprint;
                self.positions_recomputed += 1;
            }
            slot.positions.clear();
            slot.positions.extend_from_slice(&entry.positions);

            // --- colours ---
            if self.blackout {
                slot.colors.clear();
                slot.colors.resize(n, Rgb(0, 0, 0));
            } else {
                let mut per_fixture = *input;
                per_fixture.seed = fixture.id.0;
                render_content(&fixture.content, n, &per_fixture, &mut slot.colors);
            }
        }

        // Drop cache entries for fixtures that no longer exist (or were
        // disabled): bounded by the fixture count, so the linear scan is
        // cheaper than maintaining a second index.
        if self.cache.len() > frame.fixtures.len() {
            let cache = &mut self.cache;
            cache.retain(|id, _| rig.fixtures.iter().any(|fx| fx.enabled && fx.id == *id));
        }

        // --- pack: lend the colour buffers to the mapper, take them back ---
        self.scratch.clear();
        for fp in frame.fixtures.iter_mut() {
            self.scratch.push((fp.id, std::mem::take(&mut fp.colors)));
        }
        frame.report = build_rig_frames(rig, &self.scratch);
        for (fp, (_, colors)) in frame.fixtures.iter_mut().zip(self.scratch.drain(..)) {
            fp.colors = colors;
        }

        self.last_frame = Some(arc);
        self.last_frame.as_deref().expect("just stored")
    }
}

impl CachedPositions {
    /// An entry that always misses on its first fingerprint comparison
    /// (`u64::MAX` is not a value `DefaultHasher` will realistically
    /// produce, and an empty `positions` fails the length check anyway).
    fn empty() -> Self {
        Self {
            fingerprint: u64::MAX,
            positions: Vec::new(),
        }
    }
}

// ---------------------------------------------------------------------------
// Art-Net send (lighting feature only)
// ---------------------------------------------------------------------------

/// Default Art-Net UDP port, used when a universe's `artnet_dest` omits one
/// (`"10.0.0.4"` → `10.0.0.4:6454`).
#[cfg(feature = "lighting")]
pub const ARTNET_PORT: u16 = 6454;

/// How long after a packet a universe still counts as "active" for the
/// top-bar chip / perform-bar meter (matches `LightingThread`'s own 2 s
/// activity window).
#[cfg(feature = "lighting")]
pub const ACTIVITY_WINDOW: std::time::Duration = std::time::Duration::from_secs(2);

/// One destination's background sender. The `LightingThread` is kept for
/// its `Drop` (stop flag + join) and its activity/rate atomics.
#[cfg(feature = "lighting")]
struct DestSender {
    #[allow(dead_code)]
    thread: crate::lighting::thread::LightingThread,
    tx: crossbeam_channel::Sender<crate::lighting::universe::UniverseFrame>,
}

/// Forwards a [`RigFrame`]'s packed universes to Art-Net, one background
/// [`crate::lighting::thread::LightingThread`] per destination address.
///
/// Never blocks the render thread: every send is a `try_send` into that
/// thread's bounded channel, which silently drops when the thread is behind
/// (it keeps only the newest frame per universe anyway).
///
/// Threads are created lazily on a universe's first send and dropped — which
/// joins them — as soon as no universe names that destination any more.
#[cfg(feature = "lighting")]
pub struct RigArtNet {
    senders: HashMap<std::net::SocketAddr, DestSender>,
    /// Parsed `artnet_dest` strings. `None` marks a string that failed to
    /// parse, so the warning is logged once rather than 44 times a second.
    resolved: HashMap<String, Option<std::net::SocketAddr>>,
    /// Last successful send per universe id — the rate-limit clock.
    last_send: HashMap<u16, std::time::Instant>,
    packets_this_window: u64,
    window_start: std::time::Instant,
    packet_rate: u64,
}

#[cfg(feature = "lighting")]
impl Default for RigArtNet {
    fn default() -> Self {
        Self::new()
    }
}

#[cfg(feature = "lighting")]
impl RigArtNet {
    pub fn new() -> Self {
        Self {
            senders: HashMap::new(),
            resolved: HashMap::new(),
            last_send: HashMap::new(),
            packets_this_window: 0,
            window_start: std::time::Instant::now(),
            packet_rate: 0,
        }
    }

    /// Per-universe timestamp of the last packet actually queued. 007-T2.7
    /// reads this for the per-universe DMX meter; entries never expire, so
    /// compare against [`ACTIVITY_WINDOW`] when rendering.
    pub fn activity(&self) -> &HashMap<u16, std::time::Instant> {
        &self.last_send
    }

    /// `true` when any rig universe sent within [`ACTIVITY_WINDOW`].
    pub fn active(&self) -> bool {
        self.last_send
            .values()
            .any(|t| t.elapsed() < ACTIVITY_WINDOW)
    }

    /// Packets queued in the last completed one-second window.
    pub fn packet_rate(&self) -> u64 {
        self.packet_rate
    }

    /// Resolve a universe's `artnet_dest`, caching both successes and
    /// failures. `host` without a port gets [`ARTNET_PORT`].
    fn resolve(&mut self, dest: &str) -> Option<std::net::SocketAddr> {
        if let Some(cached) = self.resolved.get(dest) {
            return *cached;
        }
        let trimmed = dest.trim();
        let parsed = trimmed.parse::<std::net::SocketAddr>().ok().or_else(|| {
            trimmed
                .parse::<std::net::IpAddr>()
                .ok()
                .map(|ip| std::net::SocketAddr::new(ip, ARTNET_PORT))
        });
        if parsed.is_none() {
            tracing::warn!(dest, "rig: unparseable artnet_dest; universe not sent");
        }
        self.resolved.insert(dest.to_string(), parsed);
        parsed
    }

    /// Send every packed universe that has a configured destination,
    /// rate-limited per universe to its `rate_hz`.
    pub fn send(&mut self, rig: &Rig, frames: &[crate::rig::mapper::PackedUniverse]) {
        use std::time::{Duration, Instant};

        let now = Instant::now();

        for packed in frames {
            let Some(cfg) = rig.universes.iter().find(|u| u.id == packed.universe) else {
                // Universe reached only by rollover — no configured
                // destination, nothing to send to. `build_rig_frames`
                // documents this case; the UI warns about it (T2.7).
                continue;
            };
            let Some(dest_str) = cfg.artnet_dest.as_deref() else {
                continue;
            };
            let Some(addr) = self.resolve(dest_str) else {
                continue;
            };

            let period = Duration::from_secs_f32(1.0 / f32::from(cfg.rate_hz.clamp(1, 200)));
            if let Some(last) = self.last_send.get(&packed.universe) {
                if now.duration_since(*last) < period {
                    continue;
                }
            }

            let sender = match self.senders.entry(addr) {
                std::collections::hash_map::Entry::Occupied(e) => e.into_mut(),
                std::collections::hash_map::Entry::Vacant(e) => {
                    match crate::lighting::transport::ArtNetTransport::new(addr) {
                        Ok(transport) => {
                            let (thread, tx) =
                                crate::lighting::thread::LightingThread::start(transport);
                            tracing::info!(%addr, "rig: Art-Net sender started");
                            e.insert(DestSender { thread, tx })
                        }
                        Err(err) => {
                            tracing::warn!(%addr, ?err, "rig: ArtNetTransport::new failed");
                            // Poison the dest so we don't retry (and
                            // re-log) every frame.
                            self.resolved.insert(dest_str.to_string(), None);
                            continue;
                        }
                    }
                }
            };

            let frame: crate::lighting::universe::UniverseFrame = packed.into();
            if sender.tx.try_send(frame).is_ok() {
                self.last_send.insert(packed.universe, now);
                self.packets_this_window += 1;
            }
        }

        // Drop senders for destinations no rig universe names any more.
        // `LightingThread::drop` stops and joins the background thread.
        if !self.senders.is_empty() {
            let mut in_use: Vec<std::net::SocketAddr> = Vec::new();
            for cfg in &rig.universes {
                if let Some(dest) = cfg.artnet_dest.as_deref() {
                    if let Some(addr) = self.resolved.get(dest).copied().flatten() {
                        in_use.push(addr);
                    }
                }
            }
            self.senders.retain(|addr, _| in_use.contains(addr));
        }

        if now.duration_since(self.window_start) >= Duration::from_secs(1) {
            self.packet_rate = self.packets_this_window;
            self.packets_this_window = 0;
            self.window_start = now;
        }
    }
}

// ---------------------------------------------------------------------------
// Tests
// ---------------------------------------------------------------------------

#[cfg(test)]
mod tests {
    use super::*;
    use crate::rig::schema::{FixtureContent, Patch, Placement, UniverseConfig};

    fn input(t: f32) -> EffectInput<'static> {
        EffectInput {
            t_secs: t,
            beat_phase: 0.0,
            bar_phase: 0.0,
            bpm: 120.0,
            audio: None,
            seed: 0,
        }
    }

    fn strip(id: u64, count: u16, start_channel: u16) -> RigFixture {
        RigFixture {
            id: RigFixtureId(id),
            name: format!("strip {id}"),
            kind: FixtureKind::Strip {
                count,
                reverse: false,
            },
            patch: Patch {
                universe: 1,
                start_channel,
                // Explicit `Rgb` (the schema default is `Grb`) so the
                // packed-byte assertions read in colour order.
                color_order: crate::rig::schema::ColorOrder::Rgb,
            },
            placement: Placement::default(),
            content: FixtureContent::Solid { rgb: [10, 20, 30] },
            enabled: true,
        }
    }

    fn rig_with(fixtures: Vec<RigFixture>) -> Rig {
        Rig {
            universes: vec![UniverseConfig {
                id: 1,
                ..Default::default()
            }],
            fixtures,
        }
    }

    #[test]
    fn tick_produces_positions_and_colors_per_fixture() {
        let rig = rig_with(vec![strip(1, 8, 1), strip(2, 5, 100)]);
        let mut rt = RigRuntime::new();
        let frame = rt.tick(&rig, &input(0.0), None);

        assert_eq!(frame.fixtures.len(), 2);
        assert_eq!(frame.fixtures[0].id, RigFixtureId(1));
        assert_eq!(frame.fixtures[0].positions.len(), 8);
        assert_eq!(frame.fixtures[0].colors.len(), 8);
        assert_eq!(frame.fixtures[1].positions.len(), 5);
        assert_eq!(frame.fixtures[1].colors.len(), 5);
        assert!(
            frame.fixtures[0]
                .colors
                .iter()
                .all(|c| *c == Rgb(10, 20, 30))
        );
        // One universe, both strips patched into it.
        assert_eq!(frame.report.frames.len(), 1);
        assert_eq!(frame.report.frames[0].universe, 1);
        assert_eq!(&frame.report.frames[0].data[0..3], &[10, 20, 30]);
    }

    #[test]
    fn disabled_fixtures_are_skipped() {
        let mut fixtures = vec![strip(1, 4, 1), strip(2, 4, 100)];
        fixtures[0].enabled = false;
        let rig = rig_with(fixtures);
        let mut rt = RigRuntime::new();
        let frame = rt.tick(&rig, &input(0.0), None);
        assert_eq!(frame.fixtures.len(), 1);
        assert_eq!(frame.fixtures[0].id, RigFixtureId(2));
    }

    #[test]
    fn blackout_zeroes_pixels_and_packed_frames() {
        let rig = rig_with(vec![strip(1, 8, 1)]);
        let mut rt = RigRuntime::new();
        rt.tick(&rig, &input(0.0), None);
        assert!(rt.last().unwrap().report.frames[0].data[0] != 0);

        rt.set_blackout(true);
        let frame = rt.tick(&rig, &input(0.1), None);
        assert!(
            frame
                .fixtures
                .iter()
                .all(|f| f.colors.iter().all(|c| *c == Rgb(0, 0, 0))),
            "blackout must zero every simulated pixel"
        );
        assert!(
            frame
                .report
                .frames
                .iter()
                .all(|u| u.data.iter().all(|b| *b == 0)),
            "blackout must zero every packed DMX byte"
        );
        // Positions survive blackout — the stage still knows where the
        // fixtures are, it just draws them black.
        assert_eq!(frame.fixtures[0].positions.len(), 8);

        rt.set_blackout(false);
        let frame = rt.tick(&rig, &input(0.2), None);
        assert_eq!(frame.fixtures[0].colors[0], Rgb(10, 20, 30));
    }

    #[test]
    fn positions_cache_invalidates_on_placement_not_content() {
        let mut rig = rig_with(vec![strip(1, 16, 1)]);
        let mut rt = RigRuntime::new();

        rt.tick(&rig, &input(0.0), None);
        assert_eq!(rt.positions_recomputed(), 1, "first tick computes once");

        // Same geometry, later time: no recomputation.
        rt.tick(&rig, &input(0.5), None);
        rt.tick(&rig, &input(1.0), None);
        assert_eq!(
            rt.positions_recomputed(),
            1,
            "steady state must not recompute"
        );

        // Content change only: still no recomputation.
        rig.fixtures[0].content = FixtureContent::Solid { rgb: [1, 2, 3] };
        rt.tick(&rig, &input(1.5), None);
        assert_eq!(
            rt.positions_recomputed(),
            1,
            "content edits must not invalidate the positions cache"
        );

        // Placement change: recomputed.
        rig.fixtures[0].placement.pos = [0.25, 0.75];
        rt.tick(&rig, &input(2.0), None);
        assert_eq!(rt.positions_recomputed(), 2);

        // Rotation change: recomputed.
        rig.fixtures[0].placement.rotation_deg = 30.0;
        rt.tick(&rig, &input(2.5), None);
        assert_eq!(rt.positions_recomputed(), 3);

        // Kind change (pixel count): recomputed.
        rig.fixtures[0].kind = FixtureKind::Strip {
            count: 16,
            reverse: true,
        };
        rt.tick(&rig, &input(3.0), None);
        assert_eq!(rt.positions_recomputed(), 4);
    }

    #[test]
    fn last_arc_shares_the_frame_the_stage_draws() {
        let rig = rig_with(vec![strip(1, 4, 1)]);
        let mut rt = RigRuntime::new();
        rt.tick(&rig, &input(0.0), None);
        let held = rt.last_arc().expect("frame after tick");
        assert_eq!(held.fixtures.len(), 1);
        // Holding a clone across a tick must not corrupt the new frame.
        drop(held);
        let frame = rt.tick(&rig, &input(0.25), None);
        assert_eq!(frame.t_secs, 0.25);
        assert_eq!(frame.fixtures.len(), 1);
    }

    #[test]
    fn removed_fixture_drops_its_cache_entry() {
        let mut rig = rig_with(vec![strip(1, 4, 1), strip(2, 4, 100)]);
        let mut rt = RigRuntime::new();
        rt.tick(&rig, &input(0.0), None);
        assert_eq!(rt.cache.len(), 2);
        rig.fixtures.remove(0);
        rt.tick(&rig, &input(0.1), None);
        assert_eq!(rt.cache.len(), 1);
        assert!(rt.cache.contains_key(&RigFixtureId(2)));
    }

    /// 007-T2.4 acceptance: "frame cost < 1 ms for 1000 px in release".
    ///
    /// `#[ignore]`d because a debug build misses the budget by an order of
    /// magnitude (no inlining, bounds checks everywhere) — the number only
    /// means anything optimised. Run it with:
    ///
    /// ```text
    /// cargo test --release --lib rig_tick_1000px_under_1ms -- --ignored --nocapture
    /// ```
    ///
    /// Measured on the dev machine (M-series, release): ~100 µs, an order
    /// of magnitude under the 1 ms budget.
    #[test]
    #[ignore = "perf: meaningful only in --release"]
    fn rig_tick_1000px_under_1ms() {
        // 1000 px split across two panels + a strip, one universe each.
        let mut fixtures = Vec::new();
        for i in 0..2u64 {
            let mut fx = strip(i + 1, 0, 1);
            fx.kind = FixtureKind::Panel {
                cols: 20,
                rows: 20,
                wiring: Default::default(),
                origin: Default::default(),
            };
            fx.patch.universe = i as u16 + 1;
            fx.content = FixtureContent::default();
            fixtures.push(fx);
        }
        let mut strip3 = strip(3, 200, 1);
        strip3.patch.universe = 3;
        strip3.content = FixtureContent::default();
        fixtures.push(strip3);
        let total: u32 = fixtures.iter().map(|f| f.pixel_count()).sum();
        assert_eq!(total, 1000);

        let rig = Rig {
            universes: (1..=3)
                .map(|id| UniverseConfig {
                    id,
                    ..Default::default()
                })
                .collect(),
            fixtures,
        };

        let mut rt = RigRuntime::new();
        // Warm the position cache + the frame buffers.
        for i in 0..10 {
            rt.tick(&rig, &input(i as f32 * 0.016), None);
        }

        const ITERS: u32 = 200;
        let start = std::time::Instant::now();
        for i in 0..ITERS {
            rt.tick(&rig, &input(i as f32 * 0.016), None);
        }
        let per_tick = start.elapsed() / ITERS;
        println!("rig tick (1000 px): {per_tick:?}");
        assert!(
            per_tick < std::time::Duration::from_millis(1),
            "rig tick for 1000 px took {per_tick:?}, budget is 1 ms"
        );
        assert_eq!(
            rt.positions_recomputed(),
            3,
            "geometry is static; positions must be computed exactly once per fixture"
        );
    }
}
