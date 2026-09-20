//! 008-T1.3/T1.4 — the GPU half of the canvas-sample seam (spec 008 "GPU
//! half"): a box-filtered, master-tone-mapped downsample of the shared
//! post-warp, pre-gamma canvas (`warp_rt`) to the fixed 192×108 LED-tap
//! thumbnail, read back to the CPU for [`crate::rig::tap::CanvasTap`].
//!
//! ## Why 192×108
//!
//! Matches [`crate::rig::tap::CanvasTap::WIDTH`]/`HEIGHT` — small enough that
//! `BYTES_PER_ROW` (768) is already a multiple of
//! `wgpu::COPY_BYTES_PER_ROW_ALIGNMENT` (256), so the mapped readback buffer
//! needs no row-padding repack, and dense enough (~1.9 texels per LED on a
//! full-width 100-px strip) that per-fixture sampling in `src/rig/tap.rs`
//! looks smooth. Also reusable later for the cue thumbnail and the Perform
//! output feed (spec 008 follow-ups).
//!
//! ## Producer contract
//!
//! This module *produces* [`crate::rig::tap::CanvasTap`] snapshots; it never
//! consumes them. `record()` (T1.4) writes a box-filtered, tone-mapped frame
//! into a free ring slot's texture and kicks off an async GPU→CPU copy;
//! `collect()` (T1.4) polls (`PollType::Poll`, never `Wait` — this runs on
//! the render thread every frame and must never block) and hands back the
//! newest fully-mapped slot's bytes. Consumers (`RigRuntime::tick`) never
//! cache a stale tap: `None` only before the first rendered frame,
//! afterwards always the latest.
//!
//! ## Ring state machine
//!
//! Three slots (`SLOTS`), each independently tracked by a small state
//! machine so a slot pending an async GPU map is never reused underneath
//! itself, and so a completed-but-stale map (superseded by a newer frame)
//! is reclaimed without ever being read:
//!
//! ```text
//!        acquire()                  (GPU map callback,
//!            |                       outside this module,
//!            v                       writes into the shared
//!   Free ---------> InFlight ------> Arc<AtomicU8>) ------> Mapped
//!    ^                                                        |   \
//!    |                                                        |    \ settle():
//!    |                                                        |     \ newest Mapped
//!    | release()  <-----------------------------------------(consume)  is handed to
//!    |                                                              the caller and
//!    |                                                              stays Mapped
//!    |                                                              until release()
//!    |                                                        |
//!    +------------------------- settle(): older Mapped / Failed
//!                                 slots go straight back to Free
//! ```
//!
//! [`RingState`] is pure bookkeeping — it owns no wgpu resources. The GPU
//! callback (T1.4's `map_buffer_on_submit`) is handed the `Arc<AtomicU8>`
//! returned by [`RingState::acquire`] and writes `Mapped`/`Failed` into it
//! directly; [`RingState::settle`] only ever *reads* those two states and
//! reconciles them against `Free`/`InFlight`.
//!
//! **Never `Wait` on the render thread; never unmap a non-`Mapped` slot.**
//! Both invariants are enforced by construction here: `settle()`'s
//! `unmap_and_free` list is built only from slots observed to be `Mapped`,
//! and the polling caller (T1.4) uses `PollType::Poll`.

// 008-T1.3 ships the pure bookkeeping (`RingState`, `ToneParams`, the sizing
// helpers) ahead of the GPU-owning `CanvasTapPass` that consumes it; T1.4
// adds that pass in this same file and wires it into `render_m5_pipeline`,
// at which point every item below is reachable from `main`.
#![allow(dead_code)]

use std::sync::Arc;
use std::sync::atomic::{AtomicU8, Ordering};

use crate::project::schema::Project;

/// Tap thumbnail width — mirrors [`crate::rig::tap::CanvasTap::WIDTH`].
pub const TAP_WIDTH: u32 = crate::rig::tap::CanvasTap::WIDTH;
/// Tap thumbnail height — mirrors [`crate::rig::tap::CanvasTap::HEIGHT`].
pub const TAP_HEIGHT: u32 = crate::rig::tap::CanvasTap::HEIGHT;

/// Bytes per row of the tight RGBA8 readback buffer. `192 * 4 = 768`, which
/// is exactly `3 * wgpu::COPY_BYTES_PER_ROW_ALIGNMENT` (256) — already
/// 256-byte aligned, so the mapped buffer can be memcpy'd straight into
/// [`crate::rig::tap::CanvasTap::rgba`] with no per-row repack.
pub const BYTES_PER_ROW: u32 = TAP_WIDTH * 4;

const _: () = assert!(BYTES_PER_ROW as usize == 3 * wgpu::COPY_BYTES_PER_ROW_ALIGNMENT as usize);

/// Total bytes of one tap slot's tight RGBA8 buffer.
pub const TAP_BYTES: usize = (BYTES_PER_ROW * TAP_HEIGHT) as usize;

/// Ring depth. Three slots give the async GPU map one full frame of slack
/// (record → map pending → next record) without ever blocking the render
/// thread on a `Wait`.
pub const SLOTS: usize = 3;

// ---------------------------------------------------------------------------
// Tone params
// ---------------------------------------------------------------------------

/// Master gamma/brightness/contrast, resolved once per frame from the
/// project (no `OutputTarget` per-projector trims — spec 008 is explicit
/// that the tap samples "the shared canvas with master tone... not
/// per-projector RGB matrix / edge blend").
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct ToneParams {
    pub gamma: f32,
    pub brightness: f32,
    pub contrast: f32,
}

impl ToneParams {
    /// No-op tone: `pow(c, 1/1) * 1 + 0 == c`.
    pub const IDENTITY: Self = Self {
        gamma: 1.0,
        brightness: 0.0,
        contrast: 1.0,
    };

    /// Project-level master cascade only: `*_override.unwrap_or(base)`.
    /// Deliberately does **not** consult `project.output_targets[..]`'s own
    /// `gamma_override`/etc — those are the per-projector gamma-pass trims
    /// (`GammaPipeline`), a separate cascade the tap must not see, per the
    /// spec's "master tone, not per-projector" ruling.
    pub fn master_of(project: &Project) -> Self {
        Self {
            gamma: project.gamma_override.unwrap_or(project.gamma),
            brightness: project.brightness_override.unwrap_or(project.brightness),
            contrast: project.contrast_override.unwrap_or(project.contrast),
        }
    }

    /// Packs the 32-byte `TapUniforms` layout used by `canvas_tap.wgsl`:
    /// `tone vec4(gamma, brightness, contrast, 0)` followed by
    /// `dims vec4(TAP_WIDTH, TAP_HEIGHT, taps, 0)`, little-endian f32.
    pub fn uniform_bytes(&self, taps: u32) -> [u8; 32] {
        let mut b = [0u8; 32];
        let tone = [self.gamma, self.brightness, self.contrast, 0.0f32];
        for (i, f) in tone.iter().enumerate() {
            b[i * 4..(i + 1) * 4].copy_from_slice(&f.to_le_bytes());
        }
        let dims = [TAP_WIDTH as f32, TAP_HEIGHT as f32, taps as f32, 0.0f32];
        for (i, f) in dims.iter().enumerate() {
            let off = 16 + i * 4;
            b[off..off + 4].copy_from_slice(&f.to_le_bytes());
        }
        b
    }
}

// ---------------------------------------------------------------------------
// Sizing / format helpers
// ---------------------------------------------------------------------------

/// How many taps-per-side the box filter should sample for a source of size
/// `src` (width, height): `clamp(ceil(max(src_w/192, src_h/108)), 1, 8)`.
/// `(0, 0)` (no surface yet) is treated as `1` rather than dividing by zero.
pub fn taps_for(src: (u32, u32)) -> u32 {
    let (w, h) = src;
    if w == 0 || h == 0 {
        return 1;
    }
    let rx = w as f32 / TAP_WIDTH as f32;
    let ry = h as f32 / TAP_HEIGHT as f32;
    let n = rx.max(ry).ceil() as u32;
    n.clamp(1, 8)
}

/// The tap texture format tracks whether the surface is sRGB, so the bytes
/// read back are byte-identical to what the projector framebuffer holds (a
/// 50% grey canvas reads ≈188 under sRGB encoding, not a naive 128) and no
/// BGRA-vs-RGBA swizzle is ever needed (both formats here are RGBA-ordered).
pub fn tap_format_for(surface: wgpu::TextureFormat) -> wgpu::TextureFormat {
    if surface.is_srgb() {
        wgpu::TextureFormat::Rgba8UnormSrgb
    } else {
        wgpu::TextureFormat::Rgba8Unorm
    }
}

// ---------------------------------------------------------------------------
// Ring state machine
// ---------------------------------------------------------------------------

/// One readback slot's lifecycle state. Backed by a plain `u8` so it can
/// live in an `AtomicU8` shared with the async GPU map callback (T1.4).
#[repr(u8)]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SlotState {
    /// Available for `acquire()`.
    Free = 0,
    /// A `record()` has claimed this slot; the GPU copy + async map is
    /// pending. Never touched by `settle()`.
    InFlight = 1,
    /// The async map completed successfully; bytes are readable.
    Mapped = 2,
    /// The async map failed (e.g. device lost mid-frame). Reclaimed by
    /// `settle()` without ever being unmapped.
    Failed = 3,
}

impl SlotState {
    /// Any byte other than the three/four known discriminants is treated as
    /// `Failed` — a defensive default that keeps a corrupted state byte from
    /// ever being mistaken for `Mapped` and unmapped.
    pub fn from_u8(v: u8) -> Self {
        match v {
            0 => SlotState::Free,
            1 => SlotState::InFlight,
            2 => SlotState::Mapped,
            _ => SlotState::Failed,
        }
    }
}

/// What [`RingState::settle`] found this call. Indices are slot indices
/// (`0..RingState::len()`).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Settle {
    /// The newest `Mapped` slot, if any. Stays `Mapped` — the caller reads
    /// its bytes, then must call [`RingState::release`] when done.
    pub consume: Option<usize>,
    /// Older `Mapped` slots superseded by `consume`. The caller must
    /// `buffer.unmap()` each of these (they were genuinely mapped); the
    /// ring's own bookkeeping has already moved them to `Free`.
    pub unmap_and_free: Vec<usize>,
    /// `Failed` slots. No unmap needed (the map never completed); the
    /// ring's own bookkeeping has already moved them to `Free`.
    pub free_only: Vec<usize>,
}

struct Slot {
    state: Arc<AtomicU8>,
    /// Sequence number assigned at `acquire()` time. Only meaningful while
    /// the slot is `InFlight` or `Mapped`; not itself reset on `Free` (a
    /// stale value there is simply never read).
    seq: u64,
}

/// Pure ring bookkeeping for the [`SLOTS`]-deep tap readback ring. Owns no
/// wgpu resources — see the module doc for the full state diagram and the
/// producer contract. The GPU callback (T1.4) stores `Mapped`/`Failed` into
/// the `Arc<AtomicU8>` handed back by [`acquire`](Self::acquire); everything
/// else here only reacts to that.
pub struct RingState {
    slots: Vec<Slot>,
    next_seq: u64,
}

impl RingState {
    pub fn new(slots: usize) -> Self {
        Self {
            slots: (0..slots)
                .map(|_| Slot {
                    state: Arc::new(AtomicU8::new(SlotState::Free as u8)),
                    seq: 0,
                })
                .collect(),
            // Starts at 1 so `seq == 0` can never be confused with a real
            // assignment (e.g. a freshly-constructed, never-acquired slot).
            next_seq: 1,
        }
    }

    /// Claims the first `Free` slot, marks it `InFlight`, and assigns it the
    /// next sequence number (monotonically increasing, starting at 1).
    /// Returns `None` when every slot is `InFlight`/`Mapped`/`Failed` — the
    /// caller (T1.4's `record()`) skips the frame rather than blocking.
    pub fn acquire(&mut self) -> Option<(usize, u64, Arc<AtomicU8>)> {
        let idx = self
            .slots
            .iter()
            .position(|s| SlotState::from_u8(s.state.load(Ordering::Acquire)) == SlotState::Free)?;
        let seq = self.next_seq;
        self.next_seq += 1;
        self.slots[idx]
            .state
            .store(SlotState::InFlight as u8, Ordering::Release);
        self.slots[idx].seq = seq;
        Some((idx, seq, Arc::clone(&self.slots[idx].state)))
    }

    /// Reconciles `Mapped`/`Failed` slots: the newest `Mapped` (by `seq`) is
    /// handed to the caller as `consume` and left `Mapped`; every other
    /// `Mapped` slot and every `Failed` slot is moved to `Free` here and
    /// returned so the caller can perform the matching physical cleanup
    /// (`buffer.unmap()` for the former, nothing for the latter).
    /// `InFlight` slots are never touched.
    pub fn settle(&mut self) -> Settle {
        let mut mapped: Vec<(usize, u64)> = Vec::new();
        let mut free_only = Vec::new();

        for (idx, slot) in self.slots.iter().enumerate() {
            match SlotState::from_u8(slot.state.load(Ordering::Acquire)) {
                SlotState::Mapped => mapped.push((idx, slot.seq)),
                SlotState::Failed => {
                    slot.state.store(SlotState::Free as u8, Ordering::Release);
                    free_only.push(idx);
                }
                SlotState::Free | SlotState::InFlight => {}
            }
        }

        let mut consume = None;
        let mut unmap_and_free = Vec::new();
        if let Some(&(newest_idx, _)) = mapped.iter().max_by_key(|&&(_, seq)| seq) {
            consume = Some(newest_idx);
            for (idx, _seq) in mapped {
                if idx != newest_idx {
                    self.slots[idx]
                        .state
                        .store(SlotState::Free as u8, Ordering::Release);
                    unmap_and_free.push(idx);
                }
            }
        }

        Settle {
            consume,
            unmap_and_free,
            free_only,
        }
    }

    /// Returns a consumed (`settle()`-returned) slot to `Free`. Only ever
    /// call this on a slot the caller has finished reading — never on an
    /// `InFlight` slot.
    pub fn release(&mut self, idx: usize) {
        self.slots[idx]
            .state
            .store(SlotState::Free as u8, Ordering::Release);
    }

    pub fn in_flight(&self) -> usize {
        self.slots
            .iter()
            .filter(|s| SlotState::from_u8(s.state.load(Ordering::Acquire)) == SlotState::InFlight)
            .count()
    }

    pub fn state(&self, idx: usize) -> SlotState {
        SlotState::from_u8(self.slots[idx].state.load(Ordering::Acquire))
    }

    // `RingState` is always constructed with `SLOTS` (3) entries in
    // practice and is never meaningfully "empty"; `len()` exists to report
    // ring depth (tests, diagnostics), not as a collection API.
    #[allow(clippy::len_without_is_empty)]
    pub fn len(&self) -> usize {
        self.slots.len()
    }

    /// Test-only hook standing in for the async GPU map callback, which in
    /// production writes directly into the `Arc<AtomicU8>` returned by
    /// `acquire()`.
    #[cfg(test)]
    pub fn force_state(&mut self, idx: usize, state: SlotState) {
        self.slots[idx].state.store(state as u8, Ordering::Release);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    // -- ring: acquire ----------------------------------------------------

    #[test]
    fn ring_acquire_marks_in_flight_and_assigns_seq() {
        let mut ring = RingState::new(3);
        let (idx0, seq0, _arc0) = ring.acquire().expect("first acquire");
        assert_eq!(ring.state(idx0), SlotState::InFlight);
        assert_eq!(seq0, 1);

        let (idx1, seq1, _arc1) = ring.acquire().expect("second acquire");
        assert_ne!(idx0, idx1);
        assert_eq!(seq1, 2);
    }

    #[test]
    fn ring_all_in_flight_returns_none() {
        let mut ring = RingState::new(2);
        ring.acquire().expect("slot 0");
        ring.acquire().expect("slot 1");
        assert!(ring.acquire().is_none());
        assert_eq!(ring.in_flight(), 2);
    }

    // -- ring: settle -------------------------------------------------------

    #[test]
    fn ring_settle_consumes_newest_and_frees_older() {
        let mut ring = RingState::new(2);
        // Cycle acquire/release on a 2-slot ring to manufacture two Mapped
        // slots whose assigned sequence numbers are 3 and 5, matching the
        // spec's worked example.
        let (i0, seq_a, _) = ring.acquire().unwrap(); // seq 1
        let (i1, seq_b, _) = ring.acquire().unwrap(); // seq 2
        assert_eq!((seq_a, seq_b), (1, 2));
        ring.release(i0);
        let (i0b, seq3, _) = ring.acquire().unwrap(); // seq 3, reuses i0
        assert_eq!(seq3, 3);
        ring.release(i1);
        let (i1b, seq4, _) = ring.acquire().unwrap(); // seq 4, reuses i1
        assert_eq!(seq4, 4);
        ring.release(i1b);
        let (i1c, seq5, _) = ring.acquire().unwrap(); // seq 5, reuses i1 again
        assert_eq!(seq5, 5);

        ring.force_state(i0b, SlotState::Mapped); // seq 3
        ring.force_state(i1c, SlotState::Mapped); // seq 5

        let settle = ring.settle();
        assert_eq!(settle.consume, Some(i1c), "newest (seq 5) is consumed");
        assert_eq!(settle.unmap_and_free, vec![i0b], "older (seq 3) is freed");
        assert!(settle.free_only.is_empty());

        // Consumed slot stays Mapped; the older one is already Free.
        assert_eq!(ring.state(i1c), SlotState::Mapped);
        assert_eq!(ring.state(i0b), SlotState::Free);
    }

    #[test]
    fn ring_failed_slot_frees_without_unmap() {
        let mut ring = RingState::new(3);
        let (idx, _, _) = ring.acquire().unwrap();
        ring.force_state(idx, SlotState::Failed);

        let settle = ring.settle();
        assert_eq!(settle.consume, None);
        assert!(settle.unmap_and_free.is_empty());
        assert_eq!(settle.free_only, vec![idx]);
        assert_eq!(ring.state(idx), SlotState::Free);
    }

    #[test]
    fn ring_release_returns_to_free() {
        let mut ring = RingState::new(3);
        let (idx, _, _) = ring.acquire().unwrap();
        ring.force_state(idx, SlotState::Mapped);
        let settle = ring.settle();
        assert_eq!(settle.consume, Some(idx));
        assert_eq!(ring.state(idx), SlotState::Mapped);

        ring.release(idx);
        assert_eq!(ring.state(idx), SlotState::Free);
    }

    #[test]
    fn ring_in_flight_untouched_by_settle() {
        let mut ring = RingState::new(3);
        let (idx, _, _) = ring.acquire().unwrap();
        assert_eq!(ring.state(idx), SlotState::InFlight);

        let settle = ring.settle();
        assert_eq!(settle, Settle::default());
        assert_eq!(ring.state(idx), SlotState::InFlight);
        assert_eq!(ring.in_flight(), 1);
    }

    // -- taps_for -----------------------------------------------------------

    #[test]
    fn taps_for_ratio() {
        assert_eq!(taps_for((1920, 1080)), 8);
        assert_eq!(taps_for((1280, 720)), 7);
        assert_eq!(taps_for((192, 108)), 1);
        assert_eq!(taps_for((3840, 2160)), 8);
        assert_eq!(taps_for((0, 0)), 1);
    }

    // -- bytes_per_row --------------------------------------------------

    #[test]
    fn bytes_per_row_is_256_aligned() {
        assert_eq!(BYTES_PER_ROW, 768);
        assert_eq!(BYTES_PER_ROW % wgpu::COPY_BYTES_PER_ROW_ALIGNMENT, 0);
        assert_eq!(TAP_BYTES, 768 * 108);
    }

    // -- tone -----------------------------------------------------------

    #[test]
    fn tone_master_of_ignores_output_overrides() {
        let mut project = Project {
            gamma_override: Some(1.8),
            brightness_override: Some(0.2),
            contrast_override: Some(1.3),
            ..Project::default()
        };
        project.output_targets = vec![crate::project::schema::OutputTarget {
            gamma_override: Some(9.9),
            brightness_override: Some(9.9),
            contrast_override: Some(9.9),
            ..Default::default()
        }];

        let tone = ToneParams::master_of(&project);
        assert_eq!(
            tone,
            ToneParams {
                gamma: 1.8,
                brightness: 0.2,
                contrast: 1.3,
            }
        );
    }

    #[test]
    fn tone_master_of_falls_back_to_base() {
        let project = Project::default();
        assert_eq!(ToneParams::master_of(&project), ToneParams::IDENTITY);
    }

    #[test]
    fn uniform_packs_expected_bytes() {
        let tone = ToneParams {
            gamma: 2.2,
            brightness: 0.1,
            contrast: 1.5,
        };
        let bytes = tone.uniform_bytes(4);

        assert_eq!(&bytes[0..4], &2.2f32.to_le_bytes());
        assert_eq!(&bytes[4..8], &0.1f32.to_le_bytes());
        assert_eq!(&bytes[8..12], &1.5f32.to_le_bytes());
        assert_eq!(&bytes[12..16], &0.0f32.to_le_bytes());

        assert_eq!(&bytes[16..20], &(TAP_WIDTH as f32).to_le_bytes());
        assert_eq!(&bytes[20..24], &(TAP_HEIGHT as f32).to_le_bytes());
        assert_eq!(&bytes[24..28], &4.0f32.to_le_bytes());
        assert_eq!(&bytes[28..32], &0.0f32.to_le_bytes());
    }

    // -- format -----------------------------------------------------------

    #[test]
    fn tap_format_for_srgb_and_linear() {
        assert_eq!(
            tap_format_for(wgpu::TextureFormat::Bgra8UnormSrgb),
            wgpu::TextureFormat::Rgba8UnormSrgb
        );
        assert_eq!(
            tap_format_for(wgpu::TextureFormat::Bgra8Unorm),
            wgpu::TextureFormat::Rgba8Unorm
        );
        assert_eq!(
            tap_format_for(wgpu::TextureFormat::Rgba8UnormSrgb),
            wgpu::TextureFormat::Rgba8UnormSrgb
        );
    }

    // -- slot state ---------------------------------------------------------

    #[test]
    fn slot_state_round_trips() {
        assert_eq!(SlotState::from_u8(0), SlotState::Free);
        assert_eq!(SlotState::from_u8(1), SlotState::InFlight);
        assert_eq!(SlotState::from_u8(2), SlotState::Mapped);
        assert_eq!(SlotState::from_u8(3), SlotState::Failed);
        // Defensive default: unknown bytes are treated as Failed, never
        // mistaken for Free/Mapped.
        assert_eq!(SlotState::from_u8(255), SlotState::Failed);

        for s in [
            SlotState::Free,
            SlotState::InFlight,
            SlotState::Mapped,
            SlotState::Failed,
        ] {
            assert_eq!(SlotState::from_u8(s as u8), s);
        }
    }
}
