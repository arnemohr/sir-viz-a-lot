# Phase 5 — Strip effect engine + audio pipeline decision (P5.0.5, W0)

**Status:** decision record. Implementation lands in W12 (the native-effect
tasks). Companion to `004-phase-5-pixel-strip-transport-decision.md` (P5.0.4),
which covers transport + geometry; this doc covers **what fills the strip
buffer** and **how audio drives it**.

**Superseded in part by spec 010 (2026-09-23).** 010 D2 supersedes **Decision 3
below, for the booth effect family only** (`rig::effects::booth`): those effects
lock to the show clock's beat grid on purpose, and their children go dark in
silence by design. The never-dark idle there is a director (its QUIET interrupt
cuts to Aurora, which is beat-agnostic and works in silence) or `Breathe`.
Everywhere else — `energy_gradient`, `breathe`, the GPU `energy_swirl` — this
document stands unchanged. See `010-booth-effects.md` D2.

## Operator intent (the requirements this serves)

Verbatim goals from the operator (it is their own party):

1. **Easy to program a light** — pick an effect + palette, bind audio, done.
2. **Audioreactive but NOT firing on every beat** — energy-following, not
   beat-gated.
3. **Slow, organic patterns, on point with the music.**
4. **Rock solid + hands-off** — runs all night without monitoring or tuning.
5. Input is a **microphone (room sound)**.

These are reliability and *feel* requirements. The transport was never the
hard part; this is.

## Decision 1 — Native effect engine, not canvas-pixel sampling

The strip runs a **generative CPU effect**: a function of
`(pixel_index ∈ [0,1], time, audio features, palette) → RGB`, rendered to a
`Vec<SampledColor>` of length `pixel_count`, then packed by
`build_strip_frames` (P5.0.4) and streamed over Art-Net.

Rejected: colour-from-canvas-pixel sampling as the MVP source. It couples the
strip's look to the projection (reactivity only as good as the projected
content), and it is **blocked** on the deferred GPU lighting-tap. The native
engine is direct to author, always-looks-good (palette-bounded), and unblocked.
Canvas sampling returns later as an alternate `StripContent::CanvasLine`.

**Modulators modulate parameters; the effect owns the spatial pattern.** The
gradient / breathe / energy-bar *shape* is the effect's own job. The existing
`Modulator` system (Sine / Triangle / Noise / Bpm / Audio) supplies the
*scalar values* that animate the effect's parameters (brightness, palette
offset, speed). The `Modulator` system is the substrate, not the whole answer.

## Decision 2 — The audio pipeline is the heart: AGC + envelope + gate

The repo's audio today (`src/modulators/audio.rs`) gives 8 FFT bands with a
**fixed, symmetric one-pole** smoother and **no adaptive gain**. That is
insufficient for hands-off, musical operation. Three additions, in priority
order:

### 2a. Asymmetric attack/release envelope follower

The single highest-leverage piece. A per-band envelope with **separate attack
and release** time constants:

```
if x > env { env += (x - env) * attack_coef }   // rise
else       { env += (x - env) * release_coef }   // fall (slower)
```

Fast-ish attack + slow release is the literal definition of "lifts with the
energy, eases back down" — it converts the every-kick twitch of symmetric
smoothing into slow musical swells. Defaults tuned slow (release on the order
of seconds) for the organic aesthetic; exposed as effect parameters.

This **activates the reserved `Modulator::Audio.smoothing` field**
(`modulators/mod.rs:80`, currently unused) — extend it to an
`{ attack, release }` pair, or add an `EnvelopeFollower` the effect applies to
a band read. Keep the change additive (serde-default) so existing projects
load.

### 2b. Auto-gain (AGC) — per band, in the provider

Without adaptive gain the operator rides a sensitivity fader all night. Track
a **slow running maximum (or high percentile)** per band and normalise the
band magnitude against it, so "loud for this track" maps to full-scale
regardless of absolute level. Lives in the audio provider / a post-FFT stage
so **every** consumer benefits and there is one place to tune.

### 2c. Silence gate (squelch) — designed *with* the AGC

**AGC alone is a bug; AGC + gate is the feature.** With a **microphone** input,
the room is never silent (HVAC, chatter, bar noise). An AGC fed near-silence
between sets will gain up the noise floor and the strip goes twitchy at 2am.
The gate:

- Below a **floor threshold**, **freezes the AGC gain estimate** (does not let
  it climb on noise) and reports "silent".
- On silence, the effect **crosses-fade to an idle LFO** (Decision 3) rather
  than chasing the noise floor.

The floor is the **one knob** the operator may need to set for a given venue;
everything else is hands-off. Default conservative; surface it in the UI with
a live input-level meter so it can be set by eye in seconds.

## Decision 3 — Energy-following, not beat detection; LFO idle for silence

*Superseded for the booth family by spec 010 D2 (2026-09-23); everywhere else it stands.*

**Beat-sync is an anti-goal here, not a missing feature.** "On point with the
music" for slow washes means **following the energy contour** — swell on the
build, fall on the breakdown — which the envelope (2a) delivers with **zero
knowledge of tempo**. Reinforcing reasons:

- Beat-locking is precisely the "fires on every beat" feel the operator
  rejects.
- The slow aesthetic is latency-tolerant — envelope lag is invisible.
- The repo has **no automatic beat detection**; BPM is tap-tempo / MIDI-clock
  only (`clock.rs`) and the open-loop clock **drifts out of phase** over a long
  set (tap once, wrong by minute three).

A **slow Perlin/sine LFO** (`Modulator::Noise` / `Sine`, period on the order of
tens of seconds) provides the organic drift and is also the **silence idle**:
when the gate closes, the strip breathes gently on the LFO alone so it always
looks alive and on-brand — never blackout, never WLED's random fallback.
*(Booth family, spec 010 D2: the children do go dark in silence; the idle is a
director's QUIET → Aurora, or `Breathe`.)*

**Optional garnish (not built now):** if a DJ MIDI clock is ever present,
`Modulator::Bpm { divisor }` with a phrase-scale divisor (e.g. a sine over 8
bars) can ride *alongside* the envelope. Phrase-scale, not beat-scale.

## Decision 4 — Palette-based colour (always-looks-good)

Colour comes from a **palette**, not raw RGB params — palette-bounded output
can't drift into muddy or clashing colours no matter what the audio does.
MVP: a small set of curated gradient palettes (cosine-gradient or gradient
stops). Reuse existing palette infrastructure where practical
(`render/treatments.rs` `palette_extract`, the overlay 8-entry palette).
The audio envelope typically drives **palette offset and/or brightness**; the
LFO drives slow hue drift.

## Decision 5 — Proportionate MVP (it's a party, not a product)

Deliberately minimal — a great autonomous rig with almost no authoring:

- Audio pipeline: **AGC + asymmetric envelope + gate** (2a–2c).
- **One or two** palette effects: `EnergyGradient` (palette offset/brightness
  follow the envelope) and `Breathe` (whole-strip brightness = envelope + slow
  LFO). A VU-style `EnergyBar` is a nice-to-have, not MVP.
- **Slow LFO idle** for silence (Decision 3).
- Set palette + effect + the gate floor, walk away.

Richer effects, multi-strip, canvas-mirror, and beat-garnish are all
**later** — building them now contradicts requirement 4 ("enjoy the party",
which also means not building until the party).

## Acceptance

- With a mic in a noisy room, the strip animates musically (swells on energy,
  eases on quiet) with **no per-track tuning** beyond an initial gate floor.
- Between sets / on silence, the strip breathes on the idle LFO — never goes
  dark, never twitches on room noise.
- No beat-locking: the look never reads as "flashing on every kick".
  *(Booth family, spec 010 D2: beat-locked by design — non-strobe, not
  non-rhythmic. Its acceptance is the hardware A/B, 010 §Verification 7.)*
- Pure CPU on the lighting thread; holds the show-day frame budget at
  < 1000 LEDs.
