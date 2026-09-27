# 009 — Generative patterns: code-driven, clock-driven, endless LED content

**Status:** implemented except hardware acceptance (2026-09-23; Phases 1–5 shipped, open items in
`009-generative-patterns-review.md`). Ratified 2026-09-22 (Arne: CPU `StripEffect` + geometry home · LED gamma is a
per-fixture pack-time transfer, `2.2` for new fixtures, `1.0` for migrated). **Re-scoped
2026-09-22** after Phase 1 landed (Arne: a **GPU shader pattern system is the primary path** —
patterns render as a visible canvas layer that LEDs pick up, like Resolume · user-authored WGSL
files with hot reload · per-layer "LEDs only" flag · CPU path kept as secondary · one pattern per
layer, mixed by the compositor). See D1 (amended) and D5–D9; phases re-numbered in §Phases.
**Tasks:** `009-generative-patterns-tasks.md`. Commit prefix `009-T<phase>.<n>`.
**Inputs:** `007-ui-overhaul.md` §5.2 (strip-effect registry), `008-canvas-sample.md` (tap, LED
colour path), `004-phase-5-strip-effect-audio-decision.md` (operator feel: energy-following, slow,
hands-off all night), `roadmap.md` §1.1/§11 (no generic shader editor; transports are not sources),
the 2026-09-22 WLED bring-up session (sRGB bytes on linear LEDs read washed-out and bluish).

## Context

rmap can already generate LED content two ways: the CPU `StripEffect` registry
(`src/rig/effects/`, seven 1D effects, eight palettes, pure and unit-tested) and the GPU
`FxLayer` presets sampled onto fixtures through the 008 canvas tap. Neither is a *pattern
framework*: a `StripEffect` sees only `(index, count)` and cannot draw a centred spiral across
a strip placed on the stage plan, a palette *wraps* at 1.0 so a black→amber ramp flashes
black at its end, there is no loopable/endless noise, no shared coordinate helpers, no
loop-phase notion, and nothing between an effect's `Rgb` and the wire linearises for LEDs, so
every pattern is authored against display gamma and looks pale on hardware.

Goal: patterns are code, driven by the show `Clock`, run endlessly (no loop points, cuts or
reversals), are cheap and consistent to add (one file + one registry line, params declared once
and picked up by the inspector), and look right on LEDs. The first pattern is an **amber swirl**;
it is the acceptance test of the framework, not the point of it.

Non-goals (roadmap §1.1/§11): Syphon/NDI/Spout output, video export or offline loop render,
a shader graph or free-form shader editor, a second UI for patterns. Recall stays cue snapshots.

## Decisions

**D1 — Home: the CPU `StripEffect` registry, extended with pixel geometry.** Patterns render on
the render thread inside `RigRuntime::tick`, per fixture, into `&mut [Rgb]`, exactly as effects
do today. `EffectInput` gains the fixture's cached stage-normalised pixel positions and frame,
so a pattern is a 2D field `f(position, time, params) → colour` evaluated at each LED. Why not
the GPU `FxLayer` + tap: it costs a projector-canvas layer per pattern, the tap is 192×108 and
one frame late, results are only testable behind `gpu-tests`, and the audio decision doc already
chose "native effect engine, not canvas-pixel sampling" for LEDs. The GPU path stays the way to
light LEDs *from the projection*; a WGSL port of a pattern for the projector canvas is Phase 4. *(Re-scope: superseded by D1 amended — the GPU Pattern layer is Phase 2 and primary.)*
Cost check: `rig_tick_1000px_under_1ms` currently measures 92–145 µs for effects; a swirl is one
`atan2` + one `sin` per pixel, a 3D noise field ~40 flops per pixel, both fit with margin.

**D1 amended (re-scope 2026-09-22) — two homes; GPU is primary.** Phase 1 built the CPU home
above and it stays, as the **secondary** path: strips with no projection near them, zero
latency, no canvas layer. The **primary** path is a GPU `Pattern` layer (D5–D7): the pattern is
rendered onto the canvas like any other layer — visible on the stage and the projector, warped,
masked and blended by the existing compositor — and strips read it through `CanvasSample`
(spec 008). The shared math exists in both languages (`rig/effects/shared` and the WGSL
prelude, D5) and a parity test (T2.7) keeps them from drifting. No new CPU patterns are planned.
*Amended 2026-09-23 (spec 010): the CPU home is primary for stateful, beat-locked strip effects
(`StepEffect`); GPU stays primary for stateless canvas patterns. "No new CPU patterns are
planned" applies to stateless patterns only.*

**D2 — Geometry is additive, the trait does not change.** `EffectInput<'a>` gains
`positions: &'a [PixelPos]`, `frame: FixtureFrame { centre, size, rotation_deg }` and
`stage_aspect: f32`. Existing effects ignore them; patterns must degrade to the 1D
`pixel_pos(i, n)` layout whenever `positions.len() != out.len()` (the inspector's 64-px preview
and unit tests pass an empty slice). A pattern chooses its **space** per fixture: `Fixture`
(local −0.5..0.5 across the fixture's rotated bounding box, aspect-corrected; default, so one
strip is self-contained) or `Stage` (shared field; several strips on the plan form one picture).
`FixtureKind::Group` has no per-pixel stage geometry (`pixel_positions` returns an empty `Vec`),
so a pattern on a Group always takes the 1D degrade path; that is the intended behaviour, not a
gap. `stage_aspect` defaults to `16/9` whenever the output size is still `(0, 0)` (before the
first surface configure) so no caller divides by zero.

**D3 — LED linearisation is a pack-time transfer, per fixture, next to colour order.**
`Patch` gains `transfer: Transfer { gamma: f32 }` (schema v15→v16). `build_rig_frames` maps each
channel through a cached 256-entry LUT `out = round(255·(in/255)^gamma)` before `color_bytes`.
Patterns and effects keep authoring in display space (what the stage simulator shows); the
transfer makes the LED match the simulator. `0 → 0` and `255 → 255` exactly. Migration writes
`gamma: 1.0` for existing fixtures (byte-identical output, no surprise on a show file), while
`Patch::default()` uses `2.2` for new fixtures. The `CanvasSample` `gamma` param stays as an
artistic per-fixture curve; its inverted convention (`^(1/gamma)`) gets a relabel, not a change.
Consequence for tests: `0` and `255` survive any gamma, so the existing wire-byte assertions in
`tests/rig_blackout.rs` are unaffected, but any test that asserts a **mid-range** DMX byte must
set `transfer.gamma = 1.0` explicitly rather than rely on `Patch::default()`. The serde default
(identity) deliberately differs from `Default::default()` (2.2); `src/project/CLAUDE.md`'s
"defaults round-trip to identity" rule is satisfied on the *file* side, which is the side it
protects.

**D4 — Time.** Continuous `t_secs` remains the primary input (endless). A shared `phase(input,
speed, sync)` helper returns `0..1`: free-running `fract(t·speed)` or bar-locked
`fract(bar_index/sync_bars)`, so a pattern can be *phase-periodic* (seam-testable: the frame at
phase 0 equals the frame at phase 1) without ever looping its *appearance* (drift terms such as
endless 3D noise take `t_secs` directly). `Clock` pause and speed multiplier are Phase 5 (re-scoped; was Phase 2) with
their own decision doc, because they interact with BPM-quantised cue firing in `src/transport`.
Params stay `HashMap<String, f32>`; the `Modulator` end state of 007 §5.2 is Phase 5 (re-scoped; was Phase 3).

**D5 — Pattern contract: authors never touch bindings.** A pattern author writes one function,
`fn pattern(p: PatternIn) -> vec4<f32>` (premultiplied RGBA). rmap prepends a **prelude** and
appends the entry points, so the binding contract is fixed for every pattern and validation is
"does `pattern` exist with this signature":
- one uniform, 128 bytes, `@group(0) @binding(0)` (F9; mirrored by a `#[repr(C)]` Rust struct
  whose size and field offsets are unit-tested):
  `time @0, bpm @4, beat_phase @8, bar_phase @12, resolution: vec2 @16, aspect @24, bar_index @28,
  audio: vec4 /* low, mid, high, level — the tick_rig fold, one shared fn */ @32, seed: u32 @48,
  flags: u32 /* bit0 audio active */ @52, _pad @56..64, params: array<vec4<f32>, 4> @64 /* 16 */`;
  `seed` is the 32-bit fold of the layer's `u64` seed (`shared::seed32`, same fn on both sides);
- a 256×2 palette texture per layer (`@binding(1)`, sampler `@binding(2)`), **`Rgba8UnormSrgb`**
  filled with the CPU palette's display bytes — row 0 `Palette::sample_clamped` for `palette(t)`
  (ramps behave as in Phase 1), row 1 the wrapping `Palette::sample` for `palette_wrap(t)` (T2.6:
  a clamped row alone put a hard seam where the last stop wraps to the first). Sampling decodes to linear, patterns compute in **linear light**, the sRGB target
  re-encodes, so a palette byte round-trips (F2). Brightness multipliers are linear on the GPU and
  therefore not byte-equivalent to the CPU `scale_rgb`; parity is pinned at brightness 1;
- the WGSL shared library, a port of `rig/effects/shared`: `stage_uv`/`polar`/`kaleido`,
  `noise3`/`fbm3`/`circle_noise`, `soft_edge`, `phase(speed, sync)`;
- a fixed `vs_main` (fullscreen triangle) and `fs_main` that builds `PatternIn { uv, pos, px, res }`
  and calls `pattern()` (`pos` = 0..1 canvas position, y down). `PatternIn.uv` **is** the CPU `stage_uv` of the pixel centre
  (`((x−0.5)·a/m, (y−0.5)/m)`, `m = max(a, 1)`, y down), so the same pattern maths gives the same
  picture on both paths.
- **Noise parity (F1, T2.0):** WGSL has no `u64`, so the CPU hash (`hash01`, `lattice_grad`) is a
  32-bit integer hash (`lowbias32`) that the prelude ports verbatim; lattice gradient index is
  `hash % 12`, all integer, so CPU and GPU pick the same gradient.
Clock, BPM and audio reach patterns through the uniform — fixing today's FX clock that
carries only `.x` seconds (`src/render/fx_presets.rs`, clock binding 3).

**D6 — Manifest inside the file, no new crates.** Line annotations at the top of the `.wgsl`:
`// @pattern <id> "<Name>"`, `// @description …`, `// @param <key> "<Label>" <min> <max>
<default> [unit]` (at most 16, mapped in declaration order to `params[i / 4][i % 4]`),
`// @palette <id>`. Built-ins live in `src/render/shaders/patterns/*.wgsl`, are
`include_str!`'d, validated by `build.rs` with the prelude prepended, and go through the same
parser as user files — one code path for both. (F8) `build.rs`'s shader loop is non-recursive,
so a **second loop** walks `patterns/`, skips `prelude.wgsl`/`entry.wgsl` by name, and validates
`prelude\nuser\nentry`. That assembly lives in one dependency-free file,
`src/render/patterns/assemble.rs`, which both `build.rs` and the runtime `include!`. `build.rs`
also writes `${OUT_DIR}/pattern_builtins.rs` (an `include_str!` table), so adding a built-in is
adding a file. WGSL text is handed to wgpu as text (F7: double parse accepted, no `naga-ir`).
`PatternRegistry` is an `Arc<RwLock<_>>` shared by audit, inspector and render thread (F16).

**D7 — Pattern layer, schema v17.** `LayerKind::Pattern { pattern_id, params: HashMap<String,
f32>, seed, palette }` — a new variant of the closed enum (honours `src/render/CLAUDE.md`).
Inside it, pipelines are data-driven: a `PatternPipelines` cache keyed by `pattern_id` holds one
pipeline per pattern; **each layer owns its uniform buffer and palette texture**. This avoids the
FX preset bug where every pipeline owns a single params/clock buffer, so two layers on the same
preset render with the last one's params. Rendering reuses FxLayer's per-layer resources and
path (`src/app.rs` FxLayer arm: output-sized texture → Look chain → warp/mask → compositor →
`warp_rt`), full-frame rather than mask-shaped. `LayerKind::FxLayer` is untouched.
- **Every Pattern layer gets a `LayerState`** (F15), even with an unknown `pattern_id` (it
  renders transparent): the frame loop zips `project.layers` with the layer states, so a
  skipped layer (the `Ndi` `continue`) would shift every later layer.
- **Crossfade topology (F3):** two `Pattern` kinds are topology-equal when `pattern_id` matches;
  `interpolate` then blends `params` and snaps `seed`/`palette` at 0.5, and the Pattern arm
  re-uploads the palette texture whenever the id changes. A different `pattern_id` snaps.
- **Mutations (F14):** `SetFxLayerParams` panics on non-FxLayer kinds, so Pattern gets its own
  `SetPatternLayerParams { layer_idx, new, old }` (whole-map Reverse) and
  `SetPatternLayerPalette`; switching the pattern itself is `SetLayerKind` (whole-enum Reverse).
- **Library surface (F19):** `PatternPipelines` / `PatternLayerGpu` are public in
  `rmap::render::patterns` (exported through `src/lib.rs`'s partial render block):
  `PatternPipelines::ensure(device, &PatternEntry)` then
  `PatternLayerGpu::render(queue, encoder, &PatternPipelines, pattern_id, palette_id, dst,
  &PatternUniformValues)` (as shipped in T2.4), usable without `app.rs`, so the
  headless tests and a sibling `perf_four_pattern_layers_within_budget` (the FX perf test builds
  its own pipelines and never calls `render_m5_pipeline`) exercise the real code.

**D8 — Runtime safety for user patterns.** User files come from
`~/Library/Application Support/rmap/patterns/`, watched with the same
`notify-debouncer-full` shape as `src/svg_layer/watcher.rs`. naga becomes a runtime dependency
(same 29.0.3 wgpu already links, so no new code in the binary). On change: a worker thread
parses the manifest, prepends the prelude, runs naga parse + validate + the contract check;
the render thread then creates the pipeline between frames inside an error scope (F5, wgpu 29:
`device.push_error_scope(ErrorFilter::Validation)` returns an `ErrorScopeGuard` — `!Send`,
thread-local stack, dropping it without `pop` discards errors — and `pollster::block_on(guard.pop())`
yields `Option<wgpu::Error>`; `Some` drops the new pipeline before it is ever bound). The worker's
contract check (F6) parses prelude+user, then checks the IR: a function named `pattern` with one
argument of type `PatternIn` returning `vec4<f32>`, and `global_variables.len()` equal to a
prelude-only parse (no extra bindings); then assembles prelude+user+entry and validates again.
Reported lines are `line − prelude_lines`; a line past the user file is a contract error. On any failure
the **last good pipeline keeps rendering**, one toast fires, and the Source inspector shows the
error with line numbers mapped past the prelude. A missing pattern renders transparent and
raises an audit warning. **Reloads are frozen in GoLive and in the Perform workspace** (F12:
`EditingState.pattern_reloads_frozen`, set on Enter/Exit GoLive and the Perform toggle) and queue
until Stop (show-day rule). A per-pattern GPU timestamp warns when a pattern exceeds its budget;
`TIMESTAMP_QUERY` is requested only when the adapter offers it, otherwise the chip is absent (F13).
Today nothing installs an error handler and wgpu's default panics, and `release-show` is
`panic=abort`, so T3.0 installs `device.on_uncaptured_error` (log + toast) at device creation and in
the headless harness *before* any user pattern can reach the GPU (F4).
*As built (Phase 3, 2026-09-23):* the contract check also refuses entry points (`@vertex` /
`@fragment` / `@compute` in the user file) and names a missing `pattern`, a wrong argument and a
wrong return type separately; a naga error whose spans all fall outside the user file is reported
as `contract: …` (line 0). The build pushes **`Validation` and `Internal`** scopes (a backend
shader-compile failure surfaces as `Internal`), and builds *before* registering, so the registry
and the pipeline cache both keep the last good version. The folder can be overridden with
`RMAP_PATTERNS_DIR`; the startup scan registers user files without the GPU, before the project
audit. `pattern_reloads_frozen` is derived every frame (`GoLive || workspace == Perform`) rather
than toggled at each transition site — there are several ways into Perform and none can miss it.
The timing budget is 2 ms per pattern pass; timestamps resolve in their own submit after the frame.
Portability: `LayerKind::Pattern.source_hash` (user patterns only, not written when empty) is
folded into v17, which had not shipped; scene packs embed user pattern sources
(`ScenePackManifest.patterns`), and `install_patterns` validates, refuses built-in ids and keeps a
differing local file.

**D9 — LEDs-only layers, schema v18.** `LayerConfig.outputs: LayerOutputs { projector: bool,
leds: bool }`, both `true` by default (serde default = identity, so every existing show is
unchanged). When any layer differs, a second composite writes `led_rt` and the canvas tap samples
that instead of `warp_rt`; when none differs, nothing changes and no pass is added. (F11)
`Compositor::composite` already takes a layer slice, so the LED composite is a subset call;
`led_rt` is compositor-sized via `make_warp_render_target`, recreated in `resize_m5_gpu`, recorded
before `canvas_tap.record`, and `canvas_tap.rebind` runs only when the tap's source changes. (F10)
The stage image is the projector composite (`register_scene_preview` binds `warp_rt_view`), so an
LED-only layer vanishes from it; the stage draws its outline hatched as a `StageOverlay`.
**Clock (F17, Phase 5):** pause/speed live inside `Clock::elapsed()` (musical time) with a new
`wall_elapsed()`; `TransportState::tick` gets its delta from the same clock instead of the
hardcoded `1/60`. **Modulator params (F18, Phase 5):** MIDI-learn targets the closed
`ModulatorField`, so it gains `LearnTarget::{PatternParam, FixtureParam}`; strip effects resolve
into a scratch map on `RigRuntime` (no per-frame allocation).

**Roadmap note.** `roadmap.md` §11 keeps "deep generic shader graph authoring" deprioritised.
WGSL pattern files with a fixed contract are *named presets with source*, not a graph editor;
that clarification is recorded in §11.

## Architecture

GPU path (primary, Phases 2–4):

```
pattern files ─┬─ built-ins: include_str!, build.rs-validated
               └─ user: patterns folder → watcher → worker (manifest · prelude · naga · contract)
                        → render thread: error-scoped pipeline, last-good fallback        (Ph 3)
PatternRegistry ─► PatternPipelines (per pattern_id)  +  per-layer uniform + palette     (Ph 2)
render_m5_pipeline, per Pattern layer:
   pattern pass → layer texture → Look chain → warp/mask → compositor ─► warp_rt ─► outputs
                                                           └─(LEDs-only layers)─► led_rt   (Ph 4)
canvas_tap samples led_rt if present, else warp_rt ─► CanvasSample fixtures ─► transfer ─► DMX
```

CPU path (secondary, Phase 1 — unchanged):

```
app.rs frame assembly ── EffectInput { t_secs, beat_phase, bar_phase, bpm, audio, seed,
                                       positions, frame, stage_aspect }        (T1.2)
   └► RigRuntime::tick ── per fixture: cached positions → per_fixture input → render_content
          └► StripEffect::render(input, params, palette, out)       patterns live here
                 uses src/rig/effects/shared/{coords,noise,phase}.rs               (T1.1)
                 uses Palette::sample_clamped for ramps, sample for cycles         (T1.3)
   └► build_rig_frames ── transfer LUT (gamma) → color_bytes (colour order) → DMX   (T1.5)
   └► RigArtNet::send (unchanged)          stage simulator draws slot.colors (unchanged)
```

### Shared library — `src/rig/effects/shared/`
- `coords.rs`: `local_uv(pos, frame, stage_aspect) -> [f32;2]` (inverse of `Placement`: translate,
  rotate by `−rotation_deg` using the mapper's y-down convention, divide by size, correct aspect so
  a circle is a circle on the wall); `polar(uv) -> (r, theta)`; `kaleido(theta, n)`;
  `soft_edge(x, width)` (built on the existing `smoothstep`). Pure, `#[inline]`, tested against
  worked examples (a 90° rotated strip; a pixel at the frame corner → `(±0.5, ±0.5)`).
- `noise.rs`: deterministic gradient noise, no new crates: `noise3(p: [f32;3], seed) -> f32` in
  `−1..1` (hash-based gradients from the existing `hash01`), `fbm3(p, octaves, seed)`, and
  `circle_noise(phase, radius, seed)` = `noise3` sampled on a circle in the xy-plane so `phase 0`
  and `phase 1` coincide exactly (loopable). Tests: range, determinism, seam equality at
  `phase ∈ {0, 1}`, continuity (`|n(p) − n(p+ε)| < k·ε`).
- `phase.rs`: `Sync` (free / 1, 2, 4, 8 bars), `phase(input, speed_cps, sync) -> f32`,
  `bar_index(input)`. Tests: free phase at `t = 0, 1, 2` with `speed = 1.0` is exactly `0`;
  bar-locked phase ignores `speed`.
- `mod.rs` re-exports; `pixel_pos`, `hash01`, `smoothstep`, `hsv_to_rgb`, `lerp_rgb` stay where
  they are (`effects/mod.rs`) and are re-exported, so nothing moves.

### Palettes — `src/rig/effects/palettes.rs`
Add `amber`: `(0.0, #000000) → (1.0, #FFB000)`. Add `Palette::sample_clamped(t)` (clamp instead
of wrap) for intensity ramps; `sample` (wrapping) stays for hue cycles. Test both on `amber`:
`sample_clamped(1.0) == #FFB000`, `sample(1.0) == #000000` (documents the trap).

### Pattern contract (doc comment on `StripEffect`, enforced by the shared test in `mod.rs`)
Pure; deterministic for equal inputs; no per-frame allocation; never panics for any `out.len()`
including 0 and for `positions` of any length; degrades to 1D when geometry is absent; produces
exact `Rgb(0,0,0)` where the palette position is 0; authored in display space (no gamma inside).

### First pattern — `src/rig/effects/amber_swirl.rs`, id `amber_swirl`
Field: `theta' = theta·arms + twist·2π·r − 2π·phase` (`twist` in turns per unit radius — as landed in T1.4; plain `twist·r` gave too weak a spiral over `r ≤ 0.5`), `v = 0.5 + 0.5·cos(theta')` shaped by
`soft_edge(v, edge)`, optional distortion `r += distort·fbm3([uv, t_secs·0.05], 2, seed)` (endless,
not phase-locked, so the loop-seam test runs with `distort = 0`), colour =
`palette.sample_clamped(v)·brightness` (`scale_rgb` becomes `pub(crate)`). One direction only,
constant angular speed. Seam exactness rests on the field reading time **only** through `phase`
(which is `fract(t·speed)`, exactly `0.0` at `t = 0` and `t = 1` for `speed = 1.0`); with
`distort = 0` the pattern must not touch `t_secs` at all, or `cos(x)` vs `cos(x − 2π)` rounding
breaks byte-identity.
Params (`ParamDesc`, picker order): `speed` cyc/s `0..2` (default `0.1`), `sync` `0..4` (0 = free,
1..4 = 1/2/4/8 bars), `arms` `1..8` (2), `twist` `−6..6` (2.0), `edge` `0.02..1` (0.5),
`brightness` `0..1` (1.0), `distort` `0..0.5` (0), `space` `0..1` (0 = fixture, 1 = stage).
Default palette for the pattern: `amber`. Rotation per loop = `360°/arms` by construction.

### Transfer — `src/rig/schema.rs`, `src/rig/mapper.rs`, `src/project/migrate.rs`
`Patch { universe, start_channel, color_order, transfer }`, `Transfer { gamma: f32 }` clamped
`1.0..3.0`; `#[serde(default = "legacy_transfer")]` → `gamma 1.0`; `Default` → `2.2`.
`mapper::transfer_lut(gamma) -> [u8; 256]` memoised per distinct gamma inside `build_rig_frames`
(a `BTreeMap<u32 /*gamma bits*/, [u8;256]>` local, fixtures are few). Migration
`migrate_v15_to_v16_patch_transfer` rewrites `rig.fixtures[*].patch` **and**
`cues[*].snapshot.rig.fixtures[*].patch`, idempotent, and (per 008-T1.10's open defect) is the
first migration whose cue-snapshot half runs through `migrate` itself rather than a hand patch:
for each top-level cue whose `snapshot` carries a `schema_version`, replace it with
`migrate(snapshot)?.0`; a snapshot without the field falls back to the v15-style hand patch.
Depth 1 only — a snapshot's own nested `cues` are never restored (`restore_scene` preserves the
live cue list), so migrating them would be wasted work on blobs that grow with every save.
UI: one `slider_row` "LED gamma" under Colour order in `fixture.rs::patch_rows`, hover text
"2.2 for WS2812-class strips; 1.0 if the node applies its own gamma".

### What does not change
`StripEffect` trait, `FixtureContent::Effect` schema, the inspector's generic param rows
(`content.rs`), the browser, the stage overlay, `RigArtNet`, the canvas tap, the closed GPU
`Effect` enum.

## Phases

| Phase | Scope | Status |
|---|---|---|
| 1 | CPU framework, shared library, CPU `amber_swirl`, LED gamma (v16) | Done except the T1.10 strip tour (hardware) |
| 2 | **GPU pattern layer, built-ins** (D5–D7): prelude + WGSL library, manifest parser, `LayerKind::Pattern` (v17), `PatternPipelines`, UI, five built-ins, goldens, GPU/CPU parity, perf | Done except the T2.8 pattern-on-strip check (hardware) |
| 3 | **User patterns + hot reload** (D8): patterns folder, runtime naga, error scopes, last-good fallback, inline errors, GoLive freeze, scene-pack bundling, authoring doc | Done 2026-09-23 (`docs/patterns.md`) |
| 4 | **LEDs-only layers** (D9): `LayerOutputs` (v18), `led_rt`, tap source switch, UI | Done except the LED-only-on-strip check (hardware) |
| 5 | **Control and finish**: `Clock` pause/speed decision doc (applies to the pattern uniform and the CPU `EffectInput`), choice params (`choices=` manifest key + `ParamDesc.choices`), pack-time temporal dither, `Modulator` params for pattern layers and strip effects (v19) | Done 2026-09-23 (`009-clock-time-decision.md`); dither gradient check on the strip pending (hardware) |

The old "Phase 4 — projector port (optional)" is absorbed into Phase 2: the WGSL swirl is a
built-in pattern, and its parity test against the CPU swirl lives in T2.7. The old Phases 2 and
3 are Phase 5. Built-ins for Phase 2: `amber_swirl` (port), `noise_field` (endless fbm),
`plasma`, `palette_orbit` (wrapping palette), `energy_swirl` (audio `level` → brightness, arm
sharpness and an outward push, crossfading to an idle LFO below the gate, per
`004-phase-5-strip-effect-audio-decision.md`). *As built (T2.6):* energy does **not** drive
rotation speed — the uniform carries time, not an accumulated phase, so `phase(time · speed(t))`
jumps by `time · Δspeed` whenever the level moves; audio-driven speed waits for Phase 5's clock.

## Tasks (Phase 1; one commit each; prefix `009-T1.n`; S = Sonnet, O = Opus)

| # | M | Scope | Depends |
|---|---|---|---|
| 009-spec | — | this file + `009-generative-patterns-tasks.md` | — |
| T1.1 | S | `effects/shared/{mod,coords,noise,phase}.rs` + tests (worked examples, seam, continuity, range) | — |
| T1.2 | S | `EffectInput` geometry fields; `FixtureFrame`; runtime passes cached positions + placement + aspect (app.rs computes aspect from the output size, tests use 16/9); `render_content` callers pass empty geometry; shared test "every registered effect renders with and without geometry" | — (∥ T1.1) |
| T1.3 | S | `amber` palette; `Palette::sample_clamped`; tests incl. the wrap-vs-clamp trap | — (∥ T1.1) |
| T1.4 | O | `amber_swirl.rs` + registry line; tests: determinism, seam (`phase 0 == phase 1`, `distort 0`, `speed 1.0`, `t ∈ {0,1}`), black level exactly 0 at `v = 0`, smoothness (`speed 0.05`, consecutive frames differ ≤ 8 per channel), lengths 0/1/60/1000, degrade path, `Fixture` vs `Stage` space differ on an off-centre strip, panel 16×16 centre pixel brighter than corners at `phase 0` | T1.1–T1.3 |
| T1.5 | S | Schema v16: `Transfer`, `Patch.transfer`, `legacy_transfer`, `Default 2.2`, `arb_patch` gains transfer, object-shape test, migration incl. cue snapshots via `migrate`, `CURRENT_SCHEMA_VERSION = 16`, match-site updates, demo resave, `src/project/CLAUDE.md` v16 note | — (∥ T1.1) |
| T1.6 | O | `mapper::transfer_lut` + application in `build_rig_frames` before `color_bytes`; tests: identity at 1.0, `0→0`/`255→255` at 2.2, `128→56` at 2.2, LUT memoised (one build per distinct gamma), Art-Net loopback bytes (`tests/rig_blackout.rs` style) show the curve | T1.5 |
| T1.7 | S | UI: "LED gamma" `slider_row` in `patch_rows` with hover text; `CanvasSample` gamma slider relabelled "Curve (↑ brighter)" with hover explaining `^(1/γ)`; pattern appears in the content picker with no UI change (there is no egui test harness, so assert at the registry level: `find("amber_swirl").params()` lists `sync` and `space` with sane ranges) | T1.4, T1.5 |
| T1.8 | S | Perf + golden: `rig_tick_1000px_under_1ms` gains an `amber_swirl` phase (`distort 0.3`, still < 1 ms in release); CPU golden `tests/pattern_golden.rs` renders the swirl on a 64×36 panel at `phase 0` to `tests/golden/amber_swirl_panel.png` with a CPU `image`-crate compare and `UPDATE_GOLDEN=1` (mirror `headless_gpu.rs::assert_image_matches`, ungated) | T1.4 |
| T1.9 | S | Docs: `src/rig/CLAUDE.md` (pattern contract, geometry in `EffectInput`, transfer at pack time next to colour order, "authored in display space"), README Rig section, glossary (`Pattern`, `Transfer`), `CHANGELOG.md`, `007-ui-overhaul.md` §5.2 pointer to 009, `docs/show-day-checklist.md` line "LED gamma 2.2 unless the node does gamma" | T1.6, T1.7 |
| T1.10 | O | Acceptance tour on the WLED strip + review note `009-generative-patterns-review.md` (below) | all |

Parallelism: T1.1 ∥ T1.2 ∥ T1.3 ∥ T1.5 → T1.4 ∥ T1.6 → T1.7 ∥ T1.8 → T1.9 → T1.10.
Shared-file rule from 007/008 stands: hand-built blobs / plain `git commit` on `app.rs` and the tracker.

## Verification

- `make ci` and `cargo check --no-default-features --all-targets` green after every task.
- Seam: `amber_swirl` frame at `t = 0` and `t = 1` (`speed 1.0`, `distort 0`) byte-identical;
  `circle_noise(0) == circle_noise(1)` exactly.
- Black level: with palette `amber`, every pixel where `v = 0` is `Rgb(0,0,0)` before the
  transfer and byte `0` on the wire after it (loopback test), at every gamma.
- No flicker: at `speed 0.05` no channel changes by more than 8 between consecutive 60 Hz
  frames; with `distort 0.3`, by more than 16. Determinism test proves no hidden state.
- Perf: `cargo test --release --lib rig_tick_1000px_under_1ms -- --ignored` < 1 ms with the
  swirl phase; `perf_frame_budget` unchanged (no GPU work added).
- Migration: a v15 show with a strip and a cue loads, recalls the cue, resaves as v16 with
  `transfer.gamma 1.0` on every fixture and identical Art-Net bytes to before; a new fixture in
  the same show gets `2.2`.
- Hardware tour (300 px WS2812 on WLED, start universe 1, Multi RGB, realtime gamma disabled):
  `amber_swirl` default params → centred bands move outward in one direction at constant speed,
  no dark seam, no twitch; `sync 2` → bands land on the downbeat after a tap-tempo; `arms 4`
  halves the rotation per loop; LED gamma `1.0` vs `2.2` side by side with the stage simulator
  → `2.2` matches the simulator, `1.0` reads pale/bluish; `space 1` with two strips on the plan
  → one spiral across both; `B` blacks out in the same frame. Captures
  `specs/screenshots/2026-09-2x-v6-swirl-{live,gamma,stage}.jpg`.
- Review note lists open defects and confirms the Phase 2 (GPU pattern layer) start.

### Verification — Phases 2–4 (GPU path)

- `make ci` and `make test-gpu` green after every task; `build.rs` rejects a broken built-in.
- Goldens: one headless golden per built-in at 256×144 (`tests/pattern_gpu.rs`,
  `tests/golden/pattern_<id>.png`, `UPDATE_GOLDEN=1`); `amber_swirl` GPU vs CPU at 192×108 per-channel max diff ≤ 4 — the pattern
  pass rendered directly into a 192×108 `Rgba8UnormSrgb` target (no warp, no tap), brightness 1,
  distort 0, master tone identity, CPU side = `amber_swirl` on a 192×108 panel in `Stage` space.
- Uniform layout: `size_of::<PatternUniform>() == 128` and every field offset pinned by a test.
- Noise parity: `noise3`/`fbm3`/`circle_noise`/`phase` WGSL vs CPU on 64 points within 1e-3.
- Crossfade: `snapshots_topology_pattern_params_interpolate` (same id → interpolates, params
  blend; different id → snaps).
- Uncaptured errors (T3.0): an induced validation error outside any scope logs and the frame
  continues.
- Regression: two Pattern layers with the same `pattern_id` and different params render
  different images in one frame.
- Perf: four Pattern layers at 1280×720 in the sibling `perf_four_pattern_layers_within_budget`
  (same warp → composite → 2 outputs tail as `perf_four_fx_layers_within_budget`, p99 ≤ 16.6 ms;
  perf gates serialised in one nextest test group).
- Hot reload: saving a valid user file swaps the pipeline within one second; saving a broken one
  keeps the last good image, shows the error line in the inspector, never panics (a test drives
  `validate_pattern` with the broken sources and asserts the mapped line numbers); a reload
  during GoLive is deferred until Stop.
- LEDs-only: with one LED-only layer, tap bytes differ from the projector frame; with none, the
  tap reads `warp_rt` and the frame adds no pass.
- Hardware: a Pattern layer on the stage, a strip on `CanvasSample` under it on the 300 px WLED
  strip, LED gamma 2.2; the strip shows the pattern slice under it, one frame late.

## Review 2026-09-22 (pre-ratification, against the code)

Verified in the repo: `RigRuntime::tick` has `slot.positions` before it renders colours;
`EffectInput<'a>` already carries a lifetime; `Palette::new` takes arbitrary stops; `color_bytes`
is the single pack-time colour step; `image` is a regular dependency; `migrate` is a pure
`Value → Result<(Value, _)>`; `arb_patch` exists; `Group` has no positions; there is no egui test
harness; `tests/rig_blackout.rs` asserts only `0`/`255` bytes. Folded into the text above:
`Group` → 1D degrade, `stage_aspect` zero-size default, mid-byte tests pin gamma 1.0, snapshot
migration depth/fallback, `scale_rgb` visibility, seam exactness rule, T1.7 test shape.

Decided by Arne (2026-09-22):
- **`Default` 2.2 vs serde 1.0 on `Patch.transfer`** stands — the one deliberate divergence in
  the repo between the two defaults. New fixtures look right on hardware; migrated shows keep
  their bytes.
- **Transfer is per fixture**, next to colour order, so mixed strip types on one node work.
- **Home is the CPU `StripEffect` registry with geometry** (D1); no GPU twin in Phase 1.
- **Phase 2 kept all four control items** (clock pause/speed, combo params, dither, `energy_swirl`). *Re-scope:* they moved to Phase 5; `energy_swirl` became a Phase 2 GPU built-in.
- Breadth of the additive edits (35 `Patch { .. }` + 12 `EffectInput { .. }` literals) accepted.

## Review 2026-09-23 (re-scope, against the code)

Nineteen fixes (F1–F19) folded into D5–D9 and the tracker. Orchestrator decisions: do the
32-bit hash port now (T2.0; sparkle/noise output changes accepted, Phase 1 not yet committed);
Pattern topology rule as F3; WGSL text to wgpu, no `naga-ir`; stage stays the projector
composite with LED-only layers as a hatched outline; `TIMESTAMP_QUERY` only when offered. New
tasks T2.0 (hash port) and T3.0 (uncaptured-error handler); T3.4 split into T3.4a (freeze) /
T3.4b (timestamps); T5.4 split into T5.4a (v19 schema + `{"Static": x}` migration incl. cue
snapshots via `migrate_with` + per-frame resolve) / T5.4b (bindings UI + MIDI-learn).

## Follow-ups recorded here, not in this round
An `Aspect`-aware stage (today `stage_aspect` comes from the output size; a stage that is not the
projector canvas needs its own); a pattern stack inside one layer (rejected for now: one pattern
per layer, the compositor mixes); FX-preset per-layer buffers (the shared params/clock buffer
bug in `fx_presets.rs` is avoided for patterns, not fixed for FX presets); pattern presets if
cues fall short; `LumaKey`/`ChromaKey` from the tap (unrelated, still open from 008).
