//! `booth_vj2` and the shared [`DirectorCore`] — 010-T2.1, the port of
//! WLED's `mode_booth_vj2` (`$W/wled00/FX.cpp:8675-9020`: header comment,
//! the child preset table `CH[]` at 8721-8728, the mode machine, the cut
//! machinery and the `@` string).
//!
//! **The design change v2 made over v1** (`FX.cpp:8366-8400`): v1's graded
//! scene classifier — a `buildEnv` integrator, a two-minute energy baseline
//! and an `eRel` peak gate — was removed after the bench showed adaptive
//! baselines eating gradual builds, kickless builds classified as breaks and
//! `eRel` pinned at ~1.0 under a gain-staged DJ. v2 inverts the philosophy:
//! a shuffled, phrase-quantised **rotation** through the groove children is
//! the backbone (never clever, never contradicts the room), and only
//! near-binary, self-evident signals interrupt it — sustained quiet →
//! Aurora, a kick gap with rising highs → Riser, a kick gap without them →
//! Embers, a loud kick return → Core/Strokes on the next beat.
//!
//! **What rmap changed.** The three architectural problems v1 solved in C++
//! mostly evaporate here:
//!
//! 1. *State collision.* WLED gave every child the same `SEGENV.data`, so the
//!    VJ allocated a 2 KB **arena** the children lived in and `memset` it on
//!    every cut. rmap's children have typed `State`s ([`ChildStates`]), so a
//!    cut resets exactly one of them by assignment and nothing else can
//!    alias. The `BeatHead` clock handoff — copying the VJ's locked IBI
//!    median / phase / `gridOffset` into the incoming child so it did not
//!    cold-start — is **gone with its cause**: there is no mic beat tracker
//!    any more, the show clock is the grid (spec 010 D2), and every child
//!    derives its own position from `shared::phase::beats` on the same clock.
//!    The 8-bar DJ-Link lock, `djValid` and the arena canary go with it.
//! 2. *Transitions.* Unchanged in spirit: snapshot the outgoing frame, cut on
//!    the grid, dissolve the frozen frame over the incoming child.
//! 3. *Sliders.* WLED saved `SEGMENT.speed` &c., wrote the preset, called the
//!    child and restored — every frame. Here each child is called with its
//!    own `Params` built once from the same `CH[]` table
//!    ([`preset_params`]), so the director's own params are never in the
//!    children's way.
//!
//! Also rmap-specific: the kick Schmitt lives in the **detector**
//! (`modulators::onset`, spec 010 §A3) and reaches the director as
//! `AudioBands::kick` — it is not re-derived here; randomness is
//! [`Rng32`] seeded from `EffectInput::seed`, so a run replays exactly; and
//! WLED's "force Aurora to repaint during a dissolve" hack is unnecessary
//! because rmap's Aurora dropped the 25 Hz frame cap.
//!
//! **Palette.** Under a director each child uses **its own**
//! `default_palette()` — `booth_heat` for Embers (WLED's `CH[]` row turns
//! Embers' "WLED palette" flag off and it colours by `BE_HEAT`),
//! `booth_festival` for the rest. The fixture's palette is therefore
//! *ignored* by a director: the picker's palette combo does nothing while
//! VJ 2 is selected, by design. [`DirectorCore::step`]'s `palette_override`
//! substitutes a palette only where a child would have used festival; that
//! is the seam Night Arc's derived night palette (010-T2.2b) enters through.
//! VJ 2 passes `None`.
//!
//! **Relation to cue crossfades** (plan §A5). A cue crossfade blends
//! `Static` params on wall time and snaps `effect_id` at t = 0.5; the
//! director's freeze-dissolve is beat-locked and lives *inside* one effect.
//! Two dissolves can run over the same pixels at once — they compose, there
//! is no conflict, and neither knows about the other.
//!
//! **Paused counters.** Everything the machine times reads `input.t_secs`
//! and `shared::phase::beats`, so a paused show clock freezes the machine
//! exactly as it freezes a trail. The audio detector's sequence counters
//! keep advancing on wall time, which is why every gate here is a *level*
//! test (`kick`, `level`, `high_env`) rather than a counter read: a director
//! that consumed `kick_seq` would take a burst of queued events on resume.
//! Children that do read counters act **once per frame** regardless.
//!
//! With `input.audio == None` the feature gates are all skipped and the
//! machine stays in [`Mode::Ring`]: VJ 2 degrades to a phrase-quantised
//! rotation with freeze-dissolves, which is a legitimate look, not a
//! failure mode.
//!
//! **Black floors.** Each child floors its own buffer, as in WLED — the
//! director never re-floors. The dissolve mixes two floored frames and can
//! therefore produce values below either floor for the length of the
//! crossfade. WLED had exactly the same behaviour; it is left alone.

use std::collections::HashMap;

use super::aurora::BoothAurora;
use super::comet::{Comet, CometState};
use super::embers::{Embers, EmbersState};
use super::pump::{Core, CoreState};
use super::riser::{Riser, RiserState};
use super::shared::{Rng32, blend, ema, mapf, nscale8, smootherstep};
use super::strokes::{Strokes, StrokesState};
use crate::rig::effects::shared::phase;
use crate::rig::effects::{
    EffectInput, Palette, ParamDesc, Params, Rgb, StepEffect, StripEffect, palettes,
};

// ---------------------------------------------------------------------------
// Children
// ---------------------------------------------------------------------------

/// The six booth children a director can run, in the C++ enum's order
/// (`CH_AURORA … CH_CORE`), so [`Child::index`] indexes the ported `CH[]`
/// preset table directly.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Child {
    Aurora,
    Embers,
    Comet,
    Strokes,
    Riser,
    Core,
}

impl Child {
    /// Every child, in `CH[]` order.
    pub const ALL: [Child; 6] = [
        Child::Aurora,
        Child::Embers,
        Child::Comet,
        Child::Strokes,
        Child::Riser,
        Child::Core,
    ];

    /// Index into the `CH[]` preset table / [`preset_table`].
    #[inline]
    pub fn index(self) -> usize {
        match self {
            Child::Aurora => 0,
            Child::Embers => 1,
            Child::Comet => 2,
            Child::Strokes => 3,
            Child::Riser => 4,
            Child::Core => 5,
        }
    }

    /// The child's registry id, for logging and tests.
    pub fn effect_id(self) -> &'static str {
        match self {
            Child::Aurora => "booth_aurora",
            Child::Embers => "booth_embers",
            Child::Comet => "booth_comet",
            Child::Strokes => "booth_strokes",
            Child::Riser => "booth_riser",
            Child::Core => "booth_core",
        }
    }

    /// The palette id the child uses **under a director** — its own
    /// `default_palette()`, never the fixture's (see the module docs).
    pub fn palette_id(self) -> &'static str {
        match self {
            Child::Embers => "booth_heat",
            _ => "booth_festival",
        }
    }
}

/// The ring's initial order (`RING_INIT`, `FX.cpp:8707`). Aurora and Embers
/// are interrupt-only; Riser earns a backbone slot because it is
/// phrase-cyclic standalone.
const RING_INIT: [Child; 4] = [Child::Comet, Child::Strokes, Child::Riser, Child::Core];

/// Typed per-child state. Aurora is a stateless [`StripEffect`] and has
/// none. A cut resets exactly one of these by assignment — WLED's 2 KB
/// arena `memset` with the aliasing removed.
#[derive(Default)]
pub struct ChildStates {
    pub comet: CometState,
    pub embers: EmbersState,
    pub strokes: StrokesState,
    pub riser: RiserState,
    pub core: CoreState,
}

// ---------------------------------------------------------------------------
// The curated preset table
// ---------------------------------------------------------------------------

/// One row of WLED's `CH[]` preset table: the eight slider slots a child
/// reads. `check3` is not carried — it is WLED's "WLED palette" flag,
/// `false` in every row, and under a director the palette is the child's
/// own default anyway (see the module docs).
struct ChPreset {
    sx: u8,
    ix: u8,
    c1: u8,
    c2: u8,
    c3: u8,
    o1: bool,
    o2: bool,
}

/// A row, spelled positionally as the C++ table does.
const fn ch(sx: u8, ix: u8, c1: u8, c2: u8, c3: u8, o1: bool, o2: bool) -> ChPreset {
    ChPreset {
        sx,
        ix,
        c1,
        c2,
        c3,
        o1,
        o2,
    }
}

/// WLED's `CH[]` (`FX.cpp:8721-8728`), verbatim. This is the VJ's taste,
/// bench-verified on the booth and unchanged since v1 — do not "tidy" the
/// numbers.
const CH: [ChPreset; 6] = [
    // Aurora: c3 = 0 → audio lift OFF (the calm register must not chase the room).
    ch(35, 160, 100, 90, 0, false, false),
    // Embers: sparse, long-lived coals for patient breaks.
    ch(80, 120, 150, 160, 11, true, true),
    // Comet: stately traverse, medium bloom.
    ch(100, 160, 140, 150, 8, true, true),
    // Strokes: painterly dabs, ~3-beat overlapping fades.
    ch(90, 90, 163, 190, 12, true, true),
    // Riser: 8-bar phrase, 4-bar climb, gentle slopes.
    ch(90, 150, 140, 130, 10, true, true),
    // Core: long glow, max bass-floor coupling.
    ch(110, 170, 170, 200, 12, true, true),
];

/// WLED's byte slider → a float range (`mapf(x, 0, 255, lo, hi)`).
#[inline]
fn map8(x: u8, lo: f32, hi: f32) -> f32 {
    mapf(x as f32, 0.0, 255.0, lo, hi)
}

/// WLED's **5-bit** slider (`custom3`) → a float range. Dividing by 255
/// here instead of 31 is the classic booth porting bug: it shrinks the
/// whole range to its bottom eighth.
#[inline]
fn map5(x: u8, lo: f32, hi: f32) -> f32 {
    mapf(x as f32, 0.0, 31.0, lo, hi)
}

/// WLED's three-way choice decode, `(x · 3) / 256` in integer maths — the
/// value of a choice `ParamDesc` whose `min` is `0.0`.
#[inline]
fn choice3(x: u8) -> f32 {
    ((x as u32 * 3) / 256).min(2) as f32
}

#[inline]
fn flag(b: bool) -> f32 {
    if b { 1.0 } else { 0.0 }
}

/// The 5-bit `custom3 / 20` sliders (Comet's bloom, Riser's bloom, Core's
/// centre flash) could reach 1.55 in C++; every reader clamps them, and the
/// rmap params are `0..1`.
#[inline]
fn over20(x: u8) -> f32 {
    (x as f32 / 20.0).min(1.0)
}

/// One child's preset slider values, run through **that child's own**
/// param mapping (the tables in each child module's `PARAMS` doc comment),
/// keyed by the child's `ParamDesc.key`s.
///
/// Dropped flags have no key: WLED's "WLED palette" (the fixture palette is
/// the palette in rmap, and under a director it is the child's own default)
/// and the "Flux assist" checkboxes that only fed the removed mic beat
/// tracker.
pub fn preset_params(child: Child) -> HashMap<String, f32> {
    let ChPreset {
        sx,
        ix,
        c1,
        c2,
        c3,
        o1,
        o2,
    } = CH[child.index()];
    let kv: Vec<(&str, f32)> = match child {
        Child::Aurora => vec![
            ("drift", map8(sx, 0.30, 1.8)),
            ("brightness", ix as f32 / 255.0),
            // WLED's slider is a speed in ms (60000 → 15000); rmap names the
            // period in seconds, so the range runs the other way.
            ("palette_period_s", map8(c1, 60.0, 15.0)),
            ("depth", map8(c2, 0.20, 0.85)),
            ("audio_lift", c3 as f32 / 31.0),
        ],
        Child::Embers => vec![
            ("drift_px_s", map8(sx, 3.0, 30.0)),
            ("brightness", ix as f32 / 255.0),
            ("density", c1 as f32 / 255.0),
            ("spark_life_s", map8(c2, 1.0, 3.0)),
            ("spark_size_px", map5(c3, 1.5, 4.0)),
            ("quantise", flag(o2)),
            ("flux_burst", flag(o1)),
        ],
        Child::Comet => vec![
            ("traverse_beats", choice3(sx)),
            ("brightness", ix as f32 / 255.0),
            ("trail_ms", map8(c1, 120.0, 600.0)),
            ("hue_spread", (c2 as f32 / 255.0) * 0.45),
            ("impact_bloom", over20(c3)),
            ("counter_run", flag(o2)),
        ],
        Child::Strokes => vec![
            ("beats_per_stroke", choice3(sx)),
            ("length", map8(ix, 0.04, 0.40)),
            ("fade_beats", map8(c1, 0.5, 4.0)),
            ("loudness", c2 as f32 / 255.0),
            ("variance", map5(c3, 0.0, 0.5)),
            ("downbeat_xl", flag(o2)),
        ],
        Child::Riser => vec![
            ("phrase_bars", choice3(sx)),
            ("build_depth", ix as f32 / 255.0),
            ("build_span", choice3(c1)),
            ("rest_level", c2 as f32 / 255.0),
            ("bloom", over20(c3)),
            ("flux_drops", flag(o1)),
            ("release_hit", flag(o2)),
        ],
        Child::Core => vec![
            // WLED's "Pump speed" runs downward (higher = fewer beats);
            // rmap exposes the physical quantity, so the mapping inverts.
            ("pump_beats", map8(sx, 1.6, 0.5)),
            ("brightness", ix as f32 / 255.0),
            ("glow_ms", map8(c1, 180.0, 600.0)),
            ("wing_offset_px", map8(c2, 0.0, 40.0)),
            ("centre_flash", over20(c3)),
            ("kick_pumps", flag(o1)),
            ("downbeat_accent", flag(o2)),
        ],
    };
    kv.into_iter().map(|(k, v)| (k.to_string(), v)).collect()
}

/// All six preset maps, indexed by [`Child::index`]. Built once per
/// director state, on its first step.
pub fn preset_table() -> [HashMap<String, f32>; 6] {
    std::array::from_fn(|i| preset_params(Child::ALL[i]))
}

// ---------------------------------------------------------------------------
// Tuning + per-frame inputs
// ---------------------------------------------------------------------------

/// Every threshold the mode machine and the cut machinery hang on, in one
/// place. The numbers came off a 16-bin / 0-255 WLED spectrum and reach
/// rmap's 8 AGC'd bands unretuned, so they **will** move after a bench pass
/// — which is exactly why they are a struct the tests can override and
/// spec 010 defers director pixel goldens until after that pass.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct DirectorTuning {
    /// Seconds before the machine trusts the detector's baselines enough to
    /// leave [`Mode::Ring`].
    pub warm_s: f32,
    /// Seconds of `level < quiet_th` before the quiet gate opens.
    pub quiet_sustain_s: f32,
    /// The gate clears at `quiet_th · this` — hysteresis, so a mix gap does
    /// not trip it.
    pub quiet_clear_ratio: f32,
    /// Seconds without a kick before the kickless branch may fire.
    pub kickless_s: f32,
    /// …and the room must still be at least this loud (otherwise it is
    /// quiet, not a breakdown).
    pub kickless_level_min: f32,
    /// `high_env > high_slow · this` on a **fresh** kickless entry means a
    /// build (Riser) rather than a breakdown (Embers).
    pub build_ratio_entry: f32,
    /// The stricter ratio for the one-way Embers → Riser promotion.
    pub build_ratio_promote: f32,
    /// …which also needs this many beats of Embers first (2+ bars).
    pub promote_after_beats: f32,
    /// A drop needs the kick to have been gone at least this long.
    pub drop_gap_s: f32,
    /// …and to come back above `bass_base · this`.
    pub drop_bass_ratio: f32,
    /// …and louder than `level_slow · this`.
    pub drop_level_ratio: f32,
    /// One drop per this many seconds.
    pub drop_refractory_s: f32,
    /// Depth of the pre-cut dim dip (`1 − this` at the cut).
    pub dim_depth: f32,
    /// How many beats before the cut the dip starts.
    pub dim_beats: f32,
    /// Slew of the dim envelope, seconds.
    pub dim_tau_s: f32,
    /// Ring dwell jitter, `±(variety · this)` of `rotate_bars`.
    pub dwell_jitter: f32,
    /// A jittered dwell is never shorter than this.
    pub min_dwell_bars: f32,
    /// Cut quantum for an interrupt or a return to the ring: the next bar.
    pub interrupt_quantum: f32,
    /// Cut quantum with `phrase_lock` on: the 8-bar phrase.
    pub phrase_quantum: f32,
    /// Cut quantum for a drop: the next beat. The one place the VJ punches.
    pub drop_quantum: f32,
    /// Below this many dissolve beats a cut is hard (no snapshot kept).
    pub dissolve_min_beats: f32,
}

impl DirectorTuning {
    /// The ported C++ constants (`FX.cpp:8790-8905`).
    pub const DEFAULT: DirectorTuning = DirectorTuning {
        warm_s: 4.0,
        quiet_sustain_s: 1.5,
        quiet_clear_ratio: 1.8,
        kickless_s: 1.2,
        kickless_level_min: 0.05,
        build_ratio_entry: 1.10,
        build_ratio_promote: 1.25,
        promote_after_beats: 8.0,
        drop_gap_s: 0.8,
        drop_bass_ratio: 1.2,
        drop_level_ratio: 1.35,
        drop_refractory_s: 8.0,
        dim_depth: 0.45,
        dim_beats: 2.0,
        dim_tau_s: 0.150,
        dwell_jitter: 0.35,
        min_dwell_bars: 4.0,
        interrupt_quantum: 4.0,
        phrase_quantum: 32.0,
        drop_quantum: 1.0,
        dissolve_min_beats: 0.1,
    };

    /// The floor the pre-cut dim can never go below — `1 − dim_depth`.
    /// Spec 010's structural test asserts it.
    pub fn dim_floor(&self) -> f32 {
        1.0 - self.dim_depth
    }
}

impl Default for DirectorTuning {
    fn default() -> Self {
        Self::DEFAULT
    }
}

/// The per-frame dials a director **wrapper** hands the core. VJ 2 fills
/// them from its own params; Night Arc (010-T2.2b) fills them from the
/// time-of-night lanes, which is the whole reason they are not read from
/// `Params` inside the core.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct DirectorInputs {
    /// Backbone dwell on one ring child, bars.
    pub rotate_bars: f32,
    /// `0` = a metronomic fixed ring; `>0` shuffles each lap and jitters
    /// the dwell.
    pub variety: f32,
    /// Freeze-dissolve length, beats. `0` = a hard cut.
    pub dissolve_beats: f32,
    /// Absolute `level` below which the room counts as quiet.
    pub quiet_th: f32,
    /// Quantise ring cuts to the 8-bar phrase instead of `quantum_ring`.
    pub phrase_lock: bool,
    /// Allow the drop interrupt at all.
    pub drops: bool,
    /// How long the drop child is held after it lands, bars.
    pub hold_bars: f32,
    /// Ring cut quantum in beats when `phrase_lock` is off.
    pub quantum_ring: f32,
}

// ---------------------------------------------------------------------------
// The mode machine
// ---------------------------------------------------------------------------

/// `{M_RING, M_RISER, M_EMBERS, M_QUIET, M_DROP}` (`FX.cpp:8705`).
/// Riser/Embers **latch**: the high-band discriminator is trusted at entry
/// only, so `high_slow`'s 6 s adaptation cannot flip a scene mid-build —
/// the v1 failure this whole design exists to avoid.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Mode {
    Ring,
    Riser,
    Embers,
    Quiet,
    Drop,
}

// ---------------------------------------------------------------------------
// DirectorCore
// ---------------------------------------------------------------------------

/// The director: state **and** logic, shared by [`BoothVj2`] and (010-T2.2b)
/// `BoothNightArc`. Everything show-specific arrives per frame in
/// [`DirectorInputs`] / [`DirectorTuning`], so the wrapper is a params
/// decode plus one call.
pub struct DirectorCore {
    children: ChildStates,
    /// The six preset maps, built on the first step (they allocate, and a
    /// `Default` that allocates six hash maps per fixture reset is waste).
    presets: Option<[HashMap<String, f32>; 6]>,

    /// This frame's child render, before dissolve and dim.
    child_out: Vec<Rgb>,
    /// The frozen outgoing frame (WLED's `snap[]`).
    snap: Vec<Rgb>,
    /// Last frame's *final* output — what a cut freezes.
    last_out: Vec<Rgb>,
    /// Pre-cut dim envelope, slewed; never below `tuning.dim_floor()`.
    dim_env: f32,
    have_snap: bool,
    cut_t: f32,
    dissolve_s: f32,
    /// The dissolve mix actually used this frame (`1.0` = the incoming child
    /// alone). Kept for the structural tests and for telemetry later.
    last_mix: f32,

    cur: Child,
    /// `(target, grid time in beats)` of a queued cut.
    pending: Option<(Child, f32)>,

    mode: Mode,
    mode_since_t: f32,
    last_drop_t: f32,
    quiet_since: Option<f32>,
    drop_count: u32,

    ring: [Child; 4],
    /// 010-T2.2b — a ring **membership** handed in from outside, adopted at
    /// the next lap seam (see [`DirectorCore::queue_ring`]). `None` for
    /// VJ 2, which shuffles the four children it already has.
    pending_ring: Option<[Child; 4]>,
    ring_pos: usize,
    last_ring_child: Child,
    next_rotate_at_beats: f32,
    drop_hold_until_beats: f32,

    kick_was_lost: bool,
    kick_lost_at_t: f32,
    warmed: bool,
    start_t: f32,

    rng: Rng32,
    /// `false` only on the very first step: seeds the rng and the clock
    /// anchors (the family's `haveEdge`).
    have_edge: bool,
}

/// Plan §A5 names the director's state `DirectorState`; it is
/// [`DirectorCore`] itself, which carries both the state and the logic.
pub type DirectorState = DirectorCore;

impl Default for DirectorCore {
    fn default() -> Self {
        Self {
            children: ChildStates::default(),
            presets: None,
            child_out: Vec::new(),
            snap: Vec::new(),
            last_out: Vec::new(),
            dim_env: 1.0,
            have_snap: false,
            cut_t: 0.0,
            dissolve_s: 0.0,
            last_mix: 1.0,
            cur: RING_INIT[0],
            pending: None,
            mode: Mode::Ring,
            mode_since_t: 0.0,
            // −∞, so the very first genuine drop of a show is not swallowed
            // by the refractory (WLED got this free: `strip.now` was already
            // minutes into the boot).
            last_drop_t: f32::NEG_INFINITY,
            quiet_since: None,
            drop_count: 0,
            ring: RING_INIT,
            pending_ring: None,
            ring_pos: 0,
            last_ring_child: RING_INIT[0],
            next_rotate_at_beats: f32::INFINITY,
            drop_hold_until_beats: 0.0,
            kick_was_lost: false,
            kick_lost_at_t: 0.0,
            warmed: false,
            start_t: 0.0,
            rng: Rng32::default(),
            have_edge: false,
        }
    }
}

impl DirectorCore {
    /// The child rendering right now.
    pub fn cur(&self) -> Child {
        self.cur
    }

    /// The mode machine's current state.
    pub fn mode(&self) -> Mode {
        self.mode
    }

    /// A queued cut: `(target, the grid time in beats it lands at)`.
    pub fn pending(&self) -> Option<(Child, f32)> {
        self.pending
    }

    /// The pre-cut dim envelope as applied this frame.
    pub fn dim_env(&self) -> f32 {
        self.dim_env
    }

    /// The dissolve mix used this frame: `0.0` on a landing frame (the
    /// frozen outgoing frame alone), `1.0` once the dissolve is over.
    pub fn mix(&self) -> f32 {
        self.last_mix
    }

    /// The ring order (after any lap shuffle) and the slot the machine is
    /// standing on.
    pub fn ring(&self) -> ([Child; 4], usize) {
        (self.ring, self.ring_pos)
    }

    /// 010-T2.2b — hand the core a ring **membership** to adopt at the next
    /// lap seam, instead of shuffling the four children it already has.
    ///
    /// This is the seam Night Arc's night-weighted draw enters through
    /// (`NA-FR-VJ-4`; the C++ calls `na_ring_draw` *inside* `advanceRing`,
    /// `FX.cpp:9206`). It is queued rather than applied, so a movement
    /// boundary never cuts mid-lap — the running child plays out its dwell
    /// and the new cast takes over when the ring comes round. The one
    /// exception is the very first frame, where there is no lap to wait for:
    /// `step` adopts a membership queued before it, so the arc opens on a
    /// child the arc chose.
    ///
    /// Membership and *order* stay separate concerns: with nothing queued the
    /// lap seam still runs VJ 2's Fisher-Yates over the members it has.
    pub fn queue_ring(&mut self, ring: [Child; 4]) {
        self.pending_ring = Some(ring);
    }

    /// Is a queued membership still waiting for its lap seam? Night Arc
    /// re-arms its draw when this goes `false`, which is how the C++'s
    /// **per-lap** `na_ring_draw` maps onto a queue the wrapper owns.
    pub fn ring_queued(&self) -> bool {
        self.pending_ring.is_some()
    }

    /// This frame's child render before dissolve and dim — the seam the
    /// "incoming state was reset" test observes.
    #[cfg(test)]
    fn child_out(&self) -> &[Rgb] {
        &self.child_out
    }

    /// Test hook: stand the director on a child without waiting for the
    /// ring to reach it.
    #[cfg(test)]
    pub(crate) fn set_cur(&mut self, c: Child) {
        self.cur = c;
        self.pending = None;
    }

    /// Test hook: force the mode machine's latch.
    #[cfg(test)]
    fn force_mode(&mut self, m: Mode) {
        self.mode = m;
    }

    /// `advanceRing` (`FX.cpp:8836-8843`): step the ring, shuffle on the lap
    /// seam when `variety > 0.01`, never repeat across that seam, and never
    /// cut to the child that is already running.
    fn advance_ring(&mut self, variety: f32) {
        self.ring_pos = (self.ring_pos + 1) % RING_INIT.len();
        if self.ring_pos == 0 {
            // Lap seam. A queued membership (Night Arc's weighted draw,
            // 010-T2.2b) replaces the cast outright; otherwise VJ 2's
            // Fisher-Yates reorders the cast it has. Either way the
            // no-repeat-across-the-seam swap runs afterwards, as in the C++.
            let renewed = if let Some(next) = self.pending_ring.take() {
                self.ring = next;
                true
            } else if variety > 0.01 {
                // Fisher-Yates over the whole ring.
                for i in (1..RING_INIT.len()).rev() {
                    let j = self.rng.below(i as u32 + 1) as usize;
                    self.ring.swap(i, j);
                }
                true
            } else {
                false
            };
            if renewed && self.ring[0] == self.last_ring_child {
                let j = 1 + self.rng.below(RING_INIT.len() as u32 - 1) as usize;
                self.ring.swap(0, j);
            }
        }
        if self.ring[self.ring_pos] == self.cur {
            self.ring_pos = (self.ring_pos + 1) % RING_INIT.len();
        }
    }

    /// Reset exactly the incoming child's state on a cut — WLED's arena
    /// `memset`, with the aliasing gone.
    fn reset_child(&mut self, c: Child) {
        match c {
            Child::Aurora => {} // stateless
            Child::Embers => self.children.embers = EmbersState::default(),
            Child::Comet => self.children.comet = CometState::default(),
            Child::Strokes => self.children.strokes = StrokesState::default(),
            Child::Riser => self.children.riser = RiserState::default(),
            Child::Core => self.children.core = CoreState::default(),
        }
    }

    /// One frame: read the room, run the mode machine, schedule and perform
    /// cuts on the beat grid, render the current child, dissolve and dim.
    ///
    /// `palette` is the fixture's palette, used only as a fallback if a
    /// builtin booth palette is somehow missing. `palette_override`
    /// substitutes for `booth_festival` wherever a child would have used it
    /// (Night Arc's derived night palette); `None` keeps the builtins.
    pub fn step(
        &mut self,
        tuning: &DirectorTuning,
        inputs: &DirectorInputs,
        input: &EffectInput,
        palette: &Palette,
        palette_override: Option<&Palette>,
        out: &mut [Rgb],
    ) {
        let n = out.len();
        if self.child_out.len() != n {
            self.child_out.clear();
            self.child_out.resize(n, Rgb(0, 0, 0));
            self.snap.clear();
            self.snap.resize(n, Rgb(0, 0, 0));
            self.last_out.clear();
            self.last_out.resize(n, Rgb(0, 0, 0));
            self.have_snap = false;
        }

        let t = input.t_secs;
        let beats = phase::beats(input);
        let beat_s = 60.0 / input.bpm.max(1.0);

        // ----------------------------- first frame ---------------------------
        if !self.have_edge {
            self.have_edge = true;
            self.rng = Rng32::new(input.seed);
            self.start_t = t;
            self.mode_since_t = t;
            self.cut_t = t;
            // WLED arms the first rotation on its first live frame.
            self.next_rotate_at_beats = beats + inputs.rotate_bars.max(1.0) * 4.0;
            // 010-T2.2b: a membership queued before the first frame is
            // adopted at once — there is no lap to wait for, and the arc's
            // opening child should be one the arc chose, not `RING_INIT[0]`.
            if let Some(ring) = self.pending_ring.take() {
                self.ring = ring;
                self.ring_pos = 0;
                self.cur = ring[0];
                self.last_ring_child = ring[0];
            }
        }
        if !self.warmed && t - self.start_t >= tuning.warm_s {
            self.warmed = true;
        }

        // ------------------------------- features ----------------------------
        // The Schmitt-triggered `kick`, the level/bass/high envelopes and
        // their baselines all come from the onset detector (spec 010 §A3);
        // the director only tracks gaps and gates.
        let mut quiet = false;
        let mut drop_now = false;
        let mut kickless = false;
        let mut building_entry = false;
        let mut promote = false;
        if let Some(a) = input.audio {
            // 010-T3.3 — every gate below that the C++ writes against
            // `st.level` (the 250 ms envelope, `FX.cpp:8799-8815` and
            // `8851-8886`) reads `level_fast`, the detector's own 250 ms
            // level. `AudioBands::level` is the *smoothed-band fold* the
            // GPU uniform shares: slower, differently scaled, and not the
            // number these thresholds were tuned on. `level_slow` (4 s) is
            // unchanged — it is the same quantity in both codebases.
            if a.level_fast < inputs.quiet_th {
                if self.quiet_since.is_none() {
                    self.quiet_since = Some(t);
                }
            } else if a.level_fast > inputs.quiet_th * tuning.quiet_clear_ratio {
                self.quiet_since = None;
            }
            quiet = self
                .quiet_since
                .is_some_and(|q| t - q > tuning.quiet_sustain_s);

            // The drop is the frame the kick RETURNS after a gap, so
            // `kick_was_lost` is read before it is cleared.
            let kick_lost_s = if self.kick_was_lost {
                t - self.kick_lost_at_t
            } else {
                0.0
            };
            drop_now = inputs.drops
                && a.kick
                && self.kick_was_lost
                && kick_lost_s > tuning.drop_gap_s
                && a.bass_env > a.bass_base * tuning.drop_bass_ratio
                && a.level_fast > a.level_slow * tuning.drop_level_ratio
                && (t - self.last_drop_t) > tuning.drop_refractory_s;
            if !a.kick && !self.kick_was_lost {
                self.kick_was_lost = true;
                self.kick_lost_at_t = t;
            }
            if a.kick {
                self.kick_was_lost = false;
            }

            kickless = self.kick_was_lost
                && kick_lost_s > tuning.kickless_s
                && a.level_fast > tuning.kickless_level_min;
            building_entry = a.high_env > a.high_slow * tuning.build_ratio_entry;
            promote = a.high_env > a.high_slow * tuning.build_ratio_promote;
        }
        if !self.warmed {
            quiet = false;
            drop_now = false;
            kickless = false;
        }

        // ---------------------------- mode machine ---------------------------
        let mut des = self.cur;
        let mut q = if inputs.phrase_lock {
            tuning.phrase_quantum
        } else {
            inputs.quantum_ring
        };
        let mut d_mode = self.mode;
        if quiet {
            d_mode = Mode::Quiet;
            des = Child::Aurora;
            q = tuning.interrupt_quantum;
        } else if drop_now {
            d_mode = Mode::Drop;
            self.last_drop_t = t;
            self.drop_count = self.drop_count.wrapping_add(1);
            des = if self.drop_count % 2 == 1 {
                Child::Core
            } else {
                Child::Strokes
            };
            if des == self.cur {
                des = if des == Child::Core {
                    Child::Strokes
                } else {
                    Child::Core
                };
            }
            q = tuning.drop_quantum;
        } else if kickless {
            match self.mode {
                // Latched until the kick returns (or quiet).
                Mode::Riser => {
                    d_mode = Mode::Riser;
                    des = Child::Riser;
                }
                Mode::Embers => {
                    // One-way promotion: a build growing out of a breakdown.
                    if promote && t - self.mode_since_t > tuning.promote_after_beats * beat_s {
                        d_mode = Mode::Riser;
                        des = Child::Riser;
                        q = tuning.interrupt_quantum;
                    } else {
                        d_mode = Mode::Embers;
                        des = Child::Embers;
                    }
                }
                // Fresh kickless entry: discriminate ONCE.
                _ => {
                    d_mode = if building_entry {
                        Mode::Riser
                    } else {
                        Mode::Embers
                    };
                    des = if building_entry {
                        Child::Riser
                    } else {
                        Child::Embers
                    };
                    q = tuning.interrupt_quantum;
                }
            }
        } else if self.mode == Mode::Drop {
            if let Some((target, _)) = self.pending {
                // The drop cut is still queued: stay in Drop and keep the
                // queued target, so the cancel clause below cannot
                // reschedule the punch away (`drop_now` is a one-frame edge
                // and the cut lands ~a beat later). This is also what makes
                // the Drop landing branch reachable at all, so
                // `drop_hold_until_beats` actually gets set.
                d_mode = Mode::Drop;
                des = target;
                q = tuning.drop_quantum;
            } else if beats < self.drop_hold_until_beats {
                d_mode = Mode::Drop;
                des = self.cur;
            } else {
                d_mode = Mode::Ring;
                self.advance_ring(inputs.variety);
                des = self.ring[self.ring_pos];
            }
        } else if self.mode != Mode::Ring {
            // Returning from Riser / Embers / Quiet: come back on the next bar.
            d_mode = Mode::Ring;
            self.advance_ring(inputs.variety);
            des = self.ring[self.ring_pos];
            q = tuning.interrupt_quantum;
        } else if beats >= self.next_rotate_at_beats {
            // Advance exactly once per due rotation: `ring_pos` still points
            // at the running child's slot from the last landing, and on later
            // frames `des` must stay on the already-chosen target so the
            // cancel clause cannot clear the queued cut.
            if self.pending.is_none() && self.ring[self.ring_pos] == self.cur {
                self.advance_ring(inputs.variety);
            }
            des = self.ring[self.ring_pos];
        }
        if d_mode != self.mode {
            self.mode = d_mode;
            self.mode_since_t = t;
        }

        // ------------------------ schedule the cut ---------------------------
        let qq = if q.is_finite() && q > 0.0 { q } else { 1.0 };
        if des != self.cur && self.pending.map(|(c, _)| c) != Some(des) {
            let at = if drop_now {
                beats.floor() + 1.0
            } else {
                ((beats / qq).floor() + 1.0) * qq
            };
            self.pending = Some((des, at));
        }
        if des == self.cur {
            // The machine changed its mind before the cut.
            self.pending = None;
        }
        if drop_now {
            // A drop accelerates a cut that was already queued.
            self.pending = self.pending.map(|(c, _)| (c, beats.floor() + 1.0));
        }

        // ------------------------- perform the cut ---------------------------
        let landing = match self.pending {
            Some((target, at)) if beats >= at => Some((target, at)),
            _ => None,
        };
        if let Some((target, at)) = landing {
            self.snap.copy_from_slice(&self.last_out);
            self.have_snap = inputs.dissolve_beats > tuning.dissolve_min_beats;
            self.cut_t = t;
            self.dissolve_s = inputs.dissolve_beats * beat_s;
            self.reset_child(target);
            self.cur = target;
            self.pending = None;
            // Landing bookkeeping, armed from the LANDED grid time so dwell
            // and hold stay on the grid however late the frame was.
            if self.mode == Mode::Ring {
                let jit =
                    1.0 + inputs.variety * tuning.dwell_jitter * (self.rng.unit() * 2.0 - 1.0);
                let dwell_bars = (inputs.rotate_bars * jit)
                    .round()
                    .max(tuning.min_dwell_bars);
                self.next_rotate_at_beats = at + dwell_bars * 4.0;
                self.last_ring_child = self.cur;
            } else if self.mode == Mode::Drop {
                self.drop_hold_until_beats = at + inputs.hold_bars * 4.0;
            }
        }

        // ----------------------- render the current child --------------------
        let cur = self.cur;
        if self.presets.is_none() {
            self.presets = Some(preset_table());
        }
        let pal = child_palette(cur, palette, palette_override);
        // Disjoint field borrows: presets (read), children (write), child_out
        // (write). Typed calls, no dyn dispatch.
        if let Some(presets) = self.presets.as_ref() {
            let p = Params::new(&presets[cur.index()]);
            let co = &mut self.child_out[..];
            match cur {
                Child::Aurora => BoothAurora.render(input, &p, pal, co),
                Child::Embers => Embers.step(&mut self.children.embers, input, &p, pal, co),
                Child::Comet => Comet.step(&mut self.children.comet, input, &p, pal, co),
                Child::Strokes => Strokes.step(&mut self.children.strokes, input, &p, pal, co),
                Child::Riser => Riser.step(&mut self.children.riser, input, &p, pal, co),
                Child::Core => Core.step(&mut self.children.core, input, &p, pal, co),
            }
        }

        // ------------------ pre-cut dim ramp (hide the cut) ------------------
        let mut dim_tgt = 1.0;
        if let Some((_, at)) = self.pending {
            let to_go = at - beats;
            if to_go < tuning.dim_beats {
                dim_tgt =
                    1.0 - tuning.dim_depth * smootherstep(1.0 - to_go / tuning.dim_beats.max(1e-3));
            }
        }
        self.dim_env = ema(self.dim_env, dim_tgt, tuning.dim_tau_s, input.dt_secs);

        // ---------------------- freeze-dissolve, then dim --------------------
        // Deviation from the C++, deliberate: WLED dimmed the incoming child
        // and then blended the *undimmed* snapshot over it, so the frozen
        // frame jumped back to full brightness at the cut. Here the composite
        // is dimmed, so the dip recovers smoothly across the dissolve.
        let mix = if self.have_snap {
            let tt = if self.dissolve_s > 1e-3 {
                ((t - self.cut_t) / self.dissolve_s).max(0.0)
            } else {
                1.0
            };
            if tt >= 1.0 {
                self.have_snap = false;
                1.0
            } else {
                tt * (2.0 - tt) // ease-out: the coherent incoming rises fast
            }
        } else {
            1.0
        };
        self.last_mix = mix;
        if self.have_snap {
            let m = (mix * 255.0).clamp(0.0, 255.0) as u8;
            for (i, o) in out.iter_mut().enumerate() {
                *o = blend(self.snap[i], self.child_out[i], m);
            }
        } else {
            out.copy_from_slice(&self.child_out);
        }
        if self.dim_env < 0.995 {
            let s = (self.dim_env.clamp(0.0, 1.0) * 255.0) as u8;
            for o in out.iter_mut() {
                *o = nscale8(*o, s);
            }
        }
        self.last_out.copy_from_slice(out);
    }
}

/// The palette a child renders through under a director: **its own**
/// default, with `palette_override` substituting wherever that default is
/// `booth_festival`. Falls back to the fixture's palette only if a builtin
/// is missing, which cannot happen with the shipped table.
fn child_palette<'a>(child: Child, fixture: &'a Palette, over: Option<&'a Palette>) -> &'a Palette {
    let id = child.palette_id();
    let base: &'a Palette = palettes::find(id).unwrap_or(fixture);
    if id == "booth_festival" {
        over.unwrap_or(base)
    } else {
        base
    }
}

// ---------------------------------------------------------------------------
// Booth VJ 2
// ---------------------------------------------------------------------------

/// Params, in picker order. Ranges and defaults are WLED's `@` string
/// (`sx=170,ix=120,c1=100,c2=170,c3=8,o1=1,o2=1,o3=1`) pushed through the
/// C++'s own `mapf` calls:
///
/// | key | WLED slot | C++ | range | default |
/// |---|---|---|---|---|
/// | `rotate_bars` | `speed` 170 | `mapf(sx,0,255,48,8)` | 8–48 bars | 21.33 |
/// | `drop_hold_bars` | `intensity` 120 | `mapf(ix,0,255,4,24)` | 4–24 bars | 13.41 |
/// | `variety` | `custom1` 100 | `c1/255` | 0–1 | 0.39 |
/// | `dissolve_beats` | `custom2` 170 | `mapf(c2,0,255,0,6)` | 0–6 beats | 4.00 |
/// | `quiet_sense` | `custom3` 8 | `mapf(c3,0,**31**,0.015,0.06)` | 0.015–0.06 | 0.0266 |
/// | `phrase_lock` | `check2` 1 | bool | off/on | on |
/// | `drops` | `check3` 1 | bool | off/on | on |
///
/// `rotate_bars` inverts WLED's slider, which ran 48 → 8 ("Patience" rising
/// meant a *shorter* dwell); the param is the physical quantity, like
/// Core's `pump_beats` and Aurora's `palette_period_s`.
///
/// Dropped from the `@` string: `check1` "Flux assist", which only ever fed
/// the mic beat tracker's `fluxN > 1.8` fallback beat (`FX.cpp:8800`) —
/// verified: with the tracker gone it has no reader. WLED's palette
/// pass-through is dropped too, because under a director each child uses
/// its own default palette (see the module docs).
const PARAMS: [ParamDesc; 7] = [
    ParamDesc {
        key: "rotate_bars",
        label: "Rotate bars",
        min: 8.0,
        max: 48.0,
        default: 21.333_334,
        unit: "bars",
        ..ParamDesc::BASE
    },
    ParamDesc {
        key: "drop_hold_bars",
        label: "Drop hold",
        min: 4.0,
        max: 24.0,
        default: 13.411_765,
        unit: "bars",
        ..ParamDesc::BASE
    },
    ParamDesc {
        key: "variety",
        label: "Variety",
        min: 0.0,
        max: 1.0,
        default: 0.392_156_9,
        unit: "",
        ..ParamDesc::BASE
    },
    ParamDesc {
        key: "dissolve_beats",
        label: "Dissolve",
        min: 0.0,
        max: 6.0,
        default: 4.0,
        unit: "beats",
        ..ParamDesc::BASE
    },
    ParamDesc {
        key: "quiet_sense",
        label: "Quiet sense",
        min: 0.015,
        max: 0.06,
        default: 0.026_612_902,
        unit: "",
        ..ParamDesc::BASE
    },
    ParamDesc {
        key: "phrase_lock",
        label: "Phrase lock",
        min: 0.0,
        max: 1.0,
        default: 1.0,
        unit: "",
        choices: &["off", "on"],
    },
    ParamDesc {
        key: "drops",
        label: "Drops",
        min: 0.0,
        max: 1.0,
        default: 1.0,
        unit: "",
        choices: &["off", "on"],
    },
];

/// Ring cut quantum in beats with `phrase_lock` off: four bars.
const RING_QUANTUM_BEATS: f32 = 16.0;

/// The booth's resident VJ: a phrase-quantised rotation through Comet /
/// Strokes / Riser / Core, interrupted only by signals that are near-binary
/// (see the module docs).
///
/// **The fixture palette does nothing here.** A director runs each child
/// through the child's own `default_palette()`, so the inspector's palette
/// combo has no effect while VJ 2 is selected. `default_palette()` still
/// reports `booth_festival` so the combo shows the family's home colour
/// rather than whatever the fixture had before.
pub struct BoothVj2;

impl StepEffect for BoothVj2 {
    type State = DirectorCore;

    fn id(&self) -> &'static str {
        "booth_vj2"
    }

    fn name(&self) -> &'static str {
        "Booth VJ 2"
    }

    fn description(&self) -> &'static str {
        "Resident VJ: phrase-locked rotation through the booth children, with quiet / build / drop interrupts."
    }

    fn params(&self) -> &'static [ParamDesc] {
        &PARAMS
    }

    fn default_palette(&self) -> Option<&'static str> {
        Some("booth_festival")
    }

    /// 010-T3.3 — **no**. A director runs every child through the child's
    /// own `default_palette()` (spec D6), so the fixture's palette never
    /// reaches a pixel; the inspector says so rather than drawing a combo
    /// that does nothing. `default_palette()` still reports
    /// `booth_festival` so picking a director leaves the fixture on the
    /// family's home colour.
    fn uses_fixture_palette(&self) -> bool {
        false
    }

    fn step(
        &self,
        st: &mut Self::State,
        input: &EffectInput,
        params: &Params,
        palette: &Palette,
        out: &mut [Rgb],
    ) {
        let inputs = DirectorInputs {
            rotate_bars: params.get(&PARAMS[0]),
            hold_bars: params.get(&PARAMS[1]),
            variety: params.get(&PARAMS[2]),
            dissolve_beats: params.get(&PARAMS[3]),
            quiet_th: params.get(&PARAMS[4]),
            phrase_lock: params.get(&PARAMS[5]) >= 0.5,
            drops: params.get(&PARAMS[6]) >= 0.5,
            quantum_ring: RING_QUANTUM_BEATS,
        };
        st.step(&DirectorTuning::DEFAULT, &inputs, input, palette, None, out);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::rig::effects::shared::rows::RowView;
    use crate::rig::effects::{AudioBands, EffectRef};

    /// The booth canvas: 272 px wired as 150 centre / 88 bottom / 34 top.
    const ROWS: [RowView; 3] = [
        RowView {
            start: 0,
            len: 150,
            reversed: false,
        },
        RowView {
            start: 150,
            len: 88,
            reversed: false,
        },
        RowView {
            start: 238,
            len: 34,
            reversed: false,
        },
    ];
    const N: usize = 272;
    const DT: f32 = 1.0 / 60.0;
    const BPM: f32 = 124.0;
    /// A small canvas for the machine tests, where geometry is irrelevant
    /// and thousands of frames are not.
    const SMALL: usize = 24;

    fn pal() -> &'static Palette {
        palettes::find("booth_festival").expect("builtin")
    }

    fn params(p: &[(&str, f32)]) -> HashMap<String, f32> {
        p.iter().map(|(k, v)| (k.to_string(), *v)).collect()
    }

    fn frame<'a>(k: usize, rows: &'a [RowView], audio: Option<&'a AudioBands>) -> EffectInput<'a> {
        let t = k as f32 * DT;
        EffectInput {
            t_secs: t,
            prev_t_secs: if k == 0 { t } else { t - DT },
            dt_secs: if k == 0 { 0.0 } else { DT },
            bpm: BPM,
            rows,
            audio,
            ..EffectInput::STILL
        }
    }

    /// A scripted `AudioBands`. Only the fields the director reads are
    /// meaningful; the rest stay at their defaults, which is what a fixture
    /// with no detector would see.
    #[derive(Clone, Copy)]
    struct Room {
        level: f32,
        level_slow: f32,
        kick: bool,
        bass_env: f32,
        bass_base: f32,
        high_env: f32,
        high_slow: f32,
    }

    impl Room {
        /// A steady groove: kick present, comfortably above the quiet gate,
        /// highs at their baseline.
        fn groove() -> Self {
            Room {
                level: 0.30,
                level_slow: 0.30,
                kick: true,
                bass_env: 0.30,
                bass_base: 0.20,
                high_env: 0.10,
                high_slow: 0.10,
            }
        }
        fn silent() -> Self {
            Room {
                level: 0.01,
                level_slow: 0.05,
                kick: false,
                bass_env: 0.0,
                bass_base: 0.05,
                high_env: 0.0,
                high_slow: 0.05,
            }
        }
        fn level(mut self, v: f32) -> Self {
            self.level = v;
            self
        }
        fn kick(mut self, v: bool) -> Self {
            self.kick = v;
            self
        }
        fn highs(mut self, env: f32, slow: f32) -> Self {
            self.high_env = env;
            self.high_slow = slow;
            self
        }
        fn bands(self) -> AudioBands {
            AudioBands {
                // 010-T3.3 — the director gates read `level_fast`; the
                // room's `level` is that quantity, so both are set and a
                // test stays a one-liner.
                level: self.level,
                level_fast: self.level,
                level_slow: self.level_slow,
                kick: self.kick,
                bass_env: self.bass_env,
                bass_base: self.bass_base,
                high_env: self.high_env,
                high_slow: self.high_slow,
                ..AudioBands::default()
            }
        }
    }

    fn vj2(p: &[(&str, f32)]) -> HashMap<String, f32> {
        params(p)
    }

    /// Step the effect once through the registry-facing wrapper.
    fn one(
        st: &mut DirectorCore,
        out: &mut [Rgb],
        k: usize,
        rows: &[RowView],
        p: &HashMap<String, f32>,
        audio: Option<&AudioBands>,
    ) {
        BoothVj2.step(st, &frame(k, rows, audio), &Params::new(p), pal(), out);
    }

    // -------------------------- the step contract ------------------------

    #[test]
    fn any_length_and_no_geometry() {
        let p = vj2(&[]);
        for n in [0usize, 1, 60, 1000] {
            let mut st = DirectorCore::default();
            let mut out = vec![Rgb(9, 9, 9); n];
            for k in 0..3 {
                one(&mut st, &mut out, k, &[], &p, None);
                assert_eq!(out.len(), n, "n = {n}, step {k}");
            }
        }
        // Rows that do not sum to `n`: the degrade rule must hold, not panic.
        let mut st = DirectorCore::default();
        let mut out = vec![Rgb(0, 0, 0); 60];
        for k in 0..3 {
            one(&mut st, &mut out, k, &ROWS, &p, None);
        }
        assert_eq!(out.len(), 60);
    }

    #[test]
    fn deterministic_per_seed() {
        let p = vj2(&[("rotate_bars", 8.0), ("phrase_lock", 0.0)]);
        let run = |seed: u64| {
            let (mut st, mut out) = (DirectorCore::default(), vec![Rgb(0, 0, 0); N]);
            let room = Room::groove().bands();
            for k in 0..600 {
                let mut f = frame(k, &ROWS, Some(&room));
                f.seed = seed;
                BoothVj2.step(&mut st, &f, &Params::new(&p), pal(), &mut out);
            }
            out
        };
        assert_eq!(run(7), run(7), "same seed must replay exactly");
    }

    #[test]
    fn registry_carries_the_director() {
        let e = crate::rig::effects::find("booth_vj2").expect("registered");
        assert!(matches!(e, EffectRef::Stateful(_)));
        assert_eq!(e.name(), "Booth VJ 2");
        assert_eq!(e.default_palette(), Some("booth_festival"));
        assert_eq!(e.params().len(), 7);
    }

    // ---------------------------- the preset table -----------------------

    #[test]
    fn preset_table_pins_the_cpp_numbers() {
        let expect: [(Child, &[(&str, f32)]); 6] = [
            (
                Child::Aurora,
                &[
                    ("drift", 0.51),
                    ("brightness", 0.63),
                    ("palette_period_s", 42.35),
                    ("depth", 0.43),
                    ("audio_lift", 0.0),
                ],
            ),
            (
                Child::Embers,
                &[
                    ("drift_px_s", 11.47),
                    ("brightness", 0.47),
                    ("density", 0.59),
                    ("spark_life_s", 2.25),
                    ("spark_size_px", 2.39),
                    ("quantise", 1.0),
                    ("flux_burst", 1.0),
                ],
            ),
            (
                Child::Comet,
                &[
                    ("traverse_beats", 1.0), // choice 1 = "4 beats"
                    ("brightness", 0.63),
                    ("trail_ms", 383.53),
                    ("hue_spread", 0.26),
                    ("impact_bloom", 0.40),
                    ("counter_run", 1.0),
                ],
            ),
            (
                Child::Strokes,
                &[
                    ("beats_per_stroke", 1.0), // choice 1 = "2 beats"
                    ("length", 0.17),
                    ("fade_beats", 2.74),
                    ("loudness", 0.75),
                    ("variance", 0.19),
                    ("downbeat_xl", 1.0),
                ],
            ),
            (
                Child::Riser,
                &[
                    ("phrase_bars", 1.0), // choice 1 = "8 bars"
                    ("build_depth", 0.59),
                    ("build_span", 1.0), // choice 1 = "4 bars"
                    ("rest_level", 0.51),
                    ("bloom", 0.50),
                    ("flux_drops", 1.0),
                    ("release_hit", 1.0),
                ],
            ),
            (
                Child::Core,
                &[
                    ("pump_beats", 1.13),
                    ("brightness", 0.67),
                    ("glow_ms", 460.0),
                    ("wing_offset_px", 31.37),
                    ("centre_flash", 0.60),
                    ("kick_pumps", 1.0),
                    ("downbeat_accent", 1.0),
                ],
            ),
        ];
        let table = preset_table();
        for (child, want) in expect {
            let got = &table[child.index()];
            assert_eq!(
                got.len(),
                want.len(),
                "{:?}: key count (dropped flags must have no key)",
                child
            );
            for (k, v) in want {
                let g = *got.get(*k).unwrap_or_else(|| panic!("{child:?}: no {k}"));
                let tol = if *v > 10.0 { 0.01 * v.abs() } else { 0.01 };
                assert!(
                    (g - v).abs() <= tol,
                    "{child:?}.{k}: got {g}, want {v} (±{tol})"
                );
            }
        }
    }

    #[test]
    fn preset_keys_match_the_children() {
        for child in Child::ALL {
            let e = crate::rig::effects::find(child.effect_id()).expect("child registered");
            let keys: Vec<&str> = e.params().iter().map(|d| d.key).collect();
            let preset = preset_params(child);
            for k in preset.keys() {
                assert!(
                    keys.contains(&k.as_str()),
                    "{child:?}: preset key {k} is not one of the child's params"
                );
            }
            assert_eq!(
                preset.len(),
                keys.len(),
                "{child:?}: every child param should have a preset value"
            );
        }
    }

    // ------------------------------- cuts --------------------------------

    /// Run until a cut is queued and return `(the frame, the queued target,
    /// the grid beat it lands on)`.
    fn run_to_pending(
        st: &mut DirectorCore,
        p: &HashMap<String, f32>,
        max_frames: usize,
    ) -> (usize, Child, f32) {
        let mut out = vec![Rgb(0, 0, 0); SMALL];
        for k in 0..max_frames {
            one(st, &mut out, k, &[], p, None);
            if let Some((c, at)) = st.pending() {
                return (k, c, at);
            }
        }
        panic!("no cut queued within {max_frames} frames");
    }

    #[test]
    fn no_audio_stays_in_ring_and_cuts_on_the_quantum() {
        for (lock, q) in [(1.0f32, 32.0f32), (0.0, 16.0)] {
            let p = vj2(&[("rotate_bars", 8.0), ("phrase_lock", lock)]);
            let mut st = DirectorCore::default();
            let (_, target, at) = run_to_pending(&mut st, &p, 4000);
            assert_eq!(st.mode(), Mode::Ring, "audio: None must stay in Ring");
            assert_ne!(target, st.cur(), "a cut never targets the running child");
            assert!(
                (at / q - (at / q).round()).abs() < 1e-3,
                "phrase_lock {lock}: cut at {at} beats is not a multiple of {q}"
            );
        }
    }

    #[test]
    fn dim_stays_above_the_floor_and_mix_runs_0_to_1() {
        let p = vj2(&[
            ("rotate_bars", 8.0),
            ("phrase_lock", 0.0),
            ("dissolve_beats", 4.0),
        ]);
        let floor = DirectorTuning::DEFAULT.dim_floor();
        let (mut st, mut out) = (DirectorCore::default(), vec![Rgb(0, 0, 0); SMALL]);
        let mut landed_at: Option<usize> = None;
        let mut prev = st.cur();
        for k in 0..2600 {
            one(&mut st, &mut out, k, &[], &p, None);
            assert!(
                st.dim_env() >= floor - 1e-3,
                "frame {k}: dim {} below the floor {floor}",
                st.dim_env()
            );
            if st.cur() != prev {
                assert!(st.mix().abs() < 1e-6, "mix must be 0 on the landing frame");
                landed_at = Some(k);
                prev = st.cur();
            }
        }
        let landed = landed_at.expect("a cut must land within 2600 frames");
        // 4 dissolve beats at 124 BPM ≈ 1.94 s ≈ 116 frames.
        let after = landed + (4.0 * 60.0 / BPM / DT) as usize + 2;
        assert!(after < 2600);
        let mut st2 = DirectorCore::default();
        let mut out2 = vec![Rgb(0, 0, 0); SMALL];
        for k in 0..=after {
            one(&mut st2, &mut out2, k, &[], &p, None);
        }
        assert!(
            (st2.mix() - 1.0).abs() < 1e-6,
            "mix must be 1 once the dissolve is over, got {}",
            st2.mix()
        );
    }

    /// Step a fresh child with the director's preset and palette — the
    /// reference the reset test compares against.
    fn fresh_child_render(child: Child, input: &EffectInput, out: &mut [Rgb]) {
        let preset = preset_params(child);
        let p = Params::new(&preset);
        let cp = child_palette(child, pal(), None);
        match child {
            Child::Aurora => BoothAurora.render(input, &p, cp, out),
            Child::Embers => Embers.step(&mut EmbersState::default(), input, &p, cp, out),
            Child::Comet => Comet.step(&mut CometState::default(), input, &p, cp, out),
            Child::Strokes => Strokes.step(&mut StrokesState::default(), input, &p, cp, out),
            Child::Riser => Riser.step(&mut RiserState::default(), input, &p, cp, out),
            Child::Core => Core.step(&mut CoreState::default(), input, &p, cp, out),
        }
    }

    #[test]
    fn incoming_child_state_is_reset_on_the_cut() {
        let p = vj2(&[("rotate_bars", 8.0), ("phrase_lock", 0.0)]);
        let (mut st, mut out) = (DirectorCore::default(), vec![Rgb(0, 0, 0); N]);
        let mut prev = st.cur();
        for k in 0..2600 {
            one(&mut st, &mut out, k, &ROWS, &p, None);
            if st.cur() != prev {
                let incoming = st.cur();
                let mut want = vec![Rgb(0, 0, 0); N];
                fresh_child_render(incoming, &frame(k, &ROWS, None), &mut want);
                assert_eq!(
                    st.child_out(),
                    &want[..],
                    "frame {k}: {incoming:?} did not land from a Default state"
                );
                return;
            }
            prev = st.cur();
        }
        panic!("no cut landed within 2600 frames");
    }

    // ------------------------------ palettes -----------------------------

    #[test]
    fn embers_runs_through_booth_heat_under_the_director() {
        // A long dwell so the ring never rotates away from the forced child.
        let p = vj2(&[("rotate_bars", 48.0), ("phrase_lock", 1.0)]);
        let room = Room::groove().bands();
        let (mut st, mut out) = (DirectorCore::default(), vec![Rgb(0, 0, 0); N]);
        st.set_cur(Child::Embers);

        let preset = preset_params(Child::Embers);
        let mut heat_state = EmbersState::default();
        let mut heat = vec![Rgb(0, 0, 0); N];
        let mut fest_state = EmbersState::default();
        let mut fest = vec![Rgb(0, 0, 0); N];
        let heat_pal = palettes::find("booth_heat").expect("builtin");

        for k in 0..240 {
            let f = frame(k, &ROWS, Some(&room));
            one(&mut st, &mut out, k, &ROWS, &p, Some(&room));
            Embers.step(
                &mut heat_state,
                &f,
                &Params::new(&preset),
                heat_pal,
                &mut heat,
            );
            Embers.step(&mut fest_state, &f, &Params::new(&preset), pal(), &mut fest);
        }
        assert_eq!(st.cur(), Child::Embers, "the forced child must still run");
        assert_eq!(
            out, heat,
            "Embers under a director must render through booth_heat"
        );
        assert_ne!(
            heat, fest,
            "the palette must actually change the picture (guards the test itself)"
        );
    }

    #[test]
    fn palette_override_only_replaces_festival() {
        let over = Palette::new("x", "X", vec![(0.0, Rgb(0, 0, 255)), (1.0, Rgb(0, 0, 128))]);
        let heat = palettes::find("booth_heat").expect("builtin");
        assert_eq!(
            child_palette(Child::Embers, pal(), Some(&over)).id,
            heat.id,
            "Embers keeps booth_heat through an override"
        );
        for c in [Child::Aurora, Child::Comet, Child::Riser, Child::Core] {
            assert_eq!(child_palette(c, pal(), Some(&over)).id, "x", "{c:?}");
            assert_eq!(
                child_palette(c, pal(), None).id,
                "booth_festival",
                "{c:?} without an override"
            );
        }
    }

    // --------------------------- the mode machine ------------------------

    /// Drive the machine with one scripted room for `frames` frames, from
    /// frame `k0`, and return the frame index it stopped at.
    fn drive(
        st: &mut DirectorCore,
        out: &mut [Rgb],
        p: &HashMap<String, f32>,
        room: &AudioBands,
        k0: usize,
        frames: usize,
    ) -> usize {
        for k in k0..k0 + frames {
            one(st, out, k, &[], p, Some(room));
        }
        k0 + frames
    }

    #[test]
    fn quiet_gate_opens_after_the_sustain_and_has_hysteresis() {
        let p = vj2(&[("rotate_bars", 48.0)]);
        let (mut st, mut out) = (DirectorCore::default(), vec![Rgb(0, 0, 0); SMALL]);
        let groove = Room::groove().bands();
        let silence = Room::silent().bands();
        // Warm up (4 s), then 1.6 s of silence.
        let k = drive(&mut st, &mut out, &p, &groove, 0, 300);
        let k = drive(&mut st, &mut out, &p, &silence, k, 80);
        assert_ne!(st.mode(), Mode::Quiet, "1.33 s: the gate needs 1.5 s of it");
        let k = drive(&mut st, &mut out, &p, &silence, k, 40);
        assert_eq!(st.mode(), Mode::Quiet);
        assert_eq!(
            st.pending().map(|(c, _)| c),
            Some(Child::Aurora),
            "quiet cuts to Aurora"
        );
        let at = st.pending().expect("queued").1;
        assert!(
            (at / 4.0 - (at / 4.0).round()).abs() < 1e-3,
            "quiet cuts on the next 4-beat line, got {at}"
        );

        // Hysteresis: quiet_th default ≈ 0.0266, so 0.03 must not clear it
        // (< 1.8×) and 0.05 must.
        let bounce = Room::silent().level(0.03).bands();
        let k = drive(&mut st, &mut out, &p, &bounce, k, 30);
        assert_eq!(st.mode(), Mode::Quiet, "0.03 is below 1.8 × quiet_th");
        let loud = Room::silent().level(0.05).kick(true).bands();
        drive(&mut st, &mut out, &p, &loud, k, 30);
        assert_ne!(st.mode(), Mode::Quiet, "0.05 clears the gate");
    }

    #[test]
    fn kickless_latches_riser_when_the_highs_rise() {
        let p = vj2(&[("rotate_bars", 48.0)]);
        let (mut st, mut out) = (DirectorCore::default(), vec![Rgb(0, 0, 0); SMALL]);
        let groove = Room::groove().bands();
        // Rising highs: high_env well over high_slow.
        let build = Room::groove().kick(false).highs(0.30, 0.10).bands();
        let k = drive(&mut st, &mut out, &p, &groove, 0, 300);
        // 1.4 s without a kick.
        let k = drive(&mut st, &mut out, &p, &build, k, 90);
        assert_eq!(st.mode(), Mode::Riser);
        assert_eq!(st.pending().map(|(c, _)| c), Some(Child::Riser));

        // Latched: the highs falling back must not flip it to Embers.
        let fallen = Room::groove().kick(false).highs(0.05, 0.20).bands();
        drive(&mut st, &mut out, &p, &fallen, k, 120);
        assert_eq!(
            st.mode(),
            Mode::Riser,
            "Riser latches until the kick returns"
        );
    }

    #[test]
    fn kickless_picks_embers_when_the_highs_are_flat() {
        let p = vj2(&[("rotate_bars", 48.0)]);
        let (mut st, mut out) = (DirectorCore::default(), vec![Rgb(0, 0, 0); SMALL]);
        let groove = Room::groove().bands();
        let breakdown = Room::groove().kick(false).highs(0.05, 0.20).bands();
        let k = drive(&mut st, &mut out, &p, &groove, 0, 300);
        drive(&mut st, &mut out, &p, &breakdown, k, 90);
        assert_eq!(st.mode(), Mode::Embers);
        assert_eq!(st.pending().map(|(c, _)| c), Some(Child::Embers));
    }

    #[test]
    fn embers_promotes_to_riser_one_way() {
        let p = vj2(&[("rotate_bars", 48.0)]);
        let (mut st, mut out) = (DirectorCore::default(), vec![Rgb(0, 0, 0); SMALL]);
        let groove = Room::groove().bands();
        let breakdown = Room::groove().kick(false).highs(0.05, 0.20).bands();
        let k = drive(&mut st, &mut out, &p, &groove, 0, 300);
        let k = drive(&mut st, &mut out, &p, &breakdown, k, 90);
        assert_eq!(st.mode(), Mode::Embers);

        // 8 beats at 124 BPM ≈ 3.9 s ≈ 233 frames, then the highs climb.
        let climbing = Room::groove().kick(false).highs(0.40, 0.10).bands();
        let k = drive(&mut st, &mut out, &p, &breakdown, k, 250);
        assert_eq!(st.mode(), Mode::Embers, "still a breakdown");
        let k = drive(&mut st, &mut out, &p, &climbing, k, 30);
        assert_eq!(st.mode(), Mode::Riser, "one-way promotion");

        // …and never back: flat highs leave it in Riser.
        drive(&mut st, &mut out, &p, &breakdown, k, 300);
        assert_eq!(st.mode(), Mode::Riser, "Riser → Embers is not a transition");
    }

    #[test]
    fn a_loud_kick_return_drops_on_the_next_beat_and_holds() {
        let p = vj2(&[
            ("rotate_bars", 48.0),
            ("drop_hold_bars", 8.0),
            ("dissolve_beats", 0.0),
        ]);
        let (mut st, mut out) = (DirectorCore::default(), vec![Rgb(0, 0, 0); SMALL]);
        let groove = Room::groove().bands();
        let gap = Room::groove().kick(false).bands();
        // Warm up, then a 1 s kick gap, then a loud return.
        let k = drive(&mut st, &mut out, &p, &groove, 0, 300);
        let k = drive(&mut st, &mut out, &p, &gap, k, 60);
        let loud = Room {
            level: 0.9,
            level_slow: 0.30,
            kick: true,
            bass_env: 0.60,
            bass_base: 0.20,
            high_env: 0.10,
            high_slow: 0.10,
        }
        .bands();
        one(&mut st, &mut out, k, &[], &p, Some(&loud));
        assert_eq!(st.mode(), Mode::Drop);
        let (target, at) = st.pending().expect("a drop queues a cut");
        assert!(
            matches!(target, Child::Core | Child::Strokes),
            "a drop lands on Core or Strokes, got {target:?}"
        );
        let beats_now = (k as f32 * DT) * BPM / 60.0;
        assert!(
            (at - (beats_now.floor() + 1.0)).abs() < 1e-3,
            "a drop cuts on the next beat: at {at}, now {beats_now}"
        );

        // Let it land and hold: 8 bars = 32 beats ≈ 15.5 s ≈ 930 frames.
        let k = drive(&mut st, &mut out, &p, &groove, k + 1, 200);
        assert_eq!(st.cur(), target, "the drop child landed");
        assert_eq!(st.mode(), Mode::Drop, "and is held");
        drive(&mut st, &mut out, &p, &groove, k, 1200);
        assert_eq!(st.mode(), Mode::Ring, "the hold expires back into the ring");
    }

    // -------------------------------- the ring ---------------------------

    #[test]
    fn ring_never_repeats_across_laps() {
        let mut st = DirectorCore {
            rng: Rng32::new(12345),
            ..Default::default()
        };
        let mut seen = Vec::new();
        for _ in 0..12 {
            st.advance_ring(0.6);
            let next = st.ring[st.ring_pos];
            assert_ne!(next, st.cur, "a cut never targets the running child");
            // Landing bookkeeping, as `step` does it.
            st.cur = next;
            st.last_ring_child = next;
            seen.push(next);
        }
        for w in seen.windows(2) {
            assert_ne!(w[0], w[1], "no two consecutive children may be equal");
        }
    }

    #[test]
    fn variety_zero_keeps_the_ring_order() {
        let mut st = DirectorCore {
            rng: Rng32::new(999),
            ..Default::default()
        };
        for _ in 0..12 {
            st.advance_ring(0.0);
            st.cur = st.ring[st.ring_pos];
            st.last_ring_child = st.cur;
            assert_eq!(st.ring, RING_INIT, "variety 0 is a metronomic fixed ring");
        }
    }

    // ------------------------------ frozen clock -------------------------

    #[test]
    fn a_paused_clock_freezes_the_machine() {
        let p = vj2(&[("rotate_bars", 8.0), ("phrase_lock", 0.0)]);
        let (mut st, mut out) = (DirectorCore::default(), vec![Rgb(0, 0, 0); SMALL]);
        for k in 0..120 {
            one(&mut st, &mut out, k, &[], &p, None);
        }
        // Pause at the last live frame's time: `dt = 0`, `t` unchanged.
        let t = 119.0 * DT;
        let held = EffectInput {
            t_secs: t,
            prev_t_secs: t,
            dt_secs: 0.0,
            bpm: BPM,
            rows: &[],
            audio: None,
            ..EffectInput::STILL
        };
        // The first paused frame establishes the held picture (it is the
        // first frame with `dt = 0`); the next hundred must not move it.
        BoothVj2.step(&mut st, &held, &Params::new(&p), pal(), &mut out);
        let (mode, cur, pending, dim) = (st.mode(), st.cur(), st.pending(), st.dim_env());
        let before = out.clone();
        for _ in 0..100 {
            BoothVj2.step(&mut st, &held, &Params::new(&p), pal(), &mut out);
        }
        assert_eq!(st.mode(), mode);
        assert_eq!(st.cur(), cur);
        assert_eq!(st.pending(), pending);
        assert!((st.dim_env() - dim).abs() < 1e-6, "dim must not slew");
        assert_eq!(out, before, "a frozen clock must freeze the picture");
    }
}
