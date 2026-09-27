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
- **`Rows` is one wire, several runs** (spec 010 §A2, 010-T0.3) —
  `FixtureKind::Rows { rows: Vec<RowSpan { len, reverse, x, y }> }`. **Wire
  order = data order**: row 0 is the run the controller addresses first, so
  the booth's `[150, 88, 34]` is centre/bottom/top, not top-to-bottom. All
  rows share **one pixel pitch, taken from the longest row**
  (`size[0] / (max_len − 1)`), so a shorter row comes out *narrower* — the
  same LED spacing on a shorter piece of strip, which is what the wood
  actually holds. `x` moves a row's centre by `x · size[0]` (−0.5..0.5) and
  `reverse` mirrors it about that centre. `y` is an `Option` with one rule
  for the whole fixture: **all `None` → spread evenly by index** (first row
  at the top, y down); **any `Some` → authored**, and a remaining `None`
  row sits at `0.0`. Never mix the two readings per row — a half-authored
  list must not silently re-space the authored rows. `RigRuntime` derives
  `EffectInput.rows` for *every* kind from the same positions cache (strip
  → one row; panel → one row per panel row, `reversed` from
  `mapper::panel_row_reversed`, which reads `panel_cell_for_index` plus the
  origin corner rather than re-deriving serpentine; group → none), and
  effects read it only through `shared::rows_or_single` — see the "Rows
  degrade like positions" bullet under Stateful effects.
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

## Patterns — geometry in, display colour out (spec 009)

- **A pattern is a `StripEffect`** (one file + one `REGISTRY` line) that
  reads the fixture's geometry from `EffectInput`: `positions` (the
  runtime's cached `PixelPos`, wired order), `frame` (placement) and
  `stage_aspect`. Map a pixel to pattern space with
  `effects::shared::pattern_uv(input, space, i, n)` — it applies the
  **degrade rule**: when `positions.len() != n` (inspector preview, unit
  tests, `FixtureKind::Group`, which has no positions) it falls back to a
  centred 1D line. Never index `positions` without that check.
- **Shared library** `effects/shared/`: `coords` (`local_box` is the exact
  inverse of `mapper::rotate_cw`; `local_uv` / `stage_uv` are
  aspect-correct), `noise` (`noise3` / `fbm3` endless, `circle_noise`
  loopable — it wraps `phase` *before* the trig, which is what makes the
  seam bit-exact), `phase` (`phase(input, speed, Sync)`).
- **Seam rule**: a phase-periodic pattern reads time *only* through
  `phase` (exactly `0.0` at whole periods). Any direct `t_secs` term is an
  endless drift and must be optional (`amber_swirl`'s `distort`), or
  `cos(x)` vs `cos(x − 2π)` rounding breaks byte-identity.
- **Params are `Modulator`s (schema v19, 009-T5.4a)** —
  `FixtureContent::Effect.params: ModParams`. `RigRuntime::tick` resolves
  them at `EffectInput.t_secs`/`.bpm` (musical time) into a per-fixture
  scratch map (`RigRuntime.resolved`, keys reused — no steady-state
  allocation, evicted with the positions cache) and calls
  `effects::render_effect`; `render_content` resolves into a temporary
  map (UI preview / tests only). `StripEffect::render` and `Params` still
  see plain `f32`. `ParamDesc.choices` (009-T5.2) makes a param a combo:
  choice `i` is `min + i`; write literals with `..ParamDesc::BASE`.
- **Ramps use `Palette::sample_clamped`.** `sample` wraps at 1.0, so a
  black→colour ramp sampled with it flashes black at full brightness.
- **Author in display space; never gamma inside a pattern.** LED
  linearisation is `Patch.transfer` (pack time, per fixture), applied in
  `build_rig_frames` immediately **before** colour order, through a
  memoised 256-entry LUT (`mapper::transfer_lut`; identity skips it).
  `0 → 0`, `255 → 255` at every gamma. The file default is identity
  (`Transfer::LEGACY`, so migrated shows keep their bytes); `Patch::default()`
  is `Transfer::LED` (2.2). Tests asserting a mid-range DMX byte must pin
  `Transfer::LEGACY` explicitly.
- **Temporal dither (009-T5.3)** is `Transfer.dither` (per fixture, off by
  default, not serialised when off — no schema bump). With it on the
  transfer runs through a quarter-step LUT (`transfer_lut_quarter`, `0..=1020`)
  and each byte is `(q + d) >> 2`, `d = mapper::dither_offset(seq, pixel)`
  (1D Bayer `0,2,1,3`, stepped per pack and per pixel). Four consecutive
  packs average to the exact curve; `0` stays `0`, `255` stays `255`, gamma
  1.0 is a no-op. `seq` is `RigRuntime.pack_seq` via `build_rig_frames_at`;
  `build_rig_frames` is `seq = 0`. Tests comparing packed bytes across ticks
  must leave dither off.

## Stateful effects (`specs/010-booth-effects.md`)

The booth family (`effects/booth/`, ported from the WLED fork) is what this path
exists for; the decisions below are D2–D10 of that spec. Two of them supersede
earlier direction on purpose: the CPU registry is the primary home for stateful
beat-locked strip effects (009 D1-amended stays true for stateless canvas
patterns), and these effects **go dark in silence by design** (004-phase-5 D3's
"never blackout" is superseded for this family only — the never-dark idle is a
director's QUIET → Aurora, or `Breathe`).

- **Two traits, one registry.** `StripEffect` stays the state-free pattern
  contract. `StepEffect` (010-T0.1) adds `type State: Default + Send` and
  `step(&self, st, input, params, palette, out)` — the effect struct is
  still a shared unit type; `RigRuntime` owns one `State` per fixture
  (010-T0.2). `DynStateful` is its object-safe half (`new_state` →
  `Box<dyn Any + Send>`, `step_dyn`), produced by a blanket impl, so effect
  files never mention `Any`. Both kinds live in one `REGISTRY: &[EffectRef]`
  (`EffectRef::{Stateless, Stateful}`, `Copy`) with forwarding
  `id/name/description/params/default_palette` plus `is_stateful` — the
  picker, MIDI-learn's binding list and the browser row label call
  `find`/`registry` exactly as before and never learn which kind they got.
- **Step contract**: no panic at any `out.len()` including 0;
  *step-deterministic* (same state history + same inputs → same output, so
  a golden holds); time read **only** through `EffectInput`, never
  `Instant::now()` — the show clock pauses, scrubs and re-anchors.
- **`render_effect` is the stateless path** and has nowhere to keep state,
  so a `Stateful` entry is stepped once from a fresh `Default` and the
  result used as a documented **still** (inspector preview, unit tests).
  The live path is `RigRuntime`, which every enabled fixture goes through.
- **A mismatched state box never panics.** `step_dyn` downcasts; on a type
  mismatch (a slot recycled from another effect) it replaces the box with
  `new_state()` and steps that instead.
- **`RigRuntime` owns the state, one slot per fixture** (010-T0.2,
  `runtime.rs::EffectSlot { effect_id, n, state, prev_t }`, keyed and
  evicted like `smoothing`/`resolved`). It is **created lazily** on the
  first frame a fixture runs a stateful effect; **reset** when `effect_id`
  or the pixel count changes (a cue that recalls another effect is a hard
  cut; a strip that grew has nothing meaningful to continue from);
  **evicted** when the fixture is disabled, removed, or stops running
  *that* effect. The eviction predicate reads the effect **id**, not just
  the `Effect` variant the way `resolved`'s does — copying that one would
  hand Comet's trail to Strokes. A param edit never touches the slot. The
  frame a slot is (re)created it gets `dt_secs = 0.0` and
  `prev_t_secs == t_secs`, so nothing decays and no edge fires.
- **`out` is a fresh buffer every step.** The runtime (and the registry
  test harness) hands `step` a buffer whose previous contents are
  unspecified — an effect must write every pixel (fill black first, then
  draw), never assume `out` still holds last frame. Anything that needs the
  previous frame keeps it in `State` (Comet's phosphor `trail`). Row
  drawing uses `RowView::buf_from_visual` for the visual → buffer map and
  may slice `out[row.start..row.start + row.len]` unguarded:
  `rows_or_single` only returns rows that fit.
- **Blackout steps and discards.** A blacked-out fixture running a stateful
  effect still takes its step, into a buffer that is then filled black:
  trails decay, pools drain and beat edges are consumed *while dark*, so
  releasing `B` resumes a coherent picture instead of a burst of queued
  spawns. Stateless content keeps the plain "fill black", and the
  `CanvasSample` smoothing state is still zeroed.
- **A panicking effect blacks out; it does not take the show down.**
  `step_dyn` runs inside `catch_unwind(AssertUnwindSafe(…))`: on a panic
  the slot's state is replaced with a fresh one, the fixture goes black for
  that frame, and exactly **one** `warn!` is logged per slot — a warning at
  60 Hz is its own outage. Same principle as the render thread's
  `show_day::panic_restore` wrapper (`src/render/CLAUDE.md`). It is a no-op
  under `panic = "abort"`, which the `release-show` profile sets; the
  show-day mitigation there is upstream — every ported effect must pass the
  `n ∈ {0, 1, 60, 1000}` contract tests.
- **Four new `EffectInput` fields** (it stays `Copy`): `dt_secs` (seconds
  since *this fixture's* previous step, runtime-clamped, `0.0` on the first
  frame and while paused — a trail then freezes rather than decaying),
  `prev_t_secs` (that previous step's `t_secs`, equal to `t_secs` on the
  first frame, which is what keeps every edge helper silent there),
  `rows: &[RowView]` and `wall_clock_sod: Option<u32>` (local seconds of
  day; wall time, so it keeps advancing while the show clock is paused).
  `EffectInput::STILL` supplies `0.0, 0.0, &[], None`.
- **Rows degrade like positions.** `shared::rows_or_single(input, n)`
  returns `input.rows` only when it is non-empty *and* its lengths sum to
  exactly `n`; otherwise one row `{ 0, n, false }`. Effects call it instead
  of reading `input.rows`, the same way patterns call `pattern_uv` instead
  of indexing `positions`. `RowView::global(local)` maps a *visual* index
  to a buffer index and `shared::row_x(i, row)` maps a buffer offset to a
  visual `0..1`; both honour `reversed` and are inverses.
- **Musical phase comes from `EffectInput.beats` / `prev_beats` (011-T0.5),
  never `t_secs × bpm`.** The clock's beat count is a stored accumulator; after
  the first tempo change `t_secs × bpm / 60` is a different number and drifts.
  Read it through `shared::phase::{beats, beats_f64, bar_index, crossed}`.
  `prev_beats` is **stored** per slot (`EffectSlot.prev_beats`), not derived
  from `prev_t_secs`. `NaN` in both (`EffectInput::STILL`) means "not
  supplied" and falls back to the constant-tempo formula — tests and stills
  only; `tests/phase_site_guard.rs` enforces it.
- **`shared::crossed` / `crossings` are the only way to detect a beat or
  bar boundary.** Never compare this frame's `beat_phase` against a
  remembered one: a stalled frame skips a whole beat and a re-anchored
  clock moves time backwards. `crossed(input, every_beats)` returns the
  newest grid line in `(prev, now]`, `crossings` how many fell inside
  (>1 after a stall) — and a spawner acts **once per frame** regardless;
  `crossings` is for accounting, not for firing N times.
- **Booth shared library** (`effects/booth/shared.rs`, 010-T0.6) — the port
  of WLED's `bf_*` helpers plus the FastLED byte math the booth family is
  written in. Two traps live here. `smootherstep` is `bf_smooth`, the
  *quintic* `6t⁵−15t⁴+10t³`; `shared::smoothstep` is the *cubic* — every
  ported WLED envelope wants the quintic, and swapping them puts a kink in
  a 20-second swell. `blur1d(row, amount)`'s `amount` is FastLED's `fract8`
  blur amount, **not** a pixel radius: the kernel is always 3 taps
  (`keep = 255 − amount`, `seep = amount >> 1`), so WLED's per-row "blur 40"
  is literally `blur1d(row, 40)`, single pass and `O(n)`. Three black
  floors, each tuned to a different effect and not interchangeable:
  `black_floor_sum` (Riser, 8 — the gentle one, because the per-channel
  form eats 86 % of Riser's rest-field range on amber), `black_floor_max`
  (Comet 40, Embers/Strokes 20) and `black_floor_rgb` (Core 40/16/4,
  Aurora 24/10/3). `Rng32` replaces `hw_random8`/`hw_random16` — a counter
  through `hash_u32`, seeded from `EffectInput::seed`, so a golden replays
  the exact spark field; seed it once in `State`, never per frame.
  `ktau`/`ema` take **seconds** where WLED's `KTAU` took milliseconds
  (divide every ported tau by 1000). Colour for the family comes from the
  three `booth_*` builtins in `effects/palettes.rs` — `booth_festival`
  (home; the purple UV whisper is entry 14 and stays confined there),
  `booth_nightcool` (Night Arc's peak window only) and `booth_heat`
  (Embers, and **`sample_clamped` only**: it is an age ramp, so a dying
  ember must stay dark rather than wrap back to gold).

## Odds and ends

`rig::color::Rgb(u8, u8, u8)` is tuple fields (not `r`/`g`/`b`) since
effects/mapper pass it positionally; its own module so `mapper.rs` and
`effects/mod.rs` (concurrent tasks) share one type. `runtime::ACTIVITY_WINDOW`
(2s) is the net activity LED / Universe-chip staleness threshold, not a
rate control. `mapper.rs`/`effects/` are pure or step-deterministic — test as such, no GPU/egui;
`net.rs` uses a loopback `UdpSocket` (bind a second socket on `127.0.0.1`,
send, assert the received `ArtDmx` bytes), same as `tests/artnet_blackout.rs`.

## Not wired yet

- **`MaskNode::LumaKey`/`ChromaKey`** — evaluate as "no mask" everywhere
  (`render/sdf.rs`); they need the rendered frame, not just geometry. Spec
  008's `CanvasTapPass` now produces exactly that (a CPU-readable frame
  snapshot each frame), so both nodes are unblockable via the same tap
  whenever someone picks the task up — no new GPU plumbing required.
