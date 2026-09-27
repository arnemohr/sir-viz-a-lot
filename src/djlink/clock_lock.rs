//! 011-T2.6 — lock rmap's show clock to a DJ Link deck.
//!
//! Pure and deterministic: [`ClockLock::update`] takes the followed deck,
//! this frame's beat packets (with their **receive** instants) and the
//! clock's beat count *as it was when each packet arrived* (`beats_at`,
//! evaluated before this frame's corrections), and returns the corrections
//! the frame loop applies to the `Clock` at `now`.
//!
//! Why receive timestamps: the frame drain and the Art-Net tick add up to
//! ~40 ms of jitter between a packet's arrival and its use. Comparing the
//! grid at `rx` removes that jitter from the phase error entirely; after
//! lock, beat edges come from the clock's own prediction, so packet
//! transit only affects the correction, never the edge timing (spec 011
//! §8).
//!
//! Rules:
//! - **Tempo** follows the deck's effective BPM (track BPM × pitch).
//! - **Lock-in** (first beat, or an error > [`SNAP_THRESHOLD_BEATS`]):
//!   align to the deck's beat-in-bar — step forward, or slew fast when the
//!   grid is slightly ahead, and never run backwards.
//! - **Tracking**: a proportional correction per beat ([`GAIN`]), with a
//!   deadband so ±3 ms network jitter does not wobble the grid.
//! - **Freewheel**: no beat from the deck for [`SILENCE`] (stopped,
//!   unplugged, non-rekordbox track) → no corrections, the clock keeps its
//!   last tempo and phase (Q1b).

use std::time::{Duration, Instant};

use super::state::Deck;

/// Proportional gain of the per-beat phase correction.
pub const GAIN: f64 = 0.5;
/// Errors below this (beats) are left alone: ~2 ms at 120 BPM, under the
/// jitter of the network itself.
pub const DEADBAND_BEATS: f64 = 0.004;
/// Errors above this re-run the lock-in instead of tracking.
pub const SNAP_THRESHOLD_BEATS: f64 = 0.35;
/// Slew rate for a small negative lock-in error (15 %: half a beat absorbed
/// in ~3 beats).
pub const LOCK_SLEW_RATE: f64 = 0.15;
/// Slew rate for steady-state negative tracking corrections.
pub const TRACK_SLEW_RATE: f64 = 0.05;
/// A lock-in error behind the grid by more than this steps forward to the
/// next matching beat instead of slewing.
pub const LOCK_SLEW_MAX_BEATS: f64 = 0.5;
/// No beat from the followed deck for this long → freewheel.
pub const SILENCE: Duration = Duration::from_secs(2);
/// Ignore BPM changes smaller than this (display rounding).
pub const BPM_EPSILON: f64 = 0.005;

/// One beat packet from the followed deck, as the lock needs it.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct BeatSample {
    pub player: u8,
    pub beat_in_bar: u8,
    pub rx: Instant,
}

/// What the frame loop applies to the `Clock` at `now`, in order.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum ClockCorrection {
    /// `Clock::set_bpm_at(now, bpm)` — phase-continuous.
    SetBpm(f32),
    /// `Clock::nudge_phase(now, +beats)` — an instantaneous forward step.
    Step(f64),
    /// `Clock::nudge_phase_rate(now, -beats, rate)` — absorb `beats` of
    /// lead by running `rate` slower (never a backward step).
    Slew { beats: f64, rate: f64 },
}

/// Lock quality numbers for diagnostics.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct LockStats {
    pub beats: u64,
    pub lock_ins: u64,
    /// Last measured phase error (beats, grid − deck; + = grid behind).
    pub last_error_beats: f64,
    /// Exponential RMS of the error in beats.
    pub rms_error_beats: f64,
}

#[derive(Debug, Clone, Copy, PartialEq)]
enum State {
    Idle,
    Locked { deck: u8, last_beat: Instant },
}

#[derive(Debug, Clone)]
pub struct ClockLock {
    state: State,
    pub stats: LockStats,
}

impl Default for ClockLock {
    fn default() -> Self {
        Self::new()
    }
}

impl ClockLock {
    pub fn new() -> Self {
        Self {
            state: State::Idle,
            stats: LockStats::default(),
        }
    }

    /// `true` while locked to a deck that beat within [`SILENCE`].
    pub fn is_locked(&self) -> bool {
        matches!(self.state, State::Locked { .. })
    }

    pub fn locked_deck(&self) -> Option<u8> {
        match self.state {
            State::Locked { deck, .. } => Some(deck),
            State::Idle => None,
        }
    }

    /// Drop the lock (source deselected); the next beat locks in afresh.
    pub fn reset(&mut self) {
        self.state = State::Idle;
    }

    /// Compute this frame's corrections. `beats_at(t)` must be the clock's
    /// beat count at `t` **before** anything returned here is applied.
    pub fn update(
        &mut self,
        now: Instant,
        deck: Option<&Deck>,
        beats: &[BeatSample],
        clock_bpm: f32,
        beats_at: impl Fn(Instant) -> f64,
    ) -> Vec<ClockCorrection> {
        let mut out = Vec::new();
        let Some(deck) = deck else {
            self.state = State::Idle;
            return out;
        };
        if let State::Locked { deck: d, last_beat } = self.state {
            if d != deck.number || now.saturating_duration_since(last_beat) > SILENCE {
                self.state = State::Idle;
            }
        }
        if let Some(bpm) = deck.bpm {
            if bpm.is_finite() && bpm > 1.0 && (bpm - clock_bpm as f64).abs() > BPM_EPSILON {
                out.push(ClockCorrection::SetBpm(bpm as f32));
            }
        }
        // Only the newest beat of the followed deck matters; older ones in
        // the same frame are superseded.
        let Some(beat) = beats
            .iter()
            .filter(|b| b.player == deck.number && (1..=4).contains(&b.beat_in_bar))
            .max_by_key(|b| b.rx)
        else {
            return out;
        };
        let at = beats_at(beat.rx);
        let want = (beat.beat_in_bar - 1) as f64;
        // Nearest grid position ≡ want (mod 4), as an offset in [-2, 2).
        let delta = (want - at.rem_euclid(4.0) + 2.0).rem_euclid(4.0) - 2.0;
        self.stats.beats += 1;
        self.stats.last_error_beats = delta;
        self.stats.rms_error_beats =
            (0.9 * self.stats.rms_error_beats.powi(2) + 0.1 * delta * delta).sqrt();

        let locked = matches!(self.state, State::Locked { deck: d, .. } if d == deck.number);
        if !locked || delta.abs() > SNAP_THRESHOLD_BEATS {
            self.stats.lock_ins += 1;
            if delta >= 0.0 {
                out.push(ClockCorrection::Step(delta));
            } else if -delta <= LOCK_SLEW_MAX_BEATS {
                out.push(ClockCorrection::Slew {
                    beats: -delta,
                    rate: LOCK_SLEW_RATE,
                });
            } else {
                out.push(ClockCorrection::Step(delta + 4.0));
            }
        } else if delta.abs() > DEADBAND_BEATS {
            let c = GAIN * delta;
            if c > 0.0 {
                out.push(ClockCorrection::Step(c));
            } else {
                out.push(ClockCorrection::Slew {
                    beats: -c,
                    rate: TRACK_SLEW_RATE,
                });
            }
        }
        self.state = State::Locked {
            deck: deck.number,
            last_beat: beat.rx,
        };
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::clock::Clock;

    fn deck(n: u8, bpm: f64) -> Deck {
        let mut d = crate::djlink::state::DjLinkState::new();
        let mut ev = Vec::new();
        let t0 = Instant::now();
        let bytes = crate::djlink::packet::testdata::beat(
            n,
            (bpm * 100.0).round() as u16,
            crate::djlink::packet::NEUTRAL_PITCH,
            1,
        );
        d.apply(
            &crate::djlink::state::Received {
                rx: t0,
                port: crate::djlink::packet::PORT_BEAT,
                from: std::net::Ipv4Addr::new(169, 254, 0, n),
                packet: crate::djlink::packet::parse(crate::djlink::packet::PORT_BEAT, &bytes)
                    .unwrap(),
            },
            &mut ev,
        );
        d.decks[&n].clone()
    }

    fn apply(clock: &mut Clock, now: Instant, cs: &[ClockCorrection]) {
        for c in cs {
            match *c {
                ClockCorrection::SetBpm(b) => clock.set_bpm_at(now, b),
                ClockCorrection::Step(d) => clock.nudge_phase(now, d),
                ClockCorrection::Slew { beats, rate } => clock.nudge_phase_rate(now, -beats, rate),
            }
        }
    }

    /// Deterministic ±`jitter_ms` sequence.
    fn jitter(i: usize, jitter_ms: f64) -> f64 {
        let x = ((i as u64).wrapping_mul(2654435761) % 1000) as f64 / 1000.0;
        (x * 2.0 - 1.0) * jitter_ms
    }

    /// Drive a simulated deck: beats at `bpm`, packets arriving with jitter,
    /// frames every 16.7 ms that apply the corrections at the frame instant.
    /// Returns (per-beat phase error in ms after lock, frames to lock).
    fn simulate(bpm: f64, start_beats: f64, jitter_ms: f64, n_beats: usize) -> (Vec<f64>, usize) {
        let mut clock = Clock::new();
        let t0 = Instant::now();
        clock.set_bpm_at(t0, 120.0);
        clock.nudge_phase(t0, start_beats);
        let mut lock = ClockLock::new();
        let d = deck(2, bpm);
        let beat_s = 60.0 / bpm;
        let frame = Duration::from_micros(16_667);
        let mut errors_ms = Vec::new();
        let mut lock_frame = None;
        let mut pending: Vec<BeatSample> = Vec::new();
        let mut next_beat = 1usize;
        let mut t = t0;
        let mut frame_i = 0usize;
        while next_beat <= n_beats {
            t += frame;
            frame_i += 1;
            // Deliver every beat whose (jittered) arrival is before this frame.
            loop {
                let true_at = t0 + Duration::from_secs_f64(beat_s * next_beat as f64 + 0.05);
                let arr = true_at
                    + Duration::from_secs_f64((jitter(next_beat, jitter_ms) + 3.0) / 1000.0);
                if arr > t || next_beat > n_beats {
                    break;
                }
                // Error of the grid at the *true* beat instant.
                let g = clock.beats_at(true_at);
                let want = ((next_beat - 1) % 4) as f64;
                let e = (want - g.rem_euclid(4.0) + 2.0).rem_euclid(4.0) - 2.0;
                if lock.is_locked() {
                    errors_ms.push(e * beat_s * 1000.0);
                    if lock_frame.is_none() && e.abs() * beat_s < 0.005 {
                        lock_frame = Some(next_beat);
                    }
                }
                pending.push(BeatSample {
                    player: 2,
                    beat_in_bar: ((next_beat - 1) % 4) as u8 + 1,
                    rx: arr,
                });
                next_beat += 1;
            }
            let cs = lock.update(t, Some(&d), &pending, clock.bpm(), |x| clock.beats_at(x));
            pending.clear();
            apply(&mut clock, t, &cs);
        }
        let _ = frame_i;
        (errors_ms, lock_frame.unwrap_or(usize::MAX))
    }

    #[test]
    fn locks_within_two_beats_and_tracks_with_jitter() {
        for start in [0.0, 0.3, 1.7, 2.9, 3.95] {
            let (errs, lock_at) = simulate(126.0, start, 3.0, 64);
            assert!(lock_at <= 3, "start {start}: locked at beat {lock_at}");
            // After 8 beats: RMS ≤ 5 ms, max ≤ 15 ms. The +3 ms constant
            // arrival latency shows up as a small bias, well inside both.
            let tail = &errs[8.min(errs.len())..];
            let rms = (tail.iter().map(|e| e * e).sum::<f64>() / tail.len() as f64).sqrt();
            let max = tail.iter().fold(0.0f64, |m, e| m.max(e.abs()));
            assert!(rms <= 5.0, "start {start}: rms {rms:.2} ms");
            assert!(max <= 15.0, "start {start}: max {max:.2} ms");
        }
    }

    #[test]
    fn follows_tempo_changes_without_a_bar_jump() {
        let mut clock = Clock::new();
        let t0 = Instant::now();
        let mut lock = ClockLock::new();
        let mut d = deck(1, 120.0);
        let _ = lock.update(t0, Some(&d), &[], clock.bpm(), |x| clock.beats_at(x));
        // Pitch ramp to +8 %: tempo follows, phase continuous.
        let before = clock.beats_at(t0);
        d.bpm = Some(129.6);
        let cs = lock.update(t0, Some(&d), &[], clock.bpm(), |x| clock.beats_at(x));
        assert_eq!(cs, vec![ClockCorrection::SetBpm(129.6)]);
        apply(&mut clock, t0, &cs);
        assert!((clock.beats_at(t0) - before).abs() < 1e-9);
    }

    #[test]
    fn freewheels_after_silence_and_never_goes_backwards() {
        let mut clock = Clock::new();
        let t0 = Instant::now();
        let mut lock = ClockLock::new();
        let d = deck(3, 120.0);
        let b = BeatSample {
            player: 3,
            beat_in_bar: 1,
            rx: t0,
        };
        let cs = lock.update(t0, Some(&d), &[b], clock.bpm(), |x| clock.beats_at(x));
        apply(&mut clock, t0, &cs);
        assert!(lock.is_locked());
        let later = t0 + Duration::from_secs(3);
        let cs = lock.update(later, Some(&d), &[], clock.bpm(), |x| clock.beats_at(x));
        assert!(cs.is_empty());
        assert!(!lock.is_locked(), "silent deck → freewheel");
        // A lock-in with the grid far ahead steps forward, never back.
        let ahead = clock.beats_at(later);
        let b = BeatSample {
            player: 3,
            beat_in_bar: 1,
            rx: later,
        };
        let cs = lock.update(later, Some(&d), &[b], clock.bpm(), |x| clock.beats_at(x));
        apply(&mut clock, later, &cs);
        assert!(clock.beats_at(later) >= ahead - 1e-9);
    }

    #[test]
    fn beats_from_other_decks_are_ignored() {
        let clock = Clock::new();
        let t0 = Instant::now();
        let mut lock = ClockLock::new();
        let d = deck(1, 120.0);
        let b = BeatSample {
            player: 2,
            beat_in_bar: 3,
            rx: t0,
        };
        let cs = lock.update(t0, Some(&d), &[b], 120.0, |x| clock.beats_at(x));
        assert!(cs.is_empty());
        assert!(!lock.is_locked());
    }
}
