//! 009 Phase 5 (show reliability) — pace the frame loop when nothing was
//! presented.
//!
//! `Editing` / `GoLive` run the winit loop on `ControlFlow::Poll` and
//! request a redraw every tick; the only thing that normally throttles it
//! is the swapchain: `get_current_texture` blocks until the next vsync
//! drawable. When every output surface is **occluded** (display asleep,
//! window on another Space, minimised) wgpu returns `Occluded` immediately,
//! and while **Freeze** is on nothing is acquired at all — so the loop
//! spins as fast as the CPU allows (measured ~200 Hz during the 009
//! stage-2 smoke), submitting passes 1–4 plus the canvas-tap readback
//! every iteration. The GPU falls behind, the tap's 3-slot readback ring
//! fills ("ring full" warnings, up to 189 consecutive skipped frames) and
//! the LED colours freeze on a stale tap.
//!
//! The fix is here, not in the tap: when the previous frame presented on
//! no output, the next redraw waits until [`IDLE_FRAME_INTERVAL`] after it
//! (`ControlFlow::WaitUntil`). Passes 1–4, `tick_rig` and the Art-Net send
//! keep running at that rate, so the LEDs keep flowing while the projector
//! is dark; the first successful acquire drops back to vsync pacing on the
//! very next frame. A frame that presented is never delayed.

use std::time::{Duration, Instant};

/// Frame interval while no output presents (≈ 60 Hz — the rate the LEDs
/// and the canvas tap are designed for).
pub const IDLE_FRAME_INTERVAL: Duration = Duration::from_micros(16_667);

#[derive(Debug, Default)]
pub struct FramePacer {
    /// When the next idle-paced frame is due. Advanced from the previous
    /// due time (fixed rate), not from the late wake-up, so timer slack does
    /// not drag the LED rate below 60 Hz; reset to `now + interval` when a
    /// frame falls more than one interval behind.
    due: Option<Instant>,
    /// The last frame presented on no output (occluded / frozen).
    unthrottled: bool,
}

impl FramePacer {
    pub fn new() -> Self {
        Self::default()
    }

    /// Record a rendered frame at `now`; `presented_any` = some output
    /// surface was acquired (and so will present) this frame. Returns
    /// `Some(entered)` when the pacing mode changed — `true` on entering
    /// the idle-paced mode — so the caller can log the transition once.
    pub fn frame_rendered(&mut self, now: Instant, presented_any: bool) -> Option<bool> {
        let was = self.unthrottled;
        self.due = match self.due {
            Some(d) if was && now < d + IDLE_FRAME_INTERVAL => Some(d + IDLE_FRAME_INTERVAL),
            _ => Some(now + IDLE_FRAME_INTERVAL),
        };
        self.unthrottled = !presented_any;
        (was != self.unthrottled).then_some(self.unthrottled)
    }

    /// `None` → request redraws now (vsync or the idle interval already
    /// elapsed); `Some(t)` → wait until `t` before the next redraw.
    pub fn next_redraw(&self, now: Instant) -> Option<Instant> {
        if !self.unthrottled {
            return None;
        }
        let due = self.due?;
        (due > now).then_some(due)
    }

    #[cfg(test)]
    pub fn is_idle_paced(&self) -> bool {
        self.unthrottled
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_presented_frame_is_never_delayed() {
        let mut p = FramePacer::new();
        let t0 = Instant::now();
        assert_eq!(p.next_redraw(t0), None, "before the first frame");
        assert_eq!(p.frame_rendered(t0, true), None, "no mode change");
        assert_eq!(p.next_redraw(t0), None);
        assert_eq!(p.next_redraw(t0 + Duration::from_micros(10)), None);
        assert!(!p.is_idle_paced());
    }

    #[test]
    fn nothing_presented_paces_to_the_idle_interval() {
        let mut p = FramePacer::new();
        let t0 = Instant::now();
        assert_eq!(
            p.frame_rendered(t0, false),
            Some(true),
            "entered idle pacing"
        );
        assert!(p.is_idle_paced());
        let due = t0 + IDLE_FRAME_INTERVAL;
        assert_eq!(p.next_redraw(t0), Some(due));
        assert_eq!(p.next_redraw(t0 + Duration::from_millis(5)), Some(due));
        assert_eq!(p.next_redraw(due), None, "due now → redraw");
        assert_eq!(p.next_redraw(due + Duration::from_millis(3)), None);
    }

    /// macOS wakes a `WaitUntil` a few ms late; the schedule advances from
    /// the due time, so late wake-ups still average 60 frames/s.
    #[test]
    fn late_wakeups_keep_the_average_rate() {
        let mut p = FramePacer::new();
        let start = Instant::now();
        p.frame_rendered(start, false);
        let mut frames = 1u32;
        loop {
            let due = p.due.expect("scheduled");
            if due > start + Duration::from_secs(1) {
                break;
            }
            // Wake 4 ms late every time.
            p.frame_rendered(due + Duration::from_millis(4), false);
            frames += 1;
        }
        assert!((59..=61).contains(&frames), "{frames} frames in 1 s");
    }

    /// The occluded smoke run: a loop that would spin at ~200 Hz renders at
    /// most ~60 frames per second of simulated time, and resumes vsync
    /// pacing the frame a surface presents again.
    #[test]
    fn simulated_occluded_loop_is_capped_and_recovers() {
        let mut p = FramePacer::new();
        let start = Instant::now();
        let mut now = start;
        let mut frames = 0u32;
        // 1 s of 5 ms loop ticks (200 Hz), every surface occluded.
        while now < start + Duration::from_secs(1) {
            if p.next_redraw(now).is_none() {
                p.frame_rendered(now, false);
                frames += 1;
            }
            now += Duration::from_millis(5);
        }
        assert!((50..=61).contains(&frames), "{frames} frames in 1 s");
        // The display wakes: the next frame acquires, pacing lifts.
        let wake = now + IDLE_FRAME_INTERVAL;
        assert_eq!(p.next_redraw(wake), None);
        assert_eq!(
            p.frame_rendered(wake, true),
            Some(false),
            "left idle pacing"
        );
        assert_eq!(p.next_redraw(wake + Duration::from_millis(1)), None);
    }
}
