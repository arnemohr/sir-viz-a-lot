# rmap

rmap is a rig controller for small live shows — one laptop driving a
projector onto reflective sculptures or architecture, and/or a set of
Art-Net LED strips and panels arranged around the room, from **one show
file, in one window**. Drop in a photo or video, warp it onto the wall;
place a strip or panel anywhere on the stage and give it a palette; save a
cue; go live. No calibration rig, no second machine, no shader writing.

If you've used VJ software or a media server before, the pieces will look
familiar. If not, [Your first show](#your-first-show) below walks you from
zero to a warped image plus a running LED strip in about ten minutes.

**Media supported today:** SVG, PNG, JPG; H.264 video (mp4 / mov / m4v).
**Lighting supported today:** Art-Net DMX strips and panels, simulated live
on screen whether or not real hardware is plugged in.

See `specs/screenshots/2026-09-19-v4-*.jpg` for the current UI: `launcher`,
`topbar-wide` / `topbar-narrow`, `browser-layers`, `stage-layer` /
`stage-warp` / `stage-mask`, `inspector-layer` / `inspector-output` /
`inspector-show`, `rig-stage` / `rig-fixture` / `rig-universe`,
`performbar`, `perform` / `perform-fired`, `cues`, `mask-graph`,
`warp-cornerpin` / `warp-bezier` / `warp-nudge`, `look-picker` /
`look-picker-search`, `add-fx-picker` / `add-fx-result`, `artnet-table` /
`artnet-live`, and `demo-film-strip` / `demo-led-wall`.

## Getting rmap on your machine

There is no public prebuilt app yet. You'll need either:

- **The Rust toolchain installed** — `make setup` once, then `cargo run
  --release`. Most casual users skip this path.
- **A `.app` someone built for you** — if a developer hands you `rmap.app`,
  drag it into `/Applications` and launch it like any Mac app.

macOS is the only supported platform in v1 — the live-show features
(display-sleep prevention, App Nap suppression) are macOS-specific by
design.

## Quick start

1. Launch rmap. The launcher window opens with three cards: **Recent
   shows**, **New show**, and **Demos**.
2. Pick a card in **Demos** — one of five built-in demos, each with a
   thumbnail and a one-line description:
   - **Window Glow** — one warped photo layer, the smallest possible show.
   - **Film Strip** — four photo layers composited into a 2×2 collage.
   - **Test Grid** — SVG registration grid for projector alignment.
   - **Ripple Wash** — a procedural FX layer: a mask-edge ripple wash.
   - **LED Wall** — two Art-Net strips + a 16×16 panel framing a photo,
     the starting point for the Rig workflow.
3. To use your own visuals, pick a show from **Recent shows**, click
   **New show**, or drag a JPG, PNG, SVG, or MP4 onto the stage once a
   project is open.
4. Press **W** for Warp mode and drag the corner handles until the image
   lines up with the wall or screen.
5. Save (top bar) — the project becomes a `.rmap.json` file you can reload
   next time.

That's the floor. Everything else is decoration.

---

## The workspace

One window, two spaces, five regions:

```
┌ TOP BAR ─ file · undo/redo ┃ V W M R ┃ BPM · Cue n/N ┃ outputs ● ┃ Perform ▶ ┐
├ BROWSER ─┬─ STAGE ─────────────────────────────────────┬─ INSPECTOR ────────┤
│ Layers   │  the output frame, letterboxed to fit;      │ header: selection  │
│ Rig      │  overlays change with the mode (outlines,   │ sections filtered  │
│ Cues     │  warp handles, mask polygon, rig pixels)    │ by what's selected │
├ PERFORM BAR ─ ■ BLACKOUT B · Freeze F · Test T ─── ◀ GO ▶ Space ─── meters ─┤
```

- **Top bar** — file actions and undo/redo on the left; the four mode
  pills in the middle; BPM, tap tempo (`⇧Space`), and the current cue on the right of
  that; output status chips; **Perform ▶** at the far right. Never wraps.
- **Browser** (left) — three sections: **Layers**, **Rig**, **Cues**. Each
  row shows a kind glyph and a name (double-click to rename); hovering
  reveals state icons (eye / S / M for layers, universe/channel for
  fixtures). Drag to reorder layers. A `+` at the bottom of each section
  adds one.
- **Stage** (centre) — the output frame, live. Only the selected object
  draws at full opacity in the accent colour; everything else is ghosted.
- **Inspector** (right) — always present (collapsible to a narrow rail,
  never closable). Its header shows what's selected; the sections below it
  come from the current selection — a layer shows Source · Look ·
  Geometry · Mask · Bindings, a fixture shows Fixture · Content, a
  universe shows Universe, a cue shows Cue, an output shows Output.
  Select nothing and it shows **Show**: master trims, outputs, Art-Net,
  project, diagnostics.
- **Perform bar** (bottom) — Blackout (red, unmissable), Freeze, Test
  pattern on the left; the cue transport (◀ GO ▶, bound to `Space`) in the
  middle; fps / DMX / audio meters on the right.

### Modes

Four modes, one key each, shown as pills in the top bar:

| Key | Mode | What it's for |
|---|---|---|
| `V` | **Layer** | Select, move, and scale layers as whole objects |
| `W` | **Warp** | Drag corner-pin or bezier handles to fit a surface |
| `M` | **Mask** | Draw and edit the polygon(s) that shape a layer |
| `R` | **Rig** | Place and select LED fixtures on the stage |

### Build vs. Perform

**Build** is everything above — browser, stage with editing overlays,
inspector. **Perform** swaps the same window into a running-the-show
layout: numbered cue rows with timing and state (idle / next / live), a
large **GO**, Blackout / Freeze, meters, and a live output thumbnail — no
editing affordances at all. Reach it with the top bar's **Perform ▶**
button, the `L` key, or `⌘.` to come back to Build. There is nothing to
edit by accident once you're there.

---

## Your first show

A ten-minute walkthrough that touches projection, masking, and the LED
Rig in one pass.

1. **New show** from the launcher, or drag a photo onto an empty stage —
   it becomes your first layer.
2. Press **W** (Warp mode) and drag the four corner handles until the
   image lines up with your wall or screen.
3. Press **M** (Mask mode), click to place a polygon around the part of
   the image you want visible, and double-click to close it.
4. Press **R** (Rig mode). In the browser's **Rig** section, click
   `+` → **Add strip**, then `+` → **Add panel** and pick 16×16. Both
   fixtures spawn selected, at stage centre, already animating with a
   default look.
5. Drag each fixture on the stage to place it around the image; drag a
   corner to resize a panel's grid.
6. With the strip selected, open the inspector's **Content** section and
   pick the **Rainbow** effect.
7. Select the panel and pick **Breathe** instead, so the two fixtures read
   differently.
8. Press **V** (Layer mode), select the image layer, and save the current
   look as a cue from the browser's **Cues** section.
9. Click **Perform ▶** (or press `L`). Press **Space** to fire the cue —
   the row you saved goes live.
10. Press **B** to Blackout everything — projector and LEDs in the same
    frame — press **B** again to bring it back, then **⌘.** to return to
    Build.

No menu, no project file editing, no reading past this point required.

---

## Pick a look

Tell rmap what you want; the recipe below tells you which buttons to click.

| You want… | See |
|---|---|
| A still image that breathes / pulses with the music | [Recipe 1](#recipe-1--photo-that-breathes-with-the-beat) |
| A video that smears into trails as it plays | [Recipe 2](#recipe-2--video-with-motion-trails) |
| A logo that flashes on every beat | [Recipe 3](#recipe-3--beat-strobed-logo) |
| Glowing particles drifting through a window or portal | [Recipe 4](#recipe-4--particles-on-architecture) |
| A heavy, trippy, posterised colour-shift abstract | [Recipe 5](#recipe-5--trippy-colour-shift) |
| Strips and panels that fill a room without touching hardware | [Rig](#rig) |

Each recipe is a short click sequence. None require coding or shader work.

---

## Vocabulary primer

- **Layer** — one image, video, SVG, or generative element on the wall.
  A project can have many; they stack like Photoshop layers.
- **Effect / Treatment** — a process applied to *one* layer (Color, Blur,
  Transform, Tint, Feedback, or an image-grammar Treatment such as
  tone-map or posterize). Each layer has its own stack, run in order —
  this is the inspector's **Look** section.
- **Modulator** — what makes a parameter move on its own (BPM tap, an
  audio band, MIDI CC, OSC, or an internal LFO).
- **Mask** — the polygon(s) that define where a layer is visible on the
  wall. Outside it, the layer is invisible.
- **Fixture** — one Rig object (a strip or a panel of pixels) placed on
  the stage and patched to a DMX universe. See [Rig](#rig).

Any modulatable parameter shows a small chip at the right edge of its row.
Click it to pick a source — fixed value / sine / tri / noise / bpm /
audio / osc / midi. Right-click the row's label to arm MIDI-learn directly.

---

## Recipes

### Recipe 1 — Photo that breathes with the beat

1. Drag a PNG or JPG onto the stage. It becomes a layer with an empty
   Look chain.
2. Select it (`V` mode) and open the inspector's **Look** section.
3. Click **+** to add a **Transform** effect. Click its Scale X row's
   binding chip and choose **bpm**.
4. Set `offset = 1.0`, `amp = 0.05`, `divisor = 1` — one full breath per
   beat, centred at scale 1.0, breathing ±5 %. Repeat for Scale Y.
5. Tap tempo: press **⇧Space** four times in time with the kick, or feed
   in MIDI Clock from a DJ controller.

Push `amp` higher for stronger pulses; raise `divisor` to slow it down.

**Watch out for:** large `amp` on a straight-edged image can bleed past
the mask. Draw a tight mask polygon (`M` mode) to hide it.

### Recipe 2 — Video with motion trails

1. Drag a `.mp4` / `.mov` / `.m4v` onto the stage. It auto-plays in a loop.
2. Select the layer, open **Look**, and add a **Feedback** effect.
3. Drag its **decay** slider up — try `0.85` to start; higher holds trails
   longer. `offset` shifts the previous frame before re-blending, for
   directional smear.
4. Optional: bind **decay** to **audio** band 0 or 1 for bass-driven smear.

**Watch out for:** decay ≥ 0.95 never fully fades. Mute the layer (browser
row's **M** button) briefly to reset it.

### Recipe 3 — Beat-strobed logo

1. Drag an SVG or transparent PNG onto the stage; select it.
2. In the inspector's **Source** section, find **Opacity** and click its
   binding chip → **bpm**.
3. Set `offset = 0.5`, `amp = 0.5`, and pick a divisor (`1` = every beat,
   `2` = half-time, `4` = once per bar).
4. Tap tempo with **⇧Space**, or sync to MIDI Clock.

**Watch out for:** strobing above ~3 Hz risks photosensitive reactions in
a small fraction of the audience — keep the rate low, or lean on **B**
(Blackout) as an instant cut if needed.

### Recipe 4 — Particles on architecture

1. Drop a reference photo of the wall, then mute it (browser row's **M**)
   so only the particles show.
2. In the browser's **Layers** section, click **+ Add layer ▾ → FX
   preset…**. Pick one of the **Particle** family: constrained drift, edge
   emission, flow field, or collision reflection.
3. Press **M** and draw a mask polygon over the wall feature you want lit
   (window, doorway, alcove); tag it **Window** or **Portal** from the
   inspector's **Mask** section.
4. Unmute the reference photo once you like the particle behaviour.

**Watch out for:** the plain **Particles** preset (without "constrained" /
"edge" / "flow" / "collision" in its name) ignores the mask entirely. Use
the four mask-aware presets above; tagging the mask's zone role is what
makes them read it.

### Recipe 5 — Trippy colour shift

1. Drag an image or video onto the stage and select it.
2. In the inspector's **Look** section, click **+**, find **Palette /
   posterize** under Treatment, and add it.
3. Drag the bit-depth slider down for chunkier colour; enable ordered
   dither for a stippled look.
4. Add a **Color** effect below it; bind **hue** to **bpm**, `divisor =
   16` for one hue rotation every 16 beats.

**Watch out for:** every Treatment preset lives in the same **Look**
add-picker as the regular effects now — search by name if the grouping
doesn't put it where you expect.

### Scene templates — the five-minute stage look

Open the top bar's **… ▾** menu → **Scene wizard…**. A five-step wizard
opens: pick a template, assign media to each slot, match zone roles,
choose a palette and mood, and optionally turn on BPM sync. Press
**Confirm** and a complete scene appears in the Layers browser. `⌘Z` undoes
the whole wizard in one step.

| Template | Best for |
|---|---|
| Window Reveal | Lit interior visible through a window-mask |
| Pixel Drift | One image dispersed into drifting pixels |
| Collage Bloom | Four images blooming at the edges |
| Glow Behind Openings | Soft glow filling a portal-tagged mask |
| Fragmented Portrait | A portrait broken up by collision particles |
| Architectural Wash | Ripple wash along edges of a wall mask |
| Light Spill from Windows | Warm interior light spilling out of windows |
| Mask-Edge Ripple Wash | Pure ripple animation on the mask edge |

---

## Building blocks

### Layers — what goes on the wall

| Kind | Description | When to use |
|---|---|---|
| **Image** | PNG, JPG | Photos, posters, logos with raster detail |
| **SVG** | Scalable vector graphic | Logos, line-art, anything that should scale cleanly |
| **Video** | mp4 / mov / m4v (H.264) | Looping content, pre-rendered VJ footage |
| **FX layer** | Procedural shader preset | Particles, fluid simulation, mask-edge animation |
| **NDI** | Live network stream | Output from another machine (TouchDesigner, Resolume…) |

Every layer carries its own warp geometry, mask, blend mode, opacity, and
Look chain. Placement itself — position, size, rotation — is the mesh:
drag the whole layer in `V` mode, or read/drag its derived position/size/
rotation numbers in the inspector's **Geometry** section. There is no
separate "Transform" field to fight with.

### Effects and Treatments — the per-layer Look chain

Add from the inspector's **Look** section: click **+** for a searchable,
grouped picker with a description per entry. Effects run top to bottom;
drag to reorder; the × removes one.

| Effect | What it does | Watch out for |
|---|---|---|
| **Color** | Hue / saturation / brightness / contrast | Defaults are inert — slide to see anything |
| **Blur** | Two-pass gaussian blur | Radius 0 = inert; large radii are GPU-heavy |
| **Transform** | Translate / rotate / scale the layer's pixels | Independent of the mesh warp and the mask |
| **Tint** | Wash a colour over the layer (Multiply / Add / Screen) | `amount = 0` is inert |
| **Feedback** | Blend the previous frame back in for trails | `decay ≥ 0.95` never decays — looks frozen |
| **Treatment** | Any of nine image-grammar presets (tone-map, posterize, blur-mask, texture overlay, ripple, refraction, …) | Bit-exact identity at default parameters, safe to scrub on stage |

### Modulators — what makes effects move

Any modulatable row shows a chip at its right edge. The eight sources:

| Source | What it reads | Notes |
|---|---|---|
| **fixed value** | A static number | The default; not really a modulator |
| **sine** / **tri** / **noise** | Internal LFOs | Smooth, triangular, or drifting motion — no music needed |
| **bpm** | Sine tied to the project beat clock | `divisor` = cycle length in beats |
| **audio** | One of the FFT bands (0 = sub-bass, 7 = highs) | Needs the `audio` feature — built in by default |
| **osc** | An incoming OSC address | Bind via the chip's picker |
| **midi** | A specific MIDI CC | Right-click the row's label → "Learn next MIDI CC", then turn the knob |

All bindings are undoable.

### Masks — where the light lands

The mask polygon tells rmap where a layer is visible; outside it, the
layer is transparent. Press **M** to draw or edit it directly on the
stage: drag vertices, click an edge to insert one, right-click a vertex to
remove it. `+ Subtract polygon` / `+ Union polygon` in the inspector's
**Mask** section start a second polygon that cuts a hole or adds coverage.

Tag any mask with a **zone role** from the Mask section's combobox:
**Window**, **Portal**, **Void**, **Spill**, **Edge**, **Highlight**, or
**Light Source**. Zone-aware FX presets activate only for the matching
role; plain effects ignore the tag entirely.

---

## Rig

The Rig is how rmap drives Art-Net LED strips and panels — placed
anywhere on the same stage as your projected layers, simulated live on
screen whether or not real hardware is connected.

1. Press **R** for Rig mode. In the browser's **Rig** section, `+ Add
   strip` or `+ Add panel` — new fixtures spawn selected, at stage centre,
   already running a default look so they're never invisible.
2. Drag a fixture to place it; drag a corner to resize a panel's grid;
   `⌥`-drag to rotate; arrow keys nudge. Fixtures snap to each other's
   edges.
3. Select a fixture and open the inspector's **Content** section to give
   it a **Solid** colour, one of seven **Effects** (Solid, Gradient,
   Rainbow, Chase, Breathe, EnergyGradient, Sparkle) from a curated
   8-palette set, or **Canvas sample** — see below.
4. Open the **Fixture** section to set patch details: which **universe**,
   the starting DMX **channel**, and **colour order** (RGB / GRB / BRG /
   RGBW). A strip is a line of pixels; a panel is a grid with a chosen
   wiring order (serpentine or progressive) and origin corner.
5. Open the browser's **Rig** section (or the inspector's **Universe**
   section for one universe) to see the patch table — an overlapping
   patch highlights in red. Set each universe's **Art-Net destination**
   from the inspector's **Show** section when Selection is empty; the
   default is subnet broadcast (`255.255.255.255:6454`).
6. Click **Identify** on a fixture to flash it white for a second and
   confirm wiring order against the physical rig.

### Canvas sample — the LED-driving layer

Pick **Canvas sample** as a fixture's Content and each LED takes its
colour from the projected image under its stage position — the
Resolume/Lumiverse idiom operators already know: place your fixtures,
put a (masked) layer underneath them, and let the pixels drive the
light, rather than masking the fixture itself. Per-fixture params tune
the sample: **inset** shifts every sample point inward off the fixture's
edge; **edge** picks what happens when a shifted sample point falls
outside the frame — `Extend` clamps to the nearest edge pixel, `Black`
goes dark; **offset**/**scale** translate and scale the whole sampling
region without moving the fixture; **spread** switches from a single
bilinear sample to an `N×N` box average, useful for a jittery source;
**saturation**, **gain**, and **gamma** are a small per-fixture colour
curve applied after sampling; **smoothing** exponentially fades pixel-to-
pixel changes to de-flicker a fast cue crossfade. The sample is one
frame old (it reads the previous frame's composited canvas), and `B`
blacks out the LEDs in the same frame as the projector.

### Patterns and LED gamma

Effects are *patterns*: code evaluated at each LED's stage position, so
a strip shows the slice of the picture it sits on. **Amber swirl** is a
centred spiral that turns one way forever (speed, or locked to 1/2/4/8
bars; arms, twist, edge softness, optional slow distortion). Its
**space** param picks whether each fixture is its own picture or all
fixtures share one field across the stage. Adding a pattern is one file
plus one registry line in `src/rig/effects/` (see `src/rig/CLAUDE.md`).

LEDs are linear; screens are not. Each fixture's **LED gamma** (under
Colour order) curves the bytes at pack time so the strip matches the
stage simulator — 2.2 for WS2812-class strips (the default for new
fixtures), 1.0 if the node applies its own gamma. Shows saved before
v16 keep 1.0 and send exactly the bytes they always did.

**Pattern layers** put a pattern on the projector canvas instead: `+ Add
layer ▾ → Pattern…` picks one of the built-ins (Amber swirl, Noise field,
Plasma, Palette orbit, Energy swirl), and the Source inspector tunes it —
pattern, one slider per parameter, palette. It renders on the GPU across
the whole frame and composites like any other layer, so a strip set to
**Canvas sample** under it shows the slice it sits on (one frame late).
Energy swirl follows the music's energy when audio input is on and drifts
on a slow idle LFO when it is not. A built-in is one `.wgsl` file in
`src/render/shaders/patterns/` (see `src/render/CLAUDE.md`). Your own
patterns live in `~/Library/Application Support/rmap/patterns/`: **New
pattern file…** in the picker writes a commented template and opens it in
your editor, and every save reloads it — a broken save keeps the last good
version and shows the error line in the inspector. Reloads wait while you
are in GoLive / Perform. See [`docs/patterns.md`](docs/patterns.md).

Every pattern and strip-effect parameter can be **bound** like an effect
slider: click the chip at the end of the row to drive it from an LFO, BPM,
audio, OSC or MIDI, or right-click the label and move a MIDI control to
learn it. Bindings are saved with the show and undoable, and the Bindings
section lists them for the selected layer or fixture. Parameters with a
fixed set of values (Amber swirl's Sync and Space, a pattern's
`choices=`) are a dropdown instead of a slider.

The **show clock** drives all of it. The top bar's ⏸ button (or `P`)
pauses patterns, strip effects, modulators and quantised cues on the
frame they are showing — the LEDs keep sending that frame — and the speed
menu next to it runs them at 0.25×–4×. Video, crossfades and tap-tempo
timing stay in real time. See
[`specs/009-clock-time-decision.md`](specs/009-clock-time-decision.md).

For strips whose low end steps visibly at LED gamma 2.2, turn on
**Temporal dither** under LED gamma: the fixture alternates between the
two nearest levels over four frames so fades stay smooth. It never lifts
black and is off by default.

Everything the stage draws for a fixture — pixel positions, colours, DMX
packing — is the same computation that goes out over the wire, so what
you see in Build is what the strip will show. `Blackout` (`B`) zeroes
every universe in the same frame as the projector goes dark.

Try the bundled **LED Wall** demo (see [Demos](#demos)) for a working
starting point: two strips and a 16×16 panel already placed and patched.

---

## Keyboard

The full binding table — generated from the code, so it never drifts —
lives in [`specs/keyboard-accelerators.md`](specs/keyboard-accelerators.md).
The dozen you'll actually use:

| Key | Does |
|---|---|
| `V` `W` `M` `R` | Layer / Warp / Mask / Rig mode |
| `Esc` | Cancel a draw or MIDI-learn, then deselect, then back to Layer mode — **never quits** |
| `Space` | GO — fire the next cue |
| `⇧Space` | Tap tempo |
| `P` | Pause / resume the show clock |
| `B` | Blackout (projector + Rig, same frame) |
| `F` | Freeze |
| `T` | Cycle the per-output test pattern |
| `L` | Perform ↔ Build |
| `⌘0` / `⌘=` / `⌘-` | Fit / zoom in / zoom out the stage |
| Arrow keys | Nudge the selected corner, mask vertex, or fixture (⇧ for a bigger step) |
| `1`–`9` | Fire cue *n* |
| `⌘Z` / `⌘⇧Z` | Undo / redo |
| `Delete` / `⌫` | Delete the selection (undoable) |

One table drives both the control window and the projector output window,
so a key does the same thing regardless of which one has focus.

---

## Sync to music

Pick whichever you have; all of the below are always available.

### BPM tap tempo

Press **⇧Space** four times in time with the kick (plain `Space` is GO).
The top bar's BPM readout shows the tempo and the tap source ("Space" /
"MIDI" / "OSC"). A quantize setting can make cue fires wait for the next
bar boundary.

### MIDI controller

Plug in any USB MIDI controller. Right-click a parameter's row label →
**Learn next MIDI CC**, then turn the knob — rmap captures the CC and
scales it to the row's range. MIDI Clock drives the BPM clock
automatically.

### OSC

Phone apps (TouchOSC, Lemur), Resolume, TouchDesigner — anything that
speaks OSC. Click a row's binding chip, switch to **osc**, and enter the
address, scale, and offset.

### Audio-reactive

Built in by default (the `audio` feature). Click a row's binding chip,
switch to **audio**, and pick a band (0 = sub-bass, 7 = highs). If you (or
whoever built your binary) built with `--no-default-features` and left
`audio` out, audio-bound rows resolve to 0.0 and rmap shows a one-shot
toast at project load.

### Internal LFOs

**sine**, **tri**, and **noise** are pure software oscillators — no music
input required. Useful for slow, automatic motion in installations.

---

## Live workflow

- **Top bar** — project name with a `*` for unsaved changes; undo/redo;
  save controls; the BPM readout; output status chips.
- **Solo and mute** — every browser layer row carries **S** (solo one
  layer at a time) and **M** (drop it from output without deleting it).
  Both survive undo and cue recall.
- **Blackout** — `B` kills the projector output and every Rig universe in
  the same frame. `B` again restores.
- **Save and reload** — Save writes a `.rmap.json` with the full setup:
  layers, warp, masks, rig, cues, BPM clock, outputs, gamma.

---

## Multi-projector and edge blend

The launcher's output picker assigns up to two projectors, with an
identify-flash to confirm which physical display is which.

- **Edge blend** — set an overlap width in the inspector's **Output**
  section; a multiply-blend gradient sums the seam's intensity to 1.0.
- **Per-projector RGB matrix** — a 3×3 colour matrix in the same section
  corrects white-point and colour temperature per projector.

Project files store the projector's display UUID; on load, rmap matches
the UUID first, falls back to the saved index, then to display 0 with an
audit warning. A `.rmap.json` saved on machine A opens on the same
physical projector on machine B without a `--monitor` flag, as long as the
UUID is recognised.

---

## Glossary

**Help → Glossary** opens an in-app, searchable definition of every zone
role, modulator source, and effect — useful in the booth when memory
fails.

## Docs

- [Show-day operator checklist](docs/show-day-checklist.md) — pre-show
  steps, cables, display-sleep verification, LED rig checks.
- [Keyboard accelerators](specs/keyboard-accelerators.md) — every key
  binding, generated from the code.

---

## Power users

### CLI flags

```bash
cargo run --release -- --help
```

- `*.rmap.json` — full project (layers, warp, masks, rig, cues, gamma,
  `output_targets`, optional `output_windowed`).
- `*.svg` — bootstrap one layer; warp defaults are added automatically.
- `--monitor INDEX` — output monitor. `--list-monitors` to print indices.
- `--windowed` / `--fullscreen` — windowed draws a 1280×720 decorated
  window on the chosen monitor; fullscreen is the default.
- `--autostart` — with a `.rmap.json` argument, uses the loaded
  project's monitor index when `--monitor` is omitted.

### Native macOS menu bar

| Action | Shortcut |
|---|---|
| Save | Cmd-S |
| Save As | Cmd-Shift-S |
| Open | Cmd-O |
| Quit | Cmd-Q |
| Undo | Cmd-Z |
| Redo | Cmd-Shift-Z |

The canonical key-binding list is in
[`specs/keyboard-accelerators.md`](specs/keyboard-accelerators.md).

### Cargo features

`osc`, `midi`, `video`, `lighting`, `audio` are **all default-on** — MIDI
CC / OSC / 8-band FFT audio input, video playback, and Art-Net DMX output
(the Rig) ship in the default binary. `gpu-tests` (the headless golden-
image test harness) is off by default.

Build with `--no-default-features` to slim the binary down and add back
only what you need:

```bash
cargo build                                                     # everything
cargo build --no-default-features --features audio,osc,midi     # minimal, audio kept
cargo build --no-default-features                                # smallest binary
```

### Building

```bash
make build          # debug
make build-release  # release
make build-show      # release-show — LTO, panic=abort, stripped, for live use
make bundle          # macOS .app via cargo-bundle
```

Logs land in `~/Library/Logs/rmap/rmap.log` (daily rolling); override
with `RUST_LOG`.

### Tests

```bash
make test        # cargo nextest
make test-gpu    # golden-image tests, requires wgpu adapter
make ci          # fmt + clippy + tests + doctests
```

## Demos

Five bundled demos, reachable from the launcher's Demos card:

- **Window Glow** — a lit architectural still.
- **Film Strip** — four photo layers in a 2×2 collage.
- **Test Grid** — alignment grid, useful for verifying the warp.
- **Ripple Wash** — animated ripple along a mask edge.
- **LED Wall** — two Art-Net strips and a 16×16 panel framing a photo,
  the starting point for the Rig workflow (strips, panels, palettes).

Every demo renders non-black immediately on launch — no missing assets,
no relative-path surprises regardless of the machine's current directory.
