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
//! covered and no second owner of the runtime is needed). It also zeroes
//! each `CanvasSample` fixture's smoothing state, so releasing blackout
//! ramps back up from black at the fixture's `τ` instead of snapping to
//! the colour the strip held when the operator hit `B`.
//!
//! ## Canvas sampling (008-T1.5)
//!
//! A `FixtureContent::CanvasSample` fixture takes its colours from the GPU
//! canvas tap instead of [`render_content`]: [`RigRuntime::tick`]'s colour
//! branch is three-way — blackout, then `CanvasSample` *with* a tap
//! ([`sample_fixture`]), then everything else. The grey pulse in
//! `render_content`'s `CanvasSample` arm is therefore the **no-tap**
//! fallback only (`tap: None`, i.e. before the first rendered frame).
//!
//! Smoothing is per pixel and lives here rather than in the sampler, which
//! is pure: `smoothing: HashMap<RigFixtureId, Vec<[f32; 3]>>` holds the
//! un-quantised f32 state, sized on first use / on pixel-count change
//! (the only allocation in the path) and evicted alongside the positions
//! cache. `last_t_secs` gives the frame `dt` the exponential needs;
//! it is clamped to `0.25 s` so a stalled frame (a long modal, a project
//! load) doesn't turn a slow fade into a jump.

use std::collections::HashMap;
use std::hash::{Hash, Hasher};
use std::sync::Arc;

use crate::rig::color::Rgb;
use crate::rig::effects::{EffectInput, Params, render_content};
use crate::rig::mapper::{
    PackReport, PixelPos, build_rig_frames, inward_direction, pixel_positions,
};
use crate::rig::schema::{FixtureContent, FixtureKind, Rig, RigFixture, RigFixtureId};
use crate::rig::tap::{
    CanvasTap, PARAM_SMOOTHING, STAGE_CENTRE, SampleParams, sample_fixture, smoothing_alpha,
};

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
    /// Dimensions of the [`CanvasTap`] this frame sampled, or `None` when
    /// no tap was available (before the first rendered frame). Drives the
    /// inspector's `tap live · W×H` status chip (008-T1.7); it is *not* a
    /// per-fixture statement — a fixture only samples if its content is
    /// `CanvasSample`.
    pub tap_dims: Option<[u32; 2]>,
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
            tap_dims: None,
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
    /// Unit vector the `inset` param shifts sample points along
    /// ([`inward_direction`]). Cached *with* the positions: it is pure
    /// geometry (kind + placement), so the strip-normal trig runs only when
    /// the fingerprint changes, never on a content edit.
    inward: [f32; 2],
    /// The fixture's `placement.pos` — the pivot `scale` works about.
    centre: [f32; 2],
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
    /// Per-pixel exponential smoothing state for `CanvasSample` fixtures,
    /// un-quantised so a slow fade doesn't stall on rounding. Allocated on
    /// first use / pixel-count change only; zeroed on blackout; evicted
    /// alongside [`Self::cache`].
    smoothing: HashMap<RigFixtureId, Vec<[f32; 3]>>,
    /// `input.t_secs` of the previous tick, for the smoothing `dt`. `None`
    /// before the first tick (`dt = 0`, and the first frame snaps anyway).
    last_t_secs: Option<f32>,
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

    /// How many fixtures currently hold canvas-sampling smoothing state.
    /// Test hook for the eviction rules (gone / disabled / no longer a
    /// `CanvasSample`).
    #[cfg(test)]
    pub fn smoothing_len(&self) -> usize {
        self.smoothing.len()
    }

    /// Simulate one frame: render every enabled fixture's content, zero it
    /// if blacked out, pack the result into DMX universes, and store the
    /// frame.
    ///
    /// `input.seed` is ignored — each fixture is seeded with its own id so
    /// two Sparkle strips with identical params don't twinkle in lockstep.
    ///
    /// **Producer contract for `tap`** (spec 008 §Architecture): the
    /// caller hands in the newest canvas sample every frame. `None` means
    /// *no frame has been rendered yet* — not "nothing changed" and not
    /// "the tap is busy": a `None` after the first frame would flash the
    /// grey-pulse fallback on every `CanvasSample` fixture. The consumer
    /// never caches a tap across ticks; the borrow ends with this call, so
    /// what is sampled is always this frame's bytes (one frame old by
    /// construction — `tick_rig` runs before the render that refills it).
    pub fn tick(&mut self, rig: &Rig, input: &EffectInput, tap: Option<&CanvasTap>) -> &RigFrame {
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
        frame.tap_dims = tap.map(|t| [t.width, t.height]);

        // Frame delta for the smoothing exponential. Clamped so a stalled
        // frame (modal, project load, debugger break) advances a slow fade
        // by at most a quarter second instead of snapping it.
        let dt = match self.last_t_secs {
            Some(last) => (input.t_secs - last).clamp(0.0, 0.25),
            None => 0.0,
        };
        self.last_t_secs = Some(input.t_secs);
        // How many fixtures actually sampled the tap this frame; the
        // smoothing map can hold no more than that, so a larger map is the
        // cheap signal that an eviction scan is worth running.
        let mut sampled = 0usize;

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
                entry.inward = inward_direction(fixture, STAGE_CENTRE);
                entry.centre = fixture.placement.pos;
                entry.fingerprint = fingerprint;
                self.positions_recomputed += 1;
            }
            // Copy the two geometry scalars out so the `self.cache` borrow
            // ends here: the sampling branch below needs `self.smoothing`
            // (a disjoint field) at the same time as `slot`'s buffers.
            let (centre, inward) = (entry.centre, entry.inward);
            slot.positions.clear();
            slot.positions.extend_from_slice(&entry.positions);

            // --- colours: blackout, then tap sampling, then content ---
            if self.blackout {
                slot.colors.clear();
                slot.colors.resize(n, Rgb(0, 0, 0));
                // Zero the smoothing state too, so releasing blackout ramps
                // up from black at tau rather than snapping back to the
                // pre-blackout colour.
                if let Some(state) = self.smoothing.get_mut(&fixture.id) {
                    state.fill([0.0; 3]);
                }
            } else if let (FixtureContent::CanvasSample { params }, Some(tap)) =
                (&fixture.content, tap)
            {
                let p = Params::new(params);
                let sp = SampleParams::from_params(&p);
                let state = self.smoothing.entry(fixture.id).or_default();
                // The one allocation in this path, and only on growth /
                // first use; a steady rig re-uses the same buffer forever.
                let snap = state.len() != n;
                if snap {
                    state.resize(n, [0.0; 3]);
                }
                // A state buffer that did not exist a moment ago holds no
                // history to fade from, so the first frame (and a pixel-count
                // change) snaps regardless of the smoothing param.
                let alpha = if snap {
                    1.0
                } else {
                    smoothing_alpha(p.get(&PARAM_SMOOTHING), dt)
                };
                slot.colors.clear();
                slot.colors.resize(n, Rgb::default());
                // `slot.positions` (read) and `slot.colors` (written) are
                // disjoint fields of the same slot; `state` comes from a
                // disjoint field of `self`.
                sample_fixture(
                    tap,
                    &slot.positions,
                    centre,
                    inward,
                    &sp,
                    alpha,
                    state,
                    &mut slot.colors,
                );
                sampled += 1;
            } else {
                // Includes `CanvasSample` with no tap — `render_content`'s
                // grey pulse is exactly that fallback.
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
        // Same idea for the smoothing state, with the stricter predicate: a
        // fixture that stopped being a `CanvasSample` must not keep a stale
        // fade around to resume from if it becomes one again.
        if self.smoothing.len() > sampled {
            let smoothing = &mut self.smoothing;
            smoothing.retain(|id, _| {
                rig.fixtures.iter().any(|fx| {
                    fx.enabled
                        && fx.id == *id
                        && matches!(fx.content, FixtureContent::CanvasSample { .. })
                })
            });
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
            inward: [0.0, 0.0],
            centre: STAGE_CENTRE,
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

    /// A `CanvasSample` strip. `params` are raw `(key, value)` pairs, as
    /// the schema stores them.
    fn canvas_strip(id: u64, count: u16, params: &[(&str, f32)]) -> RigFixture {
        let mut fx = strip(id, count, 1);
        fx.content = FixtureContent::CanvasSample {
            params: params.iter().map(|(k, v)| (k.to_string(), *v)).collect(),
        };
        fx
    }

    const RED: Rgb = Rgb(255, 0, 0);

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

    // -- 008-T1.5: canvas sampling ---------------------------------------

    #[test]
    fn solid_tap_paints_every_pixel() {
        // Strip parked well outside the frame: with the default `Extend`
        // edge mode every sample clamps to an edge texel, so a solid tap
        // still paints the whole strip.
        let mut fx = canvas_strip(1, 12, &[]);
        fx.placement.pos = [1.2, 0.5];
        let rig = rig_with(vec![fx]);
        let tap = CanvasTap::solid(16, 16, RED);

        let mut rt = RigRuntime::new();
        let frame = rt.tick(&rig, &input(0.0), Some(&tap));
        assert_eq!(frame.fixtures[0].colors.len(), 12);
        assert!(
            frame.fixtures[0].colors.iter().all(|c| *c == RED),
            "solid tap must paint every pixel: {:?}",
            frame.fixtures[0].colors
        );
        // ... and that colour reaches the wire in the same frame.
        assert_eq!(&frame.report.frames[0].data[0..3], &[255, 0, 0]);
    }

    #[test]
    fn no_tap_falls_back_to_grey_pulse() {
        let rig = rig_with(vec![canvas_strip(1, 6, &[])]);
        let mut rt = RigRuntime::new();
        let frame = rt.tick(&rig, &input(0.0), None);
        for c in &frame.fixtures[0].colors {
            // Same claim as `effects::tests::render_content_canvas_sample_
            // is_pending_grey`: mid grey, never black, never coloured.
            assert!(c.0 > 0 && c.0 < 100, "expected the grey pulse, got {c:?}");
            assert_eq!(c.0, c.1);
            assert_eq!(c.1, c.2);
        }
        // No tap was sampled, so nothing was cached to smooth.
        assert_eq!(rt.smoothing_len(), 0);
    }

    #[test]
    fn tap_dims_reported_on_frame() {
        let rig = rig_with(vec![canvas_strip(1, 4, &[])]);
        let tap = CanvasTap::solid(CanvasTap::WIDTH, CanvasTap::HEIGHT, RED);
        let mut rt = RigRuntime::new();

        let frame = rt.tick(&rig, &input(0.0), Some(&tap));
        assert_eq!(frame.tap_dims, Some([192, 108]));
        // The field tracks the tap, not a sticky "we once had one".
        let frame = rt.tick(&rig, &input(0.1), None);
        assert_eq!(frame.tap_dims, None);
        assert_eq!(RigFrame::default().tap_dims, None);
    }

    #[test]
    fn smoothing_snaps_on_first_frame() {
        // tau = 2 s at smoothing 1.0 — without the first-frame snap this
        // strip would still be black after one 60 Hz tick.
        let rig = rig_with(vec![canvas_strip(1, 4, &[("smoothing", 1.0)])]);
        let tap = CanvasTap::solid(8, 8, RED);
        let mut rt = RigRuntime::new();
        let frame = rt.tick(&rig, &input(0.0), Some(&tap));
        assert!(
            frame.fixtures[0].colors.iter().all(|c| *c == RED),
            "a fresh smoothing buffer has no history to fade from"
        );
    }

    #[test]
    fn smoothing_converges() {
        // s = 0.5 -> tau = 2*s*s = 0.5 s. 180 ticks at 1/60 s is 3 s = 6
        // tau, so the residual is 255*e^-6 ~= 0.6 counts.
        let rig = rig_with(vec![canvas_strip(1, 4, &[("smoothing", 0.5)])]);
        let black = CanvasTap::new_black(8, 8);
        let red = CanvasTap::solid(8, 8, RED);
        let mut rt = RigRuntime::new();

        // Frame 0 snaps to black, so the ramp below starts from zero.
        let frame = rt.tick(&rig, &input(0.0), Some(&black));
        assert_eq!(frame.fixtures[0].colors[0], Rgb(0, 0, 0));

        let mut last = Rgb(0, 0, 0);
        for i in 1..=180 {
            last = rt.tick(&rig, &input(i as f32 / 60.0), Some(&red)).fixtures[0].colors[0];
        }
        assert!(
            last.0 >= 254,
            "after 6 tau the strip should be within a count of the target, got {last:?}"
        );
        assert_eq!((last.1, last.2), (0, 0));
    }

    #[test]
    fn blackout_resets_smoothing_state() {
        let rig = rig_with(vec![canvas_strip(1, 4, &[("smoothing", 0.5)])]);
        let tap = CanvasTap::solid(8, 8, RED);
        let mut rt = RigRuntime::new();

        // Frame 0 snaps to full red.
        assert_eq!(
            rt.tick(&rig, &input(0.0), Some(&tap)).fixtures[0].colors[0],
            RED
        );

        rt.set_blackout(true);
        let frame = rt.tick(&rig, &input(1.0 / 60.0), Some(&tap));
        assert!(frame.fixtures[0].colors.iter().all(|c| *c == Rgb(0, 0, 0)));

        rt.set_blackout(false);
        let frame = rt.tick(&rig, &input(2.0 / 60.0), Some(&tap));
        let c = frame.fixtures[0].colors[0];
        // One 60 Hz tick at tau = 0.5 s is alpha ~= 0.033: a ramp up from
        // black, not the pre-blackout red resuming where it left off.
        assert!(
            c.0 < 30,
            "release must ramp from black (alpha ~= 0.03), got {c:?}"
        );
        assert!(c.0 > 0, "the ramp should have started, got {c:?}");
    }

    #[test]
    fn dt_clamped_after_long_pause() {
        let rig = rig_with(vec![canvas_strip(1, 4, &[("smoothing", 0.5)])]);
        let black = CanvasTap::new_black(8, 8);
        let red = CanvasTap::solid(8, 8, RED);
        let mut rt = RigRuntime::new();
        rt.tick(&rig, &input(0.0), Some(&black));

        // 100 s of wall clock (a modal, a project load) must advance the
        // fade by the 0.25 s clamp, not complete it:
        // alpha = 1 - e^(-0.25/0.5) = 0.393 -> ~100 counts.
        let c = rt.tick(&rig, &input(100.0), Some(&red)).fixtures[0].colors[0];
        assert!(
            (80..=120).contains(&c.0),
            "dt must clamp to 0.25 s (expected ~100), got {c:?}"
        );
    }

    #[test]
    fn smoothing_state_evicted_when_content_changes_or_fixture_removed() {
        let mut rig = rig_with(vec![canvas_strip(1, 4, &[]), canvas_strip(2, 4, &[])]);
        rig.fixtures[1].patch.start_channel = 100;
        let tap = CanvasTap::solid(8, 8, RED);
        let mut rt = RigRuntime::new();

        rt.tick(&rig, &input(0.0), Some(&tap));
        assert_eq!(rt.smoothing_len(), 2);

        // No longer a CanvasSample: its fade must not survive to be
        // resumed if the operator switches back.
        rig.fixtures[0].content = FixtureContent::Solid { rgb: [1, 2, 3] };
        rt.tick(&rig, &input(0.1), Some(&tap));
        assert_eq!(rt.smoothing_len(), 1);

        // Disabled counts as gone (it is not in `frame.fixtures` either).
        rig.fixtures[1].enabled = false;
        rt.tick(&rig, &input(0.2), Some(&tap));
        assert_eq!(rt.smoothing_len(), 0);

        // And a removed fixture.
        rig.fixtures[1].enabled = true;
        rt.tick(&rig, &input(0.3), Some(&tap));
        assert_eq!(rt.smoothing_len(), 1);
        rig.fixtures.remove(1);
        rt.tick(&rig, &input(0.4), Some(&tap));
        assert_eq!(rt.smoothing_len(), 0);
    }

    #[test]
    fn inward_cached_with_positions() {
        // `inward` is geometry, so it rides the positions fingerprint: a
        // content edit (the every-frame case while a slider is dragged)
        // must not re-run the strip-normal trig.
        let mut rig = rig_with(vec![canvas_strip(1, 8, &[])]);
        let tap = CanvasTap::solid(8, 8, RED);
        let mut rt = RigRuntime::new();

        rt.tick(&rig, &input(0.0), Some(&tap));
        assert_eq!(rt.positions_recomputed(), 1);

        for (i, inset) in [0.1_f32, 0.2, 0.3].iter().enumerate() {
            rig.fixtures[0].content = FixtureContent::CanvasSample {
                params: [("inset".to_string(), *inset)].into_iter().collect(),
            };
            rt.tick(&rig, &input(0.1 * (i + 1) as f32), Some(&tap));
        }
        assert_eq!(
            rt.positions_recomputed(),
            1,
            "param edits must not recompute positions or inward"
        );

        // Rotation *is* geometry — inward flips with it, so the cache must
        // invalidate.
        rig.fixtures[0].placement.rotation_deg = 180.0;
        rt.tick(&rig, &input(1.0), Some(&tap));
        assert_eq!(rt.positions_recomputed(), 2);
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
    /// Two phases: the 007 baseline (registry effects) and the 008
    /// `CanvasSample` path at `spread: 3` — a 7×7 box per pixel, the worst
    /// case the param allows — against a full-size 192×108 tap. Both must
    /// fit the same 1 ms budget.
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
        let baseline = start.elapsed() / ITERS;
        println!("rig tick (1000 px, effects):      {baseline:?}");
        assert!(
            baseline < std::time::Duration::from_millis(1),
            "rig tick for 1000 px took {baseline:?}, budget is 1 ms"
        );
        assert_eq!(
            rt.positions_recomputed(),
            3,
            "geometry is static; positions must be computed exactly once per fixture"
        );

        // --- phase 2: the same 1000 px sampling the canvas tap ---------
        let mut canvas_rig = rig.clone();
        for fx in &mut canvas_rig.fixtures {
            fx.content = FixtureContent::CanvasSample {
                params: [("spread".to_string(), 3.0), ("smoothing".to_string(), 0.3)]
                    .into_iter()
                    .collect(),
            };
        }
        let tap = CanvasTap::solid(CanvasTap::WIDTH, CanvasTap::HEIGHT, Rgb(90, 140, 200));

        // Warm the smoothing buffers (the only allocation in the path).
        for i in 0..10 {
            rt.tick(&canvas_rig, &input(3.2 + i as f32 * 0.016), Some(&tap));
        }
        let start = std::time::Instant::now();
        for i in 0..ITERS {
            rt.tick(&canvas_rig, &input(3.4 + i as f32 * 0.016), Some(&tap));
        }
        let sampled = start.elapsed() / ITERS;
        println!("rig tick (1000 px, canvas spread 3): {sampled:?}");
        assert!(
            sampled < std::time::Duration::from_millis(1),
            "canvas-sampling rig tick for 1000 px took {sampled:?}, budget is 1 ms"
        );
        assert_eq!(
            rt.positions_recomputed(),
            3,
            "a content swap must not invalidate the positions cache"
        );
    }
}
