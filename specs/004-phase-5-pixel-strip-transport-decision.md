# Phase 5 — Pixel-strip output: transport + mapping decision (P5.0.4, W0)

**Status:** decision record. The data model, line-sampling, multi-universe
packer, and live wiring land in the W12 follow-up tasks once this decision
is ratified.

Resolves output strategy **#4** from `004-phase-5.md` ("Pixel-mapped LED
strips and fixture groups") for the single-line strip case driving a WLED
controller. Builds on, and deliberately does **not** modify, the W2
transport (`ArtNetTransport`, `LightingThread`) and the W3 fixture model
(`FixtureGroup`, `build_universe_frame`).

## Context

The operator drives a single continuous LED strip (a WLED / ESP controller,
e.g. Gledopto) laid along an edge of the projected scene. Target scale:
**< 1000 LEDs** at 44 Hz, **microphone (room-sound)** audio input.

The strip's **colour content** is decided in a companion doc,
`004-phase-5-strip-effect-audio-decision.md` (P5.0.5): a **native CPU
effect engine** (palette + generative pattern driven by an audio envelope),
**not** canvas-pixel sampling. This doc covers only **transport + geometry**
(Art-Net, universes, packing) — the parts that are independent of how the
strip gets its colour. Canvas-pixel sampling ("projection and strip as one
scene", roadmap §1.1) is deferred to a later mirror source (see Decision 3).

## Decision 1 — Protocol: Art-Net (not WLED-native DRGB, not DDP)

**Chosen: Art-Net**, reusing the existing `ArtNetTransport` + `LightingThread`.

WLED ingests Art-Net, sACN/E1.31, DDP, *and* its own DRGB realtime UDP
(port 21324). That breadth is the reason to pick the *broadest* target, not
the narrowest:

| Option | Verdict | Why |
| --- | --- | --- |
| **Art-Net** | **chosen** | Already built + tested in W2 (`transport.rs`, `tests/artnet_blackout.rs`). One code path reaches WLED **and** real DMX fixtures, xLights, Resolume, consoles. Specced direction (Phase 5 = Art-Net, Phase 7 = sACN). |
| WLED DRGB (21324) | rejected | WLED-only dead end. Saves nothing the existing Art-Net stack doesn't already provide; would mean a parallel transport for zero reach. |
| DDP | deferred | Materially better only at **thousands** of pixels (single low-overhead packet, no universe fragmentation). Out of scope at < 1000 LEDs. Slots in later as a third `DmxTransport`-style sibling if scale grows. |

**Scale check.** < 1000 LEDs ÷ 170 RGB-pixels-per-universe ≈ **6 universes**,
inside the 16-universe budget the thread already documents and tests against
(`src/lighting/mod.rs` `BYTES_PER_FRAME == 8192`). At 44 Hz that is ~6 small
UDP packets per tick — no fragmentation problem, no reason for DDP.

**WLED-side configuration** (documented for the operator, validated in
P5.12.1): Sync → Realtime → **Art-Net** mode; set the strip's **start
universe** and **start channel** to match the rmap strip; LED count matches
`pixel_count`. WLED falls back to its local effect once realtime frames stop
(the Art-Net timeout), so firmware effects remain the idle behaviour.

**Destination: unicast, not broadcast.** Go-live currently hardcodes
`255.255.255.255:6454` (`src/app.rs` ~L6604), which sprays every node on the
LAN. The strip must target the **controller's IP** via the configurable
Art-Net dest field already added in P5.8.1. Wiring that configured dest into
the Go-live path (instead of the hardcoded broadcast) is part of W12.

## Decision 2 — A new `PixelStrip` entity, not an extended `FixtureGroup`

A pixel strip breaks three `FixtureGroup` assumptions at once. Confirmed in
code:

1. **One colour per group.** `build_universe_frame` (`dmx_frame.rs:53`)
   resolves a single `SampledColor` per `FixtureGroupId` and writes it across
   every fixture. A strip needs a **distinct colour per LED**.
2. **`u8` count + channel.** `fixture_count: u8`, `base_channel: u8`
   (`fixture.rs`) cap at 255 — cannot represent ~1000 pixels.
3. **Single universe.** `universe_id: UniverseId` is one value per group, and
   the writer **drops** any channel ≥ 512 (`dmx_frame.rs:76 break`). A strip
   must **roll over** into successive universes (170 px each).

Shoehorning a strip into `FixtureGroup` would corrupt the tested W3 model and
violate the tasks file's own "don't bundle" rule. Instead, add a sibling:

```rust
pub struct PixelStripId(pub u64);              // mirrors FixtureGroupId

pub enum ColorOrder { Rgb, Grb }               // WS2812 strips are commonly GRB

pub struct PixelStrip {
    pub id: PixelStripId,
    pub label: String,
    // --- transport + geometry (this doc) ---
    pub start_universe: UniverseId,
    pub start_channel: u16,        // 0-indexed DMX start within start_universe
    pub pixel_count: u16,          // up to ~1000; spans multiple universes
    pub color_order: ColorOrder,
    // --- colour content (P5.0.5 doc) ---
    pub content: StripContent,     // Phase 5 MVP: Effect { .. }
}

pub enum StripContent {
    Effect(StripEffectConfig),     // native CPU effect — P5.0.5; Phase 5 MVP
    // Deferred (needs GPU tap P5.4.1/4.2):
    // CanvasLine { uv_start: (f32,f32), uv_end: (f32,f32) },
}
```

Persisted in `Project.pixel_strips: Vec<PixelStrip>` with `#[serde(default)]`
(existing projects load without it). The strip reuses the **tested** transport
pieces: `SampledColor`, `DmxUniverse`, `UniverseFrame`, `LightingThread`. The
*content* (effect engine + audio pipeline) is new and specified in P5.0.5;
only the per-LED *packing* (`build_strip_frames`, Decision 2 below) is new
here.

**Colour order** is in the model because GRB is the classic WLED mapping
footgun: a strip wired GRB but fed RGB shows swapped red/green and is the
first thing that looks "broken" on real hardware.

## Decision 3 — The native-effect path is fully unblocked (no GPU tap)

This reverses the original canvas-mirror framing. A **native effect engine**
generates colour from `(pixel_index, palette, audio/LFO modulator values)` —
it does **not** read the canvas, so it needs **none** of the deferred GPU
tasks (P5.4.1 `LightingTapPass`, P5.4.2 staging-buffer readback). The entire
W12 native path — geometry model, effect engine, audio pipeline, multi-
universe packing, and the live per-frame send loop — is **implementable and
CI-testable today** on the lighting thread, against synthetic audio inputs.

The **canvas-mirror** source (`StripContent::CanvasLine`, sampling the
projection) remains the embodiment of the roadmap's "one scene" thesis and is
the natural *later* addition — but it is **deferred** because it depends on
the GPU lighting-tap. Choosing native-effect for the MVP is therefore both
better-aligned with the operator's stated needs (musical, hands-off) and the
**unblocked** path.

## Out of scope (this decision)

- Non-line strip topologies (perimeter/polyline, matrix/grid) → Phase 7.
- DDP / sACN / DRGB transports (see Decision 1).
- Canvas-pixel sampling (`StripContent::CanvasLine`) → deferred behind the
  GPU tap; tracked but not in the W12 MVP.
- DMX channel rollover *gaps* (strips pack contiguously from `start_channel`;
  partial-universe alignment is not modelled).
- Brightness/gamma correction per-strip (WLED applies its own; revisit only
  if hardware shows banding).

## Acceptance (rolls up to Phase 5 acceptance criteria)

- An operator wires a WLED controller in Art-Net mode, defines a strip
  (start universe + pixel count + colour order), picks an effect + palette,
  and the strip animates musically to mic input with no further tuning.
- `B` (Blackout) zeros the strip in the same frame as the projector
  (the strip registers as a `LightSubscriber`, same as `FixtureGroup`).
- < 1000 LEDs at 44 Hz holds the show-day frame budget (≤ 6 universes).
