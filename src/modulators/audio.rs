//! Audio capture + FFT band extraction (T-M7-03), gated on `feature = "audio"`.
//!
//! Architecture: a `cpal` input stream pushes raw f32 samples into a bounded
//! `crossbeam-channel`; a worker thread consumes 1024-sample windows, applies
//! a Hann taper, runs `rustfft`, splits the spectrum into 8 logarithmic bands,
//! one-pole-smooths the magnitudes into a shared `RwLock<[f32; 8]>`, and the
//! `Modulator::Audio` arm reads that table via [`current_band`].
//!
//! Roadmap framing: Phase 5 — "Optional audio-reactive modulation only when
//! it supports scene design rather than adding chaos." Eight log-spaced
//! bands smoothed with a one-pole low-pass is intentionally simple, far from
//! a generic spectrum-analyser; that's the right side of "supports scene
//! design" for the event-scale target.
//!
//! ## Onset / flux / kick features (010-T0.4)
//!
//! The booth effects ported from WLED need more than a band magnitude: they
//! need to know when something *happened*. [`crate::modulators::onset`]
//! adds a pure [`OnsetDetector`] that the FFT worker feeds **once per hop**
//! (one 1024-sample window, ~43 Hz at 44.1 kHz) with the **raw**, pre-
//! smoothing bands — a low-passed difference is not an onset function — and
//! the result is published as [`AudioFeatures`] beside the band table.
//!
//! Three things about that contract are easy to get wrong:
//!
//! - **Events are wrapping counters, not booleans.** The worker runs at
//!   ~43 Hz, the rig ticks at 60 Hz: a boolean flag would be read twice, or
//!   not at all. Consumers keep a [`crate::modulators::SeqTracker`] and
//!   read the delta. `kick` is a *level*, so it stays a `bool`.
//! - **`bass` comes from FFT bins `1..=4`, not band 0.** Band 0 is bins
//!   `0..4`, and bin 0 is the DC term — any input offset or slow drift in
//!   the capture chain lands there and would sit permanently under the kick
//!   detector. Skipping DC costs one bin and removes the whole failure mode.
//! - **The thresholds need a bench retune.** They came from WLED's 16 FFT
//!   bins scaled `0..255` on an ESP32 PDM mic; rmap has 8 log-spaced bands
//!   in `0..1` off a laptop input. They live as `pub const` in `onset` for
//!   that reason.
//!
//! `smoothed` in [`AudioFeatures`] is still the existing `0.7/0.3` table,
//! written *after* the smoothing pass, so `AudioBands::from_features` folds
//! exactly what `from_fft_bands` always folded and no existing effect or
//! GPU pattern changes feel.

use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, OnceLock};

use super::onset::AudioFeatures;
#[cfg(feature = "audio")]
use super::onset::OnsetDetector;

#[cfg(feature = "audio")]
use std::sync::RwLock;

/// Process-wide counter of audio chunks dropped on the cpal callback's
/// `try_send` overflow path (P0.3.2). Read by the diagnostics surface
/// alongside the texture-upload queue's dropped counter for the
/// aggregated "dropped: N" badge.
static DROPPED: AtomicU64 = AtomicU64::new(0);

/// Total audio chunks dropped since process start. The cpal worker's
/// bounded channel (`tx.try_send` at the cpal callback site) prefers
/// dropping over blocking the audio thread; every drop bumps this
/// counter so the operator can see when audio capture is starving.
pub fn dropped_count() -> u64 {
    DROPPED.load(Ordering::Relaxed)
}

/// Increment the dropped counter. Called by the cpal callback (gated
/// on `feature = "audio"`); exposed for tests in non-audio builds so
/// the diagnostics surface can be exercised without a live audio
/// stack.
#[cfg_attr(not(feature = "audio"), allow(dead_code))]
pub fn record_drop() {
    DROPPED.fetch_add(1, Ordering::Relaxed);
}

/// Number of log-spaced bands the provider exposes. Each band averages
/// the magnitude across a half-octave-ish slice of the spectrum.
#[cfg_attr(not(feature = "audio"), allow(dead_code))]
pub const NUM_BANDS: usize = 8;

/// One named source of band magnitudes in `[0, 1]`. The trait is the
/// extension point: `CpalAudioProvider` is the in-tree default; tests
/// can install a stub that returns canned values without ever touching
/// the audio stack.
pub trait AudioProvider: Send + Sync {
    /// Magnitude in `[0, 1]` for the given band index. Out-of-range
    /// indices clamp to the last band rather than panic.
    fn band(&self, idx: u8) -> f32;

    /// Bulk read: fill `out` with all 8 bands in a single operation.
    /// Default impl falls back to per-band reads; `CpalAudioProvider`
    /// overrides for a single read-lock take (32 bytes, one atomic CAS).
    ///
    /// V31.9.1: called by `current_bands_snapshot` so the UI thread
    /// acquires the lock only once per frame.
    fn bands(&self, out: &mut [f32; NUM_BANDS]) {
        for (i, slot) in out.iter_mut().enumerate() {
            *slot = self.band(i as u8);
        }
    }

    /// 010-T0.4: the onset / flux / kick snapshot for this frame.
    ///
    /// The default fills `smoothed` and `raw` from [`AudioProvider::bands`]
    /// and leaves every derived feature at `Default` — a provider with no
    /// FFT worker (test stubs, future line-in-less sources) reports
    /// "bands, and nothing ever happened", which is exactly right and
    /// keeps them compiling unchanged. `CpalAudioProvider` overrides it.
    fn features(&self, out: &mut AudioFeatures) {
        let mut b = [0.0f32; NUM_BANDS];
        self.bands(&mut b);
        *out = AudioFeatures {
            smoothed: b,
            raw: b,
            ..AudioFeatures::default()
        };
    }
}

/// Process-wide audio provider, set once at app startup. `Modulator::Audio`
/// reads through here so the dispatch stays parameter-free.
static PROVIDER: OnceLock<Arc<dyn AudioProvider>> = OnceLock::new();

/// Install the active audio provider. Subsequent calls are silently ignored —
/// once the dispatch sees a provider it should not change for the lifetime
/// of the app, since FFT smoothing state would reset.
#[cfg_attr(not(feature = "audio"), allow(dead_code))]
pub fn install(provider: Arc<dyn AudioProvider>) {
    let _ = PROVIDER.set(provider);
}

/// Current value for `band` from the installed provider, or `0.0` if no
/// provider was installed (e.g. no input device, audio init failed).
pub fn current_band(idx: u8) -> f32 {
    PROVIDER.get().map(|p| p.band(idx)).unwrap_or(0.0)
}

/// Snapshot of all 8 bands as a `Copy` array, in one operation.
/// Returns `[0.0; 8]` when no provider is installed (audio feature off,
/// init failed, or no input device).
///
/// V31.9.1: the per-frame UI read path. The UI thread polls this once per
/// frame; the strip (V31.9.2) renders 8 vertical bars from the result.
/// Allocation-free; uses the bulk [`AudioProvider::bands`] method so
/// `CpalAudioProvider` satisfies the read with a single lock acquisition.
pub fn current_bands_snapshot() -> [f32; NUM_BANDS] {
    PROVIDER
        .get()
        .map(|p| {
            let mut buf = [0.0f32; NUM_BANDS];
            p.bands(&mut buf);
            buf
        })
        .unwrap_or([0.0; NUM_BANDS])
}

/// 010-T0.4 — snapshot of the full feature set, the `current_bands_snapshot`
/// twin. Returns `AudioFeatures::default()` (silence, no events) when no
/// provider is installed.
///
/// One read per frame per consumer: `AudioFeatures` is `Copy`, so the rig
/// tick takes it once and hands the same value to every fixture.
pub fn current_features_snapshot() -> AudioFeatures {
    let mut out = AudioFeatures::default();
    if let Some(p) = PROVIDER.get() {
        p.features(&mut out);
    }
    out
}

/// Returns `true` when an [`AudioProvider`] is installed.
///
/// V31.9.1: used by the UI strip (V31.9.2) to decide whether to render
/// the bands meter at all — when no audio source is active the strip is
/// hidden entirely. A provider is set once at app startup if and only if
/// audio capture started successfully, so this is a reliable proxy for
/// "audio is running".
pub fn is_audio_active() -> bool {
    PROVIDER.get().is_some()
}

/// 007-T0.6: one-shot cross-thread notice from the background audio-init
/// thread (`cpal_impl::spawn_start_default`) to the UI thread.
///
/// Audio capture now starts on a dedicated `rmap-audio-init` thread so the
/// macOS microphone TCC prompt (triggered somewhere inside `cpal`'s device
/// open, not exposed as its own async step) can't stall the main thread
/// before a window exists. That thread has no borrow-safe path into
/// `ControlPanelState::pending_toasts` (UI state, only ever touched from
/// the main/event-loop thread), so a failure (no input device, permission
/// denied, stream error) is left here instead. The UI drains it once per
/// frame at the existing toast-drain site in `app.rs`, alongside
/// `ToastQueue::drain_expired` and the MIDI-learn timeout poll.
///
/// Deliberately minimal: a single slot, last-write-wins. Audio init only
/// ever runs once per process, so there is at most one notice to deliver.
static PENDING_NOTICE: Mutex<Option<String>> = Mutex::new(None);

/// Queue a one-shot notice for the UI to surface as a toast. Called from
/// the background audio-init thread; overwrites any unread notice, since
/// only the latest (and, in practice, only) failure matters.
#[cfg_attr(not(feature = "audio"), allow(dead_code))]
fn set_pending_notice(message: impl Into<String>) {
    if let Ok(mut slot) = PENDING_NOTICE.lock() {
        *slot = Some(message.into());
    }
}

/// Take the pending notice, if any, clearing it. Called once per frame
/// from the UI thread's toast-drain site. Always compiles (even with
/// `audio` off) so `app.rs` doesn't need to cfg-gate the call site
/// differently from the rest of the per-frame poll block; with `audio`
/// off nothing ever calls `set_pending_notice`, so this is always `None`.
pub fn take_pending_notice() -> Option<String> {
    PENDING_NOTICE.lock().ok().and_then(|mut slot| slot.take())
}

#[cfg(feature = "audio")]
mod cpal_impl {
    use super::*;
    use cpal::traits::{DeviceTrait, HostTrait, StreamTrait};
    use rustfft::{FftPlanner, num_complex::Complex};
    use std::thread;

    /// `AudioProvider` implementation backed by an `Arc<RwLock<[f32]>>` of
    /// band magnitudes. The actual `cpal::Stream` is `!Send`, so it cannot
    /// live inside the `Arc<dyn AudioProvider: Send + Sync>` shared via the
    /// `PROVIDER` static — `start_default` returns the stream as a
    /// separate handle the caller stores on the main thread.
    pub struct CpalAudioProvider {
        bands: Arc<RwLock<[f32; NUM_BANDS]>>,
        /// 010-T0.4: a **second** lock, not extra fields on the band one.
        /// The band table is read every frame by the modulator dispatch,
        /// the performbar meter and the bands strip — three readers that
        /// want 32 bytes and nothing else. Widening that lock to ~90 bytes
        /// would make every one of them pay for features they never read,
        /// and the two are written back-to-back by the same worker thread,
        /// so there is no consistency to lose. `features.smoothed` carries
        /// the post-smoothing table for the consumer that wants both.
        features: Arc<RwLock<AudioFeatures>>,
    }

    impl AudioProvider for CpalAudioProvider {
        fn band(&self, idx: u8) -> f32 {
            let i = (idx as usize).min(NUM_BANDS - 1);
            self.bands.read().map(|b| b[i]).unwrap_or(0.0)
        }

        /// Override: acquire the read-lock once, copy all 8 bands in a
        /// single 32-byte `*out = *guard` assignment.
        /// V31.9.1: this is the "no lock contention" path for UI reads.
        fn bands(&self, out: &mut [f32; NUM_BANDS]) {
            if let Ok(guard) = self.bands.read() {
                *out = *guard;
            }
            // If poisoned, `out` keeps its caller-provided default ([0.0; 8]).
        }

        /// Override: one read-lock take for the whole `Copy` snapshot.
        fn features(&self, out: &mut AudioFeatures) {
            if let Ok(guard) = self.features.read() {
                *out = *guard;
            }
            // If poisoned, `out` keeps the caller's default (silence).
        }
    }

    /// RAII guard for the live capture stream. Stored on the main thread
    /// in `RunningApp` so dropping it stops capture cleanly. Not `Send`,
    /// matching the underlying `cpal::Stream`.
    pub struct AudioCaptureGuard {
        // Field unused by name; presence in the struct ties the stream's
        // lifetime to the guard's.
        #[allow(dead_code)]
        stream: cpal::Stream,
    }

    /// Open the platform default input device, start capture, return both a
    /// provider (Send+Sync, sharable via `Arc`) and a non-Send stream guard
    /// the caller must keep alive on its own thread.
    ///
    /// Errors propagate via `anyhow` so app startup can warn-and-continue
    /// without audio support if no device is available.
    pub fn start_default() -> anyhow::Result<(CpalAudioProvider, AudioCaptureGuard)> {
        let host = cpal::default_host();
        let device = host
            .default_input_device()
            .ok_or_else(|| anyhow::anyhow!("no default input device"))?;
        let supported = device.default_input_config()?;
        let bands: Arc<RwLock<[f32; NUM_BANDS]>> = Arc::new(RwLock::new([0.0; NUM_BANDS]));
        let features: Arc<RwLock<AudioFeatures>> = Arc::new(RwLock::new(AudioFeatures::default()));
        // 010-T0.4: the detector's time base. The worker consumes fixed
        // 1024-sample windows, so the hop period is `fft_size / sample_rate`
        // (~23.2 ms at 44.1 kHz) — known here, not on the worker thread.
        let sample_rate = supported.sample_rate().0;

        // Bounded channel: cpal callback drops if worker can't keep up.
        // Audio-quality is best-effort here; the goal is scene-driving
        // not preservation.
        let (tx, rx) = crossbeam_channel::bounded::<Vec<f32>>(8);

        let bands_for_worker = bands.clone();
        let features_for_worker = features.clone();
        thread::Builder::new()
            .name("rmap-audio-fft".into())
            .spawn(move || run_worker(rx, bands_for_worker, features_for_worker, sample_rate))?;

        let stream = match supported.sample_format() {
            cpal::SampleFormat::F32 => {
                let cfg: cpal::StreamConfig = supported.config();
                device.build_input_stream(
                    &cfg,
                    move |data: &[f32], _: &_| {
                        // try_send: drop on overflow rather than block the audio
                        // callback. P0.3.2: count drops so the diagnostics
                        // surface can warn when audio capture is starving.
                        if tx.try_send(data.to_vec()).is_err() {
                            super::record_drop();
                        }
                    },
                    |err| tracing::warn!(?err, "cpal input stream error"),
                    None,
                )?
            }
            other => {
                anyhow::bail!("unsupported audio sample format: {other:?}")
            }
        };
        stream.play()?;
        Ok((
            CpalAudioProvider { bands, features },
            AudioCaptureGuard { stream },
        ))
    }

    /// 007-T0.6: non-blocking entry point. Spawns a dedicated
    /// `rmap-audio-init` thread that calls [`start_default`] and, on
    /// success, [`super::install`]s the provider — the calling thread
    /// (main/event-loop) returns immediately and reaches window creation
    /// without waiting on the macOS microphone TCC prompt, which can
    /// otherwise stall `start_default()` for as long as the operator takes
    /// to answer it.
    ///
    /// `AudioCaptureGuard` wraps a `cpal::Stream`, which is `!Send`
    /// (see the struct doc above), so it cannot be moved back to the
    /// caller or stored in any `Send`-bounded shared state. Instead the
    /// spawned thread keeps the guard alive on its own stack for the
    /// process lifetime, parking rather than exiting once capture starts;
    /// dropping the returned `JoinHandle` does not stop capture — it is
    /// returned only so the caller has an equivalent-shaped handle to
    /// hold onto (mirroring how `audio_capture` was held on `EditingState`
    /// before this change), not as a way to join or cancel the thread.
    ///
    /// On failure (no input device, permission denied, cpal stream
    /// error), logs one `warn!` and leaves one message in
    /// [`super::take_pending_notice`] for the UI to surface as a toast.
    pub fn spawn_start_default() -> std::io::Result<thread::JoinHandle<()>> {
        thread::Builder::new()
            .name("rmap-audio-init".into())
            .spawn(|| match start_default() {
                Ok((provider, guard)) => {
                    super::install(Arc::new(provider));
                    tracing::info!("audio capture started; Modulator::Audio bands live");
                    // Keep the !Send stream guard alive on this thread for
                    // the process lifetime. `thread::park` blocks without
                    // spinning; nothing ever unparks it, which is fine —
                    // the thread exits only when the process does.
                    let _guard = guard;
                    loop {
                        thread::park();
                    }
                }
                Err(err) => {
                    tracing::warn!(?err, "audio init failed; Modulator::Audio will read 0.0");
                    super::set_pending_notice(
                        "Audio input unavailable — audio-reactive parameters read 0",
                    );
                }
            })
    }

    /// FFT worker: drains the channel, accumulates samples up to a 1024
    /// window, runs `rustfft`, computes log-spaced band magnitudes,
    /// one-pole-smooths into the shared bands table.
    ///
    /// 010-T0.4: also runs the [`OnsetDetector`] on the **raw** bands of
    /// every window, *before* the `0.7/0.3` smoothing, and publishes the
    /// result (with `smoothed` set to the post-smoothing table) into the
    /// features lock. The smoothing pass itself is untouched, so
    /// `current_bands_snapshot` behaves exactly as before.
    fn run_worker(
        rx: crossbeam_channel::Receiver<Vec<f32>>,
        bands: Arc<RwLock<[f32; NUM_BANDS]>>,
        features: Arc<RwLock<AudioFeatures>>,
        sample_rate: u32,
    ) {
        let fft_size = 1024usize;
        let mut planner = FftPlanner::<f32>::new();
        let fft = planner.plan_fft_forward(fft_size);
        let mut acc: Vec<f32> = Vec::with_capacity(fft_size * 2);
        let mut buf = vec![Complex::<f32> { re: 0.0, im: 0.0 }; fft_size];
        // Bands sub-divide the half-spectrum [0, fft_size/2). Edges chosen
        // log-ish; half-octave below 4 kHz, octave above. Adjust per taste.
        let half = fft_size / 2;
        let edges: [usize; NUM_BANDS + 1] = [0, 4, 8, 16, 32, 64, 128, 256, half];

        // 010-T0.4. Hop period: the worker consumes exactly `fft_size`
        // samples per iteration (no overlap), so one window == one hop.
        let dt_secs = fft_size as f32 / (sample_rate.max(1) as f32);
        // Sub-bass bins for the kick detector. Band 0 is `edges[0]..edges[1]`
        // = bins 0..4, and **bin 0 is DC** — a capture-chain offset would
        // otherwise sit permanently under the Schmitt trigger. Bins 1..=4 at
        // 44.1 kHz / 1024 are ~43-215 Hz: the kick, not a bassline.
        let bass_bins = 1usize..(5usize.min(half.max(1)));
        let mut detector = OnsetDetector::new();

        // Hann window, precomputed (no allocation in the hot loop).
        let mut hann = vec![0f32; fft_size];
        for (i, w) in hann.iter_mut().enumerate() {
            let phase = 2.0 * std::f32::consts::PI * i as f32 / (fft_size - 1) as f32;
            *w = 0.5 - 0.5 * phase.cos();
        }

        while let Ok(samples) = rx.recv() {
            acc.extend(samples);
            while acc.len() >= fft_size {
                for (i, x) in acc.iter().take(fft_size).enumerate() {
                    buf[i] = Complex {
                        re: x * hann[i],
                        im: 0.0,
                    };
                }
                fft.process(&mut buf);
                let mut new_bands = [0f32; NUM_BANDS];
                for b in 0..NUM_BANDS {
                    let lo = edges[b].min(half);
                    let hi = edges[b + 1].min(half);
                    if hi <= lo {
                        continue;
                    }
                    let mut sum = 0.0;
                    for c in &buf[lo..hi] {
                        let m = (c.re * c.re + c.im * c.im).sqrt();
                        sum += m;
                    }
                    let avg = sum / (hi - lo) as f32;
                    // Normalize: divide by sqrt(fft_size). Squash to [0, 1] —
                    // event-PA peaks are usually < 1 after this scaling;
                    // clamp covers the rest.
                    new_bands[b] = (avg / (fft_size as f32).sqrt()).clamp(0.0, 1.0);
                }
                // 010-T0.4: same magnitude + normalisation + clamp as the
                // bands above, over the DC-skipping sub-bass slice.
                let bass = if bass_bins.is_empty() {
                    0.0
                } else {
                    let mut sum = 0.0;
                    for c in &buf[bass_bins.clone()] {
                        sum += (c.re * c.re + c.im * c.im).sqrt();
                    }
                    let avg = sum / bass_bins.len() as f32;
                    (avg / (fft_size as f32).sqrt()).clamp(0.0, 1.0)
                };
                // Flux is a difference of *raw* spectra: run the detector
                // before the smoothing pass touches anything.
                let mut feat = detector.push(&new_bands, bass, dt_secs);

                if let Ok(mut g) = bands.write() {
                    // One-pole low-pass per band; constant chosen for
                    // ~80 ms response at 44.1 kHz audio.
                    for b in 0..NUM_BANDS {
                        g[b] = g[b] * 0.7 + new_bands[b] * 0.3;
                    }
                    feat.smoothed = *g;
                }
                if let Ok(mut f) = features.write() {
                    *f = feat;
                }
                acc.drain(0..fft_size);
            }
        }
    }

    #[cfg(test)]
    mod tests {
        use super::*;

        /// V31.9.1: bulk `bands` and per-band `band(i)` agree for
        /// `CpalAudioProvider` when the backing RwLock holds known values.
        /// Constructs the provider without a live cpal stream; tests the
        /// trait implementation directly.
        #[test]
        fn bulk_bands_matches_per_band_reads() {
            let known: [f32; NUM_BANDS] = [0.1, 0.2, 0.3, 0.4, 0.5, 0.6, 0.7, 0.8];
            let provider = CpalAudioProvider {
                bands: Arc::new(RwLock::new(known)),
                features: Arc::new(RwLock::new(AudioFeatures::default())),
            };

            // Per-band reads.
            let per_band: [f32; NUM_BANDS] = std::array::from_fn(|i| provider.band(i as u8));

            // Bulk read.
            let mut bulk = [0.0f32; NUM_BANDS];
            provider.bands(&mut bulk);

            assert_eq!(bulk, per_band, "bulk and per-band reads must agree");
            assert_eq!(bulk, known, "values must match what was written");
        }
    }
}

#[cfg(feature = "audio")]
pub use cpal_impl::spawn_start_default;
// `start_default` and `AudioCaptureGuard` are no longer named outside this
// module (007-T0.6): the only caller is `spawn_start_default`, which starts
// capture on a background thread and never hands the `!Send` guard back.
// `CpalAudioProvider` is constructed inside `start_default` and erased into
// the `Arc<dyn AudioProvider>` registered with `install`; no external caller
// names the type, so there is no re-export.

#[cfg(test)]
mod tests {
    use super::*;

    // ---------------------------------------------------------------------------
    // V31.9.1 tests
    // ---------------------------------------------------------------------------

    /// `current_bands_snapshot` returns zeros when no provider is installed.
    ///
    /// Safe to run unconditionally: `audio::install` is only called at app
    /// startup (`src/app.rs`) and never in any test, so `PROVIDER` is
    /// guaranteed to be unset in the test process.
    #[test]
    fn snapshot_zeros_when_no_provider() {
        // PROVIDER is a OnceLock that has not been set in any test.
        let snap = current_bands_snapshot();
        assert_eq!(
            snap, [0.0f32; NUM_BANDS],
            "snapshot must be all zeros when no provider is installed"
        );
    }

    /// `is_audio_active` returns `false` when no provider is installed.
    #[test]
    fn is_audio_active_false_when_no_provider() {
        assert!(
            !is_audio_active(),
            "is_audio_active must be false when no provider is installed"
        );
    }

    /// Stub provider that returns canned values. Tests the `AudioProvider`
    /// trait — both the single-band and bulk paths — without touching the
    /// process-global `PROVIDER`.
    struct StubProvider([f32; NUM_BANDS]);

    impl AudioProvider for StubProvider {
        fn band(&self, idx: u8) -> f32 {
            let i = (idx as usize).min(NUM_BANDS - 1);
            self.0[i]
        }
        // Uses the default `bands` impl (per-band loop) — exercises that path.
    }

    /// Calling `bands` on a stub provider via the default impl returns the
    /// same values as per-band `band(i)` calls.
    #[test]
    fn snapshot_returns_provider_values() {
        let canned: [f32; NUM_BANDS] = [0.1, 0.2, 0.3, 0.4, 0.5, 0.6, 0.7, 0.8];
        let provider = StubProvider(canned);

        // Test the trait directly — no global indirection.
        let mut out = [0.0f32; NUM_BANDS];
        provider.bands(&mut out);
        assert_eq!(
            out, canned,
            "bulk bands via default impl must match canned values"
        );

        // Also verify per-band path.
        for (i, &expected) in canned.iter().enumerate() {
            assert_eq!(
                provider.band(i as u8),
                expected,
                "band({i}) must match canned[{i}]"
            );
        }
    }

    /// 010-T0.4: `current_features_snapshot` is all-default (silence, no
    /// events) when no provider is installed — same reasoning as
    /// `snapshot_zeros_when_no_provider`.
    #[test]
    fn features_snapshot_default_when_no_provider() {
        assert_eq!(current_features_snapshot(), AudioFeatures::default());
    }

    /// 010-T0.4: the trait's default `features` impl fills `smoothed` and
    /// `raw` from `bands()` and leaves the derived features at `Default`,
    /// so a stub provider keeps working without knowing about onsets.
    #[test]
    fn default_features_impl_fills_bands_only() {
        let canned: [f32; NUM_BANDS] = [0.1, 0.2, 0.3, 0.4, 0.5, 0.6, 0.7, 0.8];
        let mut out = AudioFeatures::default();
        StubProvider(canned).features(&mut out);

        assert_eq!(out.smoothed, canned);
        assert_eq!(out.raw, canned);
        assert_eq!(out.flux, 0.0);
        assert_eq!(out.flux_norm, 0.0);
        assert_eq!(out.onset_seq, 0);
        assert_eq!(out.kick_seq, 0);
        assert!(!out.kick);
    }

    /// 007-T0.6: `take_pending_notice` starts empty, returns a queued
    /// message exactly once, then clears back to empty.
    ///
    /// Single test covering all three states rather than three separate
    /// tests: `PENDING_NOTICE` is a process-wide static, and this file's
    /// only writer to it is `set_pending_notice`; keeping every step in
    /// one test avoids any risk of interleaving with a `cargo test`
    /// (thread-parallel, single-process) run, independent of whether the
    /// project's normal runner (`cargo nextest`, process-per-test) would
    /// have needed it.
    #[test]
    fn pending_notice_drains_once() {
        assert_eq!(
            take_pending_notice(),
            None,
            "no notice queued yet at start of this test"
        );

        set_pending_notice("audio input unavailable");
        assert_eq!(
            take_pending_notice().as_deref(),
            Some("audio input unavailable"),
            "queued notice must be returned"
        );
        assert_eq!(
            take_pending_notice(),
            None,
            "notice must be cleared after being taken (drain semantics)"
        );
    }
}
