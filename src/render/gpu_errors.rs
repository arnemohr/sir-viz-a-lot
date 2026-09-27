//! 009-T3.0 (spec F4) — the device's uncaptured-error handler.
//!
//! wgpu reports a validation error that no error scope catches through
//! `Device::on_uncaptured_error`; with no handler installed its default
//! **panics**, and `release-show` is `panic=abort`, so one bad shader or
//! mismatched bind group would take the projector down. Every device rmap
//! creates (the app's [`GpuContext`](super::GpuContext) and the headless
//! test harnesses) gets [`install`] instead: the error is logged, counted,
//! and queued for the app to show as a toast; the frame carries on.
//!
//! The handler runs on whichever thread wgpu reports from, so the queue is
//! a process-wide `Mutex` ([`drain`] is called by the render thread once per
//! frame). Error scopes still take precedence: an error raised inside a
//! `push_error_scope` never reaches this handler (that is how user patterns
//! are built, T3.3).

use std::collections::VecDeque;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};

/// Queued messages are capped so a per-frame error cannot grow memory
/// without bound; the count keeps going.
const MAX_QUEUED: usize = 16;

static QUEUE: Mutex<VecDeque<String>> = Mutex::new(VecDeque::new());
static COUNT: AtomicU64 = AtomicU64::new(0);

/// Install the log + toast handler on `device`. Idempotent in effect (a
/// second call replaces the first handler with an identical one).
pub fn install(device: &wgpu::Device) {
    device.on_uncaptured_error(Arc::new(handle));
}

fn handle(err: wgpu::Error) {
    let n = COUNT.fetch_add(1, Ordering::Relaxed) + 1;
    let msg = first_line(&err.to_string());
    tracing::error!(count = n, error = %err, "uncaptured wgpu error (frame continues)");
    let mut q = QUEUE.lock().unwrap_or_else(|p| p.into_inner());
    // A per-frame error would repeat every frame: queue each distinct
    // message once until it is drained.
    if q.iter().any(|m| m == &msg) {
        return;
    }
    if q.len() >= MAX_QUEUED {
        q.pop_front();
    }
    q.push_back(msg);
}

/// First non-empty line of a (usually multi-line) wgpu error.
fn first_line(s: &str) -> String {
    s.lines()
        .map(str::trim)
        .find(|l| !l.is_empty())
        .unwrap_or("GPU error")
        .chars()
        .take(240)
        .collect()
}

/// Take every queued message (oldest first). The app turns each into one
/// error toast.
pub fn drain() -> Vec<String> {
    let mut q = QUEUE.lock().unwrap_or_else(|p| p.into_inner());
    q.drain(..).collect()
}

/// Uncaptured errors seen by this process since start.
#[allow(dead_code)] // tests and library consumers; the app only drains
pub fn count() -> u64 {
    COUNT.load(Ordering::Relaxed)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn first_line_trims_and_caps() {
        assert_eq!(
            first_line("\n  Validation Error\n\nCaused by: x"),
            "Validation Error"
        );
        assert_eq!(first_line(""), "GPU error");
        assert_eq!(first_line(&"x".repeat(500)).len(), 240);
    }
}
