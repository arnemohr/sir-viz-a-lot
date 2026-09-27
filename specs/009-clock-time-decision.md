# Decision: show-clock pause + speed — musical time vs wall time (009-T5.1)

**Status:** DECIDED 2026-09-23, implemented in 009-T5.1.
**Owner:** Arne Mohr
**Depends on:** `src/clock.rs` (`Clock`), spec 009 F17.
**Unblocks:** a pausable / speed-scaled show for patterns and strip effects;
T5.4a's per-frame `Modulator` resolve reads the same clock.

---

## Context

Before T5.1 `Clock::elapsed()` was `started.elapsed()` — wall time since
project load, re-anchored only by tap tempo (PCleanup.6.2 snaps `started` to
the last bar boundary). Every consumer read it directly, and
`TransportState::tick` ignored it altogether with a hardcoded
`delta_s = 1/60`. Spec 009 wants the operator to **pause** the generative
content and run it at a **speed multiplier** without a phase jump, on both
the GPU pattern uniform and the CPU `EffectInput`.

The question is which timeline pause and speed act on, and — per consumer —
which timeline that consumer should read.

## Options

**A — pause/speed inside `Clock::elapsed()` (musical time), new
`wall_elapsed()`.** One place; every existing `elapsed()` reader becomes
musical for free; the few wall-time readers opt out explicitly.

**B — keep `elapsed()` wall, add `musical_elapsed()`, migrate readers one by
one.** Same end state, but every forgotten reader silently stays wall time —
a paused show where the modulators keep moving. Rejected: the failure mode is
invisible.

**C — per-consumer scaling (each reader multiplies by speed).** Speed changes
jump every phase (`t · Δspeed`) — the exact bug the stateless pattern uniform
already documents. Rejected.

## Decision — Option A

Musical time is `anchor_musical + (now − anchor_wall) × speed`, `× 0` while
paused. Pause, resume, speed change and tap all **re-anchor first**, so musical
time is continuous across every one of them; a speed change changes only the
*rate*. Speed is clamped to `0.125 ×`…`8 ×` (`clock::SPEED_MIN/MAX`),
non-finite → `1 ×`. Neither pause nor speed is saved with the show — they are
session controls like blackout and freeze.

### Per consumer

| Consumer | Site | Timeline | Why |
|---|---|---|---|
| `tick_rig` → `EffectInput { t_secs, beat_phase, bar_phase }` | `app.rs` `tick_rig` (~886) | **musical** | Strip effects are content; pause holds the frame, speed scales it. The LEDs keep *sending* (Art-Net is wall-rate) — they send the held frame. |
| Pattern uniform (`PatternFrame::new(time, bpm, …)`) | `app.rs` `render_m5_pipeline` (~4213) | **musical** | Same clock as the CPU path, so GPU and CPU patterns stay phase-locked through pause and speed. |
| FX-preset clock (`clock_secs`) | `app.rs` (~4268) | **musical** | Content. Compute FX with a fixed `DT = 1/60` step per frame (particles, spotlights, ripples) still integrate per *frame*; pause does not freeze those simulations — known limit, not addressed. |
| Look chain `Treatment` clock | `effects/mod.rs` (~475) | **musical** | Content. |
| `Modulator::value` (LFO / BPM / …) | `modulators/mod.rs` (~114) | **musical** | A paused show must not keep breathing. T5.4a's pattern/strip param resolve goes through here too. |
| Quantised recall `bar_index` (`process_pending_cue`) | `app.rs` (~1230) | **musical** | Boundaries are bar-grid positions in musical time. Pause holds the grid; resume continues on it, so a cue armed before a pause fires on the same bar after it (test `clock::quantise_boundaries_stay_aligned_after_resume`). While paused no boundary is crossed, so an armed quantised cue **waits** — pressing GO again or turning quantise off is the escape. |
| `TransportState::tick(delta_s)` | `app.rs` (~5884) | **musical** (`Clock::musical_delta`) | Was a hardcoded `1/60`. Now the musical seconds since the previous frame, clamped to `0 … 0.25 s` (a tap moving time back is `0`; a stalled frame — display sleep, a modal — cannot fast-forward a follow chain). Follow-chain holds and the transport's own quantise window therefore pause and scale with the show. The quantise window widened from a fixed `1/60` to `max(delta, 1/60)` so a 2 × delta cannot step over a boundary (test `bpm_quantize_fires_with_double_speed_deltas`). |
| Crossfade progress (`cf.started_at.elapsed()`) | `app.rs` (~5187, ~6039) | **wall** | A crossfade is an operator action with a duration in seconds; a paused clock must not strand the stage half-way between two cues. |
| Video playback + `bpm_lock` | `app.rs` (~5435) | **wall** | Video is media with its own transport. `bpm_lock` keeps scaling by `bpm / 120` only; it ignores clock pause and speed. Freeze (`F`) is the "hold the picture" control for video. Revisit if an operator asks for "pause everything". |
| Tap tempo intervals | `Clock::tap_at` | **wall** | The operator taps the music's real tempo; BPM is the music's tempo. At speed `2 ×` the musical grid runs double-time against it. The tap still re-anchors musical time to the last bar boundary (`tap_tempo_still_re_anchors_at_speed_two`). **While paused** a tap updates BPM but does not re-anchor — snapping a frozen frame back to the bar start would be a visible jump on a held image. |
| MIDI clock `set_bpm` | `app.rs` (~5870) | BPM only | Unchanged: sets BPM, never re-anchors. MIDI Start/Stop/Continue (`0xFA/0xFC/0xFB`) are not mapped to pause; out of scope. |
| Toasts, autosave, session age, Art-Net activity, canvas-tap staleness | various | **wall** | Housekeeping; never musical. |
| `Clock::wall_elapsed()` | top-bar clock tooltip (`BpmTelemetry.wall_secs`) | **wall** | Exposed so a future wall-time reader has one name to call instead of a private `Instant`. |

### Controls

- **`P`** — `KeyAction::ToggleClockPause` in `ui::keymap::BINDINGS` (`Scope::Both`,
  `NoTextFocus`; `specs/keyboard-accelerators.md` regenerated from the table).
- **Top bar** transport group — a ⏸/▶ button (accent while paused) and a speed combo
  (`0.25 ×`…`4 ×`, accent when ≠ `1 ×`, reads "paused" while paused). Both emit
  `Command::{ToggleClockPause, SetClockSpeed}`, so an OSC/MIDI mapping can reach them
  through the same `apply_command` arm later.

### What this does not solve

The pattern uniform is still **stateless** (time, not accumulated phase). A *show-level*
speed change no longer jumps, because musical time is re-anchored, but a *per-pattern*
audio-driven speed (`energy_swirl` spinning faster on loud bars) still would: it needs a
per-layer accumulated phase integrated each frame. Not in 009; `energy_swirl` keeps
driving brightness/offset.

## Tests

`clock.rs`: `pause_freezes_musical_time_and_resume_continues_from_it`,
`pause_freezes_the_pattern_phase`, `quantise_boundaries_stay_aligned_after_resume`,
`speed_two_doubles_the_phase_rate`, `speed_is_clamped_and_non_finite_is_real_time`,
`tap_tempo_still_re_anchors_at_speed_two`, `tap_while_paused_updates_bpm_but_keeps_the_frame`,
`musical_delta_follows_pause_and_speed_and_clamps`, plus the PCleanup.6.2 tap tests
re-expressed on musical time. `transport`: `bpm_quantize_fires_with_double_speed_deltas`.
`ui::keymap`: `P` resolves in both scopes; the doc-table test pins the regenerated
accelerators file.
