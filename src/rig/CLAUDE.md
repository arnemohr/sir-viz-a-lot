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

## Odds and ends

`rig::color::Rgb(u8, u8, u8)` is tuple fields (not `r`/`g`/`b`) since
effects/mapper pass it positionally; its own module so `mapper.rs` and
`effects/mod.rs` (concurrent tasks) share one type. `runtime::ACTIVITY_WINDOW`
(2s) is the net activity LED / Universe-chip staleness threshold, not a
rate control. `mapper.rs`/`effects/` are pure — test as such, no GPU/egui;
`net.rs` uses a loopback `UdpSocket` (bind a second socket on `127.0.0.1`,
send, assert the received `ArtDmx` bytes), same as `tests/artnet_blackout.rs`.

## Not wired yet

- **`FixtureContent::CanvasSample`** — the GPU lighting tap (P5.4.x) isn't
  built; renders a placeholder slow grey pulse (`ui/inspector/content.rs`).
- **`MaskNode::LumaKey`/`ChromaKey`** — evaluate as "no mask" everywhere
  (`render/sdf.rs`); they need the rendered frame, not just geometry.
