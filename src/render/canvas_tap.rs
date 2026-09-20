//! 008-T1.3/T1.4/T1.11 — the GPU half of the canvas-sample seam (spec 008
//! "GPU half"): a box-filtered, master-tone-mapped downsample of the shared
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
//! ## The reduce chain (T1.11 — why this is not one pass)
//!
//! The original T1.3/T1.4 design was a single full-screen pass into the
//! 192×108 target whose fragment shader ran an `N×N` loop of
//! `textureSampleLevel` calls, `N = ceil(max(src_w/192, src_h/108))`. It is
//! *correct* and it is *slow*: a 192×108 target is only ~20 k fragments, and
//! each one issued 49–64 **dependent** texture fetches, so there were far
//! too few threads in flight to hide texture latency. T1.8 measured it at
//! p50 ≈ 1010 µs at 1280×720 and ≈ 1276 µs at 1920×1080, against a 150 µs
//! budget. The pass was latency-bound, not throughput-bound; more taps per
//! fragment was exactly the wrong shape.
//!
//! [`plan_chain`] replaces it with a chain of ~2× reduce steps, each with
//! four *compile-time* bilinear taps ([`tap_offset`]) and no runtime loop
//! bound:
//!
//! ```text
//!   1920×1080 → 960×540 → 480×270 → 192×108   (2×, 2×, 2.5×)
//!   1280×720  → 640×360 → 192×108             (2×, 3.33×)
//!   192×108   → 192×108                       (single final pass)
//! ```
//!
//! Every step but the last has hundreds of thousands of fragments — full
//! occupancy — and the last one issues four fetches instead of sixty-four.
//! Measured on an Apple M4 Max (`perf_canvas_tap_scaling_table`, p50 over
//! 600 frames): 1280×720 1010 µs → **74 µs**, 1920×1080 1276 µs →
//! **107 µs**, both inside the 150 µs budget.
//!
//! **Why the chain stops while the intermediate is still ≥ 2× the tap**
//! (rather than halving all the way down to 240×135 and finishing with a
//! 1.25× step): a bilinear tap always straddles two source texels, so a
//! final step with a ratio below 2 pulls in a texel that belongs to the
//! *neighbouring* destination texel, and a 240×135 intermediate is itself
//! already misaligned with the source (1080/135 = 8, and the golden's
//! feature edges sit at multiples of 20 source pixels → row 500 lands on
//! intermediate row 62.5, straddling). Either one smears the hard colour
//! edges `tests/golden/canvas_tap.png` pins. Keeping every reduce step at
//! exactly 2× and leaving the final step a ratio in `[2, 4)` keeps every
//! tap's two-texel footprint inside its destination texel's footprint, so
//! the goldens come out byte-identical.
//!
//! Intermediates are linear [`INTERMEDIATE_FORMAT`] (`Rgba16Float`): an
//! sRGB intermediate would decode/re-encode (and requantise) between every
//! step. The master tone curve runs **only in the final step** — it is not
//! distributive over an average, so applying it earlier would change the
//! result. The chain is rebuilt from `src_size` in [`CanvasTapPass::new`]
//! and [`CanvasTapPass::rebind`]; the tap texture and the readback ring
//! survive a rebuild untouched.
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
    /// No-op tone: `pow(c, 1/1) * 1 + 0 == c`. Also what every *reduce*
    /// step of the chain packs into its uniform — only the final step's
    /// tone lanes are ever read (`fs_reduce` ignores them).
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
    /// `off vec4(off_x, off_y, 0, 0)` — half the spacing between the shader's
    /// four bilinear taps, in UV (see [`tap_offset`]). Little-endian f32.
    pub fn uniform_bytes(&self, off: [f32; 2]) -> [u8; 32] {
        let mut b = [0u8; 32];
        let lanes = [
            self.gamma,
            self.brightness,
            self.contrast,
            0.0f32,
            off[0],
            off[1],
            0.0f32,
            0.0f32,
        ];
        for (i, f) in lanes.iter().enumerate() {
            b[i * 4..(i + 1) * 4].copy_from_slice(&f.to_le_bytes());
        }
        b
    }
}

// ---------------------------------------------------------------------------
// Sizing / format helpers
// ---------------------------------------------------------------------------

/// Hard cap on the length of the reduce chain, final step included. Five
/// halvings ahead of the final step covers 192×108 → 6144×3456 and then
/// some; beyond that the chain simply stops halving and the final step
/// takes a larger ratio (softer filtering, never a failure).
pub const MAX_CHAIN_PASSES: usize = 6;

/// Format of the chain's intermediate render targets: linear half-float, so
/// nothing is sRGB-encoded (or requantised) between steps. Only the final
/// step writes the sRGB-matched [`tap_format_for`] texture.
pub const INTERMEDIATE_FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::Rgba16Float;

/// The destination size of every step of the reduce chain for a source of
/// size `src`, last entry always the 192×108 tap itself.
///
/// Each axis halves while the halved size would still be at least **twice**
/// the tap's — never further. That leaves the final step a ratio in
/// `[2, 4)`, which is what keeps the shader's bilinear taps (whose footprint
/// is always two source texels wide) inside the destination texel they
/// belong to; see the module doc for why a sub-2× final step smears hard
/// edges. Axes are halved independently, so a very wide, short canvas still
/// reduces on the axis that has room.
///
/// ```text
/// (1920, 1080) → [(960, 540), (480, 270), (192, 108)]
/// (1280,  720) → [(640, 360), (192, 108)]
/// ( 192,  108) → [(192, 108)]
/// (3840, 2160) → [(1920, 1080), (960, 540), (480, 270), (192, 108)]
/// ```
///
/// `(0, 0)` (no surface yet) yields the single final step rather than
/// dividing by zero.
pub fn plan_chain(src: (u32, u32)) -> Vec<(u32, u32)> {
    let (sw, sh) = src;
    let mut plan = Vec::with_capacity(MAX_CHAIN_PASSES);
    if sw == 0 || sh == 0 {
        plan.push((TAP_WIDTH, TAP_HEIGHT));
        return plan;
    }

    let mut cur = (sw.max(TAP_WIDTH), sh.max(TAP_HEIGHT));
    while plan.len() + 1 < MAX_CHAIN_PASSES {
        let next = (
            if cur.0 / 2 >= 2 * TAP_WIDTH {
                cur.0 / 2
            } else {
                cur.0
            },
            if cur.1 / 2 >= 2 * TAP_HEIGHT {
                cur.1 / 2
            } else {
                cur.1
            },
        );
        if next == cur {
            break;
        }
        cur = next;
        plan.push(cur);
    }
    plan.push((TAP_WIDTH, TAP_HEIGHT));
    plan
}

/// Half the spacing between `canvas_tap.wgsl`'s four bilinear taps, in UV,
/// for one reduce step `src` → `dst`.
///
/// `0.25 / dst` puts the four taps at source offsets `R/4` and `3R/4` inside
/// the destination texel's `R = src/dst` pixel footprint: exactly on source
/// texel centres at `R = 2` (an exact 2×2 box), exactly between them at
/// `R = 4` (an exact 4×4 box), and contained to within half a texel in
/// between. Below `R = 2` two distinct taps cannot both stay inside the
/// footprint, so the offset collapses to `0` and the four fetches degenerate
/// into one bilinear tap at the texel centre.
pub fn tap_offset(src: (u32, u32), dst: (u32, u32)) -> [f32; 2] {
    fn axis(s: u32, d: u32) -> f32 {
        if d == 0 || s < 2 * d {
            0.0
        } else {
            0.25 / d as f32
        }
    }
    [axis(src.0, dst.0), axis(src.1, dst.1)]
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

    /// Diagnostics / tests: the slot's current state.
    // 008-T1.4: read by the unit tests and the headless ring test; the
    // binary crate has no caller of its own.
    #[allow(dead_code)]
    pub fn state(&self, idx: usize) -> SlotState {
        SlotState::from_u8(self.slots[idx].state.load(Ordering::Acquire))
    }

    /// The sequence number assigned to `idx` by the `acquire()` that
    /// claimed it. Only meaningful while the slot is `InFlight`/`Mapped`;
    /// [`CanvasTapPass::collect`] reads it for the consumed slot to stamp
    /// [`crate::rig::tap::CanvasTap::seq`].
    pub fn seq(&self, idx: usize) -> u64 {
        self.slots[idx].seq
    }

    // `RingState` is always constructed with `SLOTS` (3) entries in
    // practice and is never meaningfully "empty"; `len()` exists to report
    // ring depth (tests, diagnostics), not as a collection API.
    // 008-T1.4: tests-only consumer, same as `state()`.
    #[allow(clippy::len_without_is_empty, dead_code)]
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

// ---------------------------------------------------------------------------
// The GPU pass
// ---------------------------------------------------------------------------

/// How many consecutive `record()` calls may find the ring full before the
/// pass logs (once). One skip is normal back-pressure; a full second of
/// them means the map callbacks have stopped arriving.
const SKIP_WARN_FRAMES: u64 = 60;

/// One link of the reduce chain: what to bind, and the 32-byte uniform that
/// carries this step's tap offset (plus, for the final step, the tone).
struct ChainStep {
    bind_group: wgpu::BindGroup,
    uniform: wgpu::Buffer,
    /// Last bytes written to `uniform`; `None` until the first `record`, so
    /// an all-zero packing is still written once rather than assumed stale.
    last_uniform: Option<[u8; 32]>,
    /// Half the tap spacing in UV for this step ([`tap_offset`]). Fixed for
    /// the life of the chain — it depends only on the sizes.
    off: [f32; 2],
}

/// The GPU half of the canvas tap: a `canvas_tap.wgsl` pass that renders
/// the shared canvas into a [`TAP_WIDTH`]×[`TAP_HEIGHT`] box-filtered,
/// master-tone-mapped texture, plus the [`SLOTS`]-deep asynchronous
/// readback ring that carries those bytes to the CPU.
///
/// Call order per frame (T1.6 wiring):
///
/// 1. [`collect`](Self::collect) — early in the frame, *before* the rig
///    tick, so `RigRuntime::tick` gets the newest tap. Runs every frame,
///    even on blackout/freeze frames that record nothing, so the ring
///    never wedges.
/// 2. [`record`](Self::record) — between `compositor.composite` and
///    `queue.submit`, on the *same* encoder that is about to be submitted
///    (`map_buffer_on_submit` only fires for the submission carrying it).
/// 3. [`rebind`](Self::rebind) — whenever `warp_rt_view` is replaced
///    (`resize_m5_gpu`); the tap texture and the ring survive untouched.
///
/// Never blocks: `collect` polls with `PollType::Poll` and gives up for
/// this frame if nothing is ready. Never panics: every failure path warns
/// once and keeps handing out the previous tap.
pub struct CanvasTapPass {
    /// `fs_reduce` into [`INTERMEDIATE_FORMAT`] — every step but the last.
    reduce_pipeline: wgpu::RenderPipeline,
    /// `fs_final` into the tap format — the last step, tone applied.
    final_pipeline: wgpu::RenderPipeline,
    bgl: wgpu::BindGroupLayout,
    sampler: wgpu::Sampler,
    // 008-T1.6: read only by `format()` below — a `gpu-tests` consumer, so
    // the default-feature binary build sees no caller.
    #[allow(dead_code)]
    tap_format: wgpu::TextureFormat,
    tap_tex: wgpu::Texture,
    tap_view: wgpu::TextureView,
    src_size: (u32, u32),
    /// [`plan_chain`] of `src_size`: the destination size of every step.
    /// `plan.last()` is always `(TAP_WIDTH, TAP_HEIGHT)`.
    plan: Vec<(u32, u32)>,
    /// One `Rgba16Float` view per non-final step. A `wgpu::TextureView` owns
    /// an `Arc<Texture>` (wgpu-core `TextureView::parent`), so the textures
    /// stay alive without a second handle here.
    intermediates: Vec<wgpu::TextureView>,
    /// One per `plan` entry, in order.
    steps: Vec<ChainStep>,
    /// [`SLOTS`] × [`TAP_BYTES`] `MAP_READ | COPY_DST` buffers, allocated
    /// once in [`new`](Self::new) and never resized (the tap resolution is
    /// fixed).
    buffers: Vec<wgpu::Buffer>,
    ring: RingState,
    latest: Option<Arc<crate::rig::tap::CanvasTap>>,
    warned_no_slot: bool,
    warned_map_failed: bool,
    warned_poll_failed: bool,
    skipped_frames: u64,
}

impl CanvasTapPass {
    /// Builds the two pipelines, the tap render target (format derived from
    /// `surface_format` via [`tap_format_for`]), the reduce chain and the
    /// readback ring. `src_view` is the shared canvas view (`warp_rt_view`);
    /// `src_size` its pixel size, which drives [`plan_chain`].
    pub fn new(
        device: &wgpu::Device,
        surface_format: wgpu::TextureFormat,
        src_size: (u32, u32),
        src_view: &wgpu::TextureView,
    ) -> Self {
        let tap_format = tap_format_for(surface_format);

        let shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("canvas_tap.wgsl"),
            source: wgpu::ShaderSource::Wgsl(include_str!("shaders/canvas_tap.wgsl").into()),
        });

        let bgl = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("canvas tap bgl"),
            entries: &[
                wgpu::BindGroupLayoutEntry {
                    binding: 0,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Texture {
                        multisampled: false,
                        view_dimension: wgpu::TextureViewDimension::D2,
                        sample_type: wgpu::TextureSampleType::Float { filterable: true },
                    },
                    count: None,
                },
                wgpu::BindGroupLayoutEntry {
                    binding: 1,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Sampler(wgpu::SamplerBindingType::Filtering),
                    count: None,
                },
                wgpu::BindGroupLayoutEntry {
                    binding: 2,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Buffer {
                        ty: wgpu::BufferBindingType::Uniform,
                        has_dynamic_offset: false,
                        min_binding_size: std::num::NonZeroU64::new(32),
                    },
                    count: None,
                },
            ],
        });

        let pipeline_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("canvas tap layout"),
            bind_group_layouts: &[Some(&bgl)],
            immediate_size: 0,
        });

        let make_pipeline = |label: &str, entry: &str, format: wgpu::TextureFormat| {
            device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
                label: Some(label),
                layout: Some(&pipeline_layout),
                vertex: wgpu::VertexState {
                    module: &shader,
                    entry_point: Some("vs_main"),
                    compilation_options: wgpu::PipelineCompilationOptions::default(),
                    buffers: &[],
                },
                primitive: wgpu::PrimitiveState::default(),
                depth_stencil: None,
                multisample: wgpu::MultisampleState::default(),
                fragment: Some(wgpu::FragmentState {
                    module: &shader,
                    entry_point: Some(entry),
                    compilation_options: wgpu::PipelineCompilationOptions::default(),
                    targets: &[Some(wgpu::ColorTargetState {
                        format,
                        blend: Some(wgpu::BlendState::REPLACE),
                        write_mask: wgpu::ColorWrites::ALL,
                    })],
                }),
                multiview_mask: None,
                cache: None,
            })
        };
        let reduce_pipeline = make_pipeline(
            "canvas tap reduce pipeline",
            "fs_reduce",
            INTERMEDIATE_FORMAT,
        );
        let final_pipeline = make_pipeline("canvas tap final pipeline", "fs_final", tap_format);

        // Linear + ClampToEdge: every step takes four *bilinear* taps inside
        // each destination texel, and edge texels must not wrap.
        let sampler = device.create_sampler(&wgpu::SamplerDescriptor {
            label: Some("canvas tap sampler"),
            address_mode_u: wgpu::AddressMode::ClampToEdge,
            address_mode_v: wgpu::AddressMode::ClampToEdge,
            address_mode_w: wgpu::AddressMode::ClampToEdge,
            mag_filter: wgpu::FilterMode::Linear,
            min_filter: wgpu::FilterMode::Linear,
            mipmap_filter: wgpu::MipmapFilterMode::Nearest,
            ..Default::default()
        });

        let tap_tex = device.create_texture(&wgpu::TextureDescriptor {
            label: Some("canvas tap target"),
            size: wgpu::Extent3d {
                width: TAP_WIDTH,
                height: TAP_HEIGHT,
                depth_or_array_layers: 1,
            },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: tap_format,
            usage: wgpu::TextureUsages::RENDER_ATTACHMENT
                | wgpu::TextureUsages::COPY_SRC
                | wgpu::TextureUsages::TEXTURE_BINDING,
            view_formats: &[],
        });
        let tap_view = tap_tex.create_view(&wgpu::TextureViewDescriptor::default());

        let buffers = (0..SLOTS)
            .map(|i| {
                device.create_buffer(&wgpu::BufferDescriptor {
                    label: Some(&format!("canvas tap readback {i}")),
                    size: TAP_BYTES as u64,
                    usage: wgpu::BufferUsages::MAP_READ | wgpu::BufferUsages::COPY_DST,
                    mapped_at_creation: false,
                })
            })
            .collect();

        let mut this = Self {
            reduce_pipeline,
            final_pipeline,
            bgl,
            sampler,
            tap_format,
            tap_tex,
            tap_view,
            src_size,
            plan: Vec::new(),
            intermediates: Vec::new(),
            steps: Vec::new(),
            buffers,
            ring: RingState::new(SLOTS),
            latest: None,
            warned_no_slot: false,
            warned_map_failed: false,
            warned_poll_failed: false,
            skipped_frames: 0,
        };
        this.build_chain(device, src_size, src_view);
        this
    }

    /// (Re)builds `plan`, `intermediates` and `steps` from `src_size`. The
    /// tap texture, the readback buffers and the ring are *not* touched —
    /// a resize mid-flight still completes and `seq` keeps advancing.
    fn build_chain(
        &mut self,
        device: &wgpu::Device,
        src_size: (u32, u32),
        src_view: &wgpu::TextureView,
    ) {
        let plan = plan_chain(src_size);
        debug_assert_eq!(plan.last().copied(), Some((TAP_WIDTH, TAP_HEIGHT)));

        let intermediates: Vec<wgpu::TextureView> = plan[..plan.len() - 1]
            .iter()
            .enumerate()
            .map(|(i, &(w, h))| {
                device
                    .create_texture(&wgpu::TextureDescriptor {
                        label: Some(&format!("canvas tap reduce {i} ({w}×{h})")),
                        size: wgpu::Extent3d {
                            width: w,
                            height: h,
                            depth_or_array_layers: 1,
                        },
                        mip_level_count: 1,
                        sample_count: 1,
                        dimension: wgpu::TextureDimension::D2,
                        format: INTERMEDIATE_FORMAT,
                        usage: wgpu::TextureUsages::RENDER_ATTACHMENT
                            | wgpu::TextureUsages::TEXTURE_BINDING,
                        view_formats: &[],
                    })
                    .create_view(&wgpu::TextureViewDescriptor::default())
            })
            .collect();

        let mut steps = Vec::with_capacity(plan.len());
        for (i, &dst) in plan.iter().enumerate() {
            let step_src = if i == 0 { src_size } else { plan[i - 1] };
            let input = if i == 0 {
                src_view
            } else {
                &intermediates[i - 1]
            };
            let uniform = device.create_buffer(&wgpu::BufferDescriptor {
                label: Some(&format!("canvas tap uniforms {i}")),
                size: 32,
                usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
                mapped_at_creation: false,
            });
            let bind_group =
                Self::make_bind_group(device, &self.bgl, input, &self.sampler, &uniform);
            steps.push(ChainStep {
                bind_group,
                uniform,
                last_uniform: None,
                off: tap_offset(step_src, dst),
            });
        }

        tracing::debug!(
            src = ?src_size,
            ?plan,
            "canvas tap: reduce chain rebuilt"
        );

        self.src_size = src_size;
        self.plan = plan;
        self.intermediates = intermediates;
        self.steps = steps;
    }

    fn make_bind_group(
        device: &wgpu::Device,
        bgl: &wgpu::BindGroupLayout,
        src_view: &wgpu::TextureView,
        sampler: &wgpu::Sampler,
        uniform: &wgpu::Buffer,
    ) -> wgpu::BindGroup {
        device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("canvas tap bg"),
            layout: bgl,
            entries: &[
                wgpu::BindGroupEntry {
                    binding: 0,
                    resource: wgpu::BindingResource::TextureView(src_view),
                },
                wgpu::BindGroupEntry {
                    binding: 1,
                    resource: wgpu::BindingResource::Sampler(sampler),
                },
                wgpu::BindGroupEntry {
                    binding: 2,
                    resource: uniform.as_entire_binding(),
                },
            ],
        })
    }

    /// Re-point the pass at a replaced canvas view (`resize_m5_gpu`, after
    /// `warp_rt_view` is recreated). Re-plans the reduce chain for the new
    /// source size and rebuilds its intermediates and bind groups — the tap
    /// texture, the ring and any in-flight readback slots are deliberately
    /// left alone, so a resize mid-flight still completes and `seq` keeps
    /// advancing.
    pub fn rebind(
        &mut self,
        device: &wgpu::Device,
        src_size: (u32, u32),
        src_view: &wgpu::TextureView,
    ) {
        self.build_chain(device, src_size, src_view);
    }

    /// The reduce chain's step sizes, last entry the tap itself
    /// ([`plan_chain`] of the current source size).
    // 008-T1.11: read by the headless/perf tests; the binary only reports it
    // through the `build_chain` trace line.
    #[allow(dead_code)]
    pub fn chain(&self) -> &[(u32, u32)] {
        &self.plan
    }

    /// Records the tap pass + the GPU→CPU copy into a free ring slot on
    /// `encoder`, and arms the asynchronous map that fires when `encoder`'s
    /// submission completes. Returns `false` (recording nothing) when every
    /// slot is still pending — a skipped frame, not an error.
    ///
    /// `encoder` **must** be the one submitted this frame.
    pub fn record(
        &mut self,
        queue: &wgpu::Queue,
        encoder: &mut wgpu::CommandEncoder,
        tone: ToneParams,
    ) -> bool {
        self.record_with_timestamps(queue, encoder, tone, None)
    }

    /// [`record`](Self::record) with a timestamp-write attachment, for the
    /// `TIMESTAMP_QUERY`-gated perf harness (T1.8).
    ///
    /// The pair brackets the **whole** reduce chain: the beginning index goes
    /// on the first step, the end index on the final one, so the measurement
    /// stays comparable with the single-pass numbers T1.8 recorded.
    pub fn record_with_timestamps(
        &mut self,
        queue: &wgpu::Queue,
        encoder: &mut wgpu::CommandEncoder,
        tone: ToneParams,
        ts: Option<wgpu::RenderPassTimestampWrites<'_>>,
    ) -> bool {
        let Some((idx, _seq, handle)) = self.ring.acquire() else {
            self.skipped_frames += 1;
            if self.skipped_frames >= SKIP_WARN_FRAMES && !self.warned_no_slot {
                self.warned_no_slot = true;
                tracing::warn!(
                    skipped_frames = self.skipped_frames,
                    slots = SLOTS,
                    "canvas tap: readback ring full for {SKIP_WARN_FRAMES}+ consecutive frames; \
                     LED colours will hold the last sampled canvas (warned once)"
                );
            }
            return false;
        };
        self.skipped_frames = 0;

        // Only the final step reads the tone lanes; the reduce steps pack
        // `IDENTITY` so their uniform is written once and then never again.
        let last = self.steps.len() - 1;
        for (i, step) in self.steps.iter_mut().enumerate() {
            let step_tone = if i == last {
                tone
            } else {
                ToneParams::IDENTITY
            };
            let bytes = step_tone.uniform_bytes(step.off);
            if step.last_uniform != Some(bytes) {
                queue.write_buffer(&step.uniform, 0, &bytes);
                step.last_uniform = Some(bytes);
            }
        }

        let (ts_query_set, ts_begin, ts_end) = match &ts {
            Some(t) => (
                Some(t.query_set),
                t.beginning_of_pass_write_index,
                t.end_of_pass_write_index,
            ),
            None => (None, None, None),
        };

        for (i, step) in self.steps.iter().enumerate() {
            let is_final = i == last;
            let target = if is_final {
                &self.tap_view
            } else {
                &self.intermediates[i]
            };
            // First step opens the bracket, final step closes it; a middle
            // step gets no `timestamp_writes` at all (wgpu rejects a pair
            // with both indices unset).
            let begin = if i == 0 { ts_begin } else { None };
            let end = if is_final { ts_end } else { None };
            let step_ts = ts_query_set
                .filter(|_| begin.is_some() || end.is_some())
                .map(|query_set| wgpu::RenderPassTimestampWrites {
                    query_set,
                    beginning_of_pass_write_index: begin,
                    end_of_pass_write_index: end,
                });

            let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some(if is_final {
                    "canvas tap final pass"
                } else {
                    "canvas tap reduce pass"
                }),
                color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                    view: target,
                    depth_slice: None,
                    resolve_target: None,
                    ops: wgpu::Operations {
                        // The quad covers the whole target, so `Clear` is
                        // never a correctness requirement — it is simply
                        // cheaper than `Load` on a tile-based GPU.
                        load: wgpu::LoadOp::Clear(wgpu::Color::BLACK),
                        store: wgpu::StoreOp::Store,
                    },
                })],
                depth_stencil_attachment: None,
                timestamp_writes: step_ts,
                occlusion_query_set: None,
                multiview_mask: None,
            });
            pass.set_pipeline(if is_final {
                &self.final_pipeline
            } else {
                &self.reduce_pipeline
            });
            pass.set_bind_group(0, &step.bind_group, &[]);
            pass.draw(0..6, 0..1);
        }

        encoder.copy_texture_to_buffer(
            wgpu::TexelCopyTextureInfo {
                texture: &self.tap_tex,
                mip_level: 0,
                origin: wgpu::Origin3d::ZERO,
                aspect: wgpu::TextureAspect::All,
            },
            wgpu::TexelCopyBufferInfo {
                buffer: &self.buffers[idx],
                layout: wgpu::TexelCopyBufferLayout {
                    offset: 0,
                    // 768 B rows are already 256-aligned — no padding, so
                    // the mapped range is byte-identical to `CanvasTap::rgba`.
                    bytes_per_row: Some(BYTES_PER_ROW),
                    rows_per_image: Some(TAP_HEIGHT),
                },
            },
            wgpu::Extent3d {
                width: TAP_WIDTH,
                height: TAP_HEIGHT,
                depth_or_array_layers: 1,
            },
        );

        // The callback runs on whichever thread next polls the device —
        // `collect()`'s `PollType::Poll`, in practice. It only stores a
        // byte; all the bookkeeping happens back in `settle()`.
        encoder.map_buffer_on_submit(&self.buffers[idx], wgpu::MapMode::Read, .., move |r| {
            let next = if r.is_ok() {
                SlotState::Mapped
            } else {
                SlotState::Failed
            };
            handle.store(next as u8, Ordering::Release);
        });

        true
    }

    /// Drives the async maps forward without blocking, reconciles the ring,
    /// and copies the newest fully-mapped slot into `latest`.
    ///
    /// Returns the newest tap — `None` only before the first slot has ever
    /// completed. After that it keeps returning the previous tap on frames
    /// where nothing new arrived, so the rig never sees a gap.
    pub fn collect(&mut self, device: &wgpu::Device) -> Option<Arc<crate::rig::tap::CanvasTap>> {
        // `Poll`, never `Wait`: this runs on the render thread every frame.
        if let Err(err) = device.poll(wgpu::PollType::Poll) {
            if !self.warned_poll_failed {
                self.warned_poll_failed = true;
                tracing::warn!(
                    ?err,
                    "canvas tap: device.poll(Poll) failed; keeping the previous tap (warned once)"
                );
            }
            // Fall through: `settle()` still reclaims anything that landed
            // before the failure.
        }

        let settle = self.ring.settle();

        for idx in settle.unmap_and_free {
            // Observed `Mapped` by `settle()` — safe (and required) to unmap.
            self.buffers[idx].unmap();
        }
        if !settle.free_only.is_empty() {
            // `Failed` slots were never mapped: freeing the bookkeeping is
            // the whole cleanup — unmapping here would be a validation error.
            if !self.warned_map_failed {
                self.warned_map_failed = true;
                tracing::warn!(
                    failed = settle.free_only.len(),
                    "canvas tap: buffer map failed; slot reclaimed, previous tap kept (warned once)"
                );
            }
        }

        if let Some(idx) = settle.consume {
            let seq = self.ring.seq(idx);
            {
                let view = self.buffers[idx].slice(..).get_mapped_range();
                let src = &view[..TAP_BYTES];
                // Reuse the previous allocation whenever the consumer
                // (rig runtime / UI) has released its clone; otherwise the
                // `Arc` is shared and we must allocate a fresh tap.
                match self.latest.as_mut().and_then(Arc::get_mut) {
                    Some(tap) => {
                        if tap.rgba.len() == TAP_BYTES {
                            tap.rgba.copy_from_slice(src);
                        } else {
                            tap.rgba.clear();
                            tap.rgba.extend_from_slice(src);
                        }
                        tap.width = TAP_WIDTH;
                        tap.height = TAP_HEIGHT;
                        tap.seq = seq;
                    }
                    None => {
                        self.latest = Some(Arc::new(crate::rig::tap::CanvasTap {
                            width: TAP_WIDTH,
                            height: TAP_HEIGHT,
                            rgba: src.to_vec(),
                            seq,
                        }));
                    }
                }
                // `view` must die before `unmap()`.
            }
            self.buffers[idx].unmap();
            self.ring.release(idx);
        }

        self.latest.clone()
    }

    /// The most recent tap without touching the GPU or the ring.
    pub fn latest(&self) -> Option<Arc<crate::rig::tap::CanvasTap>> {
        self.latest.clone()
    }

    /// Slots whose async map has not completed yet.
    pub fn in_flight(&self) -> usize {
        self.ring.in_flight()
    }

    /// The tap texture's format ([`tap_format_for`] of the surface format).
    // 008-T1.6: used by the `gpu-tests`-gated headless goldens
    // (`tests/headless_gpu.rs`) to read the tap back in the right format;
    // the binary never needs it.
    #[allow(dead_code)]
    pub fn format(&self) -> wgpu::TextureFormat {
        self.tap_format
    }

    /// Consecutive [`record`](Self::record) calls that found the ring full,
    /// reset to 0 by the next one that did not. 008-T1.6's once-a-second
    /// trace line reports it, so a wedged ring shows up in the log before
    /// [`SKIP_WARN_FRAMES`] trips the warning.
    pub fn skipped_frames(&self) -> u64 {
        self.skipped_frames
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

    // -- plan_chain ---------------------------------------------------------

    #[test]
    fn plan_chain_worked_examples() {
        assert_eq!(
            plan_chain((1920, 1080)),
            vec![(960, 540), (480, 270), (192, 108)]
        );
        assert_eq!(plan_chain((1280, 720)), vec![(640, 360), (192, 108)]);
        // A source already at tap size is a single final pass (ratio 1 →
        // `tap_offset` collapses the four fetches to one bilinear tap).
        assert_eq!(plan_chain((192, 108)), vec![(192, 108)]);
        assert_eq!(tap_offset((192, 108), (192, 108)), [0.0, 0.0]);
    }

    #[test]
    fn plan_chain_4k_within_cap() {
        let plan = plan_chain((3840, 2160));
        assert_eq!(plan, vec![(1920, 1080), (960, 540), (480, 270), (192, 108)]);
        assert!(plan.len() <= MAX_CHAIN_PASSES);
        // Even an absurd source stays inside the cap.
        assert!(plan_chain((16384, 16384)).len() <= MAX_CHAIN_PASSES);
    }

    #[test]
    fn plan_chain_always_ends_at_the_tap_and_shrinks() {
        for src in [
            (0, 0),
            (1, 1),
            (192, 108),
            (640, 360),
            (1280, 720),
            (1366, 768),
            (1920, 1080),
            (1920, 200),
            (2560, 1440),
            (3840, 2160),
            (7680, 4320),
        ] {
            let plan = plan_chain(src);
            assert_eq!(
                plan.last().copied(),
                Some((TAP_WIDTH, TAP_HEIGHT)),
                "{src:?}: chain must end at the tap"
            );
            assert!(
                !plan.is_empty() && plan.len() <= MAX_CHAIN_PASSES,
                "{src:?}"
            );
            let mut prev = (src.0.max(TAP_WIDTH), src.1.max(TAP_HEIGHT));
            for (i, &step) in plan.iter().enumerate() {
                assert!(
                    step.0 <= prev.0 && step.1 <= prev.1,
                    "{src:?} step {i}: {step:?} must not grow from {prev:?}"
                );
                prev = step;
            }
        }
    }

    /// The invariant the golden depends on: every *reduce* step is an exact
    /// 2× (so it stays aligned with the source grid), and the final step's
    /// ratio never drops below 2 — below that a bilinear tap's two-texel
    /// footprint reaches into the neighbouring destination texel and smears
    /// hard edges. See the module doc.
    #[test]
    fn plan_chain_ratios_stay_at_or_above_two() {
        for src in [
            (640, 360),
            (1280, 720),
            (1366, 768),
            (1920, 1080),
            (2560, 1440),
            (3840, 2160),
        ] {
            let plan = plan_chain(src);
            let mut prev = src;
            for (i, &step) in plan.iter().enumerate() {
                let (rx, ry) = (prev.0 as f32 / step.0 as f32, prev.1 as f32 / step.1 as f32);
                assert!(rx >= 2.0 && ry >= 2.0, "{src:?} step {i}: ratio {rx}×{ry}");
                if i + 1 < plan.len() {
                    assert!(
                        (rx - 2.0).abs() < 0.01 && (ry - 2.0).abs() < 0.01,
                        "{src:?} reduce step {i} must be an exact 2×, got {rx}×{ry}"
                    );
                }
                prev = step;
            }
        }
    }

    // -- tap_offset ---------------------------------------------------------

    #[test]
    fn tap_offset_quarter_texel_above_ratio_two() {
        // R = 2: taps land exactly on source texel centres.
        assert_eq!(
            tap_offset((384, 216), (192, 108)),
            [0.25 / 192.0, 0.25 / 108.0]
        );
        // R = 4: exactly between them.
        assert_eq!(
            tap_offset((768, 432), (192, 108)),
            [0.25 / 192.0, 0.25 / 108.0]
        );
        // R < 2 on either axis collapses that axis to a single bilinear tap.
        assert_eq!(tap_offset((240, 216), (192, 108)), [0.0, 0.25 / 108.0]);
        assert_eq!(tap_offset((240, 135), (192, 108)), [0.0, 0.0]);
        // Degenerate destination never divides by zero.
        assert_eq!(tap_offset((1920, 1080), (0, 0)), [0.0, 0.0]);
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
        let bytes = tone.uniform_bytes([0.125, 0.25]);

        assert_eq!(&bytes[0..4], &2.2f32.to_le_bytes());
        assert_eq!(&bytes[4..8], &0.1f32.to_le_bytes());
        assert_eq!(&bytes[8..12], &1.5f32.to_le_bytes());
        assert_eq!(&bytes[12..16], &0.0f32.to_le_bytes());

        assert_eq!(&bytes[16..20], &0.125f32.to_le_bytes());
        assert_eq!(&bytes[20..24], &0.25f32.to_le_bytes());
        assert_eq!(&bytes[24..28], &0.0f32.to_le_bytes());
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
