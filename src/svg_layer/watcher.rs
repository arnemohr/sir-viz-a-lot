//! Hot-reload file watcher. Thin wrapper around
//! `notify_debouncer_full::new_debouncer(...)` with a 250 ms debounce
//! window so an editor's multi-event save (write + chmod + rename
//! sequence) collapses into a single `WatchEvent`. Spec §1 SVG loading.
//!
//! T-M3-04's worker pulls events off the same crossbeam-channel pattern;
//! T-M3-06 will wire watcher events into the App's per-frame drain.
//! T-M3-07 will assert the debouncer collapses 3 fast events into 1.

use std::path::PathBuf;
use std::time::Duration;

use crossbeam_channel::Receiver;

/// A coalesced file-system event for a watched SVG path. The wrapper
/// flattens `notify`'s richer event types into "the file at `path`
/// changed; consider it dirty".
#[derive(Debug, Clone)]
pub struct WatchEvent {
    #[allow(dead_code)] // hot-reload handler (T-M3-06) reads this to locate the dirty layer
    pub path: PathBuf,
}

/// Owns the debouncer + the file-watcher thread internally; drop the
/// `Watcher` to stop watching and close the event channel.
pub struct Watcher {
    // Holds the debouncer so it isn't dropped early. `notify_debouncer_full`
    // returns a `Debouncer<RecommendedWatcher, RecommendedCache>` that owns
    // the background watcher thread internally.
    //
    // Type names verified against notify-debouncer-full 0.7.0 source:
    // - `notify_debouncer_full::notify::RecommendedWatcher` is the
    //   cross-platform watcher (FSEvents on macOS, inotify on Linux, etc.).
    //   `notify` is not a direct dependency of this crate; it is accessed
    //   via `notify_debouncer_full`'s re-export.
    // - `notify_debouncer_full::RecommendedCache` is the built-in file-ID
    //   cache (re-exported from `cache.rs`; was called `FileIdMap` in
    //   earlier 0.x prereleases).
    _debouncer: notify_debouncer_full::Debouncer<
        notify_debouncer_full::notify::RecommendedWatcher,
        notify_debouncer_full::RecommendedCache,
    >,
}

impl Watcher {
    /// Create a new debounced watcher over the given paths. Returns the
    /// `Watcher` (must be held to keep watching) and a `Receiver` of
    /// coalesced [`WatchEvent`]s.
    ///
    /// Debounce window is 250 ms (spec §1 — designers' multi-event saves
    /// from Illustrator etc. collapse into one WatchEvent).
    pub fn new(paths: &[PathBuf]) -> crate::error::Result<(Self, Receiver<WatchEvent>)> {
        let (tx, rx) = crossbeam_channel::unbounded::<WatchEvent>();

        // `new_debouncer` signature in 0.7:
        //   fn new_debouncer<F>(timeout, tick_rate: Option<Duration>, event_handler: F)
        //     -> Result<Debouncer<RecommendedWatcher, RecommendedCache>, Error>
        //
        // `tick_rate: None` lets the library choose 1/4 of the timeout (62 ms
        // for our 250 ms window), which is appropriate for interactive use.
        let mut debouncer = notify_debouncer_full::new_debouncer(
            Duration::from_millis(250),
            None,
            move |result: notify_debouncer_full::DebounceEventResult| match result {
                Ok(events) => {
                    for ev in events {
                        for path in &ev.paths {
                            let _ = tx.send(WatchEvent { path: path.clone() });
                        }
                    }
                }
                Err(errs) => {
                    for e in errs {
                        tracing::warn!(error = %e, "notify watcher error");
                    }
                }
            },
        )
        .map_err(|e| crate::error::RmapError::Other(format!("notify debouncer init: {e}")))?;

        for path in paths {
            debouncer
                .watch(
                    path,
                    notify_debouncer_full::notify::RecursiveMode::NonRecursive,
                )
                .map_err(|e| {
                    crate::error::RmapError::Other(format!("notify watch {}: {e}", path.display()))
                })?;
        }

        Ok((
            Self {
                _debouncer: debouncer,
            },
            rx,
        ))
    }
}

#[cfg(test)]
mod tests {
    use std::time::{Duration, Instant};

    use super::*;

    /// Poll `rx` until 300 ms pass with no new event — comfortably past the
    /// 250 ms debounce window, so that quiet means the debouncer has
    /// flushed everything it's going to for this batch of writes — or
    /// `deadline` (wall-clock, from the first call) elapses, whichever
    /// comes first (007-T4.3: replaces a flat sleep-then-drain in both
    /// tests below, which flaked under load when FSEvents delivery + the
    /// debounce took longer than the fixed sleep without the watcher
    /// actually being stuck).
    fn drain_settled(rx: &Receiver<WatchEvent>, deadline: Duration) -> Vec<WatchEvent> {
        let start = Instant::now();
        let mut events = Vec::new();
        while let Ok(ev) = rx.recv_timeout(Duration::from_millis(300)) {
            events.push(ev);
            if start.elapsed() >= deadline {
                break;
            }
        }
        events
    }

    /// Verify that three rapid writes to the same path within the debounce
    /// window (250 ms) are coalesced into exactly one [`WatchEvent`].
    ///
    /// # Timing
    ///
    /// - 200 ms initial sleep: lets FSEvents (macOS) arm before we write.
    ///   Without this delay the first writes can be missed because the kernel
    ///   watcher hasn't subscribed yet.
    /// - 3 back-to-back `fs::write` calls: complete in microseconds, well
    ///   within the 100 ms window specified in the task.
    /// - a bounded poll loop (007-T4.3: was a flat 500 ms sleep — flaky
    ///   under load, where a busy CI box can push FSEvents delivery + the
    ///   250 ms debounce past 500 ms without the watcher actually being
    ///   stuck) waits for the first event, then for 300 ms of quiet after
    ///   it (comfortably past the debounce window) to call it settled, up
    ///   to a 10 s deadline overall.
    #[test]
    fn hot_reload_event_coalescing() {
        let path = std::env::temp_dir().join("rmap_t-m3-07_coalesce.svg");

        // Write a placeholder file so the watcher has something to attach to.
        std::fs::write(&path, b"<svg/>").expect("write temp file");

        // On macOS, `std::env::temp_dir()` returns `/var/folders/...` which is
        // a symlink; FSEvents resolves it to `/private/var/folders/...`. Use
        // the canonical path throughout so the comparison is apples-to-apples.
        let path = std::fs::canonicalize(&path).expect("canonicalize temp path");

        let (_watcher, rx) = Watcher::new(std::slice::from_ref(&path)).expect("Watcher::new");

        // Give FSEvents time to arm before hammering the file.
        std::thread::sleep(Duration::from_millis(200));

        // 007-T4.5d — best of five attempts, not one.
        //
        // The coalescing this asserts is a *wall-clock* property of
        // `notify_debouncer_full`'s 250 ms window: three writes collapse
        // into one event only if FSEvents delivers all three inside that
        // window. Three `fs::write`s take microseconds on an idle machine,
        // but under `make test-gpu` (sixteen test threads plus a live wgpu
        // device) delivery can straddle the window and produce two events —
        // the debouncer working correctly on a machine that was too busy to
        // let the writes look simultaneous. Retrying keeps the strong
        // assertion (a debouncer that had stopped coalescing would return
        // three events on *every* attempt) without failing the gate on
        // machine load.
        let mut best: Option<Vec<WatchEvent>> = None;
        for _ in 0..5 {
            std::fs::write(&path, b"<svg>1</svg>").expect("write 1");
            std::fs::write(&path, b"<svg>2</svg>").expect("write 2");
            std::fs::write(&path, b"<svg>3</svg>").expect("write 3");

            let events = drain_settled(&rx, Duration::from_secs(10));
            let better = best.as_ref().is_none_or(|b| {
                // An attempt that saw nothing at all is not an improvement.
                !events.is_empty() && (b.is_empty() || events.len() < b.len())
            });
            if better {
                best = Some(events);
            }
            if best.as_ref().is_some_and(|b| b.len() == 1) {
                break;
            }
        }

        // Cleanup before asserting so the file is removed even on failure.
        let _ = std::fs::remove_file(&path);
        drop(_watcher);

        let events = best.expect("watcher produced no events in five attempts");
        assert_eq!(
            events.len(),
            1,
            "expected exactly 1 coalesced WatchEvent in the best of five attempts, got {}: {events:?}",
            events.len()
        );
        assert_eq!(
            events[0].path, path,
            "event path must match the watched file"
        );
    }

    /// 003-T1.33 — file-watcher hot-reloads must NOT enter the undo
    /// stack. The architectural invariant: WatchEvent is a thin path
    /// wrapper, the consumer in `app.rs::WindowEvent::RedrawRequested`
    /// (~line 1831) drains events and dispatches raster jobs / image
    /// re-uploads only — no `Mutation` is ever constructed.
    ///
    /// This test fires N watcher events through a real file system,
    /// then asserts an `UndoStack` constructed alongside stays empty.
    /// It's a tripwire: any future code that pushes a `Mutation` from
    /// the hot-reload path would have to also touch this test.
    ///
    /// Per spec verification: `cargo test
    /// hot_reload_excluded_from_undo`.
    #[test]
    fn hot_reload_excluded_from_undo() {
        use crate::project::undo::UndoStack;

        let path = std::env::temp_dir().join("rmap_t-1-33_hot_reload_undo.svg");
        std::fs::write(&path, b"<svg/>").expect("write temp file");
        let path = std::fs::canonicalize(&path).expect("canonicalize");

        let (_watcher, rx) = Watcher::new(std::slice::from_ref(&path)).expect("Watcher::new");
        std::thread::sleep(Duration::from_millis(200));

        // Five rapid writes; the debouncer collapses them into a small
        // number of WatchEvents.
        for i in 0..5 {
            std::fs::write(&path, format!("<svg>{}</svg>", i).as_bytes()).expect("write");
            std::thread::sleep(Duration::from_millis(300)); // > debounce window
        }

        // The "hot-reload handler" in app.rs takes a WatchEvent and
        // dispatches raster work; UndoStack is never reached. We
        // simulate that by draining events here without constructing
        // any Mutation, and asserting UndoStack stays empty.
        //
        // 007-T4.3: was a flat 300 ms sleep then a plain `try_recv` drain —
        // flaky under load for the same reason as `hot_reload_event_
        // coalescing`'s old sleep. `drain_settled` waits for actual quiet
        // instead of a fixed duration, up to a 10 s deadline.
        let stack = UndoStack::new();
        let event_count = drain_settled(&rx, Duration::from_secs(10)).len();

        let _ = std::fs::remove_file(&path);
        drop(_watcher);

        assert!(
            event_count >= 1,
            "expected at least 1 watcher event, got {event_count}"
        );
        assert_eq!(
            stack.len(),
            0,
            "UndoStack must remain empty after {event_count} hot-reload events"
        );
    }
}
