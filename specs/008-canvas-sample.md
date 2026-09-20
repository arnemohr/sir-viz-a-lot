# 008 — CanvasSample: LEDs lit by the projection (the GPU lighting tap)

**Status:** ratified 2026-09-20 (Arne: canvas + master tone · per-fixture Extend/Black edge mode + inset · params now, v15 · Lumiverse gaps split: param-shaped halves now, editor-shaped halves follow-up).
**Tasks:** `008-canvas-sample-tasks.md`. Commit prefix `008-T1.n`. Inputs: `007-ui-overhaul-review.md` recommendation 3, `004-phase-5-color-space-decision.md` (superseded in part — see T1.9).

## Context

`FixtureContent::CanvasSample` is the one product promise in rmap that is still a
placeholder: pick it on a strip or panel and the LEDs render a slow grey pulse
(`src/rig/effects/mod.rs:234`). The intent (spec 007 §2/§5.1, README "Rig") is that
each LED takes its colour from the projector image under its stage position — the
"LED‑driving layer" idiom operators know from Resolume/Lumiverse: place fixtures, put a
(masked) layer under them, let pixels drive light. The blocker is the Phase‑5 GPU
lighting tap (`P5.4.1/4.2/4.5`), specced in May for a `FixtureGroup` + lighting‑thread
world that the 007 rig runtime (render‑thread `RigRuntime::tick`) has replaced.

Ratified with Arne (2026‑09‑20):
- Sample **the shared canvas with master tone** (project gamma/brightness/contrast);
  **not** per‑projector RGB matrix / edge blend.
- Outside‑frame behaviour is a **per‑fixture mode** (`Extend` = clamp to nearest edge
  pixel, `Black` = strictly under the LED) **plus** an `inset`.
- **Params now** → schema v14→v15.
- Lumiverse extension (my split, Arne to veto): per‑fixture **`gamma` curve** and a
  **minimal decoupled sampling region** (`offset_x/y`, `scale`) ship now as params; a
  second on‑stage sampling rectangle with handles and a multi‑point curve editor are a
  follow‑up spec. Docs state the idiom ("mask the layer under the LEDs, not the fixture").

Outcome: a strip framing a sculpture glows with the projection beside it — live on the
stage simulator and over Art‑Net — with one frame of latency and no per‑frame GPU stall.

Facts the design rests on (verified): stage‑normalised `PixelPos` **is** canvas UV,
1:1, y‑down (`src/rig/mapper.rs:58-63`, `src/ui/stage/rig.rs:241-246`); `warp_rt` is the
single shared post‑warp **pre‑gamma** canvas and already has `COPY_SRC`
(`src/app.rs:3247-3253`); passes 1‑4 end at `queue.submit` right after the compositor
(`src/app.rs:4076-4088`); `tick_rig` runs in the output‑window redraw **before** render
(`src/app.rs:5436-5442`), so a one‑frame‑old tap is natural; `wgpu::Device` is
`Clone + Send + Sync`; wgpu 29 has `CommandEncoder::map_buffer_on_submit` and
`PollType::Poll`; the crate exposes only a partial `render` module in `src/lib.rs:38-48`
(tests reach new render code only through it).

## Architecture (two halves, one seam)

```
render thread, output-window RedrawRequested (per frame)
  tick_rig ─► canvas_tap.collect(device)  ── poll(Poll) · settle ring · memcpy newest Mapped slot ──► Option<Arc<CanvasTap>>
           ─► rig_runtime.tick(&rig, &input, tap.as_deref())   ← the seam
  render_m5_pipeline: passes 1-4 … compositor → warp_rt
           ─► canvas_tap.record(encoder, ToneParams::master_of(project))   ← 192×108 box-filtered, tone-mapped pass
                 + copy_texture_to_buffer(tap_tex → ring slot) + map_buffer_on_submit
           ─► queue.submit  (passes 5-6 per output unchanged)
```

**Seam type** — `src/rig/tap.rs` (ungated; imports nothing from `crate::lighting`):
```rust
pub struct CanvasTap { pub width: u32, pub height: u32, pub rgba: Vec<u8> /* tight RGBA8, top-left, display bytes */, pub seq: u64 }
impl CanvasTap { pub const WIDTH: u32 = 192; pub const HEIGHT: u32 = 108;
  pub fn new_black(w,h) / solid(w,h,Rgb) / is_empty(); pub fn pixel(&self, x: i32, y: i32) -> Rgb /* clamped */;
  pub fn sample_bilinear(&self, uv:[f32;2]) -> Rgb; pub fn sample_box(&self, uv, radius: u8) -> Rgb; }
```
Producer contract: `None` only before the first rendered frame; afterwards always the
latest tap (a gap would flash the grey pulse). Consumer never caches a stale tap.

### GPU half — `src/render/canvas_tap.rs` + `src/render/shaders/canvas_tap.wgsl`
- **Resolution 192×108** (= `THUMB_W/H`): rows are 768 B = 3×256 → tight mapped buffer,
  no repack; ~1.9 texels per LED on a full‑width 100‑px strip; later reusable for the cue
  thumbnail and the (currently blackout‑blind) Perform output feed.
- **Shader**: 6‑vertex quad (as `feedback_blit.wgsl`/`gamma.wgsl`), fragment does an
  `N×N` grid of `textureSampleLevel(.., 0.0)` (bilinear) with
  `N = clamp(ceil(max(src_w/192, src_h/108)), 1, 8)` (≤ 64 reads/texel, ~1.3 M reads at
  1080p ≈ 20–40 µs), then the 4‑line master tone from `gamma.wgsl:45-49`
  (`pow(c, 1/gamma) * contrast + brightness`), alpha forced to 1. Uniform: tone vec4 +
  dims vec4, `write_buffer` only on change.
- **Format**: `tap_format_for(surface) = if surface.is_srgb() { Rgba8UnormSrgb } else { Rgba8Unorm }`
  → bytes equal what the projector framebuffer holds (a 50 % grey canvas reads ≈188, not 128);
  always RGBA order (no BGRA swizzle needed).
- **Readback ring**: 3 slots × 82 944 B (`MAP_READ | COPY_DST`, allocated once),
  pure `RingState { Free → InFlight → Mapped|Failed → Free }` with `Arc<AtomicU8>` per
  slot written by the `map_buffer_on_submit` callback; `record()` acquires a Free slot or
  skips the frame (warn once after 60 skips); `collect()` = `device.poll(PollType::Poll)`
  (never `Wait`, never panic) → consume newest Mapped (memcpy into `latest`, reusing the
  `Arc` allocation when the UI released it) → unmap only Mapped slots, free Failed ones.
- **Always run** (≈ <100 µs/frame all‑in); no `project.rig` gate.
- **State**: `CanvasTapPass` owned by `EditingState.canvas_tap` (next to `rig_runtime`,
  `src/app.rs:519-523`); built in `init_render_graph` after `make_warp_render_target`
  (`:2053`); `rebind(src_view)` in `resize_m5_gpu` after `warp_rt_view` is replaced
  (`:3268`); `&mut` param of `render_m5_pipeline` (`:3718-3743`), `record` called between
  `compositor.composite` and `queue.submit` (`:4076-4088`, inside `panic_restore`);
  `ControlPanelInputs.canvas_tap: Option<Arc<CanvasTap>>` (`src/windows/control_panel.rs:293`).
- Blackout/freeze/test‑pattern branches don't render → no new tap; `collect` still runs
  every frame so the ring never wedges; `latest` stays (rig zeroes itself on blackout).

### Rig half — `src/rig/tap.rs` sampler, `runtime.rs`, schema v15, UI
- **Schema**: `CanvasSample { #[serde(default)] params: HashMap<String,f32> }` mirroring
  `Effect`; `edge` encoded as a 0/1 float (precedent: `breathe.rs` `shape`). Migration
  `migrate_v14_to_v15_canvas_sample_params` (JSON level, `"CanvasSample"` string →
  `{"CanvasSample":{"params":{}}}`) **must also walk `cues[*].snapshot.rig.fixtures[*]`**
  — `restore_scene` deserialises snapshots without `migrate()` (`src/project/mod.rs:310`).
  `CURRENT_SCHEMA_VERSION = 15`; `0..=13` arm → `0..=14`; demos resaved via the
  `#[ignore]` helper in `tests/demo_media.rs`.
- **Params** (`CANVAS_SAMPLE_PARAMS: &[ParamDesc]`, auto‑rendered by the existing slider loop):

  | key | range | default | meaning |
  |---|---|---|---|
  | `inset` | −0.5…0.5 frame | 0 | rigid shift of all sample points along the fixture's inward unit vector (strip: its normal toward stage centre; panel: toward centre) |
  | `edge` | 0/1 | 0 Extend | `Extend` clamps UV; `Black` → black when the (inset‑shifted) centre point is outside `[0,1]²` |
  | `offset_x`,`offset_y` | −1…1 frame | 0 | decoupled sampling region: translate sample pattern |
  | `scale` | 0.1…3 | 1 | scale sample pattern about the fixture centre (`p' = c + (p−c)·scale + offset`, then inset) |
  | `spread` | 0…3 texels | 0 | 0 = bilinear; r≥1 = `(2r+1)²` box at nearest texel, clamped |
  | `saturation` | 0…2 | 1 | luma‑preserving mix `Y + (c−Y)·s` (Rec.709 weights), clamped — extrapolates above 1, no HSV brightness jump |
  | `gain` | 0…4 | 1 | byte‑space multiply, clamp |
  | `gamma` | 0.3…3 | 1 | per‑fixture curve: `255·(c/255)^(1/gamma)` after gain (the Lumiverse "curve", minimal form) |
  | `smoothing` | 0…1 | 0 | per‑pixel exponential in f32: `τ = 2 s·s²`, `α = 1−exp(−dt/τ)`; `s=0` instant; first frame snaps; blackout zeroes state |

  Order per pixel: region transform → inset → edge decision → bilinear/box → saturation →
  gain → gamma → clamp → smoothing → quantise. Budget ≈ 60–170 µs/1000 px on top of the
  existing ≈100 µs tick (1 ms budget).
- **Runtime** (`src/rig/runtime.rs`): `tick(&mut self, rig, input, tap: Option<&CanvasTap>)`
  (do **not** change `EffectInput` — 12 construction sites); `CachedPositions.inward`
  (from new `mapper::inward_direction(fixture, STAGE_CENTRE)`, cached with geometry);
  `RigRuntime.smoothing: HashMap<RigFixtureId, Vec<[f32;3]>>` + `last_t_secs` (dt clamped
  ≤0.25 s); three‑way colour branch (blackout → zero + reset state · CanvasSample+tap →
  `sample_fixture` · else `render_content`, grey pulse = no‑tap fallback); eviction
  alongside the positions cache; `RigFrame.tap_dims: Option<[u32;2]>` for the UI status.
  `src/app.rs:868` passes `self.canvas_tap.collect(..).as_deref()`.
- **UI** (`src/ui/inspector/content.rs`): replace the "pending GPU tap" hint with
  `canvas_rows`: `combo_row` for Edge + slider rows for the other params (copy
  `effect_rows`' one‑mutation‑per‑frame loop), status chip `tap live · 192×108` (`LIVE`) or
  "Waiting for the first canvas frame"; `preview_strip` for CanvasSample shows the fixture's
  **actual** colours from `cx.inputs.rig_frame` (truthful; no tap plumbing into UI);
  `source_combo` hover text; browser `content_summary` → `"Canvas"`. Stage: no change.
- **Reuse**: `Params::new` made `pub` (runtime needs it); `rotate_cw` in mapper; the
  `(u·(W−1))` texel convention from `lighting/color.rs`; `primitives::{slider_row, combo_row, chip}`.

## Tasks (spec 008; one commit each; prefix `008-T1.n`; S = Sonnet, O = Opus)

| # | M | Scope | Depends |
|---|---|---|---|
| 008‑spec | — | `specs/008-canvas-sample.md` (this design, incl. the Lumiverse split + follow‑ups) and `specs/008-canvas-sample-tasks.md` | — |
| T1.1 | S | `src/rig/tap.rs`: `CanvasTap`, `EdgeMode`, `CANVAS_SAMPLE_PARAMS`, `SampleParams`, `sample_point/sample_fixture/saturate/smoothing_alpha/inset_point`, tests; `mapper::inward_direction` + tests; `Params::new`; `tick(.., tap)` pass‑through + `None` at all call sites | — |
| T1.2 | S | Schema v15 + migration (incl. cue snapshots) + tests; pattern updates at the 9 match sites; proptest generator (`MutationKind::SetFixtureContent` gains a CanvasSample‑with‑params case); demo resave; `src/project/CLAUDE.md` note | — (parallel with T1.1) |
| T1.3 | S | `src/render/canvas_tap.rs` pure parts (`RingState`, `Settle`, `ToneParams::master_of`, `taps_for`, `tap_format_for`, uniform packing) + tests; `canvas_tap.wgsl`; `pub mod` in `render/mod.rs` + `lib.rs` | T1.1 |
| T1.4 | O | `CanvasTapPass` GPU impl (`new/rebind/record/record_with_timestamps/collect/latest`); headless tests `canvas_tap_golden` (quadrants + 188‑band + 1‑px checker; asserts orientation, encoding ≈188, box filter), `canvas_tap_tone_applied` (γ2.2 → ≈222), `canvas_tap_ring_two_frames`, `canvas_tap_non_srgb_source`; `tests/golden/canvas_tap.png` + README row | T1.3 |
| T1.5 | O | Runtime wiring: `CachedPositions.inward`, smoothing state, three‑way branch, eviction, `tap_dims`, perf‑test phase (`spread: 3`, still < 1 ms), runtime tests (solid tap paints all; no tap → grey; smoothing converges/snaps/resets on blackout; eviction) | T1.1, T1.2 |
| T1.6 | O | `app.rs` wiring: `EditingState.canvas_tap`, `RenderGraph`, `assemble_editing_state`, `resize_m5_gpu` rebind, `render_m5_pipeline` param + `record` call, `tick_rig` `collect` + hand‑off with the producer‑contract comment, `ControlPanelInputs.canvas_tap` | T1.4, T1.5 |
| T1.7 | S | UI: `canvas_rows`, status chip, `preview_strip` live path + `preview_cells` tests, combo hover, browser label | T1.5 |
| T1.8 | S | `perf_canvas_tap_overhead` in `tests/perf_frame_budget.rs` (`TIMESTAMP_QUERY`‑gated, p50 < 150 µs, skip path prints) | T1.4 |
| T1.9 | S | Docs: `src/render/CLAUDE.md` (4b in the graph order; never `Wait`; never unmap non‑Mapped), `src/rig/CLAUDE.md` (wired), `README.md` Rig ("LED‑driving layer" idiom + params), glossary entry, `CHANGELOG.md`, `specs/004-phase-5-tasks.md` P5.4.x superseded notes, decision‑doc addendum, `specs/007-ui-overhaul-review.md` fallback list | T1.6, T1.7 |
| T1.10 | O | Acceptance tour + review note (below) | all |

Parallelism: T1.1 ∥ T1.2 → T1.3 ∥ T1.5 → T1.4 → T1.6 → T1.7 ∥ T1.8 → T1.9 → T1.10.
Shared‑file rule from 007 stands: hand‑built blobs / plain `git commit` on `app.rs`, tracker.

Follow‑ups recorded in the spec (not this round): on‑stage second sampling rectangle
with handles; multi‑point curve editor; `+ Add layer ▾ → LED driver layer…`; cue thumbnail
+ Perform feed reading the tap (blackout‑correct); summed‑area table if large footprints
are wanted; Luma/Chroma key nodes can now be evaluated from the same tap.

## Verification

- `make ci` (fmt, clippy `--all-features -D warnings`, nextest, doctests) and
  `cargo check --no-default-features --all-targets` green after every task.
- `make test-gpu` green: new goldens pass; numeric asserts (188 / 222 / 128) prove
  encoding, tone and the non‑sRGB path; ring test proves no buffer reuse while pending.
- Perf: `cargo test --release --lib rig_tick_1000px_under_1ms -- --ignored` still < 1 ms
  with a CanvasSample phase; `perf_canvas_tap_overhead` p50 < 150 µs GPU.
- Migration: a v14 project containing a `"CanvasSample"` fixture **and** a cue saved with
  it loads, recalls the cue, and re‑saves as v15; demos load with no critical audit findings.
- Driven tour (`tools/uidrive-focused.sh`): `led-wall` demo → set Strip A to `Canvas
  sample` → stage pixels take the facade's colours within one frame; `Edge=Black` on a
  strip moved outside the frame goes dark, `Extend` shows the edge colour; `inset 0.1`
  visibly shifts the sampled band; `gamma`/`gain`/`saturation` respond; `smoothing 0.5`
  de‑flickers a cue crossfade; `B` blacks out LEDs in the same frame; with a `127.0.0.1`
  dest the Art‑Net bytes follow (loopback test extended in `tests/rig_blackout.rs` style).
  Save captures `specs/screenshots/2026-09-2x-v5-canvas-{live,edge,inset}.jpg`.
- Resize the control window / change output resolution while a CanvasSample fixture is
  live: no panic, `seq` keeps advancing (trace log), colours continue.
