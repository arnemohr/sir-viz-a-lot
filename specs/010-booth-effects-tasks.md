# 010 — Booth effects: task tracker

Companion to `010-booth-effects.md`. One commit per task, `010-T<phase>.<n>: <title>`.
`S` / `M` / `L` is the size estimate from the plan's phase table, not a model.
Every task: `make ci` + `cargo check --no-default-features --all-targets` green;
**`rustfmt --edition 2024 <file>`** on touched files — a bare `rustfmt <file>` recurses through
`mod` declarations and rewrites unrelated files, and the tree carries uncommitted work.
Gate cleared 2026-09-23: §Decisions ratified (scope = live lineage · home = CPU stateful ·
beat source = the show clock · night clock = wall clock with manual scrub).

**Status 2026-09-24:** Phase 0, Phase 1, both directors, the goldens (T2.3a) and the
Riser-build golden + perf phases (T2.3b) are **done**; docs (T3.1) and the post-review fix-ups
(T3.3) landed. Outstanding: **T2.3c** (director *pixel* goldens, waiting on the 8-band retune)
and **T3.2** (the hardware A/B), the only hardware-gated item.
**Test counts:** baseline before 010 = **2297** (5 skipped, the 009 final gate); after Phase 1 =
**2645**. `cargo nextest run` for the library, `--bins -E 'test(/inspector::content/)'` for the
inspector (`ui` lives in the **bin** crate, so `--lib ui` matches nothing).

## Phase 0 — framework (spec D2–D10)

- [x] **010-T0.1 (M)** `StepEffect` + `DynStateful` + one `REGISTRY` of
  `EffectRef::{Stateless, Stateful}` with forwarding `id/name/description/params/default_palette`
  and `is_stateful`; `EffectInput` gains `dt_secs`, `prev_t_secs`, `rows: &[RowView]`,
  `wall_clock_sod: Option<u32>` (all four on `STILL`; the one literal without `..STILL` is
  `tick_rig`); edge helpers `beats` / `prev_beats` / `crossed` / `crossings` / `is_downbeat` in
  `effects/shared/phase.rs`; `RowView` in `effects/shared/rows.rs`.
  *Accept:* both registry kinds resolve through `find`; the four UI `effects::find` sites compile
  unchanged; an exact grid landing counts once.
  **Shipped:** `RowView::global(visual) -> buffer` and `row_x(buffer) -> visual 0..1` are exact
  inverses (test-pinned); `crossed`/`crossings` share `grid_index_at_or_below` with a ±1 float
  correction; `EffectRef` has a hand-written `Debug`. One extra call site beyond the four known:
  `tests/pattern_gpu.rs:616` (behind `gpu-tests`).
- [x] **010-T0.2 (M)** `RigRuntime.effect_state`: one `EffectSlot` per fixture, lazily created,
  reset on effect-id / pixel-count change, evicted on disable / remove / content change;
  blackout **steps and discards**; `step_dyn` wrapped in `catch_unwind`.
  *Accept:* eviction keyed on the effect **id** (Comet's trail never reaches Strokes), a panicking
  `StepEffect` blacks out one fixture and warns once, a param edit does not touch the slot.
  **Shipped:** `EffectSlot { effect_id, n, state, prev_t, warned }`, the panic-log latch a
  per-slot bool; blacked-out stateful fixtures count toward the eviction size guard; `find`
  consults a `#[cfg(test)] TEST_EXTRA` slice holding `__test_counter`, a test-only `StepEffect`.
  Test `stateful_step_panic_does_not_propagate` beside `render_panic_does_not_propagate`.
- [x] **010-T0.3 (L)** `FixtureKind::Rows { rows: Vec<RowSpan { len, reverse, x, y }> }`,
  `rows_positions` (one pitch from the longest row), `RowView` cache per fixture, schema **v20**
  (stamp-only), proptest arm, every non-wildcard `FixtureKind` match site, UI (kind combo,
  per-row len / reverse / y, add/remove, `+ Add ▸ Rows`, glyph, stage px size).
  *Accept:* a v19 project + cues load byte-identically; `Rows` round-trips; pixel count = Σ len.
  **Shipped:** `booth_rows()` = `[150 y 0.0, 88 y +0.5, 34 y −0.5]`; `rows` travel on
  `FixturePixels` (frame slot), not copied from the cache, because `step_stateful` is `&mut self`;
  Panel row reversal derived from two `panel_cell_for_index` calls XOR `panel_origin_flips`, never
  a hand-written serpentine rule (4×3 serpentine TopLeft → middle row reversed);
  `rows_cell_for_index` returns a *spatial* local index and the buffer offset is `i − start`;
  pitch guard `(max_len − 1).max(1)`. Five non-exhaustive match sites outside core
  (`browser/rig.rs` ×3, `inspector/fixture.rs`, `stage/rig.rs`); `pattern_golden.rs` needed
  nothing. `src/project/CLAUDE.md` v20 note.
- [x] **010-T0.4 (M)** `src/modulators/onset.rs`: `OnsetDetector` + `AudioFeatures` running
  **inside** the FFT worker on the raw bands before the 0.7/0.3 smoothing; `AudioBands` grows the
  feature fields; `current_audio_bands()` switches to `from_features`.
  *Accept:* `from_features(f).to_array() == from_fft_bands(&f.smoothed).to_array()` (today's GPU
  and `energy_gradient` feel is unchanged); onsets are sequence counters, not booleans.
  **Shipped — real behaviour change:** seeding `flux_base` on the literal first hop seeds it to
  **zero**, so the EMA crossed the 0.01 floor at full signal and fired phantom onsets ~1 s after
  start (WLED has the same latent bug, hidden by `samplePeak`). Fix: the flux baselines seed on
  the **first hop with any flux** — the first hit after start or true silence seeds instead of
  firing. `AudioFeatures` also carries instantaneous `bass` (bins 1..=4). Two locks on the
  provider (bands, 32 B hot path, vs features, ~90 B). `SeqTracker` lives in `onset.rs` with
  `new(seq)`; `booth/shared.rs` re-exports it. The four `AudioBands { low, mid, high, level }`
  literals in `energy_gradient.rs` updated.
- [x] **010-T0.5 (S)** `Clock::wall_seconds_of_day()` + `EffectInput.wall_clock_sod` filled in
  `tick_rig`. *Accept:* no new crate; DST correct; a failed poll does not thrash.
  **Shipped:** objc2 route (`NSTimeZone::localTimeZone()` + `NSDate`, both in
  `objc2-foundation`'s defaults) — **zero dependency edits**, and `localTimeZone` is
  auto-updating so DST folds in. `Clock::wall_seconds_of_day(&mut self)` caches 250 ms, including
  a failed poll.
- [x] **010-T0.6 (S)** `effects/booth/{mod,shared}.rs` + `effects/shared/rows.rs` + three palettes
  (`booth_festival`, `booth_nightcool`, `booth_heat`), palette count test 9 → **12**.
  *Accept:* every helper names the C++ it replaces; FastLED semantics verified from
  `.pio/libdeps` source, not from memory.
  **Shipped:** `booth_heat` runs **hot at `t = 0` → dark at `t = 1`** (`heat = age/life`; the plan
  had it inverted). `WARM_HEAD` (G .88) is marginally *more* amber than `WARM_BLOOM` (G .90), not
  whiter. FastLED `scale8` is the `FASTLED_SCALE8_FIXED` variant `(i·(s+1))>>8`, not
  `scale8_video`. `blur1d`'s centre stops being the brightest tap above amount 170 (the booth's
  10–44 are safe). `ktau`/`ema` take **seconds** where `KTAU` took milliseconds.
- [x] **010-T0.7 (S)** Inspector: content picker over both registry kinds, stateful preview from
  the live frame. *Accept:* a stateful effect previews live, a disabled fixture still previews.
  **Shipped:** `prefers_live_preview(content)` shares the `CanvasSample` live-frame path; no hover
  hint on the still fallback (`CanvasSample` has none either); `⟳` marks stateful entries in the
  picker. Note: `ui` is in the **bin** crate, so `cargo nextest run --lib ui` covers nothing — use
  `--bins -E 'test(/inspector::content/)'`. `src/ui/CLAUDE.md` paragraph.

## Phase 1 — the six ring children (spec B1–B6)

Order: T1.1 → T1.2 (proves the stateful path) → T1.3 ∥ T1.4 ∥ T1.5 ∥ T1.6.

- [x] **010-T1.1 (S)** `booth/aurora.rs`, `booth_aurora`, stateless `StripEffect`, default palette
  `booth_festival`. *Accept:* deterministic; `n ∈ {0,1,60,1000}`; rows differ and are continuous;
  black at brightness 0; warm-only on `booth_festival`.
  **Shipped:** the warm-only invariant is `b ≤ 1.25·r + 1` **and** share of `b > r` < 3 % — the
  festival palette's purple whisper (150,55,175) makes the strict `b ≤ r` false by design on
  ~1.4 % of pixels. `palette_period_s` is a **period** (15–60 s), inverting WLED's speed slider.
- [x] **010-T1.2 (M)** `booth/comet.rs`, `booth_comet`, the **first `StepEffect`**.
  *Accept:* the arrival lands the bloom at the far end of row 0 and the near end of the wings under
  `counter_run`; the trail decays monotonically with `dt`; a 0.25 s stall leaves no gap; exact
  black once flash and trail have decayed.
  **Shipped:** `prev_f` dropped (no reader once `crossed` is the edge); reads **no audio at all**;
  `impact_bloom` max 1.0; the impact test is **differential** (bloom 0.6 vs 0.0), because on the
  arrival frame the relaunched head is the brightest thing; `brightness 0` alone is not black on
  an arrival frame (the bloom is additive, as in WLED); `pal_phase` wrapped `rem_euclid`.
  Frictions fixed in-tree afterwards: `RowView::buf_from_visual` + `RowView::fits`,
  `rows_or_single` degrading unless **every** row fits, and the CLAUDE.md rule "`out` is a fresh
  buffer every step — write every pixel".
- [x] **010-T1.3 (M)** `booth/embers.rs`, `booth_embers`, default palette `booth_heat`.
  *Accept:* silence → black within `life`; ≤ 3 spawns per 8th; a drop burst of 8–10 from `x = 0.5`;
  seed-deterministic; the drop gate needs a surge over the baseline.
  **Shipped:** `prev_eighth` and `onsets: SeqTracker` both dropped — `crossed(input, 0.5)` is the
  edge and the drop gate reads the `flux_norm` **level**, not an event, so a tracker would have no
  `take` site. `sample_clamped` only (an age ramp must not wrap back to gold). Silence bound is
  **< 5 s** to exact black, measured (`losing_audio_fades_to_exact_black`).
- [x] **010-T1.4 (M)** `booth/strokes.rs`, `booth_strokes`.
  *Accept:* a stroke never crosses a row seam; the steal-guard never kills a stroke < 75 % faded;
  the attack is ≥ 50 ms and an ease, not a cut; silence ends in exact black.
  **Shipped:** the attack is the **cubic** smoothstep (`FX.cpp:8340`) — the only cubic in the
  family; the fade stays quintic. Length truncates; the position bounds are applied
  **sequentially**, because `clamp(3, row.len)` **panics** for a row shorter than 3 px. No
  `brightness` param (WLED has none). Strokes reads `audio.level` only. The steal-guard's "skip
  spawn" branch is unreachable at the widest settings (steady population ≈ 6 of 14) and is tested
  directly.
- [x] **010-T1.5 (M)** `booth/pump.rs`, `booth_core`.
  *Accept:* the wavefront reaches a 34-px row end before the 150-px end; the LUT matches a
  brute-force `exp` within 1e-3; a `kick_seq` burst adds exactly one pulse; black in silence after
  `glow`.
  **Shipped:** `bass = 0.5·(bands[0] + bands[1])` — there is no instantaneous bass on
  `AudioBands`, `low` already reaches 690 Hz and `bass_env` smooths it anyway (the plan said
  `mean(bands[0..3])`). `pump_beats` exposed as the physical quantity (0.5 fast … 1.6 slow),
  inverting WLED's slider. `Pulse::down` was write-only in WLED → dropped; `t0` → per-pulse `age`;
  `lastKick` → a countdown. Grid accent 0.7, kick accent 0.75 (both C++ factors kept). The
  `k_step` exponent is capped at 88 to avoid `inf · 0 = NaN`. **Module named `pump.rs`** because
  `core` shadows the `core` crate inside `booth::`; the effect id is unchanged.
- [x] **010-T1.6 (M)** `booth/riser.rs`, `booth_riser`.
  *Accept:* `rise == 0` outside the span; the fill edge reaches the row ends exactly on the
  boundary; the release covers the collapse; the rest field is exact black at `rest_level 0`.
  **Shipped:** no `SeqTracker` — the drop gate is a level test on `flux_norm`, as in the C++.
  Cause A / Cause C seeds are moot on the show clock; Cause B is handled by the detector's seeding
  (T0.4). WLED's reversed-row double flip cancels out, so its `x` is effectively wire order; rmap
  uses the visual convention (identical for the forward-wired booth rows).
  `fill = if release > rise { smootherstep(release) } else { rise }` ported **verbatim**, not as a
  `max`. Lobe falloff is smoothstep (Riser's own copy), `fieldDiv` flat 1.5. The release test was
  re-specced to an **absolute** bound.

## Phase 2 — directors, goldens, perf (spec B7–B8, §Verification)

- [x] **010-T2.1 (L) — done 2026-09-23.** `booth/director.rs` (`booth_vj2`, registered): `DirectorCore` (typed child states, the
  `CH[]` preset table, freeze-dissolve, pre-cut dim, quantised cuts) + `BoothVj2` + its `REGISTRY`
  line. *Accept:* with scripted `AudioBands` — quiet 1.5 s → Aurora on the next bar; kick lost
  1.2 s with highs rising → Riser latched; kick return while loud → DROP on the next beat, held
  `hold_bars`; rotation lands on the `q` grid; `mix(0) = 0` / `mix(1) = 1`; `dim ≥ 0.55`; no repeat
  across the lap seam; the incoming child's state is reset on a cut; Embers under VJ 2 samples
  `booth_heat`. Thresholds live in a `DirectorTuning` const the tests override.
  *The likeliest blow-up in the plan: a ~300-line mode machine whose transitions hang on
  thresholds that need the 8-band retune.*
- [x] **010-T2.2a (M)** `booth/night_arc.rs`: the Night Arc timeline as **pure functions** — no
  effect, no state, no registry entry. *Accept:* parity with a host-compiled
  `$W/wled00/booth_night_arc.h`; `read_head` at 20:29 / 20:30 / 00:00 / 04:30 / 04:31; lanes at the
  six anchors; `palette_phase ≤ 0.78` for all inputs; `ring_draw` = 4 distinct, weight-0 excluded.
  **Shipped:** verified against the host-compiled header over **18 232 values, zero differences
  > 2e-6**. `ring_draw` keeps `hw_random8`'s `% tot` modulo bias **on purpose**.
  `read_head_window(start, end)` unwraps when `end <= start`. **Firmware finding:**
  `lf = white_lift·(1 − wg)` is 0 wherever the cool crossfade is open; the lift peaks at ≈0.088
  near `p = 0.44` and only co-acts with cool on the fade-out (`p ≈ 0.72–0.78`). The "white-hot peak
  before it cools" needs the lift window to open **before 0.41** — an `NA-DEC-7` lockstep decision
  for the firmware **and** `dmx_show.py`, **not a port bug** (spec §B8, open item 3).
  `#![allow(dead_code)]` carried until T2.2b gave the helpers a caller; dropped there.
- [x] **010-T2.2b (M)** `BoothNightArc` over `DirectorCore` (`booth_night_arc`, registered): lanes
  override rotate/variety/dissolve, `night_pos` scrub vs auto, window params, standby outside the
  window, the `q 32→16` gear change at `p ≥ 0.44`, `quiet_th·(1 − 0.45N)`, the derived night
  palette substituted for `booth_festival`, plateau wander on `t_secs`. *Accept:* manual scrub
  overrides auto; standby holds Ankunft calm; the derived palette is resampled once per second; the
  `allow(dead_code)` on `night_arc.rs` is removed.
  **Shipped:** the ring seam on `DirectorCore` is `queue_ring(ring)` / `ring_queued()` — a
  `pending_ring: Option<[Child; 4]>` adopted in `advance_ring` at the **lap seam** (and on the very
  first frame, where there is no lap to wait for), so a movement boundary never cuts mid-lap and
  the no-repeat-across-the-seam swap still runs after it. The weighted draw is re-armed on a
  movement change **and** whenever the core has consumed the last one, which is where the C++ calls
  `na_ring_draw` (inside `advanceRing`, per lap) — so a long movement still re-casts every lap
  rather than holding one draw for hours. Ring RNG is seeded once from `input.seed ^ "NA_RING"`,
  separate from the core's, so queuing a cast cannot shift the director's own shuffle stream.
  Palette re-derivation is gated on **show** time (`t_secs`), not the wall clock, so a paused show
  holds the colour with the picture; `p` keeps moving underneath and the first advancing frame
  catches up. A `#[cfg(test)]` derivation counter on the state makes "at most once a second" a
  test rather than a claim; `NightArcState::arc_position()` exposes the read-head (`None` =
  standby) for tests and later telemetry. Params are the `@` string's seven minus Variety /
  Dissolve / Flux assist, plus the two rmap window params; `phrase_lock` defaults **off**.
  `read_head_of` / `director_inputs` are free functions, so p-selection and the lanes are unit
  tests rather than 600-frame runs. 14 new tests on top of T2.2a's 19 (247 in
  `--lib rig::effects`, 2728 in the full run).
- [x] **010-T2.3a (M)** `tests/booth_golden.rs`: a `Rows [150,88,34]` fixture through
  the real `RigRuntime::tick` at 60 Hz for 16 beats at 124 BPM with a scripted `AudioBands` track
  (silence → kick → drop), one **time × pixel** PNG per **child** (272 wide, one row per frame),
  tolerance 2, `UPDATE_GOLDEN=1`, `tests/golden/README.md` rows; plus the booth phase of
  `rig_tick_1000px_under_1ms` (1000-px `Rows [400,300,200,100]` running a director mid-dissolve).
  *Accept:* goldens eyeballed once, `amber_swirl_panel.png` unchanged, release numbers recorded
  here.
  **Shipped:** six child PNGs (272 × 465) plus the sanity tests that do not read the PNGs at all
  (Embers and Strokes black through the silent lead-in; Aurora, Comet, Core and Riser not).
- [x] **010-T2.3b (S)** The **Riser build golden** (`booth_riser_build.png`, 272 × 581 — a 4-bar
  phrase over 20 beats, so the whole climb, the boundary bloom at beat 16 and the release tail
  fit in one image, with two assertions beside it that do not read the PNG) and the **director
  perf phase** of `rig_tick_1000px_under_1ms`.
  **Perf, release profile, 1000-px `Rows [400,300,200,100]`, mean µs per `RigRuntime::tick`:**

  | phase 4 — one child | `comet` | `strokes` | `embers` | `core` | `riser` | `aurora` |
  |---|---|---|---|---|---|---|
  | µs / tick | 111 | 102 | 102 | 110 | 114 | 116 |

  | phase 5 — one director | mean µs | worst 60-tick window |
  |---|---|---|
  | `booth_vj2` (`rotate_bars 8`, `dissolve_beats 6`, `phrase_lock` off) | 106 | 112 |
  | `booth_night_arc` (`night_pos 0.6`) | 116 | 123 |

  So a dissolve — two children over the same 1000 px plus the snapshot blend — costs about 6 %,
  and the whole family sits an order of magnitude under the 1 ms budget. The plan's "credibly
  300–500 µs" estimate was 3–4× pessimistic.
- [ ] **010-T2.3c (S) — pending (after the retune).** Director **pixel** goldens. Deliberately
  deferred behind T2.1's structural tests: before the 8-band threshold retune they would churn on
  every threshold change. *Renamed from T2.3b, which the Riser-build golden and the director perf
  phase already ship under (the id collided in `tests/booth_golden.rs`, `tests/golden/README.md`
  and `src/rig/runtime.rs`; the code keeps T2.3b and this deferred item moves).*
## Phase 3 — docs + hardware (spec §Verification 7)

- [x] **010-T3.1 (M)** Spec `010-booth-effects.md` + this tracker + the documentation
  amendments: `009-generative-patterns.md` D1-amended sentence, `004-phase-5-…` supersession note
  and three pointers, `roadmap.md` §5 index line, `src/rig/CLAUDE.md` (names the spec file),
  `CHANGELOG.md`, `docs/show-day-checklist.md` "Booth effects", `tests/golden/README.md`.
  *Accept:* every deviation in the plan's implementation log appears in the spec as a decision or
  a named deviation; requirement ids stay stable.
- [ ] **010-T3.2 (M) — pending hardware.** Acceptance A/B on the real 272-px booth strip per spec
  §Verification 7: rmap `Rows [150,88,34]` at universe 1 ch 1 (170 + 102, rolling into universe 2);
  WLED in **Sync → Realtime, Art-Net, start universe 1, DMX Multi RGB, colour order GRB**; rmap
  `Transfer.gamma` **1.0** to match the node's realtime gamma for a fair A/B; same music into both
  mics. Per child: native WLED, then rmap, captures
  `specs/screenshots/2026-xx-booth-<effect>-{wled,rmap}.jpg`; then both directors for ≥ 2 rotations
  plus a forced drop (mute/unmute the kick). Expect the look and the beat-lock to match, **not the
  frames**. Then a review note `010-booth-effects-review.md` with the open defects.
- [x] **010-T3.3 (M)** Post-review fix-ups. An independent review of the finished port found no
  blockers; these are its should-fixes.
  1. **`AudioBands` carries `level_fast` and `bass`** (spec D4). The detector's τ 250 ms `level`
     and its DC-free bins-`1..=4` `bass` were computed in the worker and then thrown away at the
     `AudioBands` boundary, so the ported gates were reading substitutes. `low/mid/high/level`
     and `to_array()` are untouched — the GPU fold's identity test still pins them — and
     `from_fft_bands` fills documented fallbacks (`level_fast = level`,
     `bass = 0.5·(b[0] + b[1])`) rather than a zero that would read as silence. VJ 2's three
     `st.level` gates (`FX.cpp:8815` / `8851-8852` / `8875`) now read `level_fast`; `level_slow`
     is unchanged. Core's `bass` is now `audio.bass`.
  2. **Core's `SeqTracker` is primed on the first step** (`have_edge`). A fresh `CoreState` — cue
     recall, or a director cutting into Core — used to `take` the whole night's accumulated
     `kick_seq` and emit a pump nothing played. `SeqTracker` has exactly one consumer
     (`grep SeqTracker`), so there was nothing else to fix.
  3. **`uses_fixture_palette()`** on `StripEffect` / `StepEffect` / `DynStateful` / `EffectRef`, a
     default `true` (so the "one file + one registry line" recipe is untouched) returning `false`
     for the two directors. The content inspector replaces the palette combo with a weak
     "palette: driven by the director (each child uses its own)" instead of drawing a control
     that changes nothing. Registry-wide test: the two directors are the only `false`.
  4. **Night Arc standby is logged** — one `tracing::info!` per standby ↔ running ↔ manual-scrub
     transition, and show-day checklist item 17e. An *inspector* readout needs a runtime → UI
     channel that does not exist (spec Open items 5).
  5. **Rows editor "Auto y"** seeds every row with its existing auto-spread value when the
     operator unticks one, instead of collapsing the others onto the centre line
     (`rows_with_y_authored`, three tests).
  6. **Docs/status** — this header, T2.3a/b done, the T2.3b id collision resolved as T2.3c, the
     perf numbers above, the spec's status header and §B-notes, `CHANGELOG.md`.
  7. **`Params::get` falls back to the descriptor default on a non-finite value** — `f32::clamp`
     propagates `NaN`.
  Plus one code fix the review's notes implied: **Embers' 6 s drop refractory is now a signed
  window**, matching Riser, so a backwards tap re-anchor re-arms the drop instead of swallowing
  it. All seven booth goldens stayed byte-identical.
