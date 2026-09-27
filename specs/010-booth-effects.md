# 010 — Booth effects: the WLED wedding-booth lineage in rmap

**Status:** implemented (2026-09-24) — Phase 0, the six ring children, **both directors**
(VJ 2 T2.1, Night Arc T2.2a/b), the seven pixel **goldens** and the 1000-px **perf** phases all
shipped and green. Outstanding: the 8-band threshold retune, the director *pixel* goldens that
wait on it (T2.3c), and the hardware A/B (T3.2). See tasks file. Decisions ratified
2026-09-23 (Arne): **scope** = the live lineage only · **home** = CPU stateful effects ·
**beat source** = the show clock · **night clock** = wall clock with manual scrub.
**Tasks:** `010-booth-effects-tasks.md`. Commit prefix `010-T<phase>.<n>`.
**Inputs:** the WLED fork `$W = ~/git/arnemohr/WLED` (`wled00/FX.cpp`'s `mode_booth_*`,
`wled00/booth_night_arc.h`, `$W/CLAUDE.md` for the aesthetic, `$W/specs/001-booth-director.md`
for `DP-1..7` / `FR-MAP-1..5` / `FR-CANVAS-1..3`, `$W/specs.md` for the `NA-FR-*` ids),
`009-generative-patterns.md` (D1 amended — the CPU home this spec re-opens),
`004-phase-5-strip-effect-audio-decision.md` D3 (superseded in part, D2 below),
`009-clock-time-decision.md` (pause / speed as musical time), `roadmap.md` §9.3
("BPM-locked fixture chases / pulses").

## Context

**What the booth family is.** The WLED fork carries 19 custom `mode_booth_*` effects in
`$W/wled00/FX.cpp` (~3.9k lines of C++): warm, phrase-locked, non-strobe field generators plus
"director" state machines that pick among them and cross-fade on the beat grid. They were
written for one object — the hand-painted wedding DJ booth, 272 WS2812 pixels on **one wire**
that the wood splits into three physical rows (150 centre, 88 bottom, 34 top). The look is
fixed by `$W/CLAUDE.md`: warm beacon (amber/ochre/gold), white only as a beat accent bought
with colour *temperature*, no strobe, slow over aggressive, subtract before adding.

The **live lineage** — what actually ran at the last bring-up — is two directors (Night Arc,
VJ 2) over six ring children (Aurora, Embers, Comet, Strokes, Riser, Core). Everything else in
the fork is either superseded by one of those or an experiment.

**Why rmap wants it.** rmap's `StripEffect` registry had eight effects and no content library
of this kind. The firmware has the content but no stage plan, no simulator, no cues and no show
file. Porting the live lineage gives rmap a curated amber pattern library that MadMapper and
Resolume do not have, and frees the booth work from an ESP32 — one machine, one show file, one
blackout key.

**What rmap lacked.** Four gaps, one per framework decision below:

| Gap | Fix |
|---|---|
| Effects are pure `f(index, time) → colour`; a phosphor trail or a spark pool has nowhere to live | `StepEffect` + a per-fixture state slot on `RigRuntime` (D2, D10) |
| A fixture is a strip, a panel or a zero-pixel `Group`; nothing describes "one wire, three rows of different length" | `FixtureKind::Rows` (D5) |
| The FFT worker produced eight smoothed bands and nothing else — no flux, no onsets, no kick | `OnsetDetector` in the worker, sequence counters out (D4) |
| No time of day; Night Arc is a function of the wall clock | `Clock::wall_seconds_of_day` (D7) |

## Decisions

**D1 — Scope: the live lineage only.** Eight effects come across: the six ring children
**Aurora** (`FX.cpp:7895-7960`), **Comet** (7316-7527), **Embers** (7986-8168), **Strokes**
(8172-8364), **Core** (7529-7733), **Riser** (7084-7314), and the two directors **VJ 2**
(8711-9009) and **Night Arc** (9021-9366 + `booth_night_arc.h`). Glow, Swell, Director, Field,
Field 2, Auto, Auto Warm, Bars, Spectrum, VJ and VJ 3 **stay in WLED**: Glow/Swell/Bars/Spectrum
are simpler ancestors of Aurora and Core, Field/Field 2 survive as Riser's spine (ported *inside*
Riser, not as effects), Director/VJ/VJ 3 are earlier director generations that VJ 2 replaced, and
Auto/Auto Warm are preset rotators — rmap has cues for that. *Why not port all 19:* the fork is a
sketchbook; carrying the sketches into a second codebase doubles the maintenance of things nobody
chose. If one is missed on the night it is an evening's work to add, and the WLED node still runs.

**D2 — Home: the CPU registry, as a stateful `StepEffect`.** A booth effect is one file in
`src/rig/effects/booth/` plus one `REGISTRY` line, like every other effect. `StepEffect` adds
`type State: Default + Send` and `step(&self, st, input, params, palette, out)`; `DynStateful`
is its object-safe half (blanket impl), so effect files never mention `Any`, and both kinds live
in **one** registry (`EffectRef::{Stateless, Stateful}`). *Why not two registries:* it would
break the "one file + one registry line" promise (007 §5.2) and silently miss the picker, the
MIDI-learn binding list and the browser row label, all of which call `effects::find`.

This decision **supersedes two written directions, deliberately**:

- **009 D1-amended's "No new CPU patterns are planned"** — that sentence is about *stateless
  canvas patterns*, where the GPU stays primary. The CPU registry is the primary home for
  **stateful, beat-locked strip effects**. A canvas layer sampled through `CanvasSample` is
  192×108 and one frame late: a 34-px row would read ~17 tap pixels, so row identity — the whole
  point of the booth geometry — is lost before the light reaches the LED.
- **`004-phase-5-strip-effect-audio-decision.md` D3 ("Beat-sync is an anti-goal here", "never
  blackout", "No beat-locking"), for the booth family only.** 004-phase-5 was written for an
  unattended energy-following wash driven by a room mic with no clock. The booth family is the
  opposite register: it has a real grid (D3) and it is *meant* to land on it. Its children
  **go dark in silence by design** — an ember field in a silent room is a contradiction, a
  stroke wall that keeps painting on room noise is worse. The never-dark idle is a **director**
  (its QUIET interrupt cuts to Aurora, which is beat-agnostic and works in silence) or the
  existing `Breathe`. Outside the booth family 004-phase-5 D3 stands unchanged.

Per-effect home (Arne decided per effect):

| Effect | Home | Why |
|---|---|---|
| Aurora | CPU `StripEffect` (stateless) | Stateless, so a WGSL twin stays possible later. Kept on the CPU for now because a director must call it in-process and `CanvasSample` loses row identity. |
| Comet | CPU `StepEffect` | The phosphor trail *is* feedback state. |
| Embers | CPU `StepEffect` | Particle pool with per-spark age and velocity; GPU patterns have no feedback textures (009 D5). |
| Strokes | CPU `StepEffect` | 14 timed strokes born on beat edges. |
| Core | CPU `StepEffect` | Pulse ring buffer born on beats and kicks. |
| Riser | CPU `StepEffect` | Mostly closed-form, but flash/release envelopes and flux-drop palette steps are stateful; keep it with the family. |
| Directors | CPU `StepEffect` | They own six child states, a snapshot buffer and a mode machine. |

**D3 — Beat source: the show clock is the grid.** WLED's mic beat engine is **dropped whole**:
`ibi[16]` / median / octave fold, `period`, `phase`, `beatCount`, `prevPeak`, the `gridOffset`
easing onto DJ-Link and every `djValid` branch with its 0.7/1.0 degraded-clock factors (→ 1.0,
and the deck-locked decay times win). rmap's `Clock` — tap tempo, MIDI clock, OSC — is always
valid, so there is nothing to ease onto and nothing to apologise for. *Why not port the tracker:*
two beat sources that disagree is worse than one that is occasionally wrong, and the operator can
already fix a wrong one with three taps.

Edges come from `effects::shared::phase`: `beats(input)`, `crossed(input, every_beats)` (the
newest grid line in `(prev_t, t]`, `None` if none) and `crossings(input, every_beats)` (how many
fell inside). Rules, all load-bearing:

- **Never compare this frame's `beat_phase` against a remembered one.** A stalled frame skips a
  whole beat and a re-anchored clock moves time backwards. `crossed` is computed on unclamped
  show time and handles both.
- **A spawner acts once per frame** even when `crossings > 1`. `crossings` is for accounting.
- **Pause** → `dt_secs = 0` → trails freeze and no edge fires (this matches `F`/freeze, and is
  why blackout has to *step*, D9). **Speed 2×** → decays run twice as fast in musical time, which
  is the intent: the envelopes are written in beats. **A tap re-anchor** moves musical time by at
  most one bar; `dt` clamps to 0 and one boundary may be doubled or skipped — the same caveat
  every bar-locked pattern in the tree already carries.
- A fixture's **first frame** has `prev_t_secs == t_secs`, so every edge helper is silent there.
  That is WLED's `haveEdge` guard, for free, from the slot's construction.

**D4 — One onset / flux / kick detector, in the FFT worker.** `src/modulators/onset.rs`:
`OnsetDetector::push(raw_bands, bass, dt)` runs inside the audio worker on `new_bands` **before**
the 0.7/0.3 smoothing, at the FFT hop (1024 / 44.1 kHz ≈ 23 ms, ~43 Hz), and publishes an
`AudioFeatures` snapshot on a second lock. Semantics ported from VJ 2 (`FX.cpp:8770-8790`):
`flux = Σ max(0, Δ)` over the eight raw bands, `flux_norm = flux / flux_base` (τ 1.2 s),
`level` τ 250 ms / `level_slow` τ 4 s, `bass_env` 300 ms / `bass_base` 20 s, `high_env` 400 ms /
`high_slow` 6 s, `kick` as a Schmitt trigger (`bass_env > bass_base · (lost ? 0.68 : 0.55)` and
`> 0.05`), onset `flux_norm > 1.8` with a 110 ms refractory, kick event `bass_flux_norm > 1.8`
with 120 ms.

Four things are **not** a straight port:

- **Sequence counters, not booleans.** 43 Hz hops feeding 60 Hz frames means a boolean is either
  missed or double-read. `onset_seq` / `kick_seq` / `hop_seq` are monotonic counters; a consumer
  keeps a `SeqTracker` and calls `take(seq)` for "how many since I last looked". No latch
  protocol, and many fixtures can read one snapshot. `kick` stays a bool because it is a *level*,
  not an event.
- **Smoothed vs raw is an invariant, not a detail.** `AudioBands::{low, mid, high, level}` are
  folded from the **smoothed** table, never from `raw`, so the GPU `PatternUniform.audio` fold
  and the existing `energy_gradient` / `sparkle` feel are byte-identical to before 010. Pinned by
  `from_features(f).to_array() == from_fft_bands(&f.smoothed).to_array()`. **Because that fold is
  frozen, the two quantities the ported C++ actually reads travel as their own fields**
  (010-T3.3): `level_fast` is the detector's τ 250 ms `AudioFeatures::level` — WLED's `st.level`,
  the number every VJ 2 gate was tuned against — and `bass` is `AudioFeatures::bass` from FFT
  bins `1..=4`, WLED's `fft[0]` SUB band. Neither is derivable downstream: `level` is a different
  (slower, differently scaled) quantity, and band 0 of the table spans bins 0..3 **including
  DC**. `from_fft_bands` has neither a detector nor the bins, so it fills the best fallbacks it
  can — `level_fast = level` and `bass = 0.5·(bands[0] + bands[1])`, documented on the fields —
  rather than leaving a zero that would read as "silent" instead of "unknown".
- **Band choice is structural.** The worker's band 0 is FFT bins 0..3 — **including DC**. Bass is
  therefore computed inside the worker from bins **1..=4** (it has the buffer), not from band 0;
  bass flux runs over bands 0..=2 (`BASS_FLUX_TOP_BAND = 2`; bands 0..3 would reach 1.4 kHz) and
  `high` is the mean of bands 5..8 (band 7 alone is room-mic hiss).
- **The flux-seed fix — a real behaviour change, and WLED has the same latent bug.** Seeding
  `flux_base` on the literal first hop seeds it to *zero* (there is no previous spectrum), the
  EMA then crosses the 0.01 floor while the signal is full size, and phantom onsets fire about a
  second after start. Fix: the flux baselines seed on the **first hop that carries any flux** —
  the first hit after start or after true silence *seeds* instead of *firing*. In WLED the bug is
  hidden because `samplePeak` gates the same path. This is strictly better than the C++, and
  Riser's "Cause B" first-frame seed is handled here rather than in the effect.

Thresholds (`ONSET_FLUX_RATIO 1.8`, `KICK_FLUX_RATIO 1.8`, Embers' drop gate 2.4/1.5/0.04) were
tuned on WLED's **16 bins at 0..255**. rmap has **8 bands in 0..1**. They are `const`s and a
bench retune is expected — see Open items.

**D5 — `FixtureKind::Rows`, schema v20.** `RowSpan { len: u16, reverse: bool, x: f32,
y: Option<f32> }`, `FixtureKind::Rows { rows: Vec<RowSpan> }`; `booth_rows()` seeds
`[150 y=0.0, 88 y=+0.5, 34 y=−0.5]`, which is the wire order (centre, bottom, top). Rules:

- **Wire order is data order.** Pixel `i` of the fixture is pixel `i` on the wire; the rows are
  a *description* of where that wire went, never a re-ordering.
- **One pitch for the whole fixture**, `size.x / (max_len − 1)` from the **longest** row, so a
  shorter row is *narrower*, not stretched — the 34-px mountain-edge row must not be smeared
  across the same width as the 150-px centre. `x` offsets a row's centre by `x · size.x` (the
  booth's wood is not centred), `y` places it; all-`None` spreads rows evenly by index.
  `reverse` flips a row's visual direction.
- **`RowView { start, len, reversed }` and the degrade rule.** The runtime derives rows per
  fixture into the cached positions and ships them on `EffectInput.rows`: Strip → one row, Panel
  → one view per panel row (serpentine rows marked `reversed`, derived from two
  `panel_cell_for_index` calls XOR `panel_origin_flips`, never a hand-written rule), Rows → as
  configured, Group → empty. Effects call `shared::rows_or_single(input, n)`, which returns
  `input.rows` **only** when it is non-empty, every row fits and the lengths sum to exactly `n`;
  otherwise one row `{0, n, false}`. So the inspector's 64-px preview, a unit test and a
  wrong-length input all still draw something sane, and an effect may slice
  `out[row.start .. row.start + row.len]` unguarded.
- *Why not a per-row `Panel`:* `panel_cell_for_index` / `panel_index_for_cell`, serpentine, the
  origin corner and the panel golden all lean on a rectangular grid. Three rows of 150/88/34 is
  not a grid, and faking it with a ragged one would put the special case in the wrong place.
- v19 → v20 is **stamp-only**: an additive variant of an externally-tagged enum changes no
  existing JSON, so no rig or cue-snapshot rewrite. The bump exists so an older build refuses a
  v20 file with `UnsupportedVersion` rather than a serde error on an unknown tag.

**D6 — A director is a `StepEffect` that owns typed child states.** `DirectorCore` holds
`ChildStates { embers, comet, strokes, riser, core }` (Aurora is stateless), six preset param
maps built from VJ 2's `CH[]` table (`FX.cpp:8719-8726`), a `child_out` buffer, the `snap`
freeze buffer, the mode machine and an `Rng32` seeded from `input.seed`. Children are called
**typed** (`Comet.step(&mut st.comet, …)`) — no dyn dispatch inside a director.

- *Why not a `FixtureContent::Director` variant:* a new content variant touches ~20 match sites
  across ~15 files plus mutations, migration, an inspector branch and cue-interpolate rules. A
  stateful effect is one file and one registry line, reuses `ModParams`, MIDI-learn
  (`LearnTarget::FixtureParam`) and cues unchanged, and the six children stay independently
  pickable because they are separately registered.
- **Freeze-dissolve lives inside the effect** (`FX.cpp:8905-8935`): on a cut, `snap ← last_out`,
  only the *incoming* child's state is reset, `dissolve_s = dissolve_beats · 60 / bpm`, and
  `out = lerp(snap, child_out, t(2−t))`. Pre-cut dim over the last two beats,
  `1 − 0.45 · smootherstep(…)`, slewed at τ 150 ms. Cuts are quantised on the always-valid grid
  (`pending_at = (floor(beats/q) + 1) · q`). This is **not** the cue crossfade: a cue blends
  `Static` params and snaps `effect_id` at t = 0.5 on *wall* time, the director's dissolve is
  beat-locked *inside* one effect on one fixture's pixels. Both can run at once; they do not
  interact. *Why not a rig-level "scene" director:* rmap has no per-fixture pixel dissolve, and
  it would overlap Phase 6 (cuelist, follow, BPM-quantise).
- **Palette per child, by default.** Standalone, a child takes the fixture's palette — that *is*
  WLED's "use WLED palette" checkbox, now a real choice instead of a flag. **Under a director
  each child gets its own `default_palette()`**: `booth_heat` for Embers, `booth_festival` for
  the rest, because VJ 2's `CH[]` row turns Embers' palette flag off and WLED colours Embers by
  `BE_HEAT`.
- **Night Arc's colour injection becomes data.** The firmware patches `bf_color` behind a
  `g_bfNightRemap` global (`NA-FR-COL-1`, `FX.cpp:5905-5925`). Here `night_arc::night_palette(p,
  festival, nightcool)` resamples a **64-stop derived `Palette`** once per second, and the
  director substitutes it exactly where a child would have sampled `booth_festival`. Same
  arithmetic, same pixels, no globals — and it is unit-testable without a strip.

**D7 — Time of day: wall clock, standby, manual scrub.** `Clock::wall_seconds_of_day(&mut self)
-> Option<u32>` via objc2 (`NSTimeZone::localTimeZone().secondsFromGMT()` + `NSDate`), which are
already in `objc2-foundation`'s defaults — **zero dependency edits**, and `localTimeZone` is
auto-updating so DST folds in. Cached 250 ms, including a failed poll. `tick_rig` fills
`EffectInput.wall_clock_sod`. *Why not the `time` crate:* `current_local_offset` refuses in a
multithreaded Unix process. *Why not `libc::localtime_r`:* it would have added a direct
dependency for the same answer.

- **`NA-FR-ARC-6` (clockless free-run) is dropped for rmap.** It exists because an ESP32 can boot
  without a clock and would otherwise freeze at Ankunft all night. A laptop always has a clock,
  so rmap does what `$W/logging_server/dmx_show.py` does: no clock, or a clock outside the
  window, → **standby** (`read_head` returns `None`, the director holds Ankunft calm,
  `NA-FR-ARC-2`). `night_arc::free_run` is ported anyway so the firmware parity tests can pin it.
- **The wall clock keeps advancing while the show clock is paused.** Press `P` and the Night Arc
  read-head still moves. That is correct — it is the time of night, not show time — but it is a
  surprise worth knowing at 3 a.m.
- `night_pos 0 = auto, > 0 = manual scrub`, with `window_start_min` / `window_end_min` as params
  (defaults 1230 = 20:30 and 270 = 04:30; `end <= start` unwraps past midnight). Scrub is how the
  arc gets rehearsed at four in the afternoon.

**D8 — A panicking effect blacks out; it does not take the show down.** `tick_rig` runs outside
the render thread's `panic_restore` wrapper, so `RigRuntime` wraps `step_dyn` in
`catch_unwind(AssertUnwindSafe(…))`: on a panic the slot's state is replaced with a fresh one,
the fixture goes black for that frame, and exactly **one** `warn!` is logged per slot (a warning
at 60 Hz is its own outage). **Caveat, stated plainly:** the `release-show` profile is
`panic = "abort"`, where this wrapper is a no-op. The show-day mitigation is therefore upstream —
every ported effect passes the `n ∈ {0, 1, 60, 1000}` contract tests, with and without geometry,
and the goldens replay real frame sequences. The wrapper earns its place in dev and in the
default release profile, and it is the right shape if the profile ever changes.

**D9 — Blackout steps and discards.** A blacked-out fixture running a stateful effect still takes
its step, into a buffer that is then filled black. Trails decay, pools drain and beat edges are
consumed *while dark*, so releasing `B` resumes a coherent picture instead of a burst of queued
spawns. Stateless content keeps the plain "fill black"; `CanvasSample` smoothing is still zeroed;
blacked-out stateful fixtures still count toward the eviction size guard.

**D10 — State slot lifetime.** One `EffectSlot { effect_id, n, state, prev_t, warned }` per
fixture on `RigRuntime`, keyed and evicted like `smoothing` and `resolved`:

- **Created lazily** on the first frame a fixture runs a stateful effect. That frame has
  `dt_secs = 0.0` and `prev_t_secs == t_secs`: nothing decays, no edge fires.
- **Reset** when `effect_id` **or** the pixel count changes. A cue that recalls another effect is
  a hard cut, which is correct; a strip that grew has nothing meaningful to continue from.
- **Evicted** when the fixture is disabled, removed, or stops running *that* effect. The
  eviction predicate reads the effect **id**, not just the `Effect` content variant the way
  `resolved`'s does — copying that predicate would hand Comet's trail to Strokes. Pinned by test.
- A **param edit never touches the slot.**
- **`out` is a fresh buffer every step.** Its previous contents are unspecified; an effect fills
  black first and writes every pixel. Anything that needs last frame keeps it in `State` (Comet's
  phosphor `trail`). `render_effect` — the stateless path used by the inspector preview and unit
  tests — has nowhere to keep state, so it steps a fresh `Default` once and uses the result as a
  documented **still**; the live path is always `RigRuntime`.
- A mismatched state box **never panics**: `step_dyn` downcasts and, on a type mismatch, replaces
  the box with `new_state()` and steps that.

## Per-effect port

Common to all six children (`$W` → rmap): the mic beat engine, `prevFft`/`fluxBase`/"Flux
assist" where it only fed that engine, `djValid` and its factors, and the "WLED palette"
checkbox are dropped (D3, D6). Rows come from `rows_or_single`; spatial maths is in **visual**
row coordinates (`shared::row_x`, `RowView::buf_from_visual`) and hits the buffer at the last
moment; WLED's per-row `rowOff` rule generalises to row 0 → 0, odd → +0.06, even → −0.06.
Params below are the **implemented** `PARAMS` tables; `[…]` is the VJ 2 preset value from
`CH[]`.

### B1 Aurora — `booth_aurora`, `booth/aurora.rs` (stateless `StripEffect`)

Source `FX.cpp:7895-7960`. The quiet hour: three slow interfering sine fields per row with a
per-row phase offset, blur 44, `black_floor_rgb(24,10,3)`. **The only booth child that is
beat-agnostic and works in silence**, which is why it is the directors' QUIET target and the
family's never-dark idle.

| key | range | default | VJ 2 |
|---|---|---|---|
| `drift` | 0.30–1.8 × | 0.829 | 0.51 |
| `brightness` | 0–1 | 0.667 | 0.63 |
| `palette_period_s` | 15–60 s | 52.94 | 42 |
| `depth` | 0.20–0.85 | 0.506 | 0.43 |
| `audio_lift` | 0–1 | 0 | 0 |

State: none. Dropped beyond the common set: the ~25 Hz frame cap (`SEGENV.step`, an ESP32 saving),
the hard-coded `BF_ROWS` table, `perlin8(now >> 9)` → `shared::noise3` on `t/0.512`.
**Deviations:** `palette_period_s` is a *period*, inverting WLED's speed-slider sense. The
warm-only invariant is `b ≤ 1.25·r + 1` and "share of pixels with `b > r` < 3 %", **not** `b ≤ r`:
`booth_festival`'s purple whisper (150,55,175, entry 14) makes the strict form false by design on
about 1.4 % of pixels.

### B2 Comet — `booth_comet`, `booth/comet.rs` (first `StepEffect`; validates D2/D10)

Source `FX.cpp:7316-7527`. One bright head per row launches from one end and arrives at the far
end exactly on the next grid line, dragging a **phosphor trail** — intensity stamped at the head
and decayed in *time*, not a positional function, which is what lets it reach true black, survive
the wrap with no cut and occupy the same *fraction* of every row despite 150/88/34. Centre row
runs one way, wings counter-run, so an arrival slams two heads into opposite ends on the "1".
Blur 18, `black_floor_max(40)`.

| key | range | default | VJ 2 |
|---|---|---|---|
| `traverse_beats` | choice 2 / 4 / 8 beats | 4 beats | 4 |
| `brightness` | 0–1 | 0.86 | 0.63 |
| `trail_ms` | 120–600 ms | 402 | 383 |
| `hue_spread` | 0–0.45 | 0.12 | 0.26 |
| `impact_bloom` | 0–1 | 0.6 | 0.4 |
| `counter_run` | choice off / on | on | on |

State: `trail: Vec<f32>`, `prev_head_px: SmallVec<[f32;4]>`, `have_edge`, `flash`, `pal_phase`.
**Deviations:** `prev_f` (the C++ wrap detector) is dropped — `crossed` is the same edge on
unclamped show time and survives a stalled frame that skipped a whole traverse. Comet reads **no
audio at all**: its only `fluxN` reader was the mic beat detector. `impact_bloom` maxes at 1.0
(the C++ clamps). `pal_phase` wraps with `rem_euclid`. The impact test is **differential** (bloom
0.6 vs 0.0 on the same frame), because on the arrival frame the relaunched head is the brightest
thing in the row; and `brightness 0` alone is not black on an arrival frame, because the bloom is
an additive layer — as in WLED. Frictions fixed in-tree afterwards:
`RowView::buf_from_visual` + `RowView::fits`, `rows_or_single` degrading unless *every* row fits,
and the "`out` is a fresh buffer every step" rule (D10) written into `src/rig/CLAUDE.md`.

### B3 Embers — `booth_embers`, `booth/embers.rs`

Source `FX.cpp:7986-8168` (header 7967-7985, `BE_HEAT` at 7965). Up to 24 sparks drift along the
rows and **cool with age** — pale gold → amber → ember-red → black over 1–3 s — compositing
additively, so crossing embers brighten like real coals. Spawn density follows room energy, which
is how the field breathes without a beat. Blur 26, `black_floor_max(20)`.

| key | range | default | VJ 2 |
|---|---|---|---|
| `drift_px_s` | 3–30 px/s | 12.53 | 11.5 |
| `brightness` | 0–1 | 0.71 | 0.47 |
| `density` | 0–1 | 0.59 | 0.59 |
| `spark_life_s` | 1–3 s | 2.1 | 2.26 |
| `spark_size_px` | 1.5–4 px | 2.39 | 2.4 |
| `quantise` | choice off / on | on | on |
| `flux_burst` | choice off / on | on | on |

State: `[Ember; 24]`, `spawn_acc`, `level` (400 ms), `level_slow` (4 s), `last_drop_t`, `rng`,
`seeded`. **Deviations:** the planned `prev_eighth` and `onsets: SeqTracker` are both gone —
`crossed(input, 0.5)` is the sanctioned 8th-note edge and is silent on the first frame by
construction, and the drop gate reads the per-frame `flux_norm` **level**, not an event, so a
tracker would have no `take` site. `quantise` is now a plain taste switch (in WLED it only did
anything with a deck locked). Colour uses **`Palette::sample_clamped`, never `sample`**: `heat`
is an age ramp 0 = hot → 1 = dark, and FastLED's wrapping `ColorFromPalette` makes a dying ember
flash gold on its last frame — a library artefact, not the intent. Drop gate is AGC-relative
exactly as in the C++ (`flux_norm > 2.4` **and** `level > 1.5 · level_slow` **and**
`level_slow > 0.04`, 6 s refractory), so it cannot fire on a room that is merely
quiet-then-less-quiet. Silence: `audio: None` drives the level envelope to 0 and the field
reaches **exact black in under 5 s** (test `losing_audio_fades_to_exact_black`) — by design, D2.

### B4 Strokes — `booth_strokes`, `booth/strokes.rs`

Source `FX.cpp:8172-8364`. On every Nth beat a broad block of one warm palette colour appears
**fully lit** on one row and dries out over a musically defined number of beats. Loudness at
birth sets length *and* brightness. On a downbeat two or three land on different rows — a chord,
one XL root plus quieter companions. Overlaps composite with per-channel **max** (`CRGB::|=`), so
paint layers instead of summing to a white hotspot. Blur 10, `black_floor_max(20)`.

| key | range | default | VJ 2 |
|---|---|---|---|
| `beats_per_stroke` | choice 1 / 2 / 4 beats | 2 beats | 2 |
| `length` | 0.04–0.40 | 0.28 | 0.17 |
| `fade_beats` | 0.5–4 beats | 2.01 | 2.74 |
| `loudness` | 0–1 | 0.71 | 0.75 |
| `variance` | 0–0.5 | 0.16 | 0.19 |
| `downbeat_xl` | choice off / on | on | on |

State: `[Stroke; 14]`, `level` (250 ms), `level_slow` (4 s), `gate_env` (150 ms up / 1800 ms
down), `prev_beat`, `have_edge`, `rng`. **Deviations:** the 50 ms attack is the **cubic**
smoothstep (`FX.cpp:8340` writes `t*t*(3-2t)` here) — the only cubic in the family, and
deliberate; the fade stays quintic. Length **truncates** (the C++ cast), and the position bounds
are applied **sequentially** rather than as one `clamp`, because `clamp(3, row.len)` *panics* for
a row shorter than 3 px. There is no `brightness` param — WLED has none. Strokes reads
`audio.level` only. The steal-guard's "skip the spawn" branch is unreachable at the widest
settings (steady population ≈ 6 of 14) and is therefore tested directly rather than through the
effect. Silence: no audio → `spawn_gate` 0 → **no stroke is ever born**, living strokes finish
their fade, exact black (D2).

### B5 Core — `booth_core`, `booth/pump.rs`

Source `FX.cpp:7529-7733`. The peak-time pump on the **radial** axis: a pulse is born at the
centre of the longest row and every pixel runs the same flash envelope delayed by its distance
from that centre. The lopsided geometry is the point — one wavefront reaches three row ends at
three different times, and the wings sit one `wing_offset_px` further out. The only white is the
optional warm-white core pop on the downbeat, added *after* the blur so it stays a point.
Blur 24, `black_floor_rgb(40,16,4)`.

| key | range | default | VJ 2 |
|---|---|---|---|
| `pump_beats` | 0.5–1.6 beats | 1.0 | 1.13 |
| `brightness` | 0–1 | 0.82 | 0.67 |
| `glow_ms` | 180–600 ms | 378 | 458 |
| `wing_offset_px` | 0–40 px | 14 | 31 |
| `centre_flash` | 0–1 | 0.6 | 0.6 |
| `kick_pumps` | choice off / on | on | on |
| `downbeat_accent` | choice off / on | on | on |

State: `[Pulse; 6]`, `p_head`, `bass_env` (300 ms), `kick_hold_s`, `cflash`, `pal_phase`,
`env_lut`, `kicks: SeqTracker`, `have_edge`. **Deviations, and the module is named `pump.rs`**
because a module named `core` shadows the `core` crate inside `booth::` and makes any `core::`
path there ambiguous (the effect **id stays `booth_core`**). Bass is **`AudioBands::bass`** — the
detector's DC-free bins `1..=4`, i.e. WLED's `fft[0]` — not the planned `mean(bands[0..3])` and
no longer the port's first cut `0.5·(bands[0] + bands[1])`, which carried the band table's DC
through into every pulse amplitude (010-T3.3, D4). `low` would reach 690 Hz and let a snare set
the amplitude. **`kicks` is primed on the first step** (`have_edge`, WLED's `haveEdge`): a fresh
`CoreState` — a cue recall, or a director cutting into Core — otherwise takes the whole night's
accumulated `kick_seq` as new events and pumps on a kick nobody played. `pump_beats` is exposed as the **physical quantity**
(0.5 fast … 1.6 slow), inverting WLED's slider sense. `Pulse::down` is dropped — verified
write-only in the C++. `t0 = strip.now` becomes a per-pulse `age` advanced by `dt_secs` (an f32
show-clock timestamp loses sub-millisecond resolution after an hour), and the 120 ms kick
refractory is a countdown rather than a `lastKick` stamp. `half_span` is derived
(`0.5·(longest_row.len − 1)`, 74.5 on the booth) instead of the C++'s hard-coded `74.5f` in three
places. `kick_pumps` is **kept but re-based** onto `AudioBands::kick_seq` through a `SeqTracker`
— the same musical function (an extra pump on a kick that is not on the grid) with one detector
instead of two, and no longer a crutch for a missing clock. Both C++ amp factors survive: 0.7 on
the grid path, 0.75 on the kick path. The envelope LUT's exponent is capped at 88 to avoid
`inf · 0 = NaN`.

### B6 Riser — `booth_riser`, `booth/riser.rs`

Source `FX.cpp:7084-7314`. The **build** register: over the last N bars of a phrase a lit region
climbs out from each row's centre, its leading edge reaching the row ends exactly on the
downbeat; the boundary fires a warm-white bloom, the fill recedes *under cover of the bloom*
(the `release` tail — no hard cut anywhere), and the picture relaxes to a calm three-lobe rest
field, ducked by `1 − 0.35·rise` while the climb runs. The spine is Booth Field 2 verbatim
(`FX.cpp:6125-6330`): `K = 3` lobes on `lobe_beats · {1,2,3}` / `{2,3,4}` with offsets
`{0.10, 0.37, 0.71}` / `{0.13, 0.58, 0.86}`, width 0.34, `fieldDiv` flat 1.5. Blur 40,
`black_floor_sum(8)` — the gentle one, because the per-channel form eats 86 % of Riser's
rest-field range on amber.

| key | range | default | VJ 2 |
|---|---|---|---|
| `phrase_bars` | choice 4 / 8 / 16 bars | 8 bars | 8 |
| `build_depth` | 0–1 | 0.82 | 0.59 |
| `build_span` | choice 2 / 4 / 8 bars (clamped ≤ phrase) | 4 bars | 4 |
| `rest_level` | 0–1 | 0.16 | 0.51 |
| `bloom` | 0–1 | 0.70 | 0.5 |
| `flux_drops` | choice off / on | on | on |
| `release_hit` | choice off / on | **off** | on |

State: `flash`, `release`, `pal_phase`, `level_fast` (500 ms), `level_slow` (3 s), `last_drop_t`,
`have_edge`. **Deviations:** no `SeqTracker` — the drop gate is a *level* test on `flux_norm`, as
in the C++. The three first-frame seeds are all gone: "Cause A" and "Cause C" ($W commit
`310806ba`) existed only to warm the mic tracker and the grid offset, which do not exist here, and
**"Cause B" (`fluxBase = flux`) is handled upstream** by the detector's seed-on-first-flux fix
(D4) — so `RiserState` keeps no `prevFft`/`fluxBase` and `inited` goes with them.
`fill = if release > rise { smootherstep(release) } else { rise }` is ported **verbatim**, not as
a `max`. The lobe falloff is the smoothstep form `g²(3−2g)` (Riser's own change from Field 2's
raised cosine — identical after the blur, one `cosf` cheaper). WLED's reversed-row double flip
cancels out, so its `x` is effectively wire order; rmap uses the visual convention, identical for
the forward-wired booth rows. The release test is re-specced to an **absolute** bound rather than
a relative one. Phrase origin: **bar 0 of the show clock**, so *the tap sets the "1"* — WLED's
honest limit ("on mic the phrase origin is a guess") becomes a smaller, different one.

### B7 Director VJ 2 — `booth_vj2`, `booth/director.rs` (`DirectorCore` + `BoothVj2`)

Source `FX.cpp:8711-9009`. One child at a time, freeze-dissolve between them (D6), quantised cuts
on `q = phrase_lock ? 32 : 16` beats, four interrupts plus drops. Mode machine
`{RING, RISER, EMBERS, QUIET, DROP}` driven from `AudioBands` features: quiet ≈1.5 s → Aurora on
the next bar; kick lost ≈1.2 s with highs rising → Riser latched; kick return while loud → DROP
on the next beat, held `drop_hold_bars`. With `audio: None` it stays in `RING` — documented, not
a bug.

**The `warmed` gate, 4 s.** For the first `DirectorTuning::warm_s` = 4 s of a fresh state, `quiet`,
`drop_now` and `kickless` are all forced `false`, so the machine cannot leave `RING`. This is
WLED's `st.warmed` (`FX.cpp:8794-8797`) in a different shape: the C++ seeds its envelopes to the
first real sample so the ratios start near 1.0, while rmap's envelopes live in the detector and
are already warm — but a director *state* is not, and its own `quiet_since` / `kick_was_lost`
timers are. Four seconds is one bar and a half at 90 BPM: long enough that a cue recall mid-set
does not open with an interrupt, short enough that the operator never notices. It is the reason
a director's first visible decision is always a ring rotation.

**The gates read `level_fast`, not `level`** (010-T3.3). All three sites the C++ writes against
its 250 ms `st.level` — the quiet gate and its 1.8× hysteresis clear (`FX.cpp:8851-8852`), the
drop's `level > level_slow · 1.35` (8815), and the kickless entry's `level > 0.05` (8875) — take
the detector's own 250 ms envelope. `level_slow` is unchanged: it is the same 4 s quantity in
both codebases. `AudioBands::level` (the smoothed-band fold the GPU uniform shares) is a
different number and was never what these thresholds were tuned on.

| key | range | default |
|---|---|---|
| `rotate_bars` | 8–48 bars | 21.33 |
| `drop_hold_bars` | 4–24 bars | 13.41 |
| `variety` | 0–1 | 0.392 |
| `dissolve_beats` | 0–6 beats | 4.0 |
| `quiet_sense` | 0.015–0.06 | 0.0266 |
| `phrase_lock` | choice off / on | on |
| `drops` | choice off / on | on |

Thresholds live in a `DirectorTuning` const the tests override, because they are the numbers the
8-band retune will move.

### B8 Director Night Arc — `booth_night_arc`, `booth/night_arc.rs` (math T2.2a + `BoothNightArc` T2.2b)

Source `FX.cpp:9021-9366` + `$W/wled00/booth_night_arc.h`. One wall-clock read-head `p ∈ [0,1]`
walks 20:30 → 04:30 and *every* lane is a function of it: dwell `{24,21,16,9,16,24}` bars,
variety `{.16,.39,.59,1,.43,.16}`, dissolve `{4.5,4,2.5,1,3,4}` beats, palette window, warm-white
lift, Weissglut cool (depth 0.82), ring membership (`RING_W[6][6]`, `NA-FR-VJ-4`), plateau wander
(±2 bars at 37 s / 61 s). Six movements at thresholds `{.12,.31,.44,.75,.90,1.01}`: Ankunft,
Lampionlicht, Bummelgroove, Weissglut, Glutnest, Morgengrauen. The `q 32→16` gear change at
`p ≥ 0.44` is discrete (`NA-FR-VJ-3`), the purple guard is 0.78, `quiet_th` scales by
`1 − 0.45·N`. Design params: `night_pos 0–1 (0 = auto)`, `window_start_min (1230)`,
`window_end_min (270)`, `drop_hold_bars`, `quiet_sense`, `phrase_lock (off)`, `drops (on)`.

The timeline math (T2.2a) is **pure functions** at the top of the file — the score, kept separable
from the band below it — and is verified against a host-compiled `booth_night_arc.h` over **18 232 values with zero
differences > 2e-6**. `ring_draw` keeps `hw_random8`'s `% tot` modulo bias **on purpose** (it is
part of the tuned feel). `read_head_window(start, end)` unwraps when `end <= start`. This file
must stay in lockstep with the firmware header and `$W/logging_server/dmx_show.py` (`NA-DEC-7`,
mirrored constants — no telemetry packet): only the *timeline* is shared across all three
(window, bell `N`, movement thresholds, energy floor/ceiling); the strip's lanes live here and in
the header, the pars' lanes only in `dmx_show.py`.

**Firmware finding, carried here because it is a lockstep decision, not a port bug.**
`lf = white_lift · (1 − wg)` is **zero wherever the Weissglut cool crossfade is open**. The lift
peaks at ≈0.088 near `p = 0.44` and only co-acts with cool on the fade-out (`p ≈ 0.72–0.78`), so
the intended "white-hot peak *before* it cools" never happens: the lift window would have to open
**before `p = 0.41`**. Fixing it means changing the header, `dmx_show.py` and this file together
(an `NA-DEC-7` lockstep decision for Arne), so rmap ships the arithmetic **as the firmware has
it** and the tests pin the current behaviour.

**The effect (T2.2b).** `booth_night_arc` — "Booth Night Arc" — is `BoothVj2` with the operator's
hands taken off three sliders. Its state is a `DirectorCore` plus what the arc alone owns: the
derived night palette with the `p`/`t` it was derived at, the movement its cast was drawn for, an
`Rng32`, and this frame's read-head (`NightArcState::arc_position()`). Per frame:

1. **Read-head.** `night_pos > 0` is a **manual scrub**; `0` hands the arc to the wall clock —
   `read_head_window(sod, sod.is_some(), window_start_min·60, window_end_min·60)`. `None` is
   **standby**: `p_c = 0`, so `N = 0` and every lane sits at the Ankunft anchor — calm, warm,
   never black, and never frozen at whatever `p` the clock last showed. No free-run (D7).
   **Because standby looks fine, it is logged** (010-T3.3): one `tracing::info!` per
   standby ↔ running ↔ manual-scrub transition — `night arc: running p=0.00` with `sod` and the
   window minutes as fields — so a wrong time zone or a mistyped window is a log line at 20:30
   rather than a mystery at midnight. Show-day checklist item 17e. There is no *inspector*
   readout; see Open items.
2. **Lanes → `DirectorInputs`.** `rotate_bars = dwell(p_c) + plateau_wander(t_secs, p_c)`,
   `variety = variety(p_c)`, `dissolve_beats = dissolve(p_c)`,
   `quiet_th = quiet_sense · (1 − 0.45 · night_depth(p_c))`, `hold_bars = drop_hold_bars`, and
   `quantum_ring = 32` until `p_c ≥ 0.44`, `16` after, `32` all night under `phrase_lock`
   (`NA-FR-VJ-3`, a gear change — the core applies `phrase_lock`'s own 32 on top).
3. **Cast.** `ring_draw(movement(p_c), rng)` (seeded once from `input.seed ^ "NA_RING"`) goes into
   the core through `DirectorCore::queue_ring`, and the core adopts it at the next **lap seam**
   (`advance_ring`), after which the no-repeat-across-the-seam swap still runs. A movement
   boundary therefore never cuts mid-lap: the running child plays out its dwell. The draw is
   re-armed on a movement change **and** whenever the core has consumed the last one, which is
   where the C++ calls `na_ring_draw` (inside `advanceRing`, per lap). The first frame is the one
   exception — there is no lap to wait for, so a membership queued before it is adopted at once
   and the arc opens on a child the arc chose.
4. **Colour.** `night_palette(p_c, booth_festival, booth_nightcool)` is re-derived on the first
   frame and thereafter only when `p` moved more than `1e-3` **and** at least 1 s of *show* time
   has passed, then handed to `DirectorCore::step` as `palette_override` (D6 — Embers still gets
   `booth_heat`). As with VJ 2 the **fixture palette does nothing**.

| key | range | default | note |
|---|---|---|---|
| `night_pos` | 0–1 | 0 | 0 = auto (wall clock), > 0 = manual scrub |
| `drop_hold_bars` | 4–24 bars | 13.41 | |
| `quiet_sense` | 0.015–0.06 | 0.0266 | scaled by `1 − 0.45·N` before the core sees it |
| `phrase_lock` | choice off / on | **off** | on in VJ 2: here the arc owns the quantum |
| `drops` | choice off / on | on | |
| `window_start_min` | 0–1439 min | 1230 (20:30) | rmap-only; the firmware hard-codes its window |
| `window_end_min` | 0–1439 min | 270 (04:30) | `end ≤ start` unwraps past midnight |

No `variety` / `dissolve_beats` params (the arc drives both — WLED's `@` string leaves `c1`/`c2`
blank for exactly that reason) and no "Flux assist", which only ever fed the dropped mic beat
tracker. **Pause behaviour:** `dt_secs = 0` freezes the picture and the palette (the re-derive gate
is show time), while the read-head keeps moving on the wall clock — so `P` holds the frame and the
arc resumes at the right place, one derivation later.

### B-notes — small facts the T3.3 review asked to see written down

None of these changes a decision; they are the things a reader of the code would otherwise have
to re-derive.

- **Riser's `lobe_beats = phrase_beats.max(16.0)` is a no-op today.** It is Booth Field 2's own
  floor (`FX.cpp:5793`) — never cycle the three lobes faster than 16 beats — and all three
  `phrase_bars` choices (4 / 8 / 16 bars = 16 / 32 / 64 beats) are already at or above it. Kept
  so that adding a 2-bar phrase later cannot silently speed the rest field up.
- **Aurora's `x` is visual, WLED's was wire order.** The C++ writes `buf[row.start + i]` with
  `x = i/(len−1)` and never consults `row.reversed` (`FX.cpp:7938-7947`); rmap uses
  `shared::row_x`, so on a **reversed** row the field flows the other way. Identical on the
  booth, whose three rows are all forward-wired, and rmap's is the convention the rest of the
  family uses (§B6's note on Riser is the same point from the other side).
- **Embers' 6 s drop refractory is now a signed window** (010-T3.3, a two-line change). It was
  `t − last_drop_t > 6.0`, which reads a **negative** delta as "too soon": a tap re-anchor moves
  musical time by up to a bar and can move it backwards, and the next drop would then be
  swallowed for as long as the clock stayed behind. Riser already used
  `!(0.0..REFRACTORY).contains(&(t − last))`; Embers now matches it. Pinned by
  `a_backwards_clock_re_arms_the_drop`.
- **The night palette is a 64-stop approximation, and says so at two places.** `night_palette`
  resamples the continuous remap into 64 stops, which the palette then linearly interpolates
  between. The remap is piecewise — `NA-FR-COL-2`'s warm cap and the purple mask are *clamps* —
  so a stop boundary that straddles a clamp **knee** rounds the corner slightly, and the
  wrap **seam** (stop 63 → stop 0) is a straight line across whatever the two ends happen to be
  rather than the remap's own path. Both are sub-LSB on the booth's amber at 8 bits, which is why
  64 stops was enough; a palette with a hard hue step would need more.
- **`onset_seq` and `bass_flux_norm` have no consumer today.** Embers' drop gate reads the
  `flux_norm` *level*, Riser's too, and Core spends `kick_seq`; nothing takes `onset_seq`, and
  `bass_flux_norm` is only ever read inside the detector (it is what produces `kick_seq`). Both
  stay on `AudioBands`: they cost 8 bytes in a struct that is copied once per frame, they are
  already tested, and the 8-band retune is exactly the kind of work that will want them.
- **`CH[]`, VJ 2's preset table, is `FX.cpp:8719-8726`** (the `BVJChild` struct at 8716, the six
  rows at 8720-8725). Cited from D6; repeated here because the line numbers in the plan drifted
  by two during the port.
- **f32 `t_secs` over an eight-hour night.** At 28 800 s an `f32` ulp is ~2 ms (`2^-9` of a
  second at exponent 14), so the show clock's resolution degrades through the night. No 010
  consumer is sensitive at that level: every envelope is driven by `dt_secs` (a small number,
  full precision), the beat helpers compute on differences, and the two effects that *do* compare
  absolute times — Embers' and Riser's 6 s refractories — are three orders of magnitude coarser.
  Worth knowing rather than worth fixing: the `as_secs_f32` at the root is pre-existing in
  `app.rs` and shared by every pattern and modulator in the tree, so changing it is not a 010
  decision.

## Verification

1. **`make ci`** (fmt, clippy `--all-targets --all-features -D warnings`, nextest, doctests) plus
   `cargo check --no-default-features --all-targets`, green after every task. `rustfmt --edition
   2024 <file>` per touched file — a bare `rustfmt <file>` recurses through `mod` declarations and
   rewrites unrelated files.
2. **Per-effect unit tests** (§B): determinism for a seed, `n ∈ {0, 1, 60, 1000}` with and
   without geometry, exact black where the effect claims black, the warm-only invariant, and one
   test per named deviation. Shared tests extended:
   `every_effect_renders_with_and_without_geometry` runs over **both** registry kinds with a
   fourth 3-row `rows` input (stateful: fresh state, three steps); `choice_params_are_well_formed`
   covers `all()`.
3. **Slot tests** (D10): reset on effect-id change, reset on pixel-count change, evicted on
   disable/remove/content change, survives a param edit, blackout steps and discards, a panicking
   `StepEffect` does not propagate.
4. **Goldens** (`tests/booth_golden.rs`, ungated): a `Rows [150,88,34]` fixture through the real
   `RigRuntime::tick` at 60 Hz for 16 beats at 124 BPM with a scripted `AudioBands` track
   (silence → kick → drop, injected per tick through `tick`'s `EffectInput`), one **time × pixel**
   PNG per **child** (272 wide, one row per frame), tolerance 2, `UPDATE_GOLDEN=1`, same
   conventions as `tests/pattern_golden.rs`. `amber_swirl_panel.png` must stay unchanged.
   **Directors get structural tests only** for now (mode sequence, the cut lands on the `q` grid,
   pre-cut `dim ≥ 0.55`, `mix(0) = 0` / `mix(1) = 1`, Embers under VJ 2 samples `booth_heat`, no
   repeat across a lap seam, the incoming child's state is reset on a cut) — director pixel
   goldens land **after** the hardware retune (**T2.3c**), or they churn on every threshold
   change. **Shipped:** the six child goldens plus a seventh, `booth_riser_build.png` (T2.3b) —
   Riser on a 4-bar phrase over 20 beats, so the whole climb, the boundary bloom and the release
   tail fit in one image. `tests/golden/README.md` carries the reading key.
5. **Perf:** `rig_tick_1000px_under_1ms` (release, `--ignored`) gains **two** booth phases — a
   1000-px `Rows [400,300,200,100]` running each child (phase 4), and the same fixture running
   each **director** with every tick timed across two laps so a dissolve cannot be averaged away
   (phase 5). Numbers recorded in the tasks file; measured, the whole family sits at 102–123 µs,
   an order of magnitude under the 1 ms budget, and a dissolve (two children plus the snapshot
   blend) costs ~6 % on top. The pre-measurement estimate — "credibly 300–500 µs" from
   `noise3`×1000 + the Core LUT + 4× `blur1d` + 1000 `lerp_rgb` — was **3–4× pessimistic**.
6. **Migration:** a v19 project with cues loads at v20 byte-identically (stamp-only); the fixture
   proptest round-trips `Rows`.
7. **Hardware A/B on the real strip.** rmap runs `Rows [150,88,34]` patched at universe 1
   channel 1 (272 px = 170 + 102, rolling over into universe 2). The WLED ESP32 is set to
   **Sync → Realtime, Art-Net, start universe 1, DMX mode Multi RGB, colour order GRB**. Set
   rmap's per-fixture `Transfer.gamma` to match the node's realtime gamma setting — **1.0 on both
   sides for a fair A/B**, because the two gamma stages are the one thing that will make a correct
   port look wrong. Same music into both mics. Per child: run the native WLED effect, then rmap's,
   capture `specs/screenshots/2026-xx-booth-<effect>-{wled,rmap}.jpg`; then both directors for
   ≥2 rotations plus a forced drop (mute/unmute the kick). **Expect the look and the beat-lock to
   match, not the frames.**

### Requirements carried from the WLED specs

| ID | Where rmap satisfies it — or relaxes it |
|---|---|
| `DP-1` separate intensity / colour / movement | Held per effect; rows keep distinct jobs (Comet's counter-run, Core's wings, Strokes' chord spread). |
| `DP-2` contrast and restraint | Held: Riser ducks the rest field under the climb; the directors' pre-cut dim is contrast, not brightness. |
| `DP-3` slow over aggressive, all changes cross-fade | Held: the director freeze-dissolve (D6) is the only cut, and it is beat-locked and eased. |
| `DP-4` warm light, white accents only | Held and **tested**: `never_cooler_than_the_palette` on Comet/Core/Riser, `warm_only_on_booth_festival` on Aurora/Strokes (invariant `b ≤ 1.25·r + 1`, §B1). |
| `DP-5` no strobe | Held: no per-frame toggling anywhere; Strokes' attack is a 50 ms ease, Comet's flash decays over 300 ms. |
| `DP-6` principled senses (flux, AGC-relative thresholds) | Held and **improved**: one detector (D4) instead of per-effect flux, baselines seeded correctly. Spectral **centroid** is not ported — no consumer survived the mic-beat cull. |
| `DP-7` honest scope (energy heuristic, not music structure) | Held: tempo and the 4-beat grid are reliable, true phrase structure is not. The phrase origin is the tap (§B6), stated as such. |
| `FR-CANVAS-1` one segment across all 272 px, `{start, len, reversed}` per row | `FixtureKind::Rows` + `RowView` (D5). One fixture, one wire, three rows. |
| `FR-CANVAS-2` normalised `x` per row, `reversed` corrects wiring | `shared::row_x` / `RowView::buf_from_visual`, exact inverses, test-pinned. |
| `FR-CANVAS-3` smootherstep edge falloff in normalised space | `booth::shared::smootherstep` (quintic `bf_smooth`), distinct from the pattern library's cubic `smoothstep`. |
| `FR-MAP-1` warm hue band, never full-spectrum | Relaxed in form, kept in effect: hue comes from the **palette** (`booth_festival`), not a centroid-derived FastLED hue. A user may point a booth effect at a cold palette; the defaults cannot. |
| `FR-MAP-2` white accents, warm-clamped blooms | Held: `WARM_WHITE (255,224,170)`, `warm_add` with `WARM_BLOOM (1,.9,.6)` / `WARM_HEAD (1,.88,.6)`. |
| `FR-MAP-3` no strobe | See `DP-5`. |
| `FR-MAP-4` low per-pixel grain (diffusion) | Held: per-row `blur1d` at the WLED amounts (Aurora 44, Riser 40, Embers 26, Core 24, Comet 18, Strokes 10). |
| `FR-MAP-5` power-aware, no sustained full white | Held by construction (warm beacon is cheaper than white on WS2812). **Relaxed:** rmap has no output-side power limiter — the WLED node's limiter is no longer in the path when rmap drives Art-Net directly. Author to the same restraint. |
| `NA-FR-ARC-1` one read-head | `night_arc::read_head` / `read_head_window`. |
| `NA-FR-ARC-2` out-of-window standby, not clamp | Held — and it is now the *only* degraded mode (D7). |
| `NA-FR-ARC-3` night-depth bell `N` | `night_arc::night_depth`, parity-tested against the header. |
| `NA-FR-ARC-4` colour indexed on `p`, not `N` | `night_arc::palette_phase` / `white_lift` / `weissglut_cool`, all on `p`. |
| `NA-FR-ARC-5` validity gate is load-bearing | Becomes `Option<u32>` from `Clock::wall_seconds_of_day`: `None` → standby. |
| `NA-FR-ARC-6` clockless free-run | **Dropped for rmap** (D7). A laptop has a clock; no clock or outside the window → standby, matching `dmx_show.py`. `free_run` is ported for parity tests only. |
| `NA-FR-COL-1` remap injected in `bf_color` | **Relaxed in mechanism:** the same arithmetic as a derived 64-stop `Palette` substituted by the director (D6). No global hook, and it is unit-testable. |
| `NA-FR-COL-2..5` warm cap, purple mask, chromatic-warm lift, cool crossfade | Held in `night_arc::night_palette`, parity-tested. See the `NA-DEC-7` lift/cool finding in §B8. |
| `NA-FR-VJ-3` `q 32→16` gear change, not a lerp | Held: discrete at `p ≥ 0.44`. |
| `NA-FR-VJ-4` night-weighted ring pool | Held: `RING_W[6][6]`, `ring_draw` keeps the modulo bias on purpose. |
| `NA-DEC-7` mirrored constants, three machines | Held and made explicit in `night_arc.rs`'s module doc; the firmware parity harness `$W/logging_server/check_night_arc_firmware.py` is ported into this file's tests. |

## Non-goals

- **A GPU port of the stateful children.** GPU patterns have no feedback textures (009 D5), and
  the tap loses row identity. Aurora is the only candidate for a WGSL twin, and it is not needed.
- **Pixel-level cue dissolve.** The director's freeze-dissolve is inside one effect on one
  fixture. A rig-wide pixel crossfade is Phase 6 territory and would overlap the cuelist work.
- **Mic beat tracking in rmap.** The show clock is the grid (D3). *Amended 2026-09-27
  (spec 011, Q1):* DJ Link is no longer a non-goal — it **drives** the one show clock when the
  operator selects it as the clock source, so there is still exactly one grid and D3 holds.
- **Multi-projector / multi-fixture "one picture" booth effects.** The family is authored per
  fixture, across that fixture's rows. Stage-space patterns already exist for the other case.
- **Porting the other 11 `mode_booth_*` effects** (D1).

## Open items

1. **8-band threshold retune on the strip.** `ONSET_FLUX_RATIO 1.8`, `KICK_FLUX_RATIO 1.8`,
   Embers' 2.4 / 1.5 / 0.04 and the director's quiet/kick-lost thresholds were tuned on WLED's
   16 bins at 0..255. They are `const`s; retune them at the bench with the real mic before the
   hardware A/B, not during it.
2. **Director pixel goldens (T2.3c)** land after that retune (structural tests hold the line
   until then). *Not to be confused with T2.3b, which shipped:* that id names the Riser-build
   golden and the director **perf** phase, both in the tree.
3. **The Night Arc lift/cool window** (`NA-DEC-7`, §B8): the warm-white lift is suppressed
   wherever the cool crossfade is open, so the intended white-hot peak before the cool never
   happens. Deciding it means changing the firmware header, `dmx_show.py` and `night_arc.rs`
   together. Open for Arne.
4. **Choice and boolean params cannot be bound from the UI** (009 review item) — they render as
   combos without a binding chip. `traverse_beats`, `counter_run`, `quantise`, `flux_burst`,
   `downbeat_xl`, `kick_pumps`, `downbeat_accent`, `phrase_bars`, `build_span`, `flux_drops`,
   `release_hit` are all affected. They can still be bound through JSON or OSC. Accepted.
5. **No inspector readout of the Night Arc's read-head.** The arc is *silent* in standby — it
   holds the Ankunft anchor, which is calm, warm and not black — so at 20:30 nothing on screen
   distinguishes "running at `p = 0`" from "the laptop's time zone is wrong and the arc never
   started". 010-T3.3 closed the show-day hole with a `tracing::info!` on every
   standby ↔ running ↔ scrub transition (`night arc: running p=0.00`, plus `sod` and the window)
   and checklist item 17e. A readout **in the inspector** is still missing and is not a small
   change: `NightArcState::arc_position()` lives in a `RigRuntime` state slot, and `rig_frame` —
   the only thing the UI sees per frame — carries pixels, not effect state. It would need a
   runtime → UI channel (a per-fixture "effect says" string or a typed status enum on
   `RigFrame`), which is a framework decision, not a booth one. Open.
6. **`core` → `pump.rs` rename: done.** The module is `booth::pump`, the struct is `Core`, the
   effect **id stays `booth_core`** and no show file is affected. Named here because it was carried
   as pending through Phase 1.
