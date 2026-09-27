//! Central time/BPM/tap-tempo source. Every modulator reads from the same
//! `Clock`, so blackout/freeze/scene-recall stay phase-coherent and tests can
//! advance time deterministically.

use std::time::{Duration, Instant, SystemTime};

/// Which input source produced the most-recent tap-tempo event.
///
/// Used by [`BpmTelemetry`] so the UI can show "tapped via Space 0.4 s ago"
/// without any allocation on the read path.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TapSource {
    Keyboard,
    Midi,
    Osc,
}

impl TapSource {
    /// Short user-facing label, suitable for inline display in the BPM HUD.
    pub fn label(&self) -> &'static str {
        match self {
            TapSource::Keyboard => "Space",
            TapSource::Midi => "MIDI",
            TapSource::Osc => "OSC",
        }
    }
}

/// Read-only snapshot of the clock's tap-tempo state. Returned by
/// [`Clock::telemetry`] each frame; allocation-free because all fields
/// are `Copy`.
#[derive(Debug, Clone, Copy)]
pub struct BpmTelemetry {
    pub current_bpm: f32,
    pub last_tap_source: Option<TapSource>,
    pub last_tap_at: Option<Instant>,
    /// 009-T5.1 — the show clock is paused (musical time frozen).
    pub paused: bool,
    /// 009-T5.1 — musical-time speed multiplier (`1.0` = real time).
    pub speed: f32,
    /// 009-T5.1 — [`Clock::elapsed`] (musical) and [`Clock::wall_elapsed`]
    /// in seconds, for the top bar's clock tooltip.
    pub musical_secs: f32,
    pub wall_secs: f32,
}

/// 009-T5.1 — slowest / fastest speed multiplier [`Clock::set_speed`]
/// accepts. Outside this band a pattern is either frozen (use pause) or
/// strobing; the clamp keeps an OSC/MIDI typo from doing either.
pub const SPEED_MIN: f32 = 0.125;
pub const SPEED_MAX: f32 = 8.0;

/// 010-T0.5 — how long a [`Clock::wall_seconds_of_day`] reading is reused
/// before the OS is asked again. The value only changes once a second, so a
/// 60 Hz `tick_rig` would otherwise make ~59 pointless Foundation calls per
/// second; 250 ms keeps the worst-case staleness a quarter of a second,
/// which is nothing against a Night Arc window measured in hours.
const WALL_SOD_POLL: Duration = Duration::from_millis(250);

/// 010-T0.5 — local **wall-clock** seconds since local midnight, `0..86400`.
///
/// This is real time-of-day, deliberately *independent* of the musical
/// [`Clock`]: it keeps advancing while the show clock is paused, scaled or
/// tap-re-anchored, because "it is 01:12 in the meadow" is a fact about the
/// night and not about the transport. Consumers (Night Arc, `specs/010`)
/// treat `None` as "no clock → standby", the same thing they do outside the
/// configured window.
///
/// The offset comes from Foundation's `NSTimeZone::localTimeZone`
/// (auto-updating, so DST and a travelling laptop are both handled) combined
/// with the unix second from [`SystemTime`]. Rationale for not reaching for a
/// date crate: `objc2-foundation` is already a direct macOS dependency and
/// `NSTimeZone` is in its default feature set, so this costs no new crate and
/// no new compilation; the `time` crate's `UtcOffset::current_local_offset`
/// refuses outright in a multithreaded Unix process, which rmap is.
///
/// Returns `None` off macOS, and on the two ways this can fail on macOS: a
/// system clock set before the unix epoch, or a time zone whose offset does
/// not fit an `i32` (neither is reachable in practice — both are `None`
/// rather than a panic because the caller already has a standby path).
pub fn local_seconds_of_day() -> Option<u32> {
    let unix = SystemTime::now()
        .duration_since(SystemTime::UNIX_EPOCH)
        .ok()?
        .as_secs() as i64;
    Some(seconds_of_day_from(unix, local_utc_offset_secs()?))
}

/// 010-T0.5 — the pure half of [`local_seconds_of_day`]: fold a unix second
/// and a UTC offset into seconds-since-local-midnight.
///
/// `rem_euclid` (not `%`) is load-bearing: west-of-Greenwich offsets make the
/// sum negative near UTC midnight, and Rust's `%` keeps the sign, which would
/// hand the caller a negative "second of day".
fn seconds_of_day_from(unix_secs: i64, utc_offset_secs: i32) -> u32 {
    (unix_secs + utc_offset_secs as i64).rem_euclid(86_400) as u32
}

/// 010-T0.5 — current local offset from UTC in seconds, east positive.
///
/// `localTimeZone` is the auto-updating zone and `secondsFromGMT` reports it
/// *for now*, so daylight saving is already folded in — no separate DST
/// query, and no cached offset going stale at the 03:00 changeover (which,
/// for a show running 20:30 → 04:30, is a real night).
#[cfg(target_os = "macos")]
fn local_utc_offset_secs() -> Option<i32> {
    let tz = objc2_foundation::NSTimeZone::localTimeZone();
    i32::try_from(tz.secondsFromGMT()).ok()
}

/// Non-macOS builds have no time-of-day source wired (v1 is macOS-only);
/// `None` puts every consumer in standby rather than inventing a clock.
#[cfg(not(target_os = "macos"))]
fn local_utc_offset_secs() -> Option<i32> {
    None
}

/// The show clock.
///
/// **Two timelines (009-T5.1, `specs/009-clock-time-decision.md`):**
///
/// - **Musical time** — [`Clock::elapsed`]. Starts at `0` on project load,
///   runs at `speed ×` real time, stands still while paused, and is
///   re-anchored (snapped back to the last bar boundary) by a tap. Every
///   *content* consumer reads it: `tick_rig`'s `EffectInput`, the pattern
///   uniform, the FX-preset / Look-chain clock, `Modulator::value`, the
///   quantised-recall bar index and the transport's per-frame delta
///   ([`Clock::musical_delta`]). One timeline, so a paused show is paused
///   everywhere at once and quantise boundaries stay on the same grid
///   after resume.
/// - **Wall time** — [`Clock::wall_elapsed`]. Real seconds since load,
///   never paused or scaled. Tap intervals, crossfade progress, toasts,
///   autosave and video playback are wall-time by design.
///
/// Internally musical time is `anchor_musical + (now − anchor_wall) ×
/// speed` (`× 0` while paused); every pause / resume / speed change / tap
/// re-anchors first, so musical time is continuous across all of them
/// (only a tap moves it, by at most one bar, as before).
pub struct Clock {
    /// Wall origin (project load). Only `wall_elapsed` reads it.
    started: Instant,
    /// Wall instant of the last re-anchor.
    anchor_wall: Instant,
    /// Musical seconds at `anchor_wall`.
    anchor_musical: f64,
    speed: f32,
    paused: bool,
    bpm: f32,
    last_tap: Option<Instant>,
    last_tap_source: Option<TapSource>,
    /// Musical seconds at the last [`Clock::musical_delta`] call.
    last_delta_musical: Option<f64>,
    /// 010-T0.5 — wall instant of the last [`local_seconds_of_day`] poll, and
    /// the value it returned. `None` here means "never polled"; the cached
    /// value is itself an `Option` so a failed poll is cached too (a
    /// non-macOS build must not retry the miss 60 times a second).
    wall_sod_polled_at: Option<Instant>,
    wall_sod: Option<u32>,
}

impl Clock {
    pub fn new() -> Self {
        let now = Instant::now();
        Self {
            started: now,
            anchor_wall: now,
            anchor_musical: 0.0,
            speed: 1.0,
            paused: false,
            bpm: 120.0,
            last_tap: None,
            last_tap_source: None,
            last_delta_musical: None,
            wall_sod_polled_at: None,
            wall_sod: None,
        }
    }

    /// Musical time since project load — paused, speed-scaled and
    /// tap-anchored. The time every pattern, effect, modulator and
    /// quantise boundary reads.
    pub fn elapsed(&self) -> Duration {
        self.elapsed_at(Instant::now())
    }

    /// [`Clock::elapsed`] at an explicit wall instant (deterministic tests;
    /// an instant before the last anchor reads as the anchor).
    pub fn elapsed_at(&self, now: Instant) -> Duration {
        Duration::from_secs_f64(self.musical_secs_at(now).max(0.0))
    }

    fn musical_secs_at(&self, now: Instant) -> f64 {
        if self.paused {
            return self.anchor_musical;
        }
        let dt = now
            .saturating_duration_since(self.anchor_wall)
            .as_secs_f64();
        self.anchor_musical + dt * self.speed as f64
    }

    /// Wall time since project load: never paused, never scaled, never
    /// re-anchored.
    pub fn wall_elapsed(&self) -> Duration {
        self.started.elapsed()
    }

    /// Musical seconds that passed since the previous call (the transport's
    /// per-frame delta, replacing its hardcoded `1/60`). `0` on the first
    /// call, while paused, and after a tap moved musical time back;
    /// clamped to `0.25` s so a stalled frame (display sleep, a modal
    /// dialog) cannot fast-forward a follow chain in one step.
    pub fn musical_delta(&mut self) -> f32 {
        self.musical_delta_at(Instant::now())
    }

    /// [`Clock::musical_delta`] at an explicit wall instant.
    pub fn musical_delta_at(&mut self, now: Instant) -> f32 {
        let m = self.musical_secs_at(now);
        let delta = self
            .last_delta_musical
            .map(|prev| (m - prev).clamp(0.0, 0.25))
            .unwrap_or(0.0);
        self.last_delta_musical = Some(m);
        delta as f32
    }

    fn reanchor(&mut self, now: Instant) {
        self.anchor_musical = self.musical_secs_at(now);
        self.anchor_wall = now;
    }

    pub fn is_paused(&self) -> bool {
        self.paused
    }

    /// Freeze (`true`) or resume (`false`) musical time. Idempotent.
    pub fn set_paused(&mut self, paused: bool) {
        self.set_paused_at(Instant::now(), paused);
    }

    pub fn set_paused_at(&mut self, now: Instant, paused: bool) {
        if self.paused == paused {
            return;
        }
        self.reanchor(now);
        self.paused = paused;
    }

    pub fn toggle_pause(&mut self) {
        let p = !self.paused;
        self.set_paused(p);
    }

    pub fn speed(&self) -> f32 {
        self.speed
    }

    /// Set the musical-time speed multiplier, clamped to
    /// [`SPEED_MIN`]`..=`[`SPEED_MAX`] (non-finite → `1.0`). Musical time is
    /// continuous across the change; only its rate changes.
    pub fn set_speed(&mut self, speed: f32) {
        self.set_speed_at(Instant::now(), speed);
    }

    pub fn set_speed_at(&mut self, now: Instant, speed: f32) {
        let speed = if speed.is_finite() {
            speed.clamp(SPEED_MIN, SPEED_MAX)
        } else {
            1.0
        };
        self.reanchor(now);
        self.speed = speed;
    }

    pub fn bpm(&self) -> f32 {
        self.bpm
    }

    /// P6.12.2 — Directly set the BPM (used by MIDI-clock source to drive
    /// the clock without tap events). The last-tap source is unchanged
    /// so the UI can distinguish MIDI-clock-driven BPM from tap-tempo.
    pub fn set_bpm(&mut self, bpm: f32) {
        self.bpm = bpm.clamp(20.0, 400.0);
    }

    /// Record a tap-tempo press. Two consecutive taps are sufficient to
    /// derive a BPM; subsequent taps update the running estimate.
    pub fn tap(&mut self, source: TapSource) {
        self.tap_at(Instant::now(), source);
    }

    /// Like [`tap`], but accepts an explicit timestamp. Useful for
    /// deterministic tests and for callers that need to backdate a tap.
    ///
    /// Tap intervals are **wall** time (the operator taps the music's
    /// real tempo); the BPM is the music's tempo, so at speed `2×` the
    /// musical grid runs double-time against it. While paused a tap updates
    /// the BPM but does not re-anchor — re-anchoring a frozen timeline
    /// would visibly jump the held frame back to the bar start.
    pub fn tap_at(&mut self, now: Instant, source: TapSource) {
        if let Some(prev) = self.last_tap.replace(now) {
            let interval = now.saturating_duration_since(prev).as_secs_f32().max(1e-3);
            let inferred = 60.0 / interval;
            self.bpm = (self.bpm + inferred) * 0.5;
        }
        self.last_tap_source = Some(source);

        // PCleanup.6.2 — re-anchor bar phase so the tap lands on beat 1 of a
        // new bar. Without this, `self.bpm` updates from taps but musical
        // time doesn't, so the bar index (computed from `elapsed()` in
        // `app::process_pending_cue`) drifts relative to the tap and
        // BPM-quantised cues fire off-beat after a tap.
        //
        // UX decision: tap = beat 1 of the bar (the operator-conductor
        // convention — operators tap "1, 2, 3, 4" mentally tracking
        // downbeats, not "nearest beat" which would distort the bar grid
        // mid-bar). To preserve elapsed monotonicity we snap musical time
        // back to the most recent bar boundary at or before the tap, not to
        // zero — modulators using `elapsed()` as a phase experience at most
        // one bar of phase shift, never a full-time reset.
        //
        // Constants here mirror `app::process_pending_cue`'s 4-beats-per-
        // bar assumption; a future variable-time-signature feature would
        // need to parameterise both call sites.
        if self.paused {
            return;
        }
        let bar_period_s = (60.0 / self.bpm.max(1e-3) as f64) * 4.0;
        let m = self.musical_secs_at(now);
        if m >= 0.0 && bar_period_s > 0.0 {
            let snapped = (m / bar_period_s).floor() * bar_period_s;
            self.anchor_musical = snapped;
            self.anchor_wall = now;
        }
    }

    /// 010-T0.5 — [`local_seconds_of_day`], memoised for [`WALL_SOD_POLL`].
    ///
    /// Lives on `Clock` only because `tick_rig` already holds one and needs
    /// somewhere per-frame to keep the last reading; the value has **nothing**
    /// to do with musical time and is untouched by pause, speed or tap. It is
    /// the wall clock, so Night Arc's position keeps moving under `P`.
    pub fn wall_seconds_of_day(&mut self) -> Option<u32> {
        self.wall_seconds_of_day_with(Instant::now(), local_seconds_of_day)
    }

    /// The testable shape of [`Clock::wall_seconds_of_day`]: explicit `now`
    /// and an injected poll, so the cache window can be exercised without
    /// sleeping or depending on the machine's time zone.
    fn wall_seconds_of_day_with(
        &mut self,
        now: Instant,
        poll: impl FnOnce() -> Option<u32>,
    ) -> Option<u32> {
        let fresh = self
            .wall_sod_polled_at
            .is_some_and(|at| now.saturating_duration_since(at) < WALL_SOD_POLL);
        if fresh {
            return self.wall_sod;
        }
        self.wall_sod_polled_at = Some(now);
        self.wall_sod = poll();
        self.wall_sod
    }

    /// Return a cheap, allocation-free snapshot of tap-tempo state that the
    /// UI can poll per frame. The struct is `Copy` so reads have zero heap
    /// cost.
    pub fn telemetry(&self) -> BpmTelemetry {
        BpmTelemetry {
            current_bpm: self.bpm,
            last_tap_source: self.last_tap_source,
            last_tap_at: self.last_tap,
            paused: self.paused,
            speed: self.speed,
            musical_secs: self.elapsed().as_secs_f32(),
            wall_secs: self.wall_elapsed().as_secs_f32(),
        }
    }
}

impl Default for Clock {
    fn default() -> Self {
        Self::new()
    }
}

#[cfg(test)]
impl Clock {
    /// Test-only constructor: produces a Clock that reports `elapsed`
    /// as exactly `elapsed_target` and `bpm` as `bpm`. Used by
    /// modulator dispatch tests (T-M4-11) and tap-tempo tests
    /// (T-M4-12).
    pub fn for_test(elapsed_target: std::time::Duration, bpm: f32) -> Self {
        let now = std::time::Instant::now();
        Self {
            // Musical time is anchored at `elapsed_target` now, so the next
            // elapsed() call returns ~elapsed_target (modulo the
            // microseconds between this line and the test's value() call).
            started: now.checked_sub(elapsed_target).unwrap_or(now),
            anchor_wall: now,
            anchor_musical: elapsed_target.as_secs_f64(),
            speed: 1.0,
            paused: false,
            bpm,
            last_tap: None,
            last_tap_source: None,
            last_delta_musical: None,
            wall_sod_polled_at: None,
            wall_sod: None,
        }
    }

    /// V31.7.3 — advance the clock so `elapsed()` returns approximately
    /// `elapsed` (re-anchors musical time at `now`). Used
    /// by bar-boundary integration tests to step the clock across
    /// multiple bar markers without creating a new `Clock` instance
    /// (which would reset `bpm` and `last_tap`).
    pub fn set_elapsed(&mut self, elapsed: std::time::Duration) {
        self.anchor_wall = std::time::Instant::now();
        self.anchor_musical = elapsed.as_secs_f64();
    }
}

#[cfg(test)]
mod tests {
    use std::time::{Duration, Instant};

    use super::*;

    #[test]
    fn tap_tempo_converges() {
        // Start at 100 BPM (off-target by 20). With the simple
        // averaging filter `bpm = (bpm + inferred) * 0.5`, 4 taps
        // at 0.5s (= 120 inferred BPM) converge to ~117.5 — well
        // within the spec's [115, 125] band.
        //
        // Trace:
        //   bpm = 100
        //   tap 0: last_tap=None, no update, bpm=100
        //   tap 1: interval=0.5s, inferred=120, bpm=(100+120)/2=110
        //   tap 2: same, bpm=(110+120)/2=115
        //   tap 3: same, bpm=(115+120)/2=117.5
        //
        // Total: 4 taps after starting state, bpm in range.
        let mut clock = Clock::for_test(Duration::ZERO, 100.0);

        let t0 = Instant::now();
        // First tap establishes the baseline (no inferred bpm change).
        clock.tap_at(t0, TapSource::Keyboard);
        // Three subsequent taps at 0.5s intervals -> 120 BPM inferred each.
        clock.tap_at(t0 + Duration::from_millis(500), TapSource::Keyboard);
        clock.tap_at(t0 + Duration::from_millis(1000), TapSource::Keyboard);
        clock.tap_at(t0 + Duration::from_millis(1500), TapSource::Keyboard);

        let bpm = clock.bpm();
        assert!(
            (115.0..=125.0).contains(&bpm),
            "bpm should converge into [115, 125] from initial 100; got {bpm}",
        );
    }

    #[test]
    fn tap_at_first_call_does_not_change_bpm() {
        // First tap (last_tap was None) only seeds last_tap; bpm
        // is unchanged because there's nothing to compute an
        // interval from.
        let mut clock = Clock::for_test(Duration::ZERO, 137.0);
        let t0 = Instant::now();
        clock.tap_at(t0, TapSource::Keyboard);
        assert!((clock.bpm() - 137.0).abs() < 1e-6);
    }

    // ----- PCleanup.6.2 — bar-phase re-anchor on tap -------------------

    /// PCleanup.6.2 — after a tap, the elapsed time AT the tap instant is
    /// an integer multiple of the bar period: the tap lands on beat 1 of
    /// a new bar. Operator-conductor convention: tapping "1, 2, 3, 4"
    /// places "1" on a bar boundary, not a random sub-beat.
    #[test]
    fn tap_re_anchors_bar_phase_to_beat_one() {
        // 120 BPM → bar period = 2.0s (4 beats × 0.5s/beat).
        let mut clock = Clock::for_test(Duration::from_millis(2700), 120.0);
        // Inside the bar at elapsed=2.7s: 1 full bar done (2.0s),
        // 0.7s into the second bar (i.e. mid-bar).
        let t = Instant::now();
        clock.tap_at(t, TapSource::Keyboard);
        // After the tap, musical elapsed at t must be an integer multiple
        // of the bar period. The snap moved musical time
        // forward by 0.7s, so the tap is now at elapsed = 2.0s.
        let elapsed_at_tap_s = clock.elapsed_at(t).as_secs_f32();
        let bar_period_s = (60.0 / clock.bpm()) * 4.0;
        let bars_at_tap = elapsed_at_tap_s / bar_period_s;
        let frac = bars_at_tap - bars_at_tap.floor();
        assert!(
            frac < 1e-3 || (1.0 - frac) < 1e-3,
            "expected tap on bar boundary; got frac={frac} \
             (elapsed={elapsed_at_tap_s}s, bar_period={bar_period_s}s)"
        );
    }

    /// PCleanup.6.2 — re-anchor preserves elapsed monotonicity: the
    /// post-tap elapsed at the tap instant must be ≤ pre-tap elapsed
    /// (we snap BACK to the previous bar boundary, never forward past
    /// the tap). Catches an off-by-one that would jump elapsed forward
    /// past `now`.
    #[test]
    fn tap_re_anchor_preserves_elapsed_monotonicity() {
        let mut clock = Clock::for_test(Duration::from_millis(2700), 120.0);
        let t = Instant::now();
        let pre_elapsed = clock.elapsed_at(t).as_secs_f32();
        clock.tap_at(t, TapSource::Keyboard);
        let post_elapsed = clock.elapsed_at(t).as_secs_f32();
        assert!(
            post_elapsed <= pre_elapsed + 1e-3,
            "elapsed jumped forward past the tap: pre={pre_elapsed}s, \
             post={post_elapsed}s"
        );
        // Phase shift bounded: the snap throws away at most one bar of
        // elapsed time (2.0s at 120 BPM). For pre=2.7s, post should be
        // 2.0s.
        let bar_period_s = (60.0 / clock.bpm()) * 4.0;
        assert!(
            pre_elapsed - post_elapsed <= bar_period_s + 1e-3,
            "phase shift ({}s) exceeded one bar ({}s)",
            pre_elapsed - post_elapsed,
            bar_period_s
        );
    }

    /// PCleanup.6.2 — a tap before any time has elapsed (elapsed ≈ 0) is
    /// a no-op for the re-anchor — there's no partial-bar to snap back to,
    /// and musical time never goes negative.
    #[test]
    fn tap_at_zero_elapsed_does_not_rewind_started() {
        let mut clock = Clock::for_test(Duration::ZERO, 120.0);
        let t = Instant::now();
        let before = clock.elapsed_at(t);
        clock.tap_at(t, TapSource::Keyboard);
        let after = clock.elapsed_at(t);
        assert!(
            before.abs_diff(after) < Duration::from_millis(1),
            "a zero-elapsed tap moved musical time: {before:?} -> {after:?}"
        );
    }

    #[test]
    fn telemetry_reports_zero_taps_initially() {
        let clock = Clock::for_test(Duration::ZERO, 120.0);
        let t = clock.telemetry();
        assert!(
            t.last_tap_source.is_none(),
            "fresh clock should have no tap source"
        );
        assert!(
            t.last_tap_at.is_none(),
            "fresh clock should have no tap timestamp"
        );
    }

    #[test]
    fn telemetry_after_tap_records_source() {
        let mut clock = Clock::for_test(Duration::ZERO, 120.0);
        let t0 = Instant::now();
        clock.tap_at(t0, TapSource::Keyboard);
        let t = clock.telemetry();
        assert_eq!(t.last_tap_source, Some(TapSource::Keyboard));
        assert!(t.last_tap_at.is_some(), "tap_at should set last_tap_at");
    }

    #[test]
    fn telemetry_updates_source_on_each_tap() {
        let mut clock = Clock::for_test(Duration::ZERO, 120.0);
        let t0 = Instant::now();
        clock.tap_at(t0, TapSource::Keyboard);
        clock.tap_at(t0 + Duration::from_millis(500), TapSource::Midi);
        let t = clock.telemetry();
        assert_eq!(
            t.last_tap_source,
            Some(TapSource::Midi),
            "telemetry should reflect the most recent tap source"
        );
    }

    #[test]
    fn telemetry_bpm_matches_clock_bpm() {
        let mut clock = Clock::for_test(Duration::ZERO, 100.0);
        let t0 = Instant::now();
        clock.tap_at(t0, TapSource::Osc);
        clock.tap_at(t0 + Duration::from_millis(500), TapSource::Osc);
        clock.tap_at(t0 + Duration::from_millis(1000), TapSource::Osc);
        assert_eq!(clock.telemetry().current_bpm, clock.bpm());
    }

    /// V31.7.3 — `set_elapsed` should make `elapsed()` return the target
    /// duration within a 1 ms tolerance (wall-clock drift between the two
    /// `Instant::now()` calls inside `set_elapsed` and `elapsed()`).
    #[test]
    fn set_elapsed_round_trips_within_tolerance() {
        let mut clock = Clock::for_test(Duration::ZERO, 120.0);
        let target = Duration::from_secs(8);
        clock.set_elapsed(target);
        let got = clock.elapsed();
        let diff = got.abs_diff(target);
        assert!(
            diff < Duration::from_millis(1),
            "elapsed() should match set_elapsed() target within 1 ms; got diff {diff:?}"
        );
    }

    /// `set_elapsed` must not disturb `bpm` or tap state.
    #[test]
    fn set_elapsed_preserves_bpm_and_tap_state() {
        let t0 = Instant::now();
        let mut clock = Clock::for_test(Duration::ZERO, 137.0);
        clock.tap_at(t0, TapSource::Keyboard);
        clock.set_elapsed(Duration::from_secs(4));
        assert!(
            (clock.bpm() - 137.0).abs() < 1e-3,
            "bpm should be unaffected by set_elapsed"
        );
        assert_eq!(clock.telemetry().last_tap_source, Some(TapSource::Keyboard));
    }

    // ----- 009-T5.1 — pause, speed, wall time ---------------------------

    const EPS: f64 = 1e-6;

    fn secs(clock: &Clock, t: Instant) -> f64 {
        clock.elapsed_at(t).as_secs_f64()
    }

    #[test]
    fn pause_freezes_musical_time_and_resume_continues_from_it() {
        let mut clock = Clock::for_test(Duration::from_millis(1500), 120.0);
        let t0 = Instant::now();
        let at_pause = secs(&clock, t0);
        clock.set_paused_at(t0, true);
        assert!(clock.is_paused());
        // 10 s of wall time pass while paused: musical time stands still.
        let t1 = t0 + Duration::from_secs(10);
        assert!((secs(&clock, t1) - at_pause).abs() < EPS);
        clock.set_paused_at(t1, false);
        // Resume continues from the frozen value — no jump either way.
        assert!((secs(&clock, t1) - at_pause).abs() < EPS);
        let t2 = t1 + Duration::from_millis(250);
        assert!((secs(&clock, t2) - (at_pause + 0.25)).abs() < 1e-4);
        // Wall time is unaffected by the pause.
        assert!(clock.wall_elapsed() >= Duration::from_millis(1500));
    }

    #[test]
    fn pause_freezes_the_pattern_phase() {
        // The pattern uniform and `EffectInput` derive beat/bar phase from
        // `elapsed()`; a frozen elapsed is a frozen phase.
        let mut clock = Clock::for_test(Duration::from_millis(730), 120.0);
        let t0 = Instant::now();
        clock.set_paused_at(t0, true);
        let phase = |t| (secs(&clock, t) * 120.0 / 60.0).fract();
        let p0 = phase(t0);
        for ms in [16u64, 500, 3_000, 60_000] {
            assert!((phase(t0 + Duration::from_millis(ms)) - p0).abs() < EPS);
        }
    }

    #[test]
    fn quantise_boundaries_stay_aligned_after_resume() {
        // 120 BPM → a bar is 2.0 s of musical time. Pause 0.5 s before the
        // bar-1 boundary for an arbitrary wall time; after resume the
        // boundary arrives exactly 0.5 s of (speed-1) wall time later, i.e.
        // at musical 2.0 s — the grid did not shift by the pause length.
        let mut clock = Clock::for_test(Duration::from_millis(1500), 120.0);
        let t0 = Instant::now();
        clock.set_paused_at(t0, true);
        let t1 = t0 + Duration::from_millis(7_321);
        clock.set_paused_at(t1, false);
        let bar = |t| (secs(&clock, t) * 120.0 / 60.0 / 4.0).floor() as u64;
        assert_eq!(bar(t1 + Duration::from_millis(499)), 0);
        assert_eq!(bar(t1 + Duration::from_millis(501)), 1);
    }

    #[test]
    fn speed_two_doubles_the_phase_rate() {
        let mut clock = Clock::for_test(Duration::from_secs(1), 120.0);
        let t0 = Instant::now();
        let base = secs(&clock, t0);
        clock.set_speed_at(t0, 2.0);
        assert!(
            (secs(&clock, t0) - base).abs() < EPS,
            "continuous at the change"
        );
        let t1 = t0 + Duration::from_millis(500);
        // 0.5 s of wall time = 1.0 s of musical time = 2 beats at 120 BPM.
        assert!((secs(&clock, t1) - base - 1.0).abs() < 1e-6);
        let beats = |t| secs(&clock, t) * 120.0 / 60.0;
        assert!((beats(t1) - beats(t0) - 2.0).abs() < 1e-5);
        // Back to 1×: rate halves again, still continuous.
        clock.set_speed_at(t1, 1.0);
        let t2 = t1 + Duration::from_millis(500);
        assert!((secs(&clock, t2) - base - 1.5).abs() < 1e-6);
    }

    #[test]
    fn speed_is_clamped_and_non_finite_is_real_time() {
        let mut clock = Clock::for_test(Duration::ZERO, 120.0);
        clock.set_speed(100.0);
        assert_eq!(clock.speed(), SPEED_MAX);
        clock.set_speed(0.0);
        assert_eq!(clock.speed(), SPEED_MIN);
        clock.set_speed(f32::NAN);
        assert_eq!(clock.speed(), 1.0);
    }

    #[test]
    fn tap_tempo_still_re_anchors_at_speed_two() {
        let mut clock = Clock::for_test(Duration::from_millis(2700), 120.0);
        let t0 = Instant::now();
        clock.set_speed_at(t0, 2.0);
        let t = t0 + Duration::from_millis(100); // musical 2.9 s
        clock.tap_at(t, TapSource::Keyboard);
        // Snapped back to the bar-1 boundary (2.0 s musical).
        assert!((secs(&clock, t) - 2.0).abs() < 1e-4);
        // …and keeps running at 2× from there.
        assert!((secs(&clock, t + Duration::from_millis(250)) - 2.5).abs() < 1e-4);
    }

    #[test]
    fn tap_while_paused_updates_bpm_but_keeps_the_frame() {
        let mut clock = Clock::for_test(Duration::from_millis(2700), 120.0);
        let t0 = Instant::now();
        clock.set_paused_at(t0, true);
        let held = secs(&clock, t0);
        clock.tap_at(t0, TapSource::Keyboard);
        clock.tap_at(t0 + Duration::from_millis(400), TapSource::Keyboard);
        assert!(clock.bpm() > 120.0, "bpm still follows taps");
        assert!((secs(&clock, t0 + Duration::from_secs(1)) - held).abs() < EPS);
    }

    #[test]
    fn musical_delta_follows_pause_and_speed_and_clamps() {
        let mut clock = Clock::for_test(Duration::ZERO, 120.0);
        let t0 = Instant::now();
        assert_eq!(clock.musical_delta_at(t0), 0.0, "first call is zero");
        let t1 = t0 + Duration::from_millis(16);
        assert!((clock.musical_delta_at(t1) - 0.016).abs() < 1e-4);
        clock.set_speed_at(t1, 2.0);
        let t2 = t1 + Duration::from_millis(16);
        assert!((clock.musical_delta_at(t2) - 0.032).abs() < 1e-4);
        clock.set_paused_at(t2, true);
        assert_eq!(clock.musical_delta_at(t2 + Duration::from_secs(5)), 0.0);
        clock.set_paused_at(t2 + Duration::from_secs(5), false);
        // A stalled frame (display sleep) is clamped.
        let d = clock.musical_delta_at(t2 + Duration::from_secs(30));
        assert!((d - 0.25).abs() < 1e-6, "{d}");
        assert!(clock.telemetry().speed == 2.0 && !clock.telemetry().paused);
    }

    // ----- 010-T0.5 — wall-clock time of day ----------------------------

    /// The pure fold, exercised where it is easy to get wrong: a negative
    /// sum (west of Greenwich, just after UTC midnight) and the wrap past
    /// local midnight going east. Hand-computed, no OS involved.
    #[test]
    fn seconds_of_day_handles_negative_offset_and_midnight_wrap() {
        // Unix epoch itself: 1970-01-01 00:00:00 UTC.
        assert_eq!(seconds_of_day_from(0, 0), 0);
        // …is 19:00 on 1969-12-31 in UTC−5. Naive `%` would give −18000.
        assert_eq!(seconds_of_day_from(0, -5 * 3600), 86_400 - 5 * 3600);
        // 00:16:40 UTC in UTC−1 is 23:16:40 the day before.
        assert_eq!(seconds_of_day_from(1_000, -3600), 86_400 - 3_600 + 1_000);
        // 23:30 UTC in UTC+1 wraps forward to 00:30 the next day.
        assert_eq!(seconds_of_day_from(84_600, 3_600), 1_800);
        // Last second of a UTC day, no offset: no wrap, no off-by-one.
        assert_eq!(seconds_of_day_from(86_399, 0), 86_399);
        // Half-hour zones are ordinary here (UTC+5:30 → 05:30).
        assert_eq!(seconds_of_day_from(0, 19_800), 19_800);
        // Whatever the inputs, the result is a valid second of day.
        for unix in [0_i64, 1, 86_399, 86_400, 1_758_600_000, 2_000_000_000] {
            for off in [-43_200_i32, -18_000, -1, 0, 1, 19_800, 50_400] {
                assert!(seconds_of_day_from(unix, off) < 86_400);
            }
        }
    }

    /// The OS call itself: on macOS it must succeed and land in range.
    #[cfg(target_os = "macos")]
    #[test]
    fn local_seconds_of_day_is_in_range_on_macos() {
        let sod = local_seconds_of_day().expect("macOS always has a local time zone");
        assert!(sod < 86_400, "seconds of day out of range: {sod}");
    }

    /// Two reads inside the cache window return the same value and hit the
    /// OS once; past the window the next read polls again. The injected
    /// poll counts calls, so this pins the caching itself rather than the
    /// coincidence that the wall clock rarely ticks between two frames.
    #[test]
    fn wall_seconds_of_day_caches_within_the_poll_window() {
        let mut clock = Clock::for_test(Duration::ZERO, 120.0);
        let polls = std::cell::Cell::new(0u32);
        let poll = || {
            polls.set(polls.get() + 1);
            // A different value on every poll, so a stale read is visible.
            Some(polls.get() * 1_000)
        };

        let t0 = Instant::now();
        assert_eq!(clock.wall_seconds_of_day_with(t0, poll), Some(1_000));
        assert_eq!(polls.get(), 1);
        // Several frames at 60 Hz, all inside the window: one poll total.
        for ms in [16u64, 33, 100, 249] {
            let v = clock.wall_seconds_of_day_with(t0 + Duration::from_millis(ms), poll);
            assert_eq!(v, Some(1_000), "cache went stale after {ms} ms");
        }
        assert_eq!(polls.get(), 1, "cache hit the OS more than once");
        // Past the window the value is re-read.
        let v = clock.wall_seconds_of_day_with(t0 + WALL_SOD_POLL, poll);
        assert_eq!(v, Some(2_000));
        assert_eq!(polls.get(), 2);
    }

    /// A failed poll is cached like any other reading — a build with no
    /// time-of-day source must not ask 60 times a second forever.
    #[test]
    fn wall_seconds_of_day_caches_a_missing_clock() {
        let mut clock = Clock::for_test(Duration::ZERO, 120.0);
        let polls = std::cell::Cell::new(0u32);
        let poll = || {
            polls.set(polls.get() + 1);
            None
        };
        let t0 = Instant::now();
        assert_eq!(clock.wall_seconds_of_day_with(t0, poll), None);
        assert_eq!(
            clock.wall_seconds_of_day_with(t0 + Duration::from_millis(16), poll),
            None
        );
        assert_eq!(polls.get(), 1);
    }

    /// The wall clock is not the show clock: pause and speed do not touch it.
    #[test]
    fn wall_seconds_of_day_ignores_pause_and_speed() {
        let mut clock = Clock::for_test(Duration::ZERO, 120.0);
        let t0 = Instant::now();
        clock.set_paused_at(t0, true);
        clock.set_speed_at(t0, 4.0);
        let paused = clock.wall_seconds_of_day_with(t0, || Some(42));
        assert_eq!(paused, Some(42));
        assert_eq!(
            clock.wall_seconds_of_day_with(t0 + WALL_SOD_POLL, || Some(43)),
            Some(43),
            "a paused show clock must not freeze the wall clock"
        );
    }
}
