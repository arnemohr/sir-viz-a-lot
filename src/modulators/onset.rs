//! 010-T0.4 — onset / spectral-flux / kick feature extraction.
//!
//! A pure, hop-driven port of the feature block at the top of WLED's
//! "Booth VJ 2" director (`wled00/FX.cpp:8760-8800` in the booth fork):
//! `prevFft` → spectral flux, one-pole envelopes at six time constants, and
//! a Schmitt-triggered kick level. Everything the booth effects need to
//! know about the music that the show clock cannot tell them.
//!
//! Deliberately free of `cpal`, `rustfft` and the `audio` feature gate:
//! [`OnsetDetector::push`] takes a band table and a `dt`, so the whole
//! detector is unit-testable by scripting a spectrum, and it still compiles
//! in a `--no-default-features` build where the FFT worker does not exist.
//!
//! **Hop rate, not frame rate.** The FFT worker calls `push` once per 1024
//! sample window — ~43 Hz at 44.1 kHz — while the rig ticks at 60 Hz. So
//! discrete musical events are published as **wrapping sequence counters**
//! ([`AudioFeatures::onset_seq`], [`AudioFeatures::kick_seq`]), never as
//! booleans: a boolean either double-counts (60 > 43) or is missed (two
//! onsets inside one frame). Each consumer keeps a [`SeqTracker`] and reads
//! `tracker.take(seq)` — the number of events since its own last frame.
//! `kick` is a *level*, not an event, so it stays a `bool`.
//!
//! **Tuning caveat.** Every threshold below was tuned against WLED's
//! AudioReactive usermod: 16 FFT bins scaled to `0..255`, on an ESP32 PDM
//! mic. rmap has 8 log-spaced bands in `0..1` off a laptop input. The
//! *shape* ports; the numbers will need a bench retune before the show.
//! They are `pub const` for exactly that reason.

/// Spectral-flux baseline time constant, seconds (WLED `KTAU(1200)`).
///
/// Long enough that a single hit is a clear ratio against it, short enough
/// that the detector re-normalises within a phrase when the DJ changes
/// track density.
pub const FLUX_BASE_TAU_S: f32 = 1.2;

/// Bass-flux baseline time constant, seconds. Same reasoning as
/// [`FLUX_BASE_TAU_S`], tracked separately so a busy hi-hat pattern does
/// not raise the bar for the kick.
pub const BASS_FLUX_BASE_TAU_S: f32 = 1.2;

/// Fast overall-level envelope, seconds (WLED `KTAU(250)`).
pub const LEVEL_TAU_S: f32 = 0.25;

/// Slow overall-level baseline, seconds (WLED `KTAU(4000)`). The pair
/// `level / level_slow` is the "is this louder than the last few bars"
/// test the drop gates use.
pub const LEVEL_SLOW_TAU_S: f32 = 4.0;

/// Bass envelope, seconds (WLED `KTAU(300)`) — fast enough to follow a
/// four-to-the-floor kick, slow enough not to chatter.
pub const BASS_ENV_TAU_S: f32 = 0.3;

/// Bass baseline, seconds (WLED `KTAU(20000)`). Very slow on purpose: it
/// is the room/track floor the Schmitt trigger measures against, so it must
/// not be dragged up by the kick it is supposed to detect.
pub const BASS_BASE_TAU_S: f32 = 20.0;

/// High-band envelope, seconds (WLED `KTAU(400)`).
pub const HIGH_ENV_TAU_S: f32 = 0.4;

/// High-band baseline, seconds (WLED `KTAU(6000)`).
pub const HIGH_SLOW_TAU_S: f32 = 6.0;

/// Schmitt trigger, acquire threshold: while the kick is *lost*, bass has
/// to reach `bass_base · 0.68` to count again (WLED `kTh`). Harder to
/// re-acquire than to drop, so a breakdown does not flicker the state.
pub const KICK_ACQUIRE_RATIO: f32 = 0.68;

/// Schmitt trigger, hold threshold: while the kick is *present* it only has
/// to stay above `bass_base · 0.55` (WLED `kTh`).
pub const KICK_HOLD_RATIO: f32 = 0.55;

/// Absolute floor under the Schmitt trigger: below this the bass envelope
/// is room noise, whatever the ratio says (WLED `bassEnv > 0.05f`).
pub const KICK_ABS_FLOOR: f32 = 0.05;

/// `flux_norm` above which a hop counts as an onset (WLED `fluxN > 1.8f`).
pub const ONSET_FLUX_RATIO: f32 = 1.8;

/// Onset refractory, seconds (WLED `now - st.lastBeat > 110`). ~4.8 hops at
/// 43 Hz, so back-to-back hops cannot both fire.
pub const ONSET_REFRACTORY_S: f32 = 0.110;

/// `bass_flux_norm` above which a hop counts as a kick *event*.
pub const KICK_FLUX_RATIO: f32 = 1.8;

/// Kick-event refractory, seconds — slightly longer than the onset one, so
/// the attack transient of one kick is a single event.
pub const KICK_REFRACTORY_S: f32 = 0.120;

/// Below this the flux baseline is meaningless (silence, or the first
/// second after start) and both normalised fluxes read `0.0` rather than
/// dividing by ~nothing (WLED `st.fluxBase > 0.01f`).
pub const FLUX_BASE_FLOOR: f32 = 0.01;

/// Highest band index (inclusive) counted into the bass flux. Bands 0..=2
/// on the worker's edge table reach ~690 Hz; band 3 already reaches
/// ~1.4 kHz, which is snare and vocal, not kick.
pub const BASS_FLUX_TOP_BAND: usize = 2;

/// Number of bands [`OnsetDetector`] consumes — the FFT worker's band
/// count (`super::audio::NUM_BANDS`), repeated here so this module has no
/// dependency on the feature-gated audio stack.
pub const NUM_BANDS: usize = 8;

/// A hop period we can divide by. A stalled or garbage `dt` (0, negative,
/// `NaN`, `inf`) must freeze the detector, never produce `NaN`.
#[inline]
fn usable_dt(dt_secs: f32) -> bool {
    dt_secs.is_finite() && dt_secs > 0.0
}

/// One-pole coefficient for time constant `tau_s` at step `dt_secs`:
/// `dt / (tau + dt)` — WLED's `KTAU` macro in seconds instead of ms.
/// Returns `0.0` (freeze) for a non-positive or non-finite `dt`.
#[inline]
fn ktau(tau_s: f32, dt_secs: f32) -> f32 {
    if !usable_dt(dt_secs) {
        return 0.0;
    }
    dt_secs / (tau_s.max(0.0) + dt_secs)
}

/// One-pole EMA step: `x += (target − x) · ktau(tau, dt)`.
#[inline]
fn ema(x: &mut f32, target: f32, tau_s: f32, dt_secs: f32) {
    *x += (target - *x) * ktau(tau_s, dt_secs);
}

/// A refractory expressed in hops at this hop rate: at least 1, so a
/// degenerate `dt` can never silence the detector forever.
#[inline]
fn refractory_hops(secs: f32, dt_secs: f32) -> u32 {
    if !usable_dt(dt_secs) {
        return 1;
    }
    (secs / dt_secs).ceil().clamp(1.0, u32::MAX as f32) as u32
}

#[inline]
fn mean(s: &[f32]) -> f32 {
    if s.is_empty() {
        return 0.0;
    }
    s.iter().sum::<f32>() / s.len() as f32
}

/// One hop's worth of audio features: the smoothed band table the rest of
/// rmap already folds, plus everything the booth effects need that a single
/// band magnitude cannot express.
///
/// `Default` is "silence, nothing ever happened" — the value every stub
/// [`super::audio::AudioProvider`] and every non-`audio` build reports.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct AudioFeatures {
    /// The worker's one-pole (`0.7/0.3`) band table — *today's* fold, the
    /// one `AudioBands::from_fft_bands` and the GPU `PatternUniform.audio`
    /// have always seen. Unchanged by this task on purpose.
    pub smoothed: [f32; NUM_BANDS],
    /// This hop's un-smoothed bands. Flux is computed from these: smoothing
    /// is a low-pass, and a low-passed difference is not an onset detector.
    pub raw: [f32; NUM_BANDS],
    /// Sub-bass magnitude for this hop, from FFT bins `1..=4` — the *kick*,
    /// not a rolling bassline (WLED used its SUB band alone).
    pub bass: f32,
    /// Σ over bands of `max(0, raw − prev_raw)`: half-wave-rectified
    /// spectral flux, the classic onset function.
    pub flux: f32,
    /// `flux / flux_base`, or `0.0` while the baseline is below
    /// [`FLUX_BASE_FLOOR`]. ~1.0 on steady material, ≫1 on a hit.
    pub flux_norm: f32,
    /// The same ratio over bands `0..=2` only — the kick's share of the
    /// flux, so a cymbal crash does not read as a kick.
    pub bass_flux_norm: f32,
    /// Fast overall level ([`LEVEL_TAU_S`]) of `mean(raw)`.
    pub level: f32,
    /// Slow overall level ([`LEVEL_SLOW_TAU_S`]).
    pub level_slow: f32,
    /// Bass envelope ([`BASS_ENV_TAU_S`]) of [`AudioFeatures::bass`].
    pub bass_env: f32,
    /// Bass baseline ([`BASS_BASE_TAU_S`]).
    pub bass_base: f32,
    /// High-band envelope ([`HIGH_ENV_TAU_S`]) of `mean(raw[5..8])`.
    pub high_env: f32,
    /// High-band baseline ([`HIGH_SLOW_TAU_S`]).
    pub high_slow: f32,
    /// Schmitt-triggered "there is a kick drum right now". A **level**, so
    /// a bool is the right shape — read it, don't count it.
    pub kick: bool,
    /// Wrapping count of onsets since process start. Read with a
    /// [`SeqTracker`]; the absolute value is meaningless.
    pub onset_seq: u32,
    /// Wrapping count of kick events since process start.
    pub kick_seq: u32,
    /// Wrapping count of hops pushed. Lets a consumer tell "the audio
    /// thread is alive but quiet" from "the audio thread died".
    pub hop_seq: u32,
}

/// The per-hop detector. One instance lives in the FFT worker thread; it is
/// never shared, so it needs no interior mutability — only the
/// [`AudioFeatures`] it returns are published.
///
/// All baselines are **seeded to the first sample** (`warmed`), so ratios
/// start at ~1.0 instead of dividing a real signal by zero and firing a
/// burst of phantom onsets in the first second of the show. The two flux
/// baselines are seeded one hop later, on the first hop that actually has
/// flux — hop one has no previous spectrum to difference against.
#[cfg_attr(not(feature = "audio"), allow(dead_code))]
#[derive(Debug, Clone, Default)]
pub struct OnsetDetector {
    /// Previous hop's raw bands — the `prevFft` of the flux computation.
    prev: [f32; NUM_BANDS],
    flux_base: f32,
    bass_flux_base: f32,
    level: f32,
    level_slow: f32,
    bass_env: f32,
    bass_base: f32,
    high_env: f32,
    high_slow: f32,
    /// Hop index of the last onset / kick event; `None` before the first,
    /// so the very first real hit is never swallowed by the refractory.
    last_onset_hop: Option<u32>,
    last_kick_hop: Option<u32>,
    /// Wrapping hop counter, also the refractory clock.
    hop: u32,
    onset_seq: u32,
    kick_seq: u32,
    /// Schmitt state: `true` while the kick is currently absent.
    kick_was_lost: bool,
    /// `false` until the first [`OnsetDetector::push`] seeded the baselines.
    warmed: bool,
    /// `false` until the flux baselines were seeded. Separate from `warmed`
    /// because the first hop *has* no flux: there is no previous spectrum to
    /// difference against, so the baseline is seeded on the first hop that
    /// produces one (see [`OnsetDetector::push`]).
    flux_warmed: bool,
    bass_flux_warmed: bool,
}

#[cfg_attr(not(feature = "audio"), allow(dead_code))]
impl OnsetDetector {
    pub fn new() -> Self {
        Self::default()
    }

    /// Consume one FFT hop and return this hop's features.
    ///
    /// `raw` is the un-smoothed band table, `bass` the sub-bass magnitude
    /// (FFT bins `1..=4`, see the module doc for why not band 0), and
    /// `dt_secs` the hop period (`fft_size / sample_rate`). A non-positive
    /// or non-finite `dt` freezes every envelope rather than producing
    /// `NaN`; the hop still counts.
    pub fn push(&mut self, raw: &[f32; NUM_BANDS], bass: f32, dt_secs: f32) -> AudioFeatures {
        self.hop = self.hop.wrapping_add(1);

        let level_target = mean(raw);
        let high_target = mean(&raw[5..NUM_BANDS]);

        if !self.warmed {
            // Seed everything to the first sample. `prev = raw` makes this
            // hop's flux exactly 0, so `flux_base` starts at 0 and
            // `flux_norm` reads 0 (below `FLUX_BASE_FLOOR`) until real
            // material has flowed through — no entry spike, ever.
            self.prev = *raw;
            self.level = level_target;
            self.level_slow = level_target;
            self.bass_env = bass;
            self.bass_base = bass;
            self.high_env = high_target;
            self.high_slow = high_target;
            self.flux_base = 0.0;
            self.bass_flux_base = 0.0;
            self.warmed = true;
        }

        // Half-wave-rectified spectral flux. Bands 0..=2 are the kick's
        // share (band 3 already reaches ~1.4 kHz on this band layout).
        let mut flux = 0.0f32;
        let mut bass_flux = 0.0f32;
        for (i, (&now, &prev)) in raw.iter().zip(self.prev.iter()).enumerate() {
            let d = now - prev;
            if d > 0.0 {
                flux += d;
                if i <= BASS_FLUX_TOP_BAND {
                    bass_flux += d;
                }
            }
        }
        self.prev = *raw;

        // Flux baselines: seed on the **first hop that has any flux**, not on
        // the first hop overall (which is 0 by construction, see above). An
        // EMA climbing from 0 crosses `FLUX_BASE_FLOOR` while the signal is
        // already at full size, and `flux / 0.01` is a ratio of ~2 — a burst
        // of phantom onsets in the first second of the show, exactly the
        // entry spike the seeding rule exists to prevent. The price is that
        // the very first hit after silence seeds instead of firing.
        if !self.flux_warmed && flux > 0.0 {
            self.flux_base = flux;
            self.flux_warmed = true;
        } else {
            ema(&mut self.flux_base, flux, FLUX_BASE_TAU_S, dt_secs);
        }
        if !self.bass_flux_warmed && bass_flux > 0.0 {
            self.bass_flux_base = bass_flux;
            self.bass_flux_warmed = true;
        } else {
            ema(
                &mut self.bass_flux_base,
                bass_flux,
                BASS_FLUX_BASE_TAU_S,
                dt_secs,
            );
        }
        ema(&mut self.level, level_target, LEVEL_TAU_S, dt_secs);
        ema(
            &mut self.level_slow,
            level_target,
            LEVEL_SLOW_TAU_S,
            dt_secs,
        );
        ema(&mut self.bass_env, bass, BASS_ENV_TAU_S, dt_secs);
        ema(&mut self.bass_base, bass, BASS_BASE_TAU_S, dt_secs);
        ema(&mut self.high_env, high_target, HIGH_ENV_TAU_S, dt_secs);
        ema(&mut self.high_slow, high_target, HIGH_SLOW_TAU_S, dt_secs);

        let flux_norm = if self.flux_base > FLUX_BASE_FLOOR {
            flux / self.flux_base
        } else {
            0.0
        };
        let bass_flux_norm = if self.bass_flux_base > FLUX_BASE_FLOOR {
            bass_flux / self.bass_flux_base
        } else {
            0.0
        };

        // Schmitt trigger: harder to re-acquire than to drop.
        let k_th = if self.kick_was_lost {
            KICK_ACQUIRE_RATIO
        } else {
            KICK_HOLD_RATIO
        };
        let kick = self.bass_env > self.bass_base * k_th && self.bass_env > KICK_ABS_FLOOR;
        self.kick_was_lost = !kick;

        if flux_norm > ONSET_FLUX_RATIO
            && self.elapsed_hops(self.last_onset_hop)
                >= refractory_hops(ONSET_REFRACTORY_S, dt_secs)
        {
            self.onset_seq = self.onset_seq.wrapping_add(1);
            self.last_onset_hop = Some(self.hop);
        }
        if bass_flux_norm > KICK_FLUX_RATIO
            && self.elapsed_hops(self.last_kick_hop) >= refractory_hops(KICK_REFRACTORY_S, dt_secs)
        {
            self.kick_seq = self.kick_seq.wrapping_add(1);
            self.last_kick_hop = Some(self.hop);
        }

        AudioFeatures {
            // The worker overwrites this with the post-smoothing table;
            // a caller that has no smoothing pass gets the raw bands.
            smoothed: *raw,
            raw: *raw,
            bass,
            flux,
            flux_norm,
            bass_flux_norm,
            level: self.level,
            level_slow: self.level_slow,
            bass_env: self.bass_env,
            bass_base: self.bass_base,
            high_env: self.high_env,
            high_slow: self.high_slow,
            kick,
            onset_seq: self.onset_seq,
            kick_seq: self.kick_seq,
            hop_seq: self.hop,
        }
    }

    /// Hops since `last`, wrapping-safe. `u32::MAX` when nothing has fired
    /// yet, i.e. "the refractory is over".
    #[inline]
    fn elapsed_hops(&self, last: Option<u32>) -> u32 {
        match last {
            Some(l) => self.hop.wrapping_sub(l),
            None => u32::MAX,
        }
    }
}

/// Consumes a wrapping event counter ([`AudioFeatures::onset_seq`] /
/// [`AudioFeatures::kick_seq`]) for one reader.
///
/// The counters advance on the audio thread at ~43 Hz while effects run at
/// 60 Hz, and they keep advancing while the *show clock* is paused — so on
/// resume `take` returns a burst. Every spawner must therefore act **once
/// per frame** regardless of the count, not once per event.
///
/// A freshly `Default`ed tracker has `last == 0`, so its first `take`
/// returns the counter's absolute value. Prime it with
/// [`SeqTracker::new`] on the reader's first frame when that matters.
// No caller in the binary until the booth effects land (010-T1.3 onward);
// the library target and this module's tests are the current consumers.
#[allow(dead_code)]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct SeqTracker {
    last: u32,
}

#[allow(dead_code)]
impl SeqTracker {
    /// A tracker already synchronised to `seq`: the next `take` returns
    /// only events that happen from now on.
    pub fn new(seq: u32) -> Self {
        Self { last: seq }
    }

    /// Events since the previous call — `seq.wrapping_sub(last)` — and
    /// arm for the next one.
    pub fn take(&mut self, seq: u32) -> u32 {
        let n = seq.wrapping_sub(self.last);
        self.last = seq;
        n
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 43.07 Hz: 1024-sample hops at 44.1 kHz, the real worker's rate.
    const DT: f32 = 1024.0 / 44100.0;

    fn flat(v: f32) -> [f32; NUM_BANDS] {
        [v; NUM_BANDS]
    }

    #[track_caller]
    fn near(a: f32, b: f32, what: &str) {
        assert!((a - b).abs() < 1e-5, "{what}: {a} != {b}");
    }

    #[test]
    fn first_push_seeds_and_fires_nothing() {
        let mut d = OnsetDetector::new();
        let f = d.push(&flat(0.4), 0.4, DT);

        assert_eq!(f.flux, 0.0, "prev is seeded to this sample => zero flux");
        assert_eq!(f.flux_norm, 0.0, "no baseline yet => no ratio");
        assert_eq!(f.bass_flux_norm, 0.0);
        assert_eq!(f.onset_seq, 0, "entry must never fire an onset");
        assert_eq!(f.kick_seq, 0, "entry must never fire a kick event");
        assert_eq!(f.hop_seq, 1);
        near(f.level, 0.4, "level seeded to the first sample");
        near(f.level_slow, 0.4, "level_slow seeded");
        near(f.bass_env, 0.4, "bass_env seeded");
        near(f.bass_base, 0.4, "bass_base seeded");
        assert_eq!(f.raw, flat(0.4));
    }

    #[test]
    fn constant_spectrum_never_fires() {
        let mut d = OnsetDetector::new();
        let mut last = d.push(&flat(0.3), 0.3, DT);
        for _ in 0..2000 {
            last = d.push(&flat(0.3), 0.3, DT);
            assert_eq!(last.flux, 0.0, "a still spectrum has no flux");
        }
        assert_eq!(last.onset_seq, 0, "constant input must produce no onsets");
        assert_eq!(last.kick_seq, 0, "constant input must produce no kicks");
        assert_eq!(last.hop_seq, 2001);
    }

    /// Warm the flux baseline with a steady, low-level sawtooth on one
    /// mid band: `flux` sits at `step` on most hops, so `flux_base`
    /// converges there and `flux_norm` hovers around 1.0 — well under
    /// [`ONSET_FLUX_RATIO`] — without ever firing.
    fn warm_flux(d: &mut OnsetDetector, hops: usize) -> AudioFeatures {
        let step = 0.02f32;
        let mut f = AudioFeatures::default();
        for i in 0..hops {
            let mut b = flat(0.1);
            b[4] = 0.1 + step * (i % 10) as f32;
            f = d.push(&b, 0.1, DT);
        }
        f
    }

    /// One rising-flux hop per push, so every hop is a candidate onset;
    /// `b[6]` keeps climbing so the *positive* delta never vanishes.
    fn big_flux_hop(d: &mut OnsetDetector, step: usize) -> AudioFeatures {
        let mut b = flat(0.1);
        b[6] = 0.3 * step as f32;
        d.push(&b, 0.1, DT)
    }

    #[test]
    fn single_jump_fires_one_onset_then_respects_the_refractory() {
        let mut d = OnsetDetector::new();
        let warm = warm_flux(&mut d, 400); // ~9 s; tau 1.2 s is long settled
        assert_eq!(warm.onset_seq, 0, "the warm-up ramp must not fire");
        assert!(
            warm.flux_norm < ONSET_FLUX_RATIO,
            "warm-up flux_norm {} should sit near 1.0",
            warm.flux_norm
        );

        // 8 consecutive big-flux hops = 186 ms. The refractory is 110 ms
        // (5 hops at 43 Hz), so exactly two may fire: the first hop, then
        // the first hop at least 5 hops later.
        let mut fired_at: Vec<usize> = Vec::new();
        let mut prev = warm.onset_seq;
        for step in 1..=8usize {
            let f = big_flux_hop(&mut d, step);
            assert!(
                f.flux_norm > ONSET_FLUX_RATIO,
                "hop {step}: flux_norm {} should be well over the threshold",
                f.flux_norm
            );
            if f.onset_seq != prev {
                assert_eq!(
                    f.onset_seq.wrapping_sub(prev),
                    1,
                    "a hop can contribute at most one onset"
                );
                fired_at.push(step);
                prev = f.onset_seq;
            }
        }

        assert_eq!(
            fired_at.len(),
            2,
            "8 hops (186 ms) against a 110 ms refractory: {fired_at:?}"
        );
        assert_eq!(fired_at[0], 1, "the first hop of the burst fires at once");
        assert!(
            fired_at[1] - fired_at[0] >= 5,
            "the refractory must hold for >= 5 hops: {fired_at:?}"
        );
    }

    #[test]
    fn periodic_kick_toggles_with_hysteresis_and_counts_once_per_hit() {
        let mut d = OnsetDetector::new();
        let hop_hz = 1.0 / DT; // ~43
        let half = (0.5 * hop_hz).round() as usize; // hops per half-cycle

        // Half a second of room tone first, so the *warmed* seeding hop is
        // silence and the first attack below is the one that seeds the
        // bass-flux baseline — otherwise two hits are consumed by seeding.
        for _ in 0..(half / 2) {
            d.push(&flat(0.05), 0.0, DT);
        }

        // 40 s of a 1 Hz kick: bands 0..=2 and the sub band gate on/off.
        let mut kicks_seen = 0u32;
        let mut prev_kick_seq = 0u32;
        let mut on_kick = false;
        let mut off_kick = true;
        let cycles = 40;
        for c in 0..cycles {
            for phase in 0..2 {
                let on = phase == 0;
                for h in 0..half {
                    let mut b = flat(0.05);
                    let bass = if on { 0.6 } else { 0.0 };
                    if on {
                        b[0] = 0.6;
                        b[1] = 0.6;
                        b[2] = 0.6;
                    }
                    let f = d.push(&b, bass, DT);
                    if f.kick_seq != prev_kick_seq {
                        kicks_seen += f.kick_seq.wrapping_sub(prev_kick_seq);
                        prev_kick_seq = f.kick_seq;
                        assert!(on, "a kick event must land on the attack, not the gap");
                        assert!(h < 3, "the event belongs to the attack transient");
                    }
                    // Sample the level flag late in each half-cycle, once
                    // the baselines have had 30 s to settle.
                    if c >= 30 && h == half - 1 {
                        if on {
                            on_kick = f.kick;
                        } else {
                            off_kick = f.kick;
                        }
                    }
                }
            }
        }

        assert_eq!(
            kicks_seen,
            cycles as u32 - 1,
            "one kick event per hit, minus the first: that attack seeds the \
             bass-flux baseline instead of firing (see `push`)"
        );
        assert!(on_kick, "kick level must be high during the hit");
        assert!(
            !off_kick,
            "kick level must fall back in the gap (hysteresis)"
        );
    }

    #[test]
    fn counters_wrap_without_panic() {
        let mut d = OnsetDetector {
            hop: u32::MAX,
            onset_seq: u32::MAX,
            kick_seq: u32::MAX,
            ..OnsetDetector::default()
        };
        let warm = warm_flux(&mut d, 400);
        assert_eq!(
            warm.hop_seq, 399,
            "hop counter wraps through 0 (400 pushes from u32::MAX)"
        );

        let before = warm.onset_seq;
        let mut f = warm;
        for step in 1..=4usize {
            f = big_flux_hop(&mut d, step);
        }
        assert_eq!(
            f.onset_seq, 0,
            "u32::MAX + 1 onset wraps to 0 rather than panicking"
        );
        assert_eq!(f.onset_seq.wrapping_sub(before), 1);
    }

    #[test]
    fn degenerate_dt_freezes_envelopes_without_nan() {
        let mut d = OnsetDetector::new();
        d.push(&flat(0.2), 0.2, DT);
        for dt in [0.0f32, -1.0, f32::NAN, f32::INFINITY] {
            let f = d.push(&flat(0.9), 0.9, dt);
            assert!(f.level.is_finite(), "level went non-finite at dt={dt}");
            assert!(f.flux_norm.is_finite(), "flux_norm non-finite at dt={dt}");
            assert!(f.bass_base.is_finite());
        }
    }

    #[test]
    fn seq_tracker_counts_and_wraps() {
        let mut t = SeqTracker::default();
        assert_eq!(t.take(0), 0);
        assert_eq!(t.take(3), 3, "three events since the last read");
        assert_eq!(t.take(3), 0, "no new events");

        // Priming skips the backlog.
        let mut p = SeqTracker::new(100);
        assert_eq!(p.take(100), 0);
        assert_eq!(p.take(102), 2);

        // Wrap-around: u32::MAX -> 1 is two events, not ~4 billion.
        let mut w = SeqTracker::new(u32::MAX - 1);
        assert_eq!(w.take(1), 3, "wrapping difference across the u32 seam");
        assert_eq!(w.take(0), u32::MAX, "a full lap reads as a full lap");
    }
}
