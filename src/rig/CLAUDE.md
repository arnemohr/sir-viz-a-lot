# `src/rig/` — LED strips/panels as a first-class stage object

## Data vs. runtime vs. UI

- **Data** (`schema.rs`) — `Rig { universes, fixtures }`, plain serde,
  loaded unconditionally (no feature gate): `Project.rig` must deserialise
  regardless of which cargo features are on.
- **Runtime** (`mapper.rs`, `effects/`, `runtime.rs`, `net.rs`) — pure
  functions: data → pixel colours → DMX bytes, plus the Art-Net UDP send
  loop. Never import `crate::lighting` (feature-gated); `runtime.rs`'s
  bridge to `UniverseFrame`/`LightingThread` is the one place both worlds meet.
- **UI** — `ui/inspector/{fixture,content,universe}.rs`, `ui/browser/rig.rs`,
  `ui/stage/rig.rs` — see `src/ui/CLAUDE.md`'s two Rig recipes.

## Coherence rules

- **Placement is stage-normalised** — `Placement.pos`/`size` are `0..1`,
  y down; the stage draw and the DMX packer share one geometry.
- **Wiring order = address order** — `mapper::pixel_positions` returns
  pixel centres in wired order (serpentine/progressive panels,
  forward/`reverse` strips); `build_rig_frames` addresses the wire in that
  same order. Disagree here and the simulator lies about which pixel is which.
- **170 px/universe (RGB), 128 px/universe (RGBW)** — a pixel never
  straddles a universe boundary; rollover starts a fresh one instead of
  splitting (`channel_layout`'s tests pin both thresholds).
- **Colour order applies at pack time, not content time** — effects and
  `FixtureContent` always produce `Rgb` in RGB order; `ColorOrder` reorders
  bytes only inside `build_rig_frames`. Never bake it into an effect.
- **`FixtureContent::CanvasSample` LEDs sample the canvas with master tone**
  (spec 008) — the render-thread `CanvasTapPass` (`src/render/CLAUDE.md`
  4b) hands `RigRuntime::tick` a `CanvasTap`: a tight RGBA8 192×108
  snapshot of the shared canvas, *post* master tone (gamma/brightness/
  contrast), one frame old. `PixelPos` **is** canvas UV, 1:1, y-down — the
  same stage-normalised space `Placement` already uses, so no extra
  mapping step exists to get wrong. The tap enters through `tick`'s third
  argument (`Option<&CanvasTap>`); `render_content`'s slow grey pulse is
  the **no-tap fallback only** (pre-first-frame, or a `CanvasSample`
  fixture with `tap: None` in a test) — it is not the steady-state
  behaviour any more. Per-pixel order (`src/rig/tap.rs::sample_fixture`):
  region transform (`offset_x/y`, `scale`) → inset (shift along
  `mapper::inward_direction`) → edge decision (`Extend` clamps UV,
  `Black` zeroes when the inset-shifted centre is outside `[0,1]²`) →
  bilinear/box sample (`spread`) → saturation → gain → gamma → clamp →
  smoothing → quantise. Smoothing state (`RigRuntime.smoothing:
  HashMap<RigFixtureId, Vec<[f32; 3]>>`) lives on `RigRuntime`, not the
  fixture — it is per-pixel exponential state keyed by fixture id,
  zeroed (`fill([0.0; 3])`, not removed) on blackout so releasing
  blackout ramps up from black at `tau` rather than snapping back to the
  pre-blackout colour, and evicted alongside the positions cache when a
  fixture is removed or stops being `CanvasSample`.

## Odds and ends

`rig::color::Rgb(u8, u8, u8)` is tuple fields (not `r`/`g`/`b`) since
effects/mapper pass it positionally; its own module so `mapper.rs` and
`effects/mod.rs` (concurrent tasks) share one type. `runtime::ACTIVITY_WINDOW`
(2s) is the net activity LED / Universe-chip staleness threshold, not a
rate control. `mapper.rs`/`effects/` are pure — test as such, no GPU/egui;
`net.rs` uses a loopback `UdpSocket` (bind a second socket on `127.0.0.1`,
send, assert the received `ArtDmx` bytes), same as `tests/artnet_blackout.rs`.

## Not wired yet

- **`MaskNode::LumaKey`/`ChromaKey`** — evaluate as "no mask" everywhere
  (`render/sdf.rs`); they need the rendered frame, not just geometry. Spec
  008's `CanvasTapPass` now produces exactly that (a CPU-readable frame
  snapshot each frame), so both nodes are unblockable via the same tap
  whenever someone picks the task up — no new GPU plumbing required.
