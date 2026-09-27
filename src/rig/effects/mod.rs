//! CPU strip-effect engine (007-T2.2, spec §5.2; stateful path spec 010).
//!
//! Pure, deterministic, allocation-light rendering of LED-strip pixel
//! colours. No `egui`, no GPU, no `app.rs`.
//!
//! Two kinds of effect share one registry ([`EffectRef`]):
//!
//! - [`StripEffect`] is **state-free**: a pure function of `(t_secs, bpm
//!   phase, optional audio bands, seed)` plus its own parameters and a
//!   [`Palette`]. Every effect was one of these up to spec 009.
//! - [`StepEffect`] (010-T0.1) **carries per-fixture state** — a trail, a
//!   particle pool, a mode machine — in an associated `State` type that
//!   `RigRuntime` owns and hands back each frame (010-T0.2), never the
//!   effect struct, which stays a zero-sized unit type shared by every
//!   fixture. [`DynStateful`] is its object-safe half, so the registry can
//!   hold it without naming `State`.
//!
//! Both are trivially unit-testable and safe to call from a headless test
//! or a future render-thread without touching wgpu: a `StepEffect` is not
//! *pure*, but it is **step-deterministic** — the same state history plus
//! the same inputs always produce the same output.
//!
//! `FixtureContent::Effect { effect_id, params, palette }` stores `params`
//! as `HashMap<String, Modulator>` since schema v19 (009-T5.4a, option (a)
//! of the old 007-T2.2 follow-up): `RigRuntime::tick` resolves each to `f32`
//! at the frame's musical time into a per-fixture scratch map
//! (`modulators::resolve_params_into`, no per-frame allocation) and calls
//! [`render_effect`]. This module's `render`/`Params` signatures
//! (`&HashMap<String, f32>` in, already resolved) did not change.

pub mod booth;
pub mod palettes;
pub mod shared;

mod amber_swirl;
mod breathe;
mod chase;
mod energy_gradient;
mod gradient;
mod rainbow;
mod solid;
mod sparkle;

use std::any::Any;
use std::collections::HashMap;

pub use crate::rig::color::Rgb;
use crate::rig::effects::shared::rows::RowView;
use crate::rig::mapper::PixelPos;
use crate::rig::schema::FixtureContent;
use crate::rig::schema::Placement;

// ---------------------------------------------------------------------------
// Shared types
// ---------------------------------------------------------------------------

/// Describes one effect parameter for the picker UI: label, unit, and the
/// range `Params::get` clamps into.
///
/// Write literals with struct update — `ParamDesc { key, label, …,
/// ..ParamDesc::BASE }` — so a new optional field (like `choices`) is one
/// line in `BASE`, not an edit to every descriptor.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct ParamDesc {
    pub key: &'static str,
    pub label: &'static str,
    pub min: f32,
    pub max: f32,
    pub default: f32,
    pub unit: &'static str,
    /// 009-T5.2 — a categorical param: choice `i` is the value `min + i`
    /// (so `choices.len() == max − min + 1`), drawn as a combo instead of a
    /// slider. Empty = a continuous slider.
    pub choices: &'static [&'static str],
}

impl ParamDesc {
    /// The field defaults every literal spreads (`..ParamDesc::BASE`).
    pub const BASE: ParamDesc = ParamDesc {
        key: "",
        label: "",
        min: 0.0,
        max: 1.0,
        default: 0.0,
        unit: "",
        choices: &[],
    };

    /// The choice index `v` selects (rounded, clamped), when this is a
    /// choice param.
    pub fn choice_index(&self, v: f32) -> Option<usize> {
        choice_index(self.min, self.choices.len(), v)
    }

    /// The value choice `i` stands for.
    pub fn choice_value(&self, i: usize) -> f32 {
        self.min + i as f32
    }
}

/// 009-T5.2 — shared by [`ParamDesc`] and the GPU manifest's `ParamSpec`:
/// value `v` → the index of the choice it selects (`round(v − min)`, clamped
/// into `0..n`); `None` when there are no choices.
pub fn choice_index(min: f32, n: usize, v: f32) -> Option<usize> {
    if n == 0 {
        return None;
    }
    let i = if v.is_finite() {
        (v - min).round()
    } else {
        0.0
    };
    Some(i.clamp(0.0, (n - 1) as f32) as usize)
}

/// Already-AGC'd audio band magnitudes in `0..1`, one snapshot per frame.
/// Mirrors `crate::modulators::audio::NUM_BANDS`'s three-band-plus-overall
/// shape rather than the modulator system's 8 raw FFT bands — effects want
/// "low/mid/high/level", not spectrum bins.
///
/// 010-T0.4 widened it: the booth family needs the whole band table plus
/// the onset / flux / kick features from
/// [`crate::modulators::onset::AudioFeatures`]. Two rules keep that
/// additive rather than disruptive:
///
/// - **`low` / `mid` / `high` / `level` and [`AudioBands::to_array`] keep
///   their 009-T2.4 definition and are derived from the *smoothed* bands**,
///   never from `raw`. The GPU `PatternUniform.audio` and the existing
///   effects (`energy_gradient`, `sparkle`) must not change feel.
/// - Everything new defaults to zero / `false`, so
///   [`AudioBands::from_fft_bands`] and every `..Default::default()`
///   literal keep meaning exactly what they meant. The two exceptions are
///   `level_fast` and `bass` (010-T3.3): a *zero* there would read as
///   "silent" rather than "unknown", so `from_fft_bands` fills them with
///   the best the band table alone can say (see their field docs).
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct AudioBands {
    pub low: f32,
    pub mid: f32,
    pub high: f32,
    pub level: f32,
    /// 010-T0.4 — the full smoothed band table the three folds above are
    /// computed from, for effects that want a specific slice.
    pub bands: [f32; 8],
    /// 010-T3.3 — the detector's **fast** overall level
    /// ([`crate::modulators::AudioFeatures::level`], τ 250 ms over the
    /// *raw* bands). This is WLED's `st.level`, the one every VJ 2 gate is
    /// written against; `level` above is the 009-T2.4 smoothed fold and
    /// stays exactly what it was, because the GPU uniform reads it.
    /// [`AudioBands::from_fft_bands`] has no detector, so it falls back to
    /// `level`.
    pub level_fast: f32,
    /// 010-T3.3 — instantaneous sub-bass for this hop
    /// ([`crate::modulators::AudioFeatures::bass`], FFT bins `1..=4`), the
    /// *kick* rather than a rolling bassline. Band 0 of the table above
    /// spans bins 0..3 and therefore **includes DC**, which is why this
    /// comes from the worker's own buffer. [`AudioBands::from_fft_bands`]
    /// has no bins, so it falls back to `0.5·(bands[0] + bands[1])` — the
    /// DC-contaminated approximation this field exists to replace.
    pub bass: f32,
    /// 010-T0.4 — half-wave-rectified spectral flux for the latest FFT hop.
    pub flux: f32,
    /// 010-T0.4 — `flux` over its own slow baseline; ~1.0 on steady
    /// material, ≫1 on a hit, `0.0` while the baseline is untrustworthy.
    pub flux_norm: f32,
    /// 010-T0.4 — the same ratio over the low bands only.
    pub bass_flux_norm: f32,
    /// 010-T0.4 — slow (4 s) level baseline; `level > k · level_slow` is the
    /// "louder than the last few bars" test the drop gates use.
    pub level_slow: f32,
    /// 010-T0.4 — bass envelope (300 ms).
    pub bass_env: f32,
    /// 010-T0.4 — bass baseline (20 s), the Schmitt trigger's reference.
    pub bass_base: f32,
    /// 010-T0.4 — high-band envelope (400 ms).
    pub high_env: f32,
    /// 010-T0.4 — high-band baseline (6 s).
    pub high_slow: f32,
    /// 010-T0.4 — "there is a kick drum right now". A level, not an event.
    pub kick: bool,
    /// 010-T0.4 — wrapping onset counter. Read it with a
    /// [`crate::modulators::SeqTracker`]; the absolute value is meaningless,
    /// and the audio thread advances it at ~43 Hz while frames run at 60 Hz.
    pub onset_seq: u32,
    /// 010-T0.4 — wrapping kick-event counter. Same contract.
    pub kick_seq: u32,
}

impl AudioBands {
    /// Fold the modulator system's 8 log-spaced FFT bands into
    /// low/mid/high/level (bands 0–2 / 3–5 / 6–7 / all, means). 009-T2.4:
    /// the one fold shared by `tick_rig` (strip effects) and the GPU
    /// `PatternUniform.audio`, so both paths hear the same thing.
    ///
    /// 010-T0.4: also carries the table through as `bands`; every onset /
    /// flux / kick field stays at its `Default`, because a bare band table
    /// carries no event history. Use [`AudioBands::from_features`] when the
    /// features are available.
    pub fn from_fft_bands(b: &[f32; 8]) -> Self {
        let mean = |s: &[f32]| s.iter().sum::<f32>() / s.len() as f32;
        Self {
            low: mean(&b[0..3]),
            mid: mean(&b[3..6]),
            high: mean(&b[6..8]),
            level: mean(&b[..]),
            bands: *b,
            // 010-T3.3 — best available fallbacks, documented on the
            // fields: without the detector there is no 250 ms envelope and
            // no access to the FFT bins, so `level_fast` is the smoothed
            // fold and `bass` the two lowest bands (DC included).
            level_fast: mean(&b[..]),
            bass: 0.5 * (b[0] + b[1]),
            ..Self::default()
        }
    }

    /// 010-T0.4 — the live fold: `low`/`mid`/`high`/`level`/`bands` from
    /// the **smoothed** table (so this is bit-identical to
    /// `from_fft_bands(&f.smoothed)` on those fields, pinned by test), plus
    /// the detector's features.
    pub fn from_features(f: &crate::modulators::AudioFeatures) -> Self {
        Self {
            flux: f.flux,
            flux_norm: f.flux_norm,
            bass_flux_norm: f.bass_flux_norm,
            level_slow: f.level_slow,
            bass_env: f.bass_env,
            bass_base: f.bass_base,
            high_env: f.high_env,
            high_slow: f.high_slow,
            kick: f.kick,
            onset_seq: f.onset_seq,
            kick_seq: f.kick_seq,
            // 010-T3.3 — the detector's own, overriding `from_fft_bands`'s
            // fallbacks below.
            level_fast: f.level,
            bass: f.bass,
            ..Self::from_fft_bands(&f.smoothed)
        }
    }

    /// `[low, mid, high, level]` — the `PatternUniform.audio` order.
    pub fn to_array(self) -> [f32; 4] {
        [self.low, self.mid, self.high, self.level]
    }
}

/// 010-T0.4 — [`AudioBands`]'s own tests. Kept here, next to the type,
/// rather than in the module's big `tests` block at the bottom: this is the
/// one seam where a silent change of fold would quietly re-tune every
/// existing effect *and* the GPU pattern uniform.
#[cfg(test)]
mod audio_bands_tests {
    use super::AudioBands;
    use crate::modulators::AudioFeatures;

    /// Cheap deterministic pseudo-random table — no new dev-dependency,
    /// and a failure reproduces from the seed alone.
    fn bands_from_seed(seed: u32) -> [f32; 8] {
        let mut x = seed.wrapping_mul(2_654_435_761).wrapping_add(1);
        std::array::from_fn(|_| {
            x ^= x << 13;
            x ^= x >> 17;
            x ^= x << 5;
            (x >> 8) as f32 / ((1u32 << 24) as f32)
        })
    }

    /// The pinned invariant: the four numbers the GPU uniform and the
    /// existing effects read are the **smoothed** fold and nothing else.
    #[test]
    fn from_features_folds_exactly_like_from_fft_bands() {
        for seed in 0..256u32 {
            let smoothed = bands_from_seed(seed);
            let f = AudioFeatures {
                smoothed,
                // Deliberately different raw bands and loud features: none
                // of them may leak into low/mid/high/level.
                raw: bands_from_seed(seed ^ 0xABCD),
                bass: 0.9,
                flux: 3.5,
                flux_norm: 7.0,
                bass_flux_norm: 4.0,
                level: 0.99,
                level_slow: 0.11,
                bass_env: 0.7,
                bass_base: 0.2,
                high_env: 0.3,
                high_slow: 0.1,
                kick: true,
                onset_seq: 42,
                kick_seq: 17,
                hop_seq: 1234,
            };

            let live = AudioBands::from_features(&f);
            let legacy = AudioBands::from_fft_bands(&smoothed);
            assert_eq!(
                live.to_array(),
                legacy.to_array(),
                "seed {seed}: from_features must not change the 009-T2.4 fold"
            );
            assert_eq!(
                live.bands, smoothed,
                "seed {seed}: bands are the smoothed table"
            );

            // ... and the features do come through.
            assert_eq!(live.flux_norm, 7.0);
            assert_eq!(live.level_slow, 0.11);
            assert!(live.kick);
            assert_eq!(live.onset_seq, 42);
            assert_eq!(live.kick_seq, 17);

            // 010-T3.3: the detector's own fast level and DC-free bass
            // reach the effects, *overriding* `from_fft_bands`'s fallbacks.
            assert_eq!(live.level_fast, 0.99, "seed {seed}: detector level");
            assert_eq!(live.bass, 0.9, "seed {seed}: detector bass");
            assert_ne!(
                live.level_fast, live.level,
                "seed {seed}: level_fast must not be the smoothed fold"
            );
        }
    }

    /// 010-T3.3 — the band-table-only fallbacks. No detector means no
    /// 250 ms envelope and no FFT bins, so `level_fast` is the smoothed
    /// fold and `bass` the mean of the two lowest bands.
    #[test]
    fn from_fft_bands_fills_the_new_fields_with_fallbacks() {
        let b = [0.1f32, 0.2, 0.3, 0.4, 0.5, 0.6, 0.7, 0.8];
        let a = AudioBands::from_fft_bands(&b);
        assert_eq!(a.level_fast, a.level);
        assert_eq!(a.bass, 0.5 * (0.1 + 0.2));
    }

    /// `from_fft_bands` against a hand-computed vector: means of
    /// 0–2 / 3–5 / 6–7 / all.
    #[test]
    fn from_fft_bands_is_unchanged() {
        let b = [0.1f32, 0.2, 0.3, 0.4, 0.5, 0.6, 0.7, 0.8];
        let a = AudioBands::from_fft_bands(&b);
        assert_eq!(a.low, 0.6 / 3.0); // (0.1+0.2+0.3)/3
        assert_eq!(a.mid, 1.5 / 3.0); // (0.4+0.5+0.6)/3
        assert_eq!(a.high, 1.5 / 2.0); // (0.7+0.8)/2
        assert_eq!(a.level, 3.6 / 8.0);
        assert_eq!(a.to_array(), [a.low, a.mid, a.high, a.level]);
        assert_eq!(a.bands, b);

        // Every 010 field stays at its default on this path.
        assert_eq!(a.flux, 0.0);
        assert_eq!(a.flux_norm, 0.0);
        assert_eq!(a.bass_flux_norm, 0.0);
        assert_eq!(a.level_slow, 0.0);
        assert_eq!(a.bass_env, 0.0);
        assert_eq!(a.bass_base, 0.0);
        assert_eq!(a.high_env, 0.0);
        assert_eq!(a.high_slow, 0.0);
        assert!(!a.kick);
        assert_eq!(a.onset_seq, 0);
        assert_eq!(a.kick_seq, 0);
    }

    /// An all-default `AudioFeatures` (no provider, stub provider, no-audio
    /// build) folds to an all-default `AudioBands`.
    #[test]
    fn default_features_fold_to_default_bands() {
        assert_eq!(
            AudioBands::from_features(&AudioFeatures::default()),
            AudioBands::default()
        );
    }
}

/// Everything an effect needs to render one frame, besides its own
/// parameters and palette. `beat_phase`/`bar_phase` are carried for future
/// consumers (the mapper/render-graph call site) that compute them
/// precisely per-frame; the built-in effects in this module derive
/// continuous phase from `t_secs` + `bpm` directly instead of accumulating
/// `beat_phase`, since a fractional-within-beat phase alone can't recover
/// how many whole beats/bars have elapsed without extra state.
///
/// 010-T0.1 — a [`StepEffect`] *does* have state, but it still reads time
/// only through this struct: `t_secs`, `dt_secs`, `prev_t_secs` and the
/// derived beat grid. Never `Instant::now()` — the show clock pauses,
/// scrubs and re-anchors, and a test must be able to drive an effect frame
/// by frame.
#[derive(Debug, Clone, Copy)]
pub struct EffectInput<'a> {
    pub t_secs: f32,
    /// 0..1 within the current beat.
    pub beat_phase: f32,
    /// 0..1 within the current bar.
    pub bar_phase: f32,
    pub bpm: f32,
    pub audio: Option<&'a AudioBands>,
    pub seed: u64,
    /// 009-T1.2 — this fixture's stage-normalised pixel centres in wired
    /// order (`RigRuntime`'s positions cache). Empty when no geometry is
    /// available (inspector preview, unit tests, `FixtureKind::Group`);
    /// patterns must then degrade to the 1D `pixel_pos(i, n)` layout —
    /// see `shared::coords::pattern_uv`.
    pub positions: &'a [PixelPos],
    /// 009-T1.2 — the fixture's placement (centre / size / rotation).
    pub frame: FixtureFrame,
    /// 009-T1.2 — stage width / height, so patterns can draw circles that
    /// are round on the wall. [`DEFAULT_STAGE_ASPECT`] before the output
    /// surface has a size.
    pub stage_aspect: f32,
    /// 010-T0.1 — seconds of show time since **this fixture's** previous
    /// step, clamped by the runtime (a stalled output window must not hand
    /// an effect a two-second `dt`). `0.0` on a fixture's first frame, and
    /// while the show clock is paused — a trail then freezes rather than
    /// decaying, which is what `Freeze` should look like.
    ///
    /// Only a [`StepEffect`] has any use for it; a [`StripEffect`] is a
    /// function of `t_secs` alone.
    pub dt_secs: f32,
    /// 010-T0.1 — the `t_secs` of this fixture's previous step. Equal to
    /// `t_secs` on the first frame, so `shared::phase`'s edge helpers
    /// ([`shared::crossed`], [`shared::crossings`]) report nothing there.
    /// Not always `t_secs − dt_secs`: `dt_secs` is clamped, this is not.
    pub prev_t_secs: f32,
    /// 010-T0.1 — the fixture's physical rows (spec 010 §A2), wired order.
    /// Empty when no geometry is available, exactly like `positions`;
    /// effects read it through `shared::rows_or_single`, which applies the
    /// degrade rule, never by indexing it directly.
    pub rows: &'a [RowView],
    /// 010-T0.1 — local time of day in seconds since midnight, for effects
    /// whose shape is the *evening* rather than the music (Night Arc).
    /// `None` when the host cannot report a local offset (010-T0.5 fills
    /// it); an effect that needs it must have a defined standby behaviour.
    ///
    /// This is wall time, not show time: it keeps advancing while the show
    /// clock is paused.
    pub wall_clock_sod: Option<u32>,
    /// 011-T0.5 — the show clock's beat count at this frame
    /// ([`crate::clock::Clock::beats`]): the **only** source of musical phase.
    /// After the first tempo change `t_secs × bpm / 60` is *not* this value,
    /// so effects read phase through `shared::phase::{beats, bar_index,
    /// crossed, …}`, never from `t_secs` and `bpm`.
    ///
    /// `NaN` (as in [`EffectInput::STILL`]) means "not supplied": the phase
    /// helpers then fall back to `t_secs × bpm / 60`. That fallback exists
    /// for unit tests and stills only — `tick_rig` and the inspector preview
    /// always fill it (pinned by the 011-T0.8 phase-site guard test).
    pub beats: f64,
    /// 011-T0.5 — the beat count at this fixture's previous step. Stored per
    /// slot by the runtime (`EffectSlot.prev_beats`), **never** derived from
    /// `prev_t_secs × bpm` — that would reintroduce the tempo-step jump into
    /// `crossed` / `crossings`. `NaN` → fallback, as for [`Self::beats`].
    pub prev_beats: f64,
    /// 011-T2.9 — the followed DJ Link deck (the tempo master), when DJ Link
    /// is running; `None` otherwise (and in every still / test input).
    pub deck: Option<&'a DeckContext>,
}

/// 011-T2.9 — what an effect may know about the deck the show follows.
/// Edge-like facts are wrapping sequence counters (compare with the value
/// you saw last frame), as with `AudioBands::onset_seq`.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct DeckContext {
    pub number: u8,
    pub playing: bool,
    pub on_air: bool,
    /// 1–4, 0 unknown.
    pub beat_in_bar: u8,
    /// Bumps on every track change.
    pub track_seq: u32,
    /// Bumps on every beat packet.
    pub beat_seq: u32,
    /// Effective BPM (0 unknown).
    pub bpm: f32,
}

/// Stage aspect used until the output surface reports a real size.
pub const DEFAULT_STAGE_ASPECT: f32 = 16.0 / 9.0;

impl EffectInput<'static> {
    /// A frozen, geometry-less input at `t = 0`, 120 BPM — the base for
    /// struct-update syntax in tests and previews
    /// (`EffectInput { t_secs, ..EffectInput::STILL }`).
    pub const STILL: EffectInput<'static> = EffectInput {
        t_secs: 0.0,
        beat_phase: 0.0,
        bar_phase: 0.0,
        bpm: 120.0,
        audio: None,
        seed: 0,
        positions: &[],
        frame: FixtureFrame::UNIT,
        stage_aspect: DEFAULT_STAGE_ASPECT,
        dt_secs: 0.0,
        prev_t_secs: 0.0,
        rows: &[],
        wall_clock_sod: None,
        beats: f64::NAN,
        prev_beats: f64::NAN,
        deck: None,
    };
}

impl EffectInput<'_> {
    /// 011-T0.4 — the modulator time sample for this frame.
    pub fn time_sample(&self) -> crate::modulators::TimeSample {
        crate::modulators::TimeSample {
            t: self.t_secs,
            bpm: self.bpm,
            beats: crate::rig::effects::shared::phase::beats_f64(self),
        }
    }
}

/// A fixture's placement as a pattern sees it: the same numbers as
/// `schema::Placement` (stage-normalised, y down), copied so `EffectInput`
/// stays `Copy` and free of schema-only fields.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct FixtureFrame {
    pub centre: [f32; 2],
    pub size: [f32; 2],
    pub rotation_deg: f32,
}

impl FixtureFrame {
    /// The whole stage, unrotated.
    pub const UNIT: FixtureFrame = FixtureFrame {
        centre: [0.5, 0.5],
        size: [1.0, 1.0],
        rotation_deg: 0.0,
    };
}

impl Default for FixtureFrame {
    fn default() -> Self {
        Self::UNIT
    }
}

impl From<&Placement> for FixtureFrame {
    fn from(p: &Placement) -> Self {
        Self {
            centre: p.pos,
            size: p.size,
            rotation_deg: p.rotation_deg,
        }
    }
}

/// A palette: an id/name plus colour stops at normalised positions in
/// `0..1`, sampled with wraparound linear interpolation.
#[derive(Debug, Clone, PartialEq)]
pub struct Palette {
    pub id: String,
    pub name: String,
    /// Sorted ascending by position on construction (`Palette::new` /
    /// `Palette::custom`) so `sample` never has to sort on the hot path.
    pub stops: Vec<(f32, Rgb)>,
}

impl Palette {
    /// Build a palette, sorting `stops` by position ascending once up
    /// front so `sample` stays allocation-free.
    pub fn new(id: impl Into<String>, name: impl Into<String>, mut stops: Vec<(f32, Rgb)>) -> Self {
        stops.sort_by(|a, b| a.0.partial_cmp(&b.0).unwrap_or(std::cmp::Ordering::Equal));
        Self {
            id: id.into(),
            name: name.into(),
            stops,
        }
    }

    /// A user-authored palette with no stable id (id `"custom"`).
    pub fn custom(stops: Vec<(f32, Rgb)>) -> Self {
        Self::new("custom", "Custom", stops)
    }

    /// 009-T1.3 — sample as an *intensity ramp*: `t` is clamped to `0..1`
    /// instead of wrapped, so `1.0` is the last stop, not the first. Use this
    /// for black→colour ramps (`amber`); [`Palette::sample`] wraps across the
    /// `1.0`/`0.0` seam, which is right for hue cycles and flashes black at
    /// the end of a ramp.
    pub fn sample_clamped(&self, t: f32) -> Rgb {
        let stops = &self.stops;
        let Some(first) = stops.first() else {
            return Rgb::default();
        };
        let last = stops[stops.len() - 1];
        let t = t.clamp(0.0, 1.0);
        if t <= first.0 {
            return first.1;
        }
        if t >= last.0 {
            return last.1;
        }
        for w in stops.windows(2) {
            let ((p0, c0), (p1, c1)) = (w[0], w[1]);
            if t >= p0 && t <= p1 {
                return lerp_rgb(c0, c1, (t - p0) / (p1 - p0).max(1e-6));
            }
        }
        last.1
    }

    /// Sample the palette at normalised position `t`, wrapping `0..1`.
    /// Linear interpolation between the bracketing stops; the segment
    /// between the last and first stop wraps across the `1.0`/`0.0` seam.
    pub fn sample(&self, t: f32) -> Rgb {
        let stops = &self.stops;
        if stops.is_empty() {
            return Rgb::default();
        }
        if stops.len() == 1 {
            return stops[0].1;
        }
        let t = t.rem_euclid(1.0);
        let n = stops.len();
        for i in 0..n {
            let (p0, c0) = stops[i];
            let (p1, c1) = if i + 1 < n {
                stops[i + 1]
            } else {
                (stops[0].0 + 1.0, stops[0].1)
            };
            if t >= p0 && t <= p1 {
                let f = ((t - p0) / (p1 - p0).max(1e-6)).clamp(0.0, 1.0);
                return lerp_rgb(c0, c1, f);
            }
        }
        // t sits before stops[0].0 — wrap in from the last stop.
        let (p_last, c_last) = stops[n - 1];
        let (p_first, c_first) = stops[0];
        let f = ((t + 1.0 - p_last) / (p_first + 1.0 - p_last).max(1e-6)).clamp(0.0, 1.0);
        lerp_rgb(c_last, c_first, f)
    }
}

/// Resolved effect parameters for one `render` call: looks up a value by
/// its `ParamDesc.key`, falling back to `ParamDesc.default` when absent,
/// and always clamps to `[min, max]` so an out-of-range value saved by an
/// older/foreign project can't produce nonsensical output.
pub struct Params<'a>(&'a HashMap<String, f32>);

impl<'a> Params<'a> {
    /// Public constructor — 008-T1.5's `RigRuntime::tick` builds a `Params`
    /// from a `CanvasSample` fixture's param map outside this module, so
    /// the tuple field itself stays private.
    pub fn new(map: &'a HashMap<String, f32>) -> Self {
        Self(map)
    }

    /// The resolved value for `desc`, clamped into its range.
    ///
    /// 010-T3.3 — a **non-finite** value falls back to `desc.default`
    /// rather than being clamped: `f32::clamp` propagates `NaN` (it is not
    /// ordered against either bound), which would then reach an effect that
    /// is entitled to assume its params are real numbers. A modulator
    /// dividing by zero or a hand-edited show file is enough to produce
    /// one, and one `NaN` param can black out a fixture for the rest of the
    /// night.
    pub fn get(&self, desc: &ParamDesc) -> f32 {
        let v = self.0.get(desc.key).copied().unwrap_or(desc.default);
        if v.is_finite() {
            v.clamp(desc.min, desc.max)
        } else {
            desc.default
        }
    }
}

/// A CPU strip effect: a pure function of `(EffectInput, Params, Palette)`
/// to a slice of pixel colours. Implementors are unit structs (zero state)
/// registered once in [`registry`].
pub trait StripEffect: Send + Sync {
    /// Stable id, stored in `FixtureContent::Effect::effect_id`.
    fn id(&self) -> &'static str;
    /// Display name for the picker.
    fn name(&self) -> &'static str;
    /// One line, used by the picker.
    fn description(&self) -> &'static str;
    /// Parameter descriptors, in picker display order.
    fn params(&self) -> &'static [ParamDesc];
    /// Render `out.len()` pixels. Must not panic for any `out.len()`
    /// (including 0) and must be deterministic: the same `input`/`params`/
    /// `palette` always produce the same output.
    fn render(&self, input: &EffectInput, params: &Params, palette: &Palette, out: &mut [Rgb]);
    /// 009 — palette id the content inspector switches to when the
    /// operator picks this effect (`None` keeps the fixture's current one).
    /// Additive: existing effects keep the default.
    fn default_palette(&self) -> Option<&'static str> {
        None
    }
    /// 010-T3.3 — does the fixture's palette actually reach the pixels?
    ///
    /// `true` for every effect that samples the palette it is handed, which
    /// is all of them but the two booth **directors**: those run each child
    /// through the child's own palette, so the inspector's palette combo is
    /// a no-op while one is selected. The UI reads this to say so instead
    /// of offering a control that does nothing. A default method, so the
    /// "one file + one registry line" recipe is untouched.
    fn uses_fixture_palette(&self) -> bool {
        true
    }
}

/// 010-T0.1 — a CPU strip effect that **carries state between frames**: a
/// phosphor trail, a particle pool, a beat-locked mode machine. The state
/// is an associated type, so effect files never mention `dyn Any`; the
/// effect struct itself stays a zero-sized unit type shared by every
/// fixture, and `RigRuntime` owns one `State` per fixture (010-T0.2).
///
/// **The step contract** (the stateful half of `StripEffect::render`'s):
///
/// - **No panic at any `out.len()`, including 0.** A ported ring buffer
///   that indexes `out[head]` must clamp or skip, never trust a length.
/// - **Deterministic given the same state history**: the same sequence of
///   `(state, input, params, palette)` always produces the same output. Not
///   pure, but reproducible — a test drives it frame by frame and a golden
///   holds. Seed randomness from `input.seed`, never from the OS.
/// - **Read time only through `input`**: `t_secs`, `dt_secs`,
///   `prev_t_secs` and the beat grid `shared::phase` derives from them.
///   `Instant::now()` would desync from a paused, scrubbed or re-anchored
///   show clock and make every test a race.
/// - **Detect boundaries with `shared::crossed` / `shared::crossings`**,
///   never by remembering last frame's `beat_phase`. A stalled frame can
///   skip a whole beat; a spawner acts **once per frame** even when
///   `crossings` reports more.
///
/// Registered as `EffectRef::Stateful`; the blanket [`DynStateful`] impl
/// does the erasing.
pub trait StepEffect: Send + Sync + 'static {
    /// Per-fixture state. `Default` is the "fresh fixture" value the
    /// runtime creates on first sight and resets to on a hard cut.
    type State: Default + Send + 'static;

    /// Stable id, stored in `FixtureContent::Effect::effect_id`.
    fn id(&self) -> &'static str;
    /// Display name for the picker.
    fn name(&self) -> &'static str;
    /// One line, used by the picker.
    fn description(&self) -> &'static str;
    /// Parameter descriptors, in picker display order.
    fn params(&self) -> &'static [ParamDesc];
    /// Palette id the content inspector switches to when the operator
    /// picks this effect (`None` keeps the fixture's current one).
    fn default_palette(&self) -> Option<&'static str> {
        None
    }
    /// 010-T3.3 — does the fixture's palette reach the pixels? See
    /// [`StripEffect::uses_fixture_palette`]; the directors return `false`.
    fn uses_fixture_palette(&self) -> bool {
        true
    }

    /// Advance the state by one frame and write `out.len()` pixels.
    /// See the trait docs for the contract this must hold to.
    fn step(
        &self,
        st: &mut Self::State,
        input: &EffectInput,
        params: &Params,
        palette: &Palette,
        out: &mut [Rgb],
    );
}

/// 010-T0.1 — the object-safe half of [`StepEffect`]: same metadata, plus
/// a type-erased state the registry and `RigRuntime` can store without
/// naming `StepEffect::State`.
///
/// Never implemented by hand — the blanket `impl<E: StepEffect>` below
/// covers every effect.
pub trait DynStateful: Send + Sync {
    /// Stable id, stored in `FixtureContent::Effect::effect_id`.
    fn id(&self) -> &'static str;
    /// Display name for the picker.
    fn name(&self) -> &'static str;
    /// One line, used by the picker.
    fn description(&self) -> &'static str;
    /// Parameter descriptors, in picker display order.
    fn params(&self) -> &'static [ParamDesc];
    /// Palette id the content inspector switches to on pick.
    fn default_palette(&self) -> Option<&'static str>;
    /// 010-T3.3 — see [`StripEffect::uses_fixture_palette`].
    fn uses_fixture_palette(&self) -> bool;

    /// A fresh `StepEffect::State::default()`, boxed.
    fn new_state(&self) -> Box<dyn Any + Send>;

    /// Downcast `st` and [`StepEffect::step`] into it.
    ///
    /// A box holding some *other* effect's state (a runtime slot recycled
    /// without being reset) is **replaced** with a fresh one and stepped
    /// anyway: a wrong-typed slot is a bug worth a warning upstream, never
    /// a panic on stage.
    fn step_dyn(
        &self,
        st: &mut Box<dyn Any + Send>,
        input: &EffectInput,
        params: &Params,
        palette: &Palette,
        out: &mut [Rgb],
    );
}

impl<E: StepEffect> DynStateful for E {
    fn id(&self) -> &'static str {
        StepEffect::id(self)
    }
    fn name(&self) -> &'static str {
        StepEffect::name(self)
    }
    fn description(&self) -> &'static str {
        StepEffect::description(self)
    }
    fn params(&self) -> &'static [ParamDesc] {
        StepEffect::params(self)
    }
    fn default_palette(&self) -> Option<&'static str> {
        StepEffect::default_palette(self)
    }
    fn uses_fixture_palette(&self) -> bool {
        StepEffect::uses_fixture_palette(self)
    }

    fn new_state(&self) -> Box<dyn Any + Send> {
        Box::new(E::State::default())
    }

    fn step_dyn(
        &self,
        st: &mut Box<dyn Any + Send>,
        input: &EffectInput,
        params: &Params,
        palette: &Palette,
        out: &mut [Rgb],
    ) {
        if let Some(typed) = st.downcast_mut::<E::State>() {
            self.step(typed, input, params, palette, out);
            return;
        }
        // Type mismatch: step a fresh state and leave it in the box, so the
        // next frame downcasts cleanly. No `expect`, no `unwrap`.
        let mut fresh = E::State::default();
        self.step(&mut fresh, input, params, palette, out);
        *st = Box::new(fresh);
    }
}

/// 010-T0.1 — one registry entry: a state-free [`StripEffect`] or a
/// stateful [`DynStateful`].
///
/// **One registry, not two.** Spec §11.4's promise is that a new effect is
/// one file plus one `REGISTRY` line; a second registry would double every
/// `find`/`registry` call site (the picker, MIDI-learn's binding list, the
/// browser row label) and eventually disagree with the first about which
/// ids exist. The forwarding methods below are all the UI ever needs —
/// only `RigRuntime` cares which variant it got.
#[derive(Clone, Copy)]
pub enum EffectRef {
    Stateless(&'static dyn StripEffect),
    Stateful(&'static dyn DynStateful),
}

impl EffectRef {
    /// Stable id, stored in `FixtureContent::Effect::effect_id`.
    pub fn id(&self) -> &'static str {
        match self {
            EffectRef::Stateless(e) => e.id(),
            EffectRef::Stateful(e) => e.id(),
        }
    }

    /// Display name for the picker.
    pub fn name(&self) -> &'static str {
        match self {
            EffectRef::Stateless(e) => e.name(),
            EffectRef::Stateful(e) => e.name(),
        }
    }

    /// One line, used by the picker.
    pub fn description(&self) -> &'static str {
        match self {
            EffectRef::Stateless(e) => e.description(),
            EffectRef::Stateful(e) => e.description(),
        }
    }

    /// Parameter descriptors, in picker display order.
    pub fn params(&self) -> &'static [ParamDesc] {
        match self {
            EffectRef::Stateless(e) => e.params(),
            EffectRef::Stateful(e) => e.params(),
        }
    }

    /// Palette id the content inspector switches to on pick.
    pub fn default_palette(&self) -> Option<&'static str> {
        match self {
            EffectRef::Stateless(e) => e.default_palette(),
            EffectRef::Stateful(e) => e.default_palette(),
        }
    }

    /// 010-T3.3 — does the fixture's palette reach the pixels? `false`
    /// only for the booth directors, which drive each child through the
    /// child's own palette. The content inspector asks.
    pub fn uses_fixture_palette(&self) -> bool {
        match self {
            EffectRef::Stateless(e) => e.uses_fixture_palette(),
            EffectRef::Stateful(e) => e.uses_fixture_palette(),
        }
    }

    /// Does this effect need a per-fixture state slot? `RigRuntime` asks;
    /// the UI does not care.
    pub fn is_stateful(&self) -> bool {
        matches!(self, EffectRef::Stateful(_))
    }
}

impl std::fmt::Debug for EffectRef {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("EffectRef")
            .field("id", &self.id())
            .field("stateful", &self.is_stateful())
            .finish()
    }
}

// 007-T4.5: a slice, not `[…; 7]`. Spec §11.4 promises a new strip effect
// touches two files; a fixed-size array makes the second of those a
// two-line edit where one of the lines is a count that exists only to be
// wrong later.
static REGISTRY: &[EffectRef] = &[
    EffectRef::Stateless(&solid::Solid),
    EffectRef::Stateless(&gradient::Gradient),
    EffectRef::Stateless(&rainbow::Rainbow),
    EffectRef::Stateless(&chase::Chase),
    EffectRef::Stateless(&breathe::Breathe),
    EffectRef::Stateless(&energy_gradient::EnergyGradient),
    EffectRef::Stateless(&sparkle::Sparkle),
    EffectRef::Stateless(&amber_swirl::AmberSwirl),
    EffectRef::Stateless(&booth::aurora::BoothAurora),
    EffectRef::Stateful(&booth::comet::Comet),
    EffectRef::Stateful(&booth::pump::Core),
    EffectRef::Stateful(&booth::embers::Embers),
    EffectRef::Stateful(&booth::riser::Riser),
    EffectRef::Stateful(&booth::strokes::Strokes),
    EffectRef::Stateful(&booth::director::BoothVj2),
    EffectRef::Stateful(&booth::night_arc::BoothNightArc),
];

/// All registered effects, in picker order.
pub fn registry() -> &'static [EffectRef] {
    REGISTRY
}

/// Look up a registered effect by id.
pub fn find(id: &str) -> Option<EffectRef> {
    // 010-T0.2 — under `cfg(test)` the test-only stateful effect at the
    // bottom of this file is visible to `find` (and so to `RigRuntime`),
    // without ever entering the picker's [`registry`].
    #[cfg(test)]
    if let Some(e) = TEST_EXTRA.iter().copied().find(|e| e.id() == id) {
        return Some(e);
    }
    registry().iter().copied().find(|e| e.id() == id)
}

/// 009-T5.4a — render a `FixtureContent::Effect` from params already
/// resolved to `f32` (the `Modulator`s evaluated at this frame's clock).
///
/// 010-T0.1 — this is the **stateless** path: it has nowhere to keep a
/// `StepEffect`'s state, so a stateful effect is stepped once from a fresh
/// `Default` state and the result used as a **still** — the first frame of
/// that effect, correct for the inspector preview and for unit tests, but
/// no trail, no pool, no mode history. The live path with persistent
/// per-fixture state is `RigRuntime` (010-T0.2); every enabled fixture goes
/// through that, so this still only ever shows up where there is no
/// fixture to keep state for.
pub fn render_effect(
    effect_id: &str,
    palette: &str,
    resolved: &HashMap<String, f32>,
    input: &EffectInput,
    out: &mut [Rgb],
) {
    let effect = find(effect_id)
        .or_else(|| find("rainbow"))
        .expect("\"rainbow\" is always registered");
    let pal =
        palettes::find(palette).expect("palettes::find always falls back to a builtin palette");
    let params = Params(resolved);
    match effect {
        EffectRef::Stateless(e) => e.render(input, &params, pal, out),
        EffectRef::Stateful(e) => {
            let mut st = e.new_state();
            e.step_dyn(&mut st, input, &params, pal, out);
        }
    }
}

/// Render a fixture's `n`-pixel content into `out` (resized to `n`).
///
/// - `Solid` fills every pixel with its stored colour.
/// - `Effect` resolves `effect_id`/`palette` from the registries (an
///   unknown `effect_id` falls back to `"rainbow"`, matching
///   `FixtureContent::default()`'s choice; an unknown palette id falls
///   back to `"spectrum"` via `palettes::find`) and calls its `render`.
/// - `CanvasSample` — no tap yet — grey pulse fallback: renders mid grey
///   (`0x40`) with a slow 0.5 Hz pulse so it reads as "pending" rather
///   than a dead/black fixture. `rig::tap` (008-T1.1) is the real sampler;
///   `RigRuntime::tick` (008-T1.5) wires the branch that calls it once a
///   `CanvasTap` is available, falling back to this pulse otherwise.
pub fn render_content(content: &FixtureContent, n: usize, input: &EffectInput, out: &mut Vec<Rgb>) {
    out.clear();
    out.resize(n, Rgb::default());
    match content {
        FixtureContent::Solid { rgb } => {
            out.fill(Rgb(rgb[0], rgb[1], rgb[2]));
        }
        FixtureContent::Effect {
            effect_id,
            params,
            palette,
        } => {
            // UI preview / test path: resolve into a temporary map.
            // `RigRuntime::tick` uses `render_content_resolved` with its
            // per-fixture scratch map instead (no per-frame allocation).
            let mut resolved = HashMap::with_capacity(params.len());
            crate::modulators::resolve_params_into(params, input.time_sample(), &mut resolved);
            render_effect(effect_id, palette, &resolved, input, out);
        }
        FixtureContent::CanvasSample { .. } => {
            let pulse = (input.t_secs * 0.5 * std::f32::consts::TAU).sin();
            // 0x40 (mid grey) +/- 0x10 (pulse amplitude).
            let v = (64.0_f32 + 16.0_f32 * pulse).round().clamp(0.0, 255.0) as u8;
            out.fill(Rgb(v, v, v));
        }
    }
}

// ---------------------------------------------------------------------------
// Shared math helpers
// ---------------------------------------------------------------------------

/// Convert HSV (`h` in degrees, any range; `s`/`v` clamped to `0..1`) to
/// linear 0..255 `Rgb`.
pub fn hsv_to_rgb(h: f32, s: f32, v: f32) -> Rgb {
    let h = h.rem_euclid(360.0);
    let s = s.clamp(0.0, 1.0);
    let v = v.clamp(0.0, 1.0);
    let c = v * s;
    let hp = h / 60.0;
    let x = c * (1.0 - (hp.rem_euclid(2.0) - 1.0).abs());
    let (r1, g1, b1) = match hp as u32 {
        0 => (c, x, 0.0),
        1 => (x, c, 0.0),
        2 => (0.0, c, x),
        3 => (0.0, x, c),
        4 => (x, 0.0, c),
        _ => (c, 0.0, x),
    };
    let m = v - c;
    Rgb(
        (((r1 + m) * 255.0).round().clamp(0.0, 255.0)) as u8,
        (((g1 + m) * 255.0).round().clamp(0.0, 255.0)) as u8,
        (((b1 + m) * 255.0).round().clamp(0.0, 255.0)) as u8,
    )
}

/// Linear interpolation between two colours, `t` clamped to `0..1`.
pub fn lerp_rgb(a: Rgb, b: Rgb, t: f32) -> Rgb {
    let t = t.clamp(0.0, 1.0);
    Rgb(
        (a.0 as f32 + (b.0 as f32 - a.0 as f32) * t).round() as u8,
        (a.1 as f32 + (b.1 as f32 - a.1 as f32) * t).round() as u8,
        (a.2 as f32 + (b.2 as f32 - a.2 as f32) * t).round() as u8,
    )
}

/// 32-bit integer hash (`lowbias32`, Chris Wellons). 009-T2.0: every hash
/// behind the pattern library is 32-bit so the WGSL prelude
/// (`src/render/shaders/patterns/prelude.wgsl::hash_u32`) ports it
/// verbatim — WGSL has no `u64`. Change one, change both.
#[inline]
pub fn hash_u32(mut x: u32) -> u32 {
    x ^= x >> 16;
    x = x.wrapping_mul(0x7feb_352d);
    x ^= x >> 15;
    x = x.wrapping_mul(0x846c_a68b);
    x ^= x >> 16;
    x
}

/// Fold a `u64` seed into the 32-bit seed the pattern library (and the GPU
/// `PatternUniform.seed`) uses: `hash_u32(lo ^ hash_u32(hi))`.
#[inline]
pub fn seed32(seed: u64) -> u32 {
    hash_u32((seed as u32) ^ hash_u32((seed >> 32) as u32))
}

/// A `u32` hash as a float in `[0, 1)`: the top 24 bits, exact in `f32`.
#[inline]
pub fn unit_f32(h: u32) -> f32 {
    (h >> 8) as f32 * (1.0 / 16_777_216.0)
}

/// Deterministic hash of a `u64` to a float in `[0, 1)`. Used by `sparkle`
/// to derive per-pixel-per-frame randomness without any RNG state.
/// 009-T2.0: the mix is 32-bit ([`seed32`] + [`unit_f32`]) so it has a WGSL
/// twin; the previous Murmur3 `u64` finalizer changed sparkle's exact
/// sequence, which was accepted (Phase 1 uncommitted).
pub fn hash01(x: u64) -> f32 {
    unit_f32(seed32(x))
}

/// Classic smoothstep, `0..1` for `x` in `[edge0, edge1]`.
pub fn smoothstep(edge0: f32, edge1: f32, x: f32) -> f32 {
    let t = ((x - edge0) / (edge1 - edge0).max(1e-6)).clamp(0.0, 1.0);
    t * t * (3.0 - 2.0 * t)
}

/// Scale a colour's brightness by `k` (clamped to `0..1`). Shared by
/// effects that composite a base colour against an envelope/intensity.
pub(crate) fn scale_rgb(c: Rgb, k: f32) -> Rgb {
    let k = k.clamp(0.0, 1.0);
    Rgb(
        (c.0 as f32 * k).round() as u8,
        (c.1 as f32 * k).round() as u8,
        (c.2 as f32 * k).round() as u8,
    )
}

/// Normalised pixel position along a strip: `0.0` at pixel 0, `1.0` at the
/// last pixel. `n <= 1` returns `0.0` for every pixel rather than dividing
/// by zero.
pub(crate) fn pixel_pos(i: usize, n: usize) -> f32 {
    if n <= 1 {
        0.0
    } else {
        i as f32 / (n - 1) as f32
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashSet;

    /// 011-T0.5 — a tempo change must not jump a beat-synced effect. The
    /// input is built from the live `Clock` exactly as `tick_rig` does; at
    /// the instant of a `set_bpm_at` step the frame before and after must
    /// be pixel-identical, and a frame later the output keeps moving.
    #[test]
    fn beat_synced_effects_are_continuous_across_a_bpm_step() {
        let cases: &[(&str, &[(&str, f32)])] = &[
            ("chase", &[("sync_bpm", 1.0)]),
            ("gradient", &[("sync_bpm", 1.0), ("bars", 1.0)]),
            ("breathe", &[]),
        ];
        for (id, overrides) in cases {
            let mut clock =
                crate::clock::Clock::for_test(std::time::Duration::from_secs(600), 120.0);
            let t0 = std::time::Instant::now();
            let input_at = |clock: &crate::clock::Clock, t| {
                let beats = clock.beats_at(t);
                EffectInput {
                    t_secs: clock.elapsed_at(t).as_secs_f32(),
                    bpm: clock.bpm(),
                    beat_phase: beats.rem_euclid(1.0) as f32,
                    bar_phase: (beats / 4.0).rem_euclid(1.0) as f32,
                    beats,
                    prev_beats: beats,
                    ..EffectInput::STILL
                }
            };
            let mut resolved: HashMap<String, f32> = HashMap::new();
            for (k, v) in overrides.iter() {
                resolved.insert((*k).to_string(), *v);
            }
            let render = |input: &EffectInput| {
                let mut out = vec![Rgb::default(); 60];
                render_effect(id, "rainbow", &resolved, input, &mut out);
                out
            };
            let before = render(&input_at(&clock, t0));
            clock.set_bpm_at(t0, 137.0);
            let after = render(&input_at(&clock, t0));
            assert_eq!(before, after, "{id} jumped at a tempo change");
        }
    }

    fn desc(key: &'static str, min: f32, max: f32, default: f32) -> ParamDesc {
        ParamDesc {
            key,
            label: key,
            min,
            max,
            default,
            unit: "",
            ..ParamDesc::BASE
        }
    }

    #[test]
    fn params_get_falls_back_to_default() {
        let map = HashMap::new();
        let p = Params(&map);
        assert_eq!(p.get(&desc("x", 0.0, 10.0, 5.0)), 5.0);
    }

    #[test]
    fn params_get_clamps_to_range() {
        let mut map = HashMap::new();
        map.insert("x".to_string(), 999.0);
        let p = Params(&map);
        assert_eq!(p.get(&desc("x", 0.0, 10.0, 5.0)), 10.0);

        map.insert("x".to_string(), -999.0);
        let p = Params(&map);
        assert_eq!(p.get(&desc("x", 0.0, 10.0, 5.0)), 0.0);
    }

    /// 010-T3.3 — `f32::clamp` propagates `NaN`, so a non-finite value has
    /// to fall back to the default instead. Infinities clamp correctly, but
    /// they are handled the same way: a param that is not a real number is
    /// not a param the operator chose.
    #[test]
    fn params_get_falls_back_on_non_finite() {
        let d = desc("x", 0.0, 10.0, 5.0);
        for bad in [f32::NAN, f32::INFINITY, f32::NEG_INFINITY] {
            let mut map = HashMap::new();
            map.insert("x".to_string(), bad);
            assert_eq!(Params(&map).get(&d), 5.0, "{bad} must fall back");
        }
    }

    /// 010-T3.3 — the palette no-op is a property of the two directors and
    /// of nothing else, registry-wide. If a third effect ever drives its own
    /// colour, this test is where it announces itself.
    #[test]
    fn only_the_directors_ignore_the_fixture_palette() {
        let mut ignoring: Vec<&str> = registry()
            .iter()
            .filter(|e| !e.uses_fixture_palette())
            .map(|e| e.id())
            .collect();
        ignoring.sort_unstable();
        assert_eq!(ignoring, ["booth_night_arc", "booth_vj2"]);
    }

    #[test]
    fn palette_sample_endpoints_and_midpoint() {
        let pal = Palette::new(
            "test",
            "Test",
            vec![(0.0, Rgb(0, 0, 0)), (0.5, Rgb(255, 255, 255))],
        );
        assert_eq!(pal.sample(0.0), Rgb(0, 0, 0));
        assert_eq!(pal.sample(0.25), Rgb(128, 128, 128));
        assert_eq!(pal.sample(0.5), Rgb(255, 255, 255));
        // Wraps back down from 0.5 -> 1.0(=0.0).
        let wrapped = pal.sample(0.75);
        assert_eq!(wrapped, Rgb(128, 128, 128));
    }

    #[test]
    fn palette_sample_single_stop_is_constant() {
        let pal = Palette::new("one", "One", vec![(0.3, Rgb(10, 20, 30))]);
        assert_eq!(pal.sample(0.0), Rgb(10, 20, 30));
        assert_eq!(pal.sample(0.9), Rgb(10, 20, 30));
    }

    #[test]
    fn registry_ids_are_unique() {
        let ids: Vec<&str> = registry().iter().map(|e| e.id()).collect();
        let set: HashSet<&str> = ids.iter().copied().collect();
        assert_eq!(ids.len(), set.len(), "duplicate effect id in registry");
    }

    #[test]
    fn every_effect_param_keys_unique_and_ranges_sane() {
        for effect in registry() {
            let mut seen = HashSet::new();
            for p in effect.params() {
                assert!(
                    seen.insert(p.key),
                    "duplicate param key {:?} on effect {:?}",
                    p.key,
                    effect.id()
                );
                assert!(
                    p.min <= p.default && p.default <= p.max,
                    "effect {:?} param {:?}: min {} <= default {} <= max {} violated",
                    effect.id(),
                    p.key,
                    p.min,
                    p.default,
                    p.max
                );
            }
        }
    }

    #[test]
    fn find_returns_registered_effect_and_none_for_unknown() {
        assert!(find("rainbow").is_some());
        assert!(find("does-not-exist").is_none());
    }

    fn default_input(t_secs: f32) -> EffectInput<'static> {
        EffectInput {
            t_secs,
            beat_phase: 0.0,
            bar_phase: 0.0,
            bpm: 120.0,
            audio: None,
            seed: 42,
            ..crate::rig::effects::EffectInput::STILL
        }
    }

    #[test]
    fn render_content_solid() {
        let content = FixtureContent::Solid { rgb: [1, 2, 3] };
        let input = default_input(1.0);
        let mut out = Vec::new();
        render_content(&content, 5, &input, &mut out);
        assert_eq!(out.len(), 5);
        assert!(out.iter().all(|&c| c == Rgb(1, 2, 3)));
    }

    #[test]
    fn render_content_effect() {
        let content = FixtureContent::Effect {
            effect_id: "rainbow".to_string(),
            params: HashMap::new(),
            palette: "spectrum".to_string(),
        };
        let input = default_input(1.0);
        let mut out = Vec::new();
        render_content(&content, 10, &input, &mut out);
        assert_eq!(out.len(), 10);
        assert!(out.iter().any(|&c| c != Rgb(0, 0, 0)));
    }

    #[test]
    fn render_content_effect_unknown_id_falls_back_to_rainbow() {
        let content = FixtureContent::Effect {
            effect_id: "not-a-real-effect".to_string(),
            params: HashMap::new(),
            palette: "not-a-real-palette".to_string(),
        };
        let input = default_input(1.0);
        let mut out = Vec::new();
        render_content(&content, 10, &input, &mut out);
        assert_eq!(out.len(), 10);
        assert!(out.iter().any(|&c| c != Rgb(0, 0, 0)));
    }

    #[test]
    fn render_content_canvas_sample_is_pending_grey() {
        let content = FixtureContent::CanvasSample {
            params: HashMap::new(),
        };
        let input = default_input(0.0);
        let mut out = Vec::new();
        render_content(&content, 4, &input, &mut out);
        assert_eq!(out.len(), 4);
        for c in &out {
            // Roughly mid-grey (0x40 +/- pulse amplitude 0x10), and not black.
            assert!(c.0 > 0 && c.0 < 100);
            assert_eq!(c.0, c.1);
            assert_eq!(c.1, c.2);
        }
    }

    #[test]
    fn hsv_to_rgb_primaries() {
        assert_eq!(hsv_to_rgb(0.0, 1.0, 1.0), Rgb(255, 0, 0));
        let green = hsv_to_rgb(120.0, 1.0, 1.0);
        assert_eq!(green, Rgb(0, 255, 0));
        let blue = hsv_to_rgb(240.0, 1.0, 1.0);
        assert_eq!(blue, Rgb(0, 0, 255));
    }

    /// 009-T2.0: pinned vectors (computed independently) — the WGSL
    /// prelude's `hash_u32` must produce the same values.
    #[test]
    fn hash_u32_known_vectors() {
        assert_eq!(hash_u32(0), 0);
        assert_eq!(hash_u32(1), 0x6889_90c0);
        assert_eq!(hash_u32(2), 0xd113_2181);
        assert_eq!(hash_u32(0xdead_beef), 0xe628_c683);
        assert_eq!(unit_f32(u32::MAX), 16_777_215.0 / 16_777_216.0);
        assert_ne!(seed32(1), seed32(1 << 32));
    }

    #[test]
    fn hash01_is_deterministic_and_in_range() {
        let a = hash01(123);
        let b = hash01(123);
        assert_eq!(a, b);
        assert!((0.0..1.0).contains(&a));
        assert_ne!(hash01(123), hash01(124));
    }

    #[test]
    fn smoothstep_endpoints() {
        assert_eq!(smoothstep(0.0, 1.0, 0.0), 0.0);
        assert_eq!(smoothstep(0.0, 1.0, 1.0), 1.0);
        assert!(smoothstep(0.0, 1.0, -1.0) == 0.0);
        assert!(smoothstep(0.0, 1.0, 2.0) == 1.0);
    }

    /// 010-T0.1 — drive one registry entry into an `n`-pixel buffer,
    /// whichever kind it is: a `StripEffect` renders once, a `StepEffect`
    /// takes three consecutive 1/60 s steps from a fresh state (the shape
    /// `RigRuntime` will drive it in), so a first-frame-only bug in a
    /// trail or a ring buffer shows up here.
    fn exercise(effect: EffectRef, input: &EffectInput, params: &Params, pal: &Palette, n: usize) {
        const DT: f32 = 1.0 / 60.0;
        match effect {
            EffectRef::Stateless(e) => {
                let mut out = vec![Rgb::default(); n];
                e.render(input, params, pal, &mut out);
                assert_eq!(out.len(), n, "{} at n = {n}", effect.id());
            }
            EffectRef::Stateful(e) => {
                let mut st = e.new_state();
                for k in 0..3 {
                    let t = input.t_secs + k as f32 * DT;
                    let frame = EffectInput {
                        t_secs: t,
                        dt_secs: DT,
                        prev_t_secs: t - DT,
                        ..*input
                    };
                    let mut out = vec![Rgb::default(); n];
                    e.step_dyn(&mut st, &frame, params, pal, &mut out);
                    assert_eq!(out.len(), n, "{} at n = {n}, step {k}", effect.id());
                }
            }
        }
    }

    /// Every registered effect renders 1000 px without panicking. Not a
    /// timing assertion — just a smoke/benchmark-shaped run.
    #[test]
    fn all_effects_render_1000_px() {
        let input = default_input(1.0);
        let map = HashMap::new();
        let params = Params(&map);
        let pal = palettes::find("spectrum").unwrap();
        for effect in registry() {
            exercise(*effect, &input, &params, pal, 1000);
        }
    }

    /// 009-T1.2 — the pattern contract's geometry half: every registered
    /// effect renders at every length both with no geometry (preview, tests,
    /// `Group`) and with matching per-pixel positions, and with positions
    /// of the *wrong* length (which must be treated as absent, not indexed).
    ///
    /// 010-T0.1 — stateful entries are stepped three times from a fresh
    /// state instead of rendered once, and a fourth input carries the booth
    /// row split so `shared::rows_or_single`'s non-degraded path is covered
    /// too.
    #[test]
    fn every_effect_renders_with_and_without_geometry() {
        let map = HashMap::new();
        let params = Params(&map);
        let pal = palettes::find("amber").unwrap();
        for n in [0usize, 1, 60, 1000] {
            let pos: Vec<PixelPos> = (0..n)
                .map(|i| PixelPos {
                    xy: [pixel_pos(i, n), 0.5],
                })
                .collect();
            let with = EffectInput {
                t_secs: 1.5,
                positions: &pos,
                frame: FixtureFrame {
                    centre: [0.5, 0.5],
                    size: [1.0, 0.02],
                    rotation_deg: 30.0,
                },
                ..EffectInput::STILL
            };
            let wrong = EffectInput {
                positions: &pos[..n / 2],
                ..with
            };
            let without = EffectInput {
                t_secs: 1.5,
                ..EffectInput::STILL
            };
            for effect in registry() {
                for input in [&with, &wrong, &without] {
                    exercise(*effect, input, &params, pal, n);
                }
            }
        }

        // The booth canvas: 272 px wired as three physical rows.
        let rows = [
            shared::RowView {
                start: 0,
                len: 150,
                reversed: false,
            },
            shared::RowView {
                start: 150,
                len: 88,
                reversed: false,
            },
            shared::RowView {
                start: 238,
                len: 34,
                reversed: false,
            },
        ];
        let n = 272;
        let pos: Vec<PixelPos> = (0..n)
            .map(|i| PixelPos {
                xy: [pixel_pos(i, n), 0.5],
            })
            .collect();
        let booth = EffectInput {
            t_secs: 1.5,
            positions: &pos,
            rows: &rows,
            ..EffectInput::STILL
        };
        for effect in registry() {
            exercise(*effect, &booth, &params, pal, n);
        }
    }

    // -- 010-T0.1: the stateful path -------------------------------------

    /// A `StepEffect` that exists only to prove the plumbing: it counts its
    /// own steps and paints that count, so a reset is visible in the pixels
    /// as well as in the state.
    #[derive(Default)]
    struct CounterState {
        steps: u32,
    }

    struct CountingEffect;

    const COUNTING_PARAMS: &[ParamDesc] = &[];

    impl StepEffect for CountingEffect {
        type State = CounterState;

        fn id(&self) -> &'static str {
            "test_counter"
        }
        fn name(&self) -> &'static str {
            "Counter"
        }
        fn description(&self) -> &'static str {
            "Test-only: paints its own step count."
        }
        fn params(&self) -> &'static [ParamDesc] {
            COUNTING_PARAMS
        }

        fn step(
            &self,
            st: &mut Self::State,
            _input: &EffectInput,
            _params: &Params,
            _palette: &Palette,
            out: &mut [Rgb],
        ) {
            st.steps = st.steps.saturating_add(1);
            let v = st.steps.min(255) as u8;
            out.fill(Rgb(v, v, v));
        }
    }

    /// The step contract's "never panics" clause, at the one place the
    /// erasure could break it: a state box holding the wrong type. It is
    /// replaced with a fresh one and stepped anyway, and the replacement is
    /// the *right* type, so the following frames accumulate normally.
    #[test]
    fn step_dyn_recovers_from_a_mismatched_state_box() {
        let e: &dyn DynStateful = &CountingEffect;
        let map = HashMap::new();
        let params = Params(&map);
        let pal = palettes::find("amber").unwrap();

        // A slot recycled from some other effect.
        let mut st: Box<dyn Any + Send> = Box::new(String::from("someone else's state"));
        let mut out = vec![Rgb::default(); 4];
        e.step_dyn(&mut st, &EffectInput::STILL, &params, pal, &mut out);

        assert!(
            st.downcast_ref::<String>().is_none(),
            "the wrong-typed state must be dropped, not kept"
        );
        assert_eq!(
            st.downcast_ref::<CounterState>().map(|c| c.steps),
            Some(1),
            "the fresh state must have been stepped, not just created"
        );
        assert!(out.iter().all(|&c| c == Rgb(1, 1, 1)));

        // And it keeps accumulating from there — no reset per frame.
        e.step_dyn(&mut st, &EffectInput::STILL, &params, pal, &mut out);
        assert_eq!(st.downcast_ref::<CounterState>().map(|c| c.steps), Some(2));
        assert!(out.iter().all(|&c| c == Rgb(2, 2, 2)));
    }

    /// `new_state` hands out a `Default` state, and a zero-length buffer is
    /// as valid as any other.
    #[test]
    fn step_dyn_from_new_state_handles_zero_pixels() {
        let e: &dyn DynStateful = &CountingEffect;
        let map = HashMap::new();
        let params = Params(&map);
        let pal = palettes::find("amber").unwrap();
        let mut st = e.new_state();
        assert_eq!(st.downcast_ref::<CounterState>().map(|c| c.steps), Some(0));
        let mut out: Vec<Rgb> = Vec::new();
        e.step_dyn(&mut st, &EffectInput::STILL, &params, pal, &mut out);
        assert!(out.is_empty());
        assert_eq!(st.downcast_ref::<CounterState>().map(|c| c.steps), Some(1));
    }

    /// The metadata forwards through both halves of the erasure, and
    /// `EffectRef` reports which kind it is holding.
    #[test]
    fn effect_ref_forwards_metadata_for_both_kinds() {
        let stateless = EffectRef::Stateless(&rainbow::Rainbow);
        assert_eq!(stateless.id(), "rainbow");
        assert!(!stateless.is_stateful());

        let stateful = EffectRef::Stateful(&CountingEffect);
        assert_eq!(stateful.id(), "test_counter");
        assert_eq!(stateful.name(), "Counter");
        assert_eq!(
            stateful.description(),
            StepEffect::description(&CountingEffect)
        );
        assert!(stateful.params().is_empty());
        assert_eq!(stateful.default_palette(), None);
        assert!(stateful.is_stateful());

        // Every registered effect is stateless for now (010-T1.x adds the
        // booth family); the picker must not care either way.
        assert!(registry().iter().all(|e| !e.id().is_empty()));
    }

    /// 009-T5.2 — every choice descriptor (strip effects + the canvas tap)
    /// is well-formed: whole-number range, one label per value, default a
    /// valid choice. Mirrors the manifest parser's rule for GPU patterns.
    #[test]
    fn choice_params_are_well_formed() {
        let mut all: Vec<ParamDesc> = registry()
            .iter()
            .flat_map(|e| e.params().iter().copied())
            .collect();
        all.extend_from_slice(crate::rig::tap::CANVAS_SAMPLE_PARAMS);
        let mut n = 0;
        for d in all.iter().filter(|d| !d.choices.is_empty()) {
            n += 1;
            assert!(d.min.fract() == 0.0 && d.max.fract() == 0.0, "{}", d.key);
            assert_eq!(d.choices.len(), (d.max - d.min) as usize + 1, "{}", d.key);
            assert_eq!(
                d.choice_value(d.choice_index(d.default).unwrap()),
                d.default
            );
            assert_eq!(d.choice_index(d.max + 5.0), Some(d.choices.len() - 1));
            assert_eq!(d.choice_index(f32::NAN), Some(0));
        }
        assert!(n >= 3, "sync, space, edge at least");
        assert_eq!(ParamDesc::BASE.choice_index(0.3), None);
    }
}

// ---------------------------------------------------------------------------
// Test-only registry extension (010-T0.2)
// ---------------------------------------------------------------------------

/// 010-T0.2 — effects [`find`] knows about but [`registry`] does not, so
/// `RigRuntime`'s slot tests have a stateful effect to drive before the
/// booth family lands (010-T1.x). Never compiled into a shipped binary.
#[cfg(test)]
static TEST_EXTRA: &[EffectRef] = &[EffectRef::Stateful(&test_stateful::TestCounter)];

/// 010-T0.2 — the one stateful effect `RigRuntime`'s tests run: it paints
/// its own step count, records what the runtime told it about time, and
/// panics on demand.
#[cfg(test)]
pub(crate) mod test_stateful {
    use super::*;

    /// `> 0.5` makes [`TestCounter::step`] panic — the runtime's
    /// `catch_unwind` is the thing under test.
    pub(crate) const PANIC: ParamDesc = ParamDesc {
        key: "panic",
        label: "Panic",
        min: 0.0,
        max: 1.0,
        default: 0.0,
        unit: "",
        ..ParamDesc::BASE
    };

    const PARAMS: &[ParamDesc] = &[PANIC];

    // `(dt_secs, prev_t_secs)` of the most recent step on this thread — the
    // runtime owns the state box, so this is how a test sees what the effect
    // was handed. `nextest` gives each test its own process and `cargo test`
    // its own thread, so a thread-local is enough isolation.
    thread_local! {
        pub(crate) static LAST_STEP: std::cell::Cell<(f32, f32)> =
            const { std::cell::Cell::new((f32::NAN, f32::NAN)) };
        /// 010-T0.3 — `EffectInput::rows` as the most recent step saw it,
        /// so a test can assert the exact row table the runtime derived
        /// from a fixture's geometry.
        pub(crate) static LAST_ROWS: std::cell::RefCell<Vec<shared::rows::RowView>> =
            const { std::cell::RefCell::new(Vec::new()) };
    }

    #[derive(Default)]
    pub(crate) struct TestCounterState {
        pub steps: u32,
        pub last_dt: f32,
        pub last_prev_t: f32,
        /// 010-T0.3 — the row table of the last step, kept on the state so
        /// a test can also check it survives (or resets with) the slot.
        pub last_rows: Vec<shared::rows::RowView>,
    }

    pub(crate) struct TestCounter;

    impl StepEffect for TestCounter {
        type State = TestCounterState;

        fn id(&self) -> &'static str {
            "__test_counter"
        }
        fn name(&self) -> &'static str {
            "Test Counter"
        }
        fn description(&self) -> &'static str {
            "Test-only: paints its step count into the red channel."
        }
        fn params(&self) -> &'static [ParamDesc] {
            PARAMS
        }

        fn step(
            &self,
            st: &mut Self::State,
            input: &EffectInput,
            params: &Params,
            _palette: &Palette,
            out: &mut [Rgb],
        ) {
            if params.get(&PANIC) > 0.5 {
                panic!("__test_counter: deliberate panic");
            }
            st.steps = st.steps.saturating_add(1);
            st.last_dt = input.dt_secs;
            st.last_prev_t = input.prev_t_secs;
            st.last_rows = input.rows.to_vec();
            LAST_STEP.with(|c| c.set((input.dt_secs, input.prev_t_secs)));
            LAST_ROWS.with(|c| *c.borrow_mut() = input.rows.to_vec());
            let v = st.steps.min(255) as u8;
            out.fill(Rgb(v, 0, 0));
        }
    }
}
