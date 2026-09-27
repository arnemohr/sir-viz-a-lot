# 009 — review note (final, 2026-09-23, after Phase 5)

Spec 009 is implemented. Everything that can run without the WLED strip is green. What is left
is the hardware tour below, plus the risks listed under it.

## Status

- **Phase 1** (CPU framework, `amber_swirl`, LED gamma v16): T1.1–T1.9 shipped. Only the T1.10
  strip tour is left.
- **Phase 2** (GPU pattern layers, v17): T2.0–T2.8 shipped. The T2.8 pattern-on-strip check is
  left.
- **Phase 3** (user patterns + hot reload): T3.0–T3.6 shipped.
- **Phase 4** (LEDs-only layers, v18): T4.1–T4.3 shipped. The LED-only-on-strip check is left.
- **Phase 5** (control and finish, v19): T5.1–T5.4b shipped. Decision record:
  `009-clock-time-decision.md`.
- **Show reliability:** the frame loop no longer spins when nothing presents (see "Ring full"
  below).
- **Gates (2026-09-23, final):** fmt · clippy `--all-targets --all-features -D warnings` ·
  `check --no-default-features --all-targets` · nextest 2297 (5 skipped) · nextest `gpu-tests`
  2336 (6 skipped) · doctests green · `build --profile release-show` green (1 m 41 s incremental).

## Pending hardware: one sitting on the 300 px WLED strip

1. **T1.10 strip tour.** Set the strip to `Effect: amber_swirl` at the defaults with LED gamma 2.2.
   Check for centred bands, one direction of travel, no seam and no twitch. `Sync 2 bars` should
   land on the downbeat after tap tempo. Compare gamma 1.0 with 2.2 beside the simulator. Try
   `Space: Stage` with two strips. `B` should black out in the same frame. Captures go in
   `specs/screenshots/2026-09-2x-v6-swirl-{live,gamma,stage}.jpg`.
2. **T2.8 pattern on strip.** Put the strip on `CanvasSample` and add a Pattern layer
   (`+ Add layer → Pattern… → Amber swirl`) to the canvas. The strip should show the slice under
   it, one frame late. Then try Energy swirl with audio on and off. Captures go in
   `…-v6-pattern-{stage,strip}.jpg`.
3. **T4 LED-only on strip.** Set a Pattern layer to `Shows on: LEDs` only. The strip shows the
   pattern while the projector shows the base layer. The stage draws the hatched "LEDs only"
   outline.
4. **T5 on strip** (new):
   - Press `P` during the swirl: the strip holds its frame and Art-Net keeps sending it. Press
     `P` again: it resumes with no jump, and a `Sync 2` swirl is still on the bar.
   - Speed 2×: the strip moves twice as fast, with no jump at the switch.
   - Temporal dither on a slow 2.2 fade near black: no low-end steps and no visible flicker.
   - MIDI-learn a strip param (right-click → *Learn next MIDI CC*) and a pattern param, then move
     the knob.
   - Let the display sleep or hide the output window: the strips keep animating, and the log
     shows `frame pacing … pacing to 60 Hz` and no `ring full`.

## Ring full (investigated, fixed)

**Cause.** `Editing` / `GoLive` run the loop on `ControlFlow::Poll` and request a redraw every
tick. Only the swapchain throttles the loop: `get_current_texture` blocks until the next vsync
drawable. An occluded surface (display asleep, window on another Space, minimised) returns
`Occluded` at once. Freeze acquires nothing. In both cases nothing blocks. The loop then ran at
about 200 Hz and submitted passes 1–4 plus a canvas-tap readback every time. The GPU fell behind
and the 3-slot readback ring stayed full, up to 189 consecutive skipped frames. The LEDs froze on
a stale tap. A heavy pattern (`noise_field`) made it visible; `palette_orbit` did not.

**Fix.** `OutputWindow.acquired` is set on every successful acquire, and output 0 clears it at
the start of each frame. `show_day::frame_pacer::FramePacer` records whether any output presented.
If none did, `about_to_wait` sets `ControlFlow::WaitUntil(last frame + 16.7 ms)` instead of
requesting redraws. A presented frame is never delayed, and the first successful acquire returns
to vsync. Passes 1–4, `tick_rig` and Art-Net keep running at 60 Hz, so the LEDs keep flowing.
One `info` log line marks each transition.

**Evidence.**
- Unit tests in `show_day::frame_pacer` (4). One simulates the 200 Hz occluded loop: it is capped
  at about 60 frames/s and recovers on the first present. Another wakes 4 ms late every time and
  still averages 60/s, because the schedule advances from the due time rather than from the late
  wake-up. A first cut paced from the wake-up and measured only 47–48 Hz.
- App smoke: debug build, `--windowed --autostart`, the stage-2 `noise_field` show, display
  asleep. That is the same condition that warned 1.2 s in on stage 2. Pacing engaged 30 ms
  after start. With `rmap::app=trace`, the per-second `canvas_tap` line showed `seq` rising
  60–61 per second for 15 s, with `in_flight=0 skipped=0` and no `ring full` warning.

**Not verified:** the show machine with the projector display actually asleep during GoLive.
That is in the hardware list above.

## Open defects and risks

- **UI is compile-checked only.** There is no egui harness. The clock button and speed combo,
  the choice combos, the modulator rows on pattern and strip params, the Bindings section for
  fixtures and the dither toggle have not been clicked through. Their logic is covered through
  `bind_param_mutation`, the keymap table and the manifest/`ParamDesc` tests. A driven capture
  pass is worth doing before a show.
- **Pattern perf gate headroom** is still about 1 ms. `perf_four_pattern_layers_within_budget`
  p99 was 15.87 ms (p50 6.36 ms, max 16.40 ms at 1280×720) in this run. Re-measure on the show machine, or gate on the T3.4b GPU
  timestamps instead.
- **Pause does not freeze the compute FX simulations.** Particles, spotlights and ripples step a
  fixed `DT = 1/60` per frame; their time inputs pause but their integration does not. Freeze
  (`F`) is the hold-the-projector control.
- **Per-layer audio-driven speed** still needs an accumulated per-layer phase. The show-level
  speed no longer jumps (musical time is re-anchored), but a pattern whose speed follows audio
  would. `energy_swirl` keeps driving brightness and offset.
- **Static choice params can't be bound from the UI.** They are combos without a chip. They can
  still be bound in JSON / OSC, and a bound one shows as a modulator row.
- **MIDI Start/Stop/Continue** are not mapped to clock pause. MIDI clock still sets BPM only.
- **Two outputs.** Each output window's `RedrawRequested` renders the full pipeline (unchanged
  from before 009). The pacer samples on output 0 only, so the idle rate applies to the loop and
  not to each window.
- **FX presets still share a params/clock buffer** (the old follow-up). Pattern layers avoid this
  by design. FX presets still have it.
- **`LearnTarget` is no longer `Copy`.** It is an enum with `String` keys, and
  `is_armed_for(&_)` takes a reference. Any out-of-tree caller has to follow.
