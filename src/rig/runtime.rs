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

use std::any::Any;
use std::collections::HashMap;
use std::hash::{Hash, Hasher};
use std::sync::Arc;

use crate::rig::color::Rgb;
use crate::rig::effects::shared::rows::RowView;
use crate::rig::effects::{
    DynStateful, EffectInput, EffectRef, FixtureFrame, Params, palettes, render_content,
    render_effect,
};
use crate::rig::mapper::{
    PackReport, PixelPos, build_rig_frames_at, inward_direction, panel_row_reversed,
    pixel_positions,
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
///
/// `rows` (010-T0.3) is the same geometry split into physical rows, the
/// form a booth effect reads it in (`EffectInput::rows`). It lives on the
/// frame slot rather than only in the runtime's cache for one concrete
/// reason: `tick` hands `&slot.positions` to a `&mut self` method, so a
/// second slice borrowed out of `self.cache` at the same time would not
/// compile — `slot` is disjoint from `self`, the cache is not. Keeping the
/// rows beside the positions reuses the same `Vec` frame to frame (no
/// steady-state allocation) and lets the stage overlay read them too.
#[derive(Debug, Clone, PartialEq)]
pub struct FixturePixels {
    pub id: RigFixtureId,
    pub positions: Vec<PixelPos>,
    /// Physical rows of `positions`/`colors`, in wired order; empty for a
    /// fixture with no pixels. Lengths always sum to `colors.len()`.
    pub rows: Vec<RowView>,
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
            rows: Vec::new(),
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
    /// 010-T0.3 — the same pixels split into physical rows
    /// (`EffectInput::rows`), recomputed with `positions` under the same
    /// fingerprint: `Strip` → one row, `Panel` → one row per panel row
    /// (`reversed` per [`panel_row_reversed`]), `Rows` → its spans laid out
    /// cumulatively, `Group` → none.
    rows: Vec<RowView>,
    /// Unit vector the `inset` param shifts sample points along
    /// ([`inward_direction`]). Cached *with* the positions: it is pure
    /// geometry (kind + placement), so the strip-normal trig runs only when
    /// the fingerprint changes, never on a content edit.
    inward: [f32; 2],
    /// The fixture's `placement.pos` — the pivot `scale` works about.
    centre: [f32; 2],
}

// ---------------------------------------------------------------------------
// Stateful-effect slots (010-T0.2)
// ---------------------------------------------------------------------------

/// One fixture's live state for a stateful effect (`EffectRef::Stateful`,
/// spec 010 §A1): the type-erased `StepEffect::State` the runtime owns on
/// the effect's behalf, plus what it was created for.
///
/// **Lifetime**: created lazily the first frame the fixture runs a stateful
/// effect, recreated whenever `effect_id` or the pixel count changes (a cue
/// that recalls another effect is a hard cut; a strip that grew has nothing
/// meaningful to continue from), and evicted when the fixture is disabled,
/// removed, or stops running *this* effect — see the `retain` in
/// [`RigRuntime::tick`].
struct EffectSlot {
    /// The effect this state belongs to. Not just the *variant*: reusing a
    /// Comet trail as a Strokes pool is the exact bug this field exists to
    /// prevent.
    effect_id: String,
    /// Pixel count the state was created for.
    n: usize,
    /// `StepEffect::State`, boxed by `DynStateful::new_state`.
    state: Box<dyn Any + Send>,
    /// `t_secs` of this slot's previous step — `EffectInput::prev_t_secs`.
    /// Equal to `t_secs` on the slot's first frame, which is what keeps
    /// every edge helper silent there.
    prev_t: f32,
    /// 011-T0.5 — the beat count of this slot's previous step —
    /// `EffectInput::prev_beats`. Stored, never derived from `prev_t × bpm`
    /// (a tempo step would otherwise fake a jump in `crossed`).
    prev_beats: f64,
    /// Has this slot's panic already been logged? A panicking effect must
    /// not write 60 warnings a second; cleared with the slot itself.
    warned: bool,
}

impl EffectSlot {
    fn new(
        e: &'static dyn DynStateful,
        effect_id: &str,
        n: usize,
        t_secs: f32,
        beats: f64,
    ) -> Self {
        Self {
            effect_id: effect_id.to_string(),
            n,
            state: e.new_state(),
            prev_t: t_secs,
            prev_beats: beats,
            warned: false,
        }
    }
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
        // 010-T0.3 — every `RowSpan` field, floats by `to_bits` and `y` as
        // an `Option` (a row that gains an explicit `y` of `0.0` changes
        // the *whole* fixture's vertical regime, so `None` and `Some(0.0)`
        // must fingerprint differently).
        FixtureKind::Rows { rows } => {
            3u8.hash(&mut h);
            rows.len().hash(&mut h);
            for row in rows {
                row.len.hash(&mut h);
                row.reverse.hash(&mut h);
                row.x.to_bits().hash(&mut h);
                match row.y {
                    Some(y) => {
                        1u8.hash(&mut h);
                        y.to_bits().hash(&mut h);
                    }
                    None => 0u8.hash(&mut h),
                }
            }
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

/// 010-T0.3 — a fixture's pixels split into physical rows, in wired order
/// (`EffectInput::rows`, spec 010 §A2).
///
/// The lengths always sum to `pixel_count()`, which is what
/// `shared::rows_or_single`'s degrade rule checks — a fixture whose rows do
/// not add up gets one row covering everything instead, and that must be a
/// bug here rather than a routine outcome.
///
/// - **Strip** — one row, `reversed` from the strip's own `reverse`.
/// - **Panel** — one row per panel row, `cols` wide, in wiring order.
///   Which of them run right-to-left comes from
///   [`panel_row_reversed`] (i.e. from `panel_cell_for_index` plus the
///   origin corner), never from a second reading of the serpentine rule.
/// - **Rows** — the configured spans, laid out cumulatively.
/// - **Group** — none: a group has no per-pixel stage geometry at all.
fn row_views(fixture: &RigFixture) -> Vec<RowView> {
    match &fixture.kind {
        FixtureKind::Strip { count, reverse } => {
            if *count == 0 {
                return Vec::new();
            }
            vec![RowView {
                start: 0,
                len: usize::from(*count),
                reversed: *reverse,
            }]
        }
        FixtureKind::Panel { cols, rows, .. } => {
            if *cols == 0 || *rows == 0 {
                return Vec::new();
            }
            let cols = usize::from(*cols);
            (0..*rows)
                .map(|r| RowView {
                    start: usize::from(r) * cols,
                    len: cols,
                    reversed: panel_row_reversed(&fixture.kind, r),
                })
                .collect()
        }
        FixtureKind::Rows { rows } => {
            let mut start = 0usize;
            rows.iter()
                .map(|row| {
                    let view = RowView {
                        start,
                        len: usize::from(row.len),
                        reversed: row.reverse,
                    };
                    start += view.len;
                    view
                })
                .collect()
        }
        FixtureKind::Group { .. } => Vec::new(),
    }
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
    /// 009-T5.3 — pack counter for `Transfer.dither`'s ordered offset.
    pack_seq: u64,
    /// 009-T5.4a — per-fixture scratch map of a strip effect's
    /// `Modulator` params resolved at this frame's clock
    /// (`modulators::resolve_params_into`). Keyed by fixture so each map
    /// keeps its key set frame to frame: the steady state writes values in
    /// place and allocates nothing. Evicted with the positions cache.
    resolved: HashMap<RigFixtureId, HashMap<String, f32>>,
    /// 010-T0.2 — per-fixture state for stateful effects
    /// (`EffectRef::Stateful`). The effect struct itself is a shared unit
    /// type; everything that changes between frames — a trail, a particle
    /// pool, a director's mode machine — lives here, one [`EffectSlot`] per
    /// fixture, keyed exactly like [`Self::smoothing`] and [`Self::resolved`]
    /// and evicted on the same scan. `RigRuntime` is the *only* place a
    /// stateful effect's state persists; `render_effect` (preview, tests)
    /// steps a fresh one and throws it away.
    effect_state: HashMap<RigFixtureId, EffectSlot>,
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

    /// How many fixtures currently hold a stateful effect's state slot.
    /// Test hook for the slot lifetime rules (created lazily, reset on
    /// effect-id / pixel-count change, evicted on disable / remove /
    /// content change).
    #[cfg(test)]
    pub fn effect_state_len(&self) -> usize {
        self.effect_state.len()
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
        let mut effect_fixtures = 0usize;
        // 010-T0.2 — how many fixtures ran a *stateful* effect this frame
        // (blackout included: those still step). Size guard for the
        // `effect_state` eviction scan, exactly like `sampled`.
        let mut stateful_fixtures = 0usize;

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
                // 010-T0.3 — rows are the same geometry, so they ride the
                // same fingerprint and are never recomputed on their own.
                entry.rows = row_views(fixture);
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
            slot.rows.clear();
            slot.rows.extend_from_slice(&entry.rows);

            // --- colours: blackout, then tap sampling, then content ---
            if self.blackout {
                slot.colors.clear();
                slot.colors.resize(n, Rgb(0, 0, 0));
                // 010-T0.2 — a stateful effect is **stepped and discarded**
                // while blacked out, not skipped: trails decay, pools drain
                // and beat edges are consumed in time, so releasing blackout
                // resumes a coherent picture instead of a burst of queued
                // spawns from a state frozen minutes ago. The step writes
                // into `slot.colors`; the fill below throws it away.
                if let FixtureContent::Effect {
                    effect_id,
                    params,
                    palette,
                } = &fixture.content
                {
                    if let Some(EffectRef::Stateful(e)) = crate::rig::effects::find(effect_id) {
                        effect_fixtures += 1;
                        stateful_fixtures += 1;
                        let mut per_fixture = *input;
                        per_fixture.seed = fixture.id.0;
                        per_fixture.positions = &slot.positions;
                        per_fixture.rows = &slot.rows;
                        per_fixture.frame = FixtureFrame::from(&fixture.placement);
                        self.step_stateful(
                            e,
                            fixture.id,
                            effect_id,
                            params,
                            palette,
                            n,
                            &per_fixture,
                            dt,
                            &mut slot.colors,
                        );
                    }
                }
                slot.colors.fill(Rgb(0, 0, 0));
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
                // 009-T1.2 — hand patterns this fixture's geometry.
                // `slot.positions` (read) and `slot.colors` (written) are
                // disjoint fields; a `Group` has no positions and so an
                // empty slice, which patterns treat as "degrade to 1D".
                per_fixture.positions = &slot.positions;
                // 010-T0.3 — row geometry, for the stateful path below and
                // for any stateless effect that asks (through
                // `shared::rows_or_single`, never by indexing).
                per_fixture.rows = &slot.rows;
                per_fixture.frame = FixtureFrame::from(&fixture.placement);
                if let FixtureContent::Effect {
                    effect_id,
                    params,
                    palette,
                } = &fixture.content
                {
                    effect_fixtures += 1;
                    slot.colors.clear();
                    slot.colors.resize(n, Rgb::default());
                    match crate::rig::effects::find(effect_id) {
                        // 010-T0.2 — the live stateful path: this fixture's
                        // slot, stepped once, panic-guarded.
                        Some(EffectRef::Stateful(e)) => {
                            stateful_fixtures += 1;
                            self.step_stateful(
                                e,
                                fixture.id,
                                effect_id,
                                params,
                                palette,
                                n,
                                &per_fixture,
                                dt,
                                &mut slot.colors,
                            );
                        }
                        // Stateless, or an unknown id — `render_effect`
                        // keeps its `"rainbow"` fallback for the latter.
                        _ => {
                            // 009-T5.4a — resolve the Modulator params at
                            // this frame's musical time into the fixture's
                            // scratch map.
                            let resolved = self.resolved.entry(fixture.id).or_default();
                            crate::modulators::resolve_params_into(
                                params,
                                per_fixture.time_sample(),
                                resolved,
                            );
                            render_effect(
                                effect_id,
                                palette,
                                resolved,
                                &per_fixture,
                                &mut slot.colors,
                            );
                        }
                    }
                } else {
                    render_content(&fixture.content, n, &per_fixture, &mut slot.colors);
                }
            }
        }

        // Drop cache entries for fixtures that no longer exist (or were
        // disabled): bounded by the fixture count, so the linear scan is
        // cheaper than maintaining a second index.
        if self.cache.len() > frame.fixtures.len() {
            let cache = &mut self.cache;
            cache.retain(|id, _| rig.fixtures.iter().any(|fx| fx.enabled && fx.id == *id));
        }
        // 009-T5.4a — and for the resolved-params scratch maps: a fixture
        // that stopped being an `Effect` drops its map.
        if self.resolved.len() > effect_fixtures {
            let resolved = &mut self.resolved;
            resolved.retain(|id, _| {
                rig.fixtures.iter().any(|fx| {
                    fx.enabled
                        && fx.id == *id
                        && matches!(fx.content, FixtureContent::Effect { .. })
                })
            });
        }
        // 010-T0.2 — and for the stateful slots, with the strictest
        // predicate of the three: the fixture must still be enabled, still
        // be an `Effect`, still be running **this** effect id, and that id
        // must still resolve to a stateful effect. The `resolved` predicate
        // above is variant-only; copying it here would hand Comet's trail to
        // Strokes the frame the operator switches effect.
        if self.effect_state.len() > stateful_fixtures {
            let effect_state = &mut self.effect_state;
            effect_state.retain(|id, state_slot| {
                rig.fixtures.iter().any(|fx| {
                    fx.enabled
                        && fx.id == *id
                        && matches!(
                            &fx.content,
                            FixtureContent::Effect { effect_id, .. }
                                if *effect_id == state_slot.effect_id
                                    && matches!(
                                        crate::rig::effects::find(effect_id),
                                        Some(EffectRef::Stateful(_))
                                    )
                        )
                })
            });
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
        // 009-T5.3 — one pack number per tick drives the temporal dither.
        frame.report = build_rig_frames_at(rig, &self.scratch, self.pack_seq);
        self.pack_seq = self.pack_seq.wrapping_add(1);
        for (fp, (_, colors)) in frame.fixtures.iter_mut().zip(self.scratch.drain(..)) {
            fp.colors = colors;
        }

        self.last_frame = Some(arc);
        self.last_frame.as_deref().expect("just stored")
    }

    /// 010-T0.2 — step one stateful effect into `out`, keeping (and, when
    /// it is wrong for this effect, rebuilding) the fixture's state slot.
    ///
    /// `input` is the per-fixture input `tick` already filled with seed,
    /// positions and placement; `dt` is the tick's one clamped frame delta
    /// (`0..0.25 s`), shared by every fixture so a stall costs the same
    /// everywhere. The slot supplies `prev_t_secs`, and a slot created this
    /// frame gets `dt_secs = 0.0` — no trail decays and no edge fires on a
    /// fixture's first frame.
    ///
    /// ## Why the `catch_unwind`
    ///
    /// Same principle the render thread already holds to
    /// (`show_day::panic_restore`, `src/render/CLAUDE.md` §"Show-day frame
    /// wrapper"): **a bug in one effect must not take the show down**. A
    /// ported ring buffer that indexes one past its head kills a wedding at
    /// midnight otherwise. On a panic the slot's state is replaced with a
    /// fresh one, this fixture goes black for the frame, and the failure is
    /// logged **once** per slot — at 60 Hz a per-frame warning is its own
    /// outage.
    ///
    /// This does nothing under `panic = "abort"`, which the `release-show`
    /// profile sets: the wrapper protects `dev` and plain `release`. The
    /// show-day mitigation for `release-show` is upstream — every ported
    /// effect must pass the `n ∈ {0, 1, 60, 1000}` contract tests, which is
    /// what the `StepEffect` "no panic at any `out.len()`" clause is for.
    #[allow(clippy::too_many_arguments)]
    fn step_stateful(
        &mut self,
        e: &'static dyn DynStateful,
        fixture_id: RigFixtureId,
        effect_id: &str,
        params: &crate::modulators::ModParams,
        palette: &str,
        n: usize,
        input: &EffectInput,
        dt: f32,
        out: &mut [Rgb],
    ) {
        // 009-T5.4a — the same per-fixture scratch map the stateless path
        // uses; `self.resolved` and `self.effect_state` are disjoint fields,
        // so both borrows live at once and the state is never cloned.
        let resolved = self.resolved.entry(fixture_id).or_default();
        crate::modulators::resolve_params_into(params, input.time_sample(), resolved);

        // A slot for another effect, or for another pixel count, is not
        // state to continue from: rebuild it. `fresh` then suppresses this
        // frame's `dt`, so the effect starts from a standstill.
        let mut fresh = false;
        let state_slot = match self.effect_state.entry(fixture_id) {
            std::collections::hash_map::Entry::Occupied(o) => {
                let state_slot = o.into_mut();
                if state_slot.effect_id != effect_id || state_slot.n != n {
                    *state_slot = EffectSlot::new(e, effect_id, n, input.t_secs, input.beats);
                    fresh = true;
                }
                state_slot
            }
            std::collections::hash_map::Entry::Vacant(v) => {
                fresh = true;
                v.insert(EffectSlot::new(e, effect_id, n, input.t_secs, input.beats))
            }
        };

        let mut per_fixture = *input;
        per_fixture.dt_secs = if fresh { 0.0 } else { dt };
        per_fixture.prev_t_secs = state_slot.prev_t;
        per_fixture.prev_beats = state_slot.prev_beats;
        // `input.rows` already carries this fixture's row views (010-T0.3);
        // `tick` filled them from the positions cache alongside `positions`.

        let pal =
            palettes::find(palette).expect("palettes::find always falls back to a builtin palette");
        let resolved_params = Params::new(resolved);
        let state = &mut state_slot.state;
        let outcome = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            e.step_dyn(state, &per_fixture, &resolved_params, pal, out);
        }));
        if outcome.is_err() {
            state_slot.state = e.new_state();
            out.fill(Rgb(0, 0, 0));
            if !state_slot.warned {
                state_slot.warned = true;
                tracing::warn!(
                    fixture = fixture_id.0,
                    effect = effect_id,
                    "rig: stateful effect panicked; state reset and fixture blacked out \
                     (logged once per slot)"
                );
            }
        }
        state_slot.prev_t = input.t_secs;
        state_slot.prev_beats = input.beats;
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
            rows: Vec::new(),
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
            ..crate::rig::effects::EffectInput::STILL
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
                transfer: crate::rig::schema::Transfer::LEGACY,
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

    /// 009-T5.4a — a strip-effect param bound to a modulator is resolved
    /// per tick at the input's musical time, into a per-fixture scratch map
    /// whose keys are reused (no per-frame key allocation), and the map is
    /// evicted when the fixture stops being an `Effect`.
    #[test]
    fn modulated_strip_params_resolve_per_tick_without_reallocating() {
        use crate::modulators::Modulator;
        let mut fx = strip(1, 16, 1);
        let mut params = crate::modulators::statics([("speed", 0.0)]);
        // Brightness swings 0 → 1 over a 2 s sine.
        params.insert(
            "brightness".into(),
            Modulator::Sine {
                period_s: 2.0,
                amp: 0.5,
                phase: 0.0,
                offset: 0.5,
            },
        );
        fx.content = FixtureContent::Effect {
            effect_id: "amber_swirl".into(),
            params,
            palette: "amber".into(),
        };
        let mut rig = rig_with(vec![fx]);
        let mut rt = RigRuntime::new();
        let lum = |f: &RigFrame| {
            f.fixtures[0]
                .colors
                .iter()
                .map(|c| u32::from(c.0) + u32::from(c.1) + u32::from(c.2))
                .sum::<u32>()
        };
        let a = lum(rt.tick(&rig, &input(0.5), None)); // sine peak
        let key_ptrs = |rt: &RigRuntime| {
            let mut v: Vec<usize> = rt.resolved[&RigFixtureId(1)]
                .keys()
                .map(|k| k.as_ptr() as usize)
                .collect();
            v.sort_unstable();
            v
        };
        let before = key_ptrs(&rt);
        let b = lum(rt.tick(&rig, &input(1.5), None)); // sine trough
        assert!(a > b, "the bound param moved the output: {a} vs {b}");
        assert_eq!(key_ptrs(&rt), before, "steady state reuses the key strings");
        assert_eq!(
            rt.resolved[&RigFixtureId(1)]["brightness"],
            Modulator::Sine {
                period_s: 2.0,
                amp: 0.5,
                phase: 0.0,
                offset: 0.5
            }
            .value_at(crate::modulators::TimeSample::constant_tempo(1.5, 120.0))
        );
        rig.fixtures[0].content = FixtureContent::Solid { rgb: [1, 2, 3] };
        rt.tick(&rig, &input(2.0), None);
        assert!(rt.resolved.is_empty(), "evicted with the Effect content");
    }

    /// 009-T5.3 — a dithered fixture's bytes step with the tick counter,
    /// average to the curve over four ticks, and blackout stays black.
    #[test]
    fn dithered_fixture_steps_per_tick_and_blackout_stays_black() {
        let mut fx = strip(1, 4, 1);
        fx.content = FixtureContent::Solid { rgb: [9, 9, 9] };
        fx.patch.transfer = crate::rig::schema::Transfer {
            gamma: 2.2,
            dither: true,
        };
        let rig = rig_with(vec![fx]);
        let mut rt = RigRuntime::new();
        let mut firsts = Vec::new();
        for k in 0..4 {
            let f = rt.tick(&rig, &input(k as f32 * 0.016), None);
            firsts.push(f.report.frames[0].data[0]);
        }
        let mean = firsts.iter().map(|&b| f32::from(b)).sum::<f32>() / 4.0;
        let exact = 255.0 * (9.0_f32 / 255.0).powf(2.2);
        assert!(
            (mean - exact).abs() <= 0.125 + 1e-4,
            "{firsts:?} vs {exact}"
        );
        assert!(firsts.iter().any(|&b| b != firsts[0]), "{firsts:?} steps");
        rt.set_blackout(true);
        for k in 0..4 {
            let f = rt.tick(&rig, &input(1.0 + k as f32 * 0.016), None);
            assert!(f.report.frames[0].data.iter().all(|&b| b == 0));
        }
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

    // -----------------------------------------------------------------
    // 010-T0.2 — stateful effect slots
    // -----------------------------------------------------------------

    /// A strip running the test-only stateful effect
    /// (`effects::test_stateful::TestCounter`, id `"__test_counter"`,
    /// visible to `effects::find` but never to the picker's `registry`).
    /// It paints its own step count into the red channel, so the frame
    /// says how often the *same* state has been stepped.
    fn counter_strip(id: u64, count: u16, params: &[(&str, f32)]) -> RigFixture {
        let mut fx = strip(id, count, 1);
        fx.content = FixtureContent::Effect {
            effect_id: "__test_counter".into(),
            params: crate::modulators::statics(params.iter().copied()),
            palette: "amber".into(),
        };
        fx
    }

    /// `(dt_secs, prev_t_secs)` the counter saw on its most recent step.
    fn last_step() -> (f32, f32) {
        crate::rig::effects::test_stateful::LAST_STEP.with(|c| c.get())
    }

    /// 010-T0.3 — `EffectInput::rows` the counter saw on its most recent
    /// step: the row table the runtime derived from the fixture's geometry.
    fn last_rows() -> Vec<RowView> {
        crate::rig::effects::test_stateful::LAST_ROWS.with(|c| c.borrow().clone())
    }

    fn view(start: usize, len: usize, reversed: bool) -> RowView {
        RowView {
            start,
            len,
            reversed,
        }
    }

    /// The booth canvas through the real `tick`: 272 px in three rows, the
    /// wire order `[150, 88, 34]`, handed to the effect as cumulative
    /// `RowView`s. This is what 010's whole row-geometry path exists for.
    #[test]
    fn stateful_booth_rows_reach_the_effect() {
        let mut fx = counter_strip(1, 0, &[]);
        fx.kind = FixtureKind::booth_rows();
        let rig = rig_with(vec![fx]);
        let mut rt = RigRuntime::new();

        let frame = rt.tick(&rig, &input(0.0), None);
        assert_eq!(frame.fixtures[0].colors.len(), 272);
        assert_eq!(
            frame.fixtures[0].rows,
            vec![
                view(0, 150, false),
                view(150, 88, false),
                view(238, 34, false)
            ]
        );
        assert_eq!(
            last_rows(),
            vec![
                view(0, 150, false),
                view(150, 88, false),
                view(238, 34, false)
            ]
        );
        // The degrade rule must *not* fire: the rows add up to the pixel
        // count, so `rows_or_single` hands the effect the real geometry.
        let total: usize = last_rows().iter().map(|r| r.len).sum();
        assert_eq!(total, 272);
    }

    /// A strip is one row, carrying its own `reverse`; a panel is one row
    /// per panel row, and which of them run right-to-left comes from
    /// `mapper::panel_row_reversed` — for a `Serpentine` panel wired from
    /// `TopLeft`, that is the odd rows, so a 4x3 panel reverses the middle
    /// one only.
    #[test]
    fn stateful_strip_and_panel_row_views() {
        let mut fx = counter_strip(1, 6, &[]);
        fx.kind = FixtureKind::Strip {
            count: 6,
            reverse: true,
        };
        let rig = rig_with(vec![fx]);
        let mut rt = RigRuntime::new();
        rt.tick(&rig, &input(0.0), None);
        assert_eq!(last_rows(), vec![view(0, 6, true)]);

        let mut fx = counter_strip(2, 0, &[]);
        fx.kind = FixtureKind::Panel {
            cols: 4,
            rows: 3,
            wiring: crate::rig::schema::Wiring::Serpentine,
            origin: crate::rig::schema::PanelOrigin::TopLeft,
        };
        let rig = rig_with(vec![fx]);
        let mut rt = RigRuntime::new();
        let frame = rt.tick(&rig, &input(0.0), None);
        assert_eq!(frame.fixtures[0].colors.len(), 12);
        assert_eq!(
            last_rows(),
            vec![view(0, 4, false), view(4, 4, true), view(8, 4, false)],
            "serpentine from the top-left: the odd row runs back"
        );

        // A `Group` has no geometry at all, so no rows — and the effect
        // degrades to a single row through `rows_or_single`.
        let mut fx = counter_strip(3, 0, &[]);
        fx.kind = FixtureKind::Group { group_id: 1 };
        let rig = rig_with(vec![fx]);
        let mut rt = RigRuntime::new();
        let frame = rt.tick(&rig, &input(0.0), None);
        assert!(frame.fixtures[0].rows.is_empty());
        assert!(last_rows().is_empty());
    }

    /// Rows ride the positions fingerprint: a `RowSpan` edit recomputes
    /// both, a content edit recomputes neither.
    #[test]
    fn rows_ride_the_geometry_fingerprint() {
        use crate::rig::schema::RowSpan;

        let mut fx = counter_strip(1, 0, &[]);
        fx.kind = FixtureKind::Rows {
            rows: vec![RowSpan {
                len: 4,
                reverse: false,
                x: 0.0,
                y: None,
            }],
        };
        let mut rig = rig_with(vec![fx]);
        let mut rt = RigRuntime::new();
        rt.tick(&rig, &input(0.0), None);
        rt.tick(&rig, &input(0.1), None);
        assert_eq!(rt.positions_recomputed(), 1);

        // `y: None` -> `Some(0.0)` moves nothing on a one-row fixture but
        // *does* change the placement regime, so it must invalidate.
        rig.fixtures[0].kind = FixtureKind::Rows {
            rows: vec![RowSpan {
                len: 4,
                reverse: false,
                x: 0.0,
                y: Some(0.0),
            }],
        };
        rt.tick(&rig, &input(0.2), None);
        assert_eq!(rt.positions_recomputed(), 2);

        rig.fixtures[0].kind = FixtureKind::Rows {
            rows: vec![RowSpan {
                len: 4,
                reverse: true,
                x: 0.0,
                y: Some(0.0),
            }],
        };
        rt.tick(&rig, &input(0.3), None);
        assert_eq!(rt.positions_recomputed(), 3);
        assert_eq!(last_rows(), vec![view(0, 4, true)]);
    }

    /// The step count the counter painted for fixture `i` of `frame`.
    fn steps(frame: &RigFrame, i: usize) -> u8 {
        let c = frame.fixtures[i].colors[0];
        assert!(
            frame.fixtures[i].colors.iter().all(|&p| p == c),
            "the counter paints every pixel the same"
        );
        c.0
    }

    fn near(a: f32, b: f32) -> bool {
        (a - b).abs() < 1e-6
    }

    /// The slot is the whole point: the same state is handed back every
    /// frame, and the time it is told about is *this fixture's* — `dt` 0
    /// and `prev == t` on the first frame (so no edge helper fires there),
    /// the real deltas afterwards.
    #[test]
    fn stateful_slot_persists_across_ticks() {
        let rig = rig_with(vec![counter_strip(1, 4, &[])]);
        let mut rt = RigRuntime::new();

        assert_eq!(steps(rt.tick(&rig, &input(0.0), None), 0), 1);
        assert_eq!(last_step(), (0.0, 0.0), "first frame: dt 0, prev == t");
        assert_eq!(rt.effect_state_len(), 1);

        assert_eq!(steps(rt.tick(&rig, &input(0.1), None), 0), 2);
        let (dt, prev) = last_step();
        assert!(near(dt, 0.1) && near(prev, 0.0), "{dt} {prev}");

        assert_eq!(steps(rt.tick(&rig, &input(0.25), None), 0), 3);
        let (dt, prev) = last_step();
        assert!(near(dt, 0.15) && near(prev, 0.1), "{dt} {prev}");
    }

    /// A cue that recalls another effect is a hard cut: the slot is not
    /// recycled, it is rebuilt — and while the fixture runs a *stateless*
    /// effect it holds no slot at all. The eviction predicate has to read
    /// the effect id for this; the variant-only `resolved` predicate would
    /// keep the old state alive under the new effect.
    #[test]
    fn stateful_slot_resets_on_effect_id_change() {
        let mut rig = rig_with(vec![counter_strip(1, 4, &[])]);
        let mut rt = RigRuntime::new();
        assert_eq!(steps(rt.tick(&rig, &input(0.0), None), 0), 1);
        assert_eq!(steps(rt.tick(&rig, &input(0.1), None), 0), 2);

        rig.fixtures[0].content = FixtureContent::Effect {
            effect_id: "rainbow".into(),
            params: crate::modulators::statics([("speed", 0.0)]),
            palette: "amber".into(),
        };
        rt.tick(&rig, &input(0.2), None);
        assert_eq!(rt.effect_state_len(), 0, "a stateless effect keeps no slot");

        rig.fixtures[0] = counter_strip(1, 4, &[]);
        assert_eq!(
            steps(rt.tick(&rig, &input(0.3), None), 0),
            1,
            "back on the counter: a fresh state, not the one from 0.1 s"
        );
        assert!(
            near(last_step().0, 0.0),
            "a slot created this frame gets dt 0"
        );
    }

    /// A strip that grew has nothing meaningful to continue from — every
    /// per-pixel buffer in the state is the wrong length.
    #[test]
    fn stateful_slot_resets_on_pixel_count_change() {
        let mut rig = rig_with(vec![counter_strip(1, 4, &[])]);
        let mut rt = RigRuntime::new();
        assert_eq!(steps(rt.tick(&rig, &input(0.0), None), 0), 1);
        assert_eq!(steps(rt.tick(&rig, &input(0.1), None), 0), 2);

        rig.fixtures[0].kind = FixtureKind::Strip {
            count: 8,
            reverse: false,
        };
        let frame = rt.tick(&rig, &input(0.2), None);
        assert_eq!(frame.fixtures[0].colors.len(), 8);
        assert_eq!(steps(frame, 0), 1, "restarted at the new length");
        assert_eq!(rt.effect_state_len(), 1, "rebuilt in place, not evicted");
    }

    /// Dragging a slider must not wipe a trail: params are resolved per
    /// frame, the slot is not keyed on them.
    #[test]
    fn stateful_slot_survives_param_edit() {
        let mut rig = rig_with(vec![counter_strip(1, 4, &[("brightness", 0.2)])]);
        let mut rt = RigRuntime::new();
        assert_eq!(steps(rt.tick(&rig, &input(0.0), None), 0), 1);
        assert_eq!(steps(rt.tick(&rig, &input(0.1), None), 0), 2);

        if let FixtureContent::Effect { params, .. } = &mut rig.fixtures[0].content {
            params.insert(
                "brightness".into(),
                crate::modulators::Modulator::Static(0.9),
            );
        }
        assert_eq!(steps(rt.tick(&rig, &input(0.2), None), 0), 3);
        assert_eq!(rt.effect_state_len(), 1);
    }

    /// Disabled counts as gone (a disabled fixture is not in the frame
    /// either), and so does removed — the slot must not be waiting to be
    /// resumed from minutes-old state.
    #[test]
    fn stateful_slot_evicted_when_fixture_disabled_or_removed() {
        let mut rig = rig_with(vec![counter_strip(1, 4, &[]), counter_strip(2, 4, &[])]);
        rig.fixtures[1].patch.start_channel = 100;
        let mut rt = RigRuntime::new();

        rt.tick(&rig, &input(0.0), None);
        assert_eq!(rt.effect_state_len(), 2);

        rig.fixtures[1].enabled = false;
        rt.tick(&rig, &input(0.1), None);
        assert_eq!(rt.effect_state_len(), 1);

        rig.fixtures[1].enabled = true;
        let frame = rt.tick(&rig, &input(0.2), None);
        assert_eq!(steps(frame, 1), 1, "re-enabled starts over");
        assert_eq!(steps(frame, 0), 3, "its neighbour kept counting");

        rig.fixtures.remove(1);
        rt.tick(&rig, &input(0.3), None);
        assert_eq!(rt.effect_state_len(), 1);

        rig.fixtures[0].content = FixtureContent::Solid { rgb: [1, 2, 3] };
        rt.tick(&rig, &input(0.4), None);
        assert_eq!(rt.effect_state_len(), 0);
    }

    /// Blackout **steps and discards**: the pixels go black, but time keeps
    /// passing inside the effect, so releasing `B` resumes a coherent
    /// picture instead of replaying a minute of queued spawns.
    #[test]
    fn blackout_steps_and_discards() {
        let rig = rig_with(vec![counter_strip(1, 4, &[])]);
        let mut rt = RigRuntime::new();
        assert_eq!(steps(rt.tick(&rig, &input(0.0), None), 0), 1);

        rt.set_blackout(true);
        let frame = rt.tick(&rig, &input(0.1), None);
        assert!(
            frame.fixtures[0].colors.iter().all(|&c| c == Rgb(0, 0, 0)),
            "dark on the stage and on the wire"
        );
        assert!(
            frame
                .report
                .frames
                .iter()
                .all(|u| u.data.iter().all(|&b| b == 0)),
            "and in the packed universe"
        );
        let (dt, prev) = last_step();
        assert!(near(dt, 0.1) && near(prev, 0.0), "the effect still stepped");
        rt.tick(&rig, &input(0.2), None);

        rt.set_blackout(false);
        assert_eq!(
            steps(rt.tick(&rig, &input(0.3), None), 0),
            4,
            "three dark frames advanced the state, they were not skipped"
        );
        assert_eq!(rt.effect_state_len(), 1);
    }

    /// The show-day contract, the rig half of it: a panic inside a
    /// stateful effect drops that fixture's frame, not the show. The slot
    /// stays (with a fresh state), the fixture goes black, and the next
    /// frame starts over from `Default`.
    #[test]
    fn stateful_step_panic_does_not_propagate() {
        let mut rig = rig_with(vec![counter_strip(1, 4, &[("panic", 1.0)])]);
        let mut rt = RigRuntime::new();

        let frame = rt.tick(&rig, &input(0.0), None);
        assert!(
            frame.fixtures[0].colors.iter().all(|&c| c == Rgb(0, 0, 0)),
            "a panicking effect's fixture is black, not stale"
        );
        assert_eq!(rt.effect_state_len(), 1, "the slot survives the panic");
        // Twice, to exercise the warn-once flag (and prove the second
        // panic is caught just as cleanly).
        rt.tick(&rig, &input(0.1), None);

        if let FixtureContent::Effect { params, .. } = &mut rig.fixtures[0].content {
            params.insert("panic".into(), crate::modulators::Modulator::Static(0.0));
        }
        assert_eq!(
            steps(rt.tick(&rig, &input(0.2), None), 0),
            1,
            "the state was replaced on the panic, so it counts from 1"
        );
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

        // --- phase 3 (009-T1.8): the same 1000 px running `amber_swirl`
        // with distortion on — the most expensive pattern path (atan2 +
        // cos + a 2-octave fbm per pixel) through real stage geometry.
        let mut swirl_rig = rig.clone();
        for fx in &mut swirl_rig.fixtures {
            fx.content = FixtureContent::Effect {
                effect_id: "amber_swirl".into(),
                params: crate::modulators::statics([("distort", 0.3)]),
                palette: "amber".into(),
            };
        }
        for i in 0..10 {
            rt.tick(&swirl_rig, &input(5.0 + i as f32 * 0.016), None);
        }
        let start = std::time::Instant::now();
        for i in 0..ITERS {
            rt.tick(&swirl_rig, &input(5.2 + i as f32 * 0.016), None);
        }
        let swirl = start.elapsed() / ITERS;
        println!("rig tick (1000 px, amber_swirl distort 0.3): {swirl:?}");
        assert!(
            swirl < std::time::Duration::from_millis(1),
            "amber_swirl rig tick for 1000 px took {swirl:?}, budget is 1 ms"
        );

        // --- phase 4 (010-T2.3a): the six booth children at 1000 px ------
        //
        // A `Rows [400, 300, 200, 100]` fixture — 1000 px on one wire,
        // rolling over six universes at 170 px each — running each child in
        // turn with a scripted kick on every beat, so the spark pools,
        // phosphor trails and pulse rings are populated rather than idling
        // empty. Comet goes first: it is the heaviest child today (a
        // full-length phosphor trail, a gap-free sweep and `blur1d(…, 18)`
        // per row).
        //
        // Phase 5 below (010-T2.3b) is the same fixture under the two
        // directors, measured mid-dissolve.
        let booth_rig = {
            let mut fx = strip(4, 0, 1);
            fx.kind = FixtureKind::Rows {
                rows: [(400u16, -0.45f32), (300, -0.15), (200, 0.15), (100, 0.45)]
                    .into_iter()
                    .map(|(len, y)| crate::rig::schema::RowSpan {
                        len,
                        reverse: false,
                        x: 0.0,
                        y: Some(y),
                    })
                    .collect(),
            };
            fx.patch.universe = 1;
            fx.content = FixtureContent::default();
            Rig {
                universes: (1..=6)
                    .map(|id| UniverseConfig {
                        id,
                        ..Default::default()
                    })
                    .collect(),
                fixtures: vec![fx],
            }
        };
        assert_eq!(booth_rig.fixtures[0].pixel_count(), 1000);

        // A steady groove on the 120 BPM clock the phases above use: a kick
        // for the first three frames of every beat (30 frames at 60 Hz),
        // one `kick_seq` increment per beat, one `onset_seq` per bar.
        let audio_at = |i: u32| crate::rig::effects::AudioBands {
            kick: i % 30 < 3,
            kick_seq: i / 30,
            onset_seq: i / 120,
            flux_norm: 1.0,
            bass_flux_norm: 1.0,
            level_slow: 0.35,
            bass_env: 0.4,
            bass_base: 0.25,
            ..crate::rig::effects::AudioBands::from_fft_bands(&[
                0.60, 0.50, 0.42, 0.36, 0.30, 0.25, 0.20, 0.17,
            ])
        };
        // A `fn`, not a closure: the returned `EffectInput` borrows `a`, and
        // closure inference cannot tie those two lifetimes together.
        fn booth_input(i: u32, a: &crate::rig::effects::AudioBands) -> EffectInput<'_> {
            let t = 8.0 + i as f32 / 60.0;
            let beats = t * 120.0 / 60.0;
            EffectInput {
                t_secs: t,
                beat_phase: beats.fract(),
                bar_phase: (beats / 4.0).fract(),
                bpm: 120.0,
                audio: Some(a),
                dt_secs: 1.0 / 60.0,
                prev_t_secs: t - 1.0 / 60.0,
                ..crate::rig::effects::EffectInput::STILL
            }
        }

        let mut booth_rt = RigRuntime::new();
        assert_eq!(
            booth_rt
                .tick(&booth_rig, &booth_input(0, &audio_at(0)), None)
                .report
                .frames
                .len(),
            6,
            "1000 px on one wire rolls over six universes"
        );
        for id in [
            "booth_comet",
            "booth_strokes",
            "booth_embers",
            "booth_core",
            "booth_riser",
            "booth_aurora",
        ] {
            let mut r = booth_rig.clone();
            let e = crate::rig::effects::find(id).expect("booth child is registered");
            r.fixtures[0].content = FixtureContent::Effect {
                effect_id: id.into(),
                params: Default::default(),
                palette: e
                    .default_palette()
                    .expect("booth child has a default palette")
                    .into(),
            };
            // Warm the positions cache, the frame buffers and the effect's
            // own pools (a Comet trail is all zeroes on its first frame).
            for i in 0..10 {
                booth_rt.tick(&r, &booth_input(i, &audio_at(i)), None);
            }
            let start = std::time::Instant::now();
            for i in 10..10 + ITERS {
                booth_rt.tick(&r, &booth_input(i, &audio_at(i)), None);
            }
            let mean = start.elapsed() / ITERS;
            println!(
                "rig tick (1000 px, {id:<13}): {:7.1} µs",
                mean.as_secs_f64() * 1e6
            );
            assert!(
                mean < std::time::Duration::from_millis(1),
                "{id} rig tick for 1000 px took {mean:?}, budget is 1 ms"
            );
        }

        // --- phase 5 (010-T2.3b): the directors, mid-dissolve ------------
        //
        // The worst case the family has: during a dissolve a director steps
        // **two** children over the same 1000 px and then blends the
        // outgoing snapshot over the incoming child pixel by pixel. The
        // budget has to hold there, not just on a settled lap.
        //
        // The cut is internal state and the runtime does not expose it, so
        // there is nothing to poll: instead the rig is driven across more
        // than two laps and **every tick is timed**, then the worst
        // one-second sliding window is reported next to the overall mean.
        // VJ 2 runs at `rotate_bars 8` (the minimum) with `phrase_lock` off
        // — cut quantum 16 beats — and `dissolve_beats 6`, so a dissolve is
        // ~2.9 s ≈ 174 ticks and a 60-tick window fits comfortably inside
        // one. 480 ticks of warm-up cover the position cache, the frame
        // buffers, both children's pools and the director's own 4 s
        // settle.
        //
        // Night Arc is measured at `night_pos 0.6` — Weissglut, where the
        // arc's quantum is 16 beats and its dissolve 1 beat, so cuts come
        // thick and fast and the sliding window cannot miss them.
        const WARM: u32 = 480;
        /// Timed ticks — 2000 at 60 Hz = 33 s, more than two 8-bar laps at
        /// 124 BPM (929 ticks each).
        const SPAN: u32 = 2000;
        /// Sliding window, in ticks: one second of show, a third of a
        /// 6-beat dissolve.
        const WIN: usize = 60;

        // 124 BPM: 29 frames per beat at 60 Hz (60·60/124 = 29.03).
        fn dir_audio(i: u32) -> crate::rig::effects::AudioBands {
            crate::rig::effects::AudioBands {
                kick: i % 29 < 3,
                kick_seq: i / 29,
                onset_seq: i / 116,
                flux_norm: 1.0,
                bass_flux_norm: 1.0,
                level_slow: 0.35,
                bass_env: 0.4,
                bass_base: 0.25,
                ..crate::rig::effects::AudioBands::from_fft_bands(&[
                    0.60, 0.50, 0.42, 0.36, 0.30, 0.25, 0.20, 0.17,
                ])
            }
        }
        fn dir_input(i: u32, a: &crate::rig::effects::AudioBands) -> EffectInput<'_> {
            let t = 8.0 + i as f32 / 60.0;
            let beats = t * 124.0 / 60.0;
            EffectInput {
                t_secs: t,
                beat_phase: beats.fract(),
                bar_phase: (beats / 4.0).fract(),
                bpm: 124.0,
                audio: Some(a),
                dt_secs: 1.0 / 60.0,
                prev_t_secs: t - 1.0 / 60.0,
                ..crate::rig::effects::EffectInput::STILL
            }
        }
        /// `(mean over the whole span, mean of the worst `WIN`-tick window)`.
        fn director_perf(rig: &Rig) -> (std::time::Duration, std::time::Duration) {
            let mut rt = RigRuntime::new();
            for i in 0..WARM {
                rt.tick(rig, &dir_input(i, &dir_audio(i)), None);
            }
            // `Instant::now()` costs tens of nanoseconds against a ~100 µs
            // tick, so per-tick timing is free at this resolution and buys
            // a real sliding window rather than fixed blocks that would
            // average a dissolve away.
            let mut ticks = Vec::with_capacity(SPAN as usize);
            for i in WARM..WARM + SPAN {
                let start = std::time::Instant::now();
                rt.tick(rig, &dir_input(i, &dir_audio(i)), None);
                ticks.push(start.elapsed());
            }
            let mean = ticks.iter().sum::<std::time::Duration>() / SPAN;
            let mut window: std::time::Duration = ticks[..WIN].iter().sum();
            let mut worst = window;
            for i in WIN..ticks.len() {
                window += ticks[i];
                window -= ticks[i - WIN];
                worst = worst.max(window);
            }
            (mean, worst / WIN as u32)
        }

        let director_params: [(&str, Vec<(&str, f32)>); 2] = [
            (
                "booth_vj2",
                vec![
                    ("dissolve_beats", 6.0),
                    ("rotate_bars", 8.0),
                    ("phrase_lock", 0.0),
                ],
            ),
            ("booth_night_arc", vec![("night_pos", 0.6)]),
        ];
        for (id, params) in director_params {
            let mut r = booth_rig.clone();
            let e = crate::rig::effects::find(id).expect("director is registered");
            r.fixtures[0].content = FixtureContent::Effect {
                effect_id: id.into(),
                params: crate::modulators::statics(params),
                palette: e
                    .default_palette()
                    .expect("director has a default palette")
                    .into(),
            };
            let (mean, worst) = director_perf(&r);
            println!(
                "rig tick (1000 px, {id:<15}): {:7.1} µs mean, {:7.1} µs worst 1 s (mid-dissolve)",
                mean.as_secs_f64() * 1e6,
                worst.as_secs_f64() * 1e6
            );
            assert!(
                mean < std::time::Duration::from_millis(1),
                "{id} rig tick for 1000 px took {mean:?} on average, budget is 1 ms"
            );
            assert!(
                worst < std::time::Duration::from_millis(1),
                "{id} rig tick for 1000 px peaked at {worst:?} mid-dissolve, budget is 1 ms"
            );
        }
    }
}
