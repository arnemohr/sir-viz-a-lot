# 006 — UI review and redesign proposal (2026-09-18)

**Scope:** every operator-facing surface of the v3 default build, reviewed as a
UI/UX pass against the goal in `006-ui-direction.md` (rig controller, not photo
composer). Companion wireframe: `006-workspace-wireframe.html` (open in a browser).

**Method.** Code-level walkthrough of `src/windows/*` (17.4 kLoC), `toolbar.rs`,
`app.rs` key handling, `macos/menu.rs`, plus one live capture of the default
state (`screenshots/2026-09-18-v3-default-state.jpg`, §B0). `specs/screenshots/0*.png`
are the obsolete v2 tab UI and were not used. Every finding cites the code it
was read from, so it can be checked in five minutes with the app open.

Four questions were asked of every surface, in this order:

1. **Where am I?** (mode, selection, what the projector is showing right now)
2. **What is selected, and where do I edit it?**
3. **What can I do here that I can't do elsewhere?**
4. **What happens to the rig if I press this?**

---

## A. The workspace as it is

```
┌ toolbar ── name · Save as… · BPM 120 · Tap · Quantize · cue · New scene… · Go live ▾ · Preview │ Controls · Output · Warp · Glossary · ? ┐
├──────┬──────────────────────────────────────────────────────────────────┬───────────────┤
│layer │                                                                  │ Output panel  │
│strip │                        CANVAS                                    │ (toggle,      │
│136px │        ┌ Controls (floating 380×640, closable) ───┐              │  SidePanel)   │
│ eye  │        │ ▸ Master                                 │              │               │
│ ▣    │        │ ▸ Display output                         │              │  Per-proj     │
│layer0│        │ ▾ Selected layer                         │              │  trims        │
│ ▲▼   │        │   ▸ FX params  ▸ Transform  ▸ Blend      │              │  Edge blend   │
│ S M  │        │   ▸ Look chain ▸ Source fit ▸ Video      │              │  Art-Net dest │
│      │        │   ▸ Effect chain                         │              │  Fixture grps │
│      │        │   ▸ Advanced ▸ Placement ▸ Mapping       │              │               │
│      │        │ ▸ Project  ▸ OSC bindings  ▸ Diagnostics │              │               │
│      │        └──────────────────────────────────────────┘              │               │
├──────┴──────────────────────────────────────────────────────────────────┴───────────────┤
│ cue strip: [thumb][thumb][LIVE]… Save cue                                                │
│ cue detail: in / hold / out / follow                                                     │
│ show-day: [Blackout B] [Freeze F] [Test T] [Outlines O]     (4 × 90×36, equal weight)   │
└──────────────────────────────────────────────────────────────────────────────────────────┘
+ floating: "Selection details" (on vertex select) · Glossary window · Preset browser modal
```

---

## B. Findings by surface

### B0. Live captures (film-strip demo, 1800×1169 pt, 2026-09-18/19)
Launched with `--windowed --monitor 0 --autostart assets/demos/film-strip.rmap.json`.
`screenshots/2026-09-18-v3-default-state.jpg`.

- **Toolbar wraps to two rows and overlaps itself.** At a full-width control
  window the row breaks after `Quantize: Off 1 2 4 8`; row two (`? · Glossary ·
  Warp · Output · Controls · Preview · Go live · New scene…`) lands *under*
  unrelated row-one items (`Warp` under `via —`, `Output` under `Live: —`), and
  `Preview / Go live / New scene…` are partially hidden behind the output
  thumbnail. The three most important buttons in the app are the ones you can't
  read. `toolbar.rs` uses a single `ui.horizontal` with no wrap policy.
- **No per-layer controls are visible on launch.** `controls_open` defaults to
  false, so the first frame is: a layer strip, a black canvas with a purple
  polygon and a yellow frame, and a strip of five buttons. Nothing says "your
  layer's settings are behind the `Controls` toggle in the second toolbar row".
- **Layers are indistinguishable.** Four rows: green, purple, purple, red colour
  blocks; every label reads `demo_film…` (truncated). Two layers share the same
  palette hue. Eye / S / M are ~9 pt glyphs.
- **The demo renders black.** All four layers reference `window-glow/photo.jpg`
  relative to the project file; the raster worker resolves it against CWD and
  logs `raster worker: skipping failed job … error=I/O error` ×8. The image
  path *does* resolve (`image layer loaded … width=64 height=96`) — the demo
  photo is a 64×96 placeholder from `examples/gen_demo_photo.rs`. Net effect:
  the built-in "multi-layer composition" demo is a black rectangle. First-run
  impression, and the README promises otherwise.
- **`Outlines` is the only active-looking control on screen** (accent colour,
  because it defaults on) — the debug overlay reads as the app's primary state.
- The mode hint (`Drag to move. Shift-drag to scale. Alt-drag to rotate.`) is
  present and well placed — keep this pattern (B3 / E4 build on it).
- The output window opens as a decorated 1280×720 window *behind* the control
  window, half off-screen. In windowed mode the operator has no idea what the
  projector is showing without rearranging windows (→ output thumbnail must be
  legible, or the stage must be trusted as the truth).

**Driven tour** (CGEvent clicks; frames in `screenshots/2026-09-19-v3-*.jpg`):

- **Controls opens as a ~300×320 pt floating panel over the layer strip**,
  showing `Master · Display output · Selected layer ("Select a layer to see
  per-layer controls.") · Project · OSC bindings · Diagnostics`. It covers the
  very strip you need to click to make it useful. Moved and enlarged by hand
  before any of the following was readable.
- **Layer selected** (`controls-layer-selected.jpg`): `Transform` (Position /
  Scale as four `DragValue`s, Rotate, Opacity slider), `Blend mode`, `Look
  chain` (tabs `Look chain | A/B compare`, then **`Preset: Architectural Wash ▾
  Apply Reload`**, "No effects. Use '+ Add to chain' below."), `Source fit`,
  **`Effect chain`** (again `Preset: Architectural Wash ▾ Apply Reload`, "No
  effects on this layer."), `Advanced`. The same preset row appears twice under
  two different headings — B4's duplicate-surface finding, verified.
- **A third transform surface appears on selection**: a collapsible
  `▾ Selected: demo_film_strip_frame_1` band between canvas and cue strip with
  `translate x / translate y` sliders and the hint *"Esc to deselect"*. So:
  canvas drag, Controls → Transform, and this band — roadmap **M7** live. (And
  the app's own copy documents Esc as *deselect* while the output window binds
  it to *quit*.)
- **`+ Add to chain` picker** (`look-chain-add-picker.jpg`): ~30 entries in one
  flat text column grouped by faint headers (Warp · Color · Texture · Compose ·
  Animate · Generative), no thumbnails, no descriptions, no search; taller than
  the window (the Generative group is cut off at the bottom edge). The best
  content in the app is behind the worst picker.
- **Output panel** (`output-panel.jpg`): opens as a right `SidePanel` **behind
  the floating Controls window** — only `Output / Edge-Blend Region / Enable`
  peeks out above it until Controls is closed. Content once visible: `Output 0:
  Built-in Retina Display`, `Preview pending`, a 3×3 RGB-matrix `DragValue`
  grid, disabled `Calibrate…`, per-projector trim checkboxes. No fixture
  section (default build has no `lighting` feature). `Edge-Blend Region` sits
  *above* the output heading, orphaned from the output it belongs to.
- **Canvas does not reflow when Output opens**: the preview is cropped on the
  right, not re-fit. In Warp mode (`warp-mode.jpg`) the TL/BL corner handles are
  visible and TR/BR are under the Output panel — two of four warp handles
  unreachable while the panel is open. No fit-to-view exists.
- **Warp mode** works as designed: hint flips to "Drag the corners to position
  the layer on the wall", handles turn accent. This is the pattern; Mask has no
  equivalent entry.
- **Glossary**: floating window, long scroll, opens on top of the layer strip.
  Its own intro copy says *"Hover the ? next to a label in the Advanced panel"*
  — a panel that no longer exists under that name.
- **`+ Add FX layer`** (`add-fx-layer.jpg`): one click, no dialog. A row `fx_1`
  appears in the strip, a purple rectangle appears on the canvas, the canvas
  stays black, and **selection stays on the previous layer** — the `Selected:`
  band still says `demo_film_strip_frame_1`. The operator has just created
  something they cannot see, did not choose, and are not editing. This is the
  exact moment behind "I created an FX layer and apparently it has some kind of
  mask".

### B1. Toolbar (`toolbar.rs:49-430`)
Fourteen controls from seven different categories in one row: file (name, Save
as…), transport (BPM, Tap, Quantize), cue readout, scene (New scene…),
state-machine (Go live ▾, Stop, Preview), panel toggles (Controls, Output),
edit mode (Warp), help (Glossary, ?). No separators between categories; no
visual difference between a *toggle*, a *mode* and an *action*.
- **Where am I?** Not answerable from the toolbar: the only mode indicator is
  the Warp toggle; Layer / Mask / Inspect modes have no representation.
- "Controls" is a panel visibility toggle sitting in the same row as tools. A
  panel you can hide is a panel you will lose.
- Go live is a plain `ui.button` between Stop and Preview (`:288-334`); no
  armed state, no confirm.

### B2. Layer strip (`layer_strip.rs`)
Per row: eye · 64×36 **colour block** · id label · ▲▼ · S · M.
- Thumbnails are flat colours from `LAYER_PALETTE`, not content
  (`layer_strip.rs:44-59`). The strip identifies layers by hue, and the label
  is the internal id (`layer0`). Operators name things "the logo" and "the back
  wall"; the UI never asks for a name.
- Reorder by arrows, not drag — a reorder is two clicks per step.
- Kind (Image / Video / SVG / FX / NDI) is not shown. With the shift, kind is
  the first thing an operator needs to read.
- 136 px cannot grow into a rig browser (outputs, fixtures, strips). It will
  need to become a tree.

### B3. Canvas (`scene_editor.rs`, `control_panel.rs:909-1020`)
- `paint_mask_overlays` (`scene_editor.rs:1440`) paints **every** layer's mask
  in one purple, every frame, regardless of mode or selection. Nothing reads
  as "yours"; on a 4-layer scene the canvas is a polygon soup.
- The layer outline uses the accent when selected — good — but warp grid,
  mask and outline use three unrelated visual languages (accent handles,
  purple mask, per-layer palette outlines).
- No output frame: the canvas *is* the projector frame, but nothing says so —
  no frame label, no resolution, no safe-area, no "this is what BenQ shows".
- No zoom / fit; dragging a mask vertex at 1280 px control-window width on a
  4K target is 3 output px per screen px.
- Empty-state drop hint exists (`paint_drop_target`) and is good copy. Mode
  hints exist in code (`mode_banner_copy`) and are not surfaced persistently.

### B4. Inspector = the floating Controls window (`control_panel.rs:648-695`)
Covered in `006-ui-direction.md` §1.1-1.3: primary surface behind a toggle,
global sections above per-layer, four disclosure levels to the mask. Additional:
- Slider pattern is `[slider][value] label` (`command_slider`): label *after*
  the value, unit-less, no reset gesture, no scrub on the value field.
- The container vocabulary is `CollapsingHeader` only — ten of them in the
  layer section. Disclosure is being used as *layout*, not as progressive
  disclosure.
- Two effect surfaces coexist: **Look chain** (`controls.rs:331`) and **Effect
  chain** (`controls.rs:595`). One is the v3 unified chain; the other is legacy.
  An operator cannot know which one to use.
- **Bindings have no home.** MIDI-learn exists (`controls::midi_learn`), OSC
  bindings exist, audio modulators exist — but the only surface is a read-only
  OSC summary at the *global* level (`controls.rs:660`). For a rig controller,
  bindings are a first-class per-parameter affordance.

### B5. Look chain (`look_chain.rs`)
Master-detail (chain rail → detail panel), grouped add-picker by intent
(Color grade / Blur / Generative / Particle-based / Compose), capability hints
("Needs a mask polygon"), Auto-fix, A/B compare, per-node bypass. **This is the
best-designed surface in the app.** Its problem is its container — a 380 px
floating window. Given a docked 360-420 px inspector it works as-is.

### B6. Cue strip + detail (`cue_strip.rs`, `control_panel.rs:1023-1215`)
Real thumbnails (GPU readback), `LIVE` badge, `Save cue`, detail with in / hold
/ out / follow (Off · Follow · Go-on-trigger). Good bones.
- No **next / armed** state (roadmap I6). A cue strip without "what fires next"
  is a thumbnail gallery.
- No GO button and no Space-to-GO. Scene recall is on number keys from the
  *output* window (`keyboard-accelerators.md` A.2) — i.e. focus must be on the
  projector window to fire cues.
- Cues are tiles only; there is no list view with numbers, names, timings. For
  a rig, a cue is a row, not a thumbnail.

### B7. Show-day strip (`show_day_strip.rs:54-75`)
Four identical 90×36 buttons: Blackout · Freeze · Test · **Outlines**. Outlines
is a debug overlay toggle sitting at the same weight and 90 px from the one
control that must never be mis-hit (roadmap **M1**, open since May).

### B8. Keyboard model (`app.rs:5580`, `keyboard-accelerators.md`)
- **`Escape` on the output window calls `event_loop.exit()`** — quits the
  application, no confirm, mid-show. Every other tool in this category treats
  Esc as "deselect / leave mode". This is the single most dangerous binding in
  the app and should be removed before anything else in this document.
- Letter keys (B/F/T/O/L, scene numbers) work only with output-window focus;
  the control window has a partial `Cmd` set. Two keyboard worlds, one
  operator.
- No `Cmd-0` fit, no arrow nudge, no Space GO, no `V/W/M` mode keys.

### B9. Output panel (`output_panel.rs`)
A 360 px form: per-projector trims, edge blend (overlap/falloff/cosine),
Art-Net dest, then fixture groups as inline rows with `Label · Universe · Base
ch · Fixtures · UV min/max · RGBW · W scale`. That is a **patch table** rendered
as a stack of `DragValue`s. It is only reachable behind the `lighting` feature
(default-off) and a toolbar toggle. For the rig direction this is the surface
that has to grow most, and it currently has the least room.

### B10. Launcher + wizard (`launcher.rs`, `wizard.rs:34-46`)
Launcher: demos + recents. Wizard: TemplateSelect → Media → ZoneBinding →
Palette → Tempo. Both ask "what picture?". A rig controller's first question is
"what am I driving?" — outputs and fixtures — and the answer should persist
across shows (venue), not per project.

### B11. Vocabulary
Places: Controls · Advanced · Mapping · Placement · Source fit · FX params ·
Look chain · Effect chain · Selection details · Output. Ten nouns for four
concepts (source, look, geometry, output). The **Glossary** (1.7 kLoC, 129+
terms, its own window and toolbar button) is a symptom: the UI needs a
dictionary because it does not explain itself in place.

### B12. Visual system (`theme.rs`)
Solid foundation: dark neutrals, warm accent `#EBBE6E`, semantic warning /
destructive / success, 13.5 pt body, 22 px interact height. The tokens exist;
they are not yet *used to mean things* — e.g. destructive red is defined but
Blackout is not red; accent means both "selected" and "solo" and "active
toggle".

---

## C. Principles for the redesign

1. **The canvas is the stage.** It represents the projector frame(s), labelled
   with output name + resolution, and only ever shows the selected object's
   geometry emphasised; everything else is ghosted.
2. **One selection, one inspector.** The inspector is docked, always present,
   and describes whatever is selected — layer, effect node, cue, output,
   fixture, strip — or the show when nothing is.
3. **Modes are visible verbs.** Segmented pills, a tinted canvas frame, a
   one-line banner. Never entered by side effect.
4. **Two spaces: Build and Perform.** Editing and running a show are different
   jobs with different risk profiles. Perform is a *layout* of the same window
   (big cue rows, GO, Blackout, meters, no editing affordances), not just a
   fullscreen projector.
5. **Everything lives in a tree.** Layers, Rig (outputs → surfaces / fixtures /
   strips), Cues — one browser, three sections, drag to reorder.
6. **Disclosure by role, never "Advanced".** Sections are named for what the
   operator wants (Source, Look, Geometry, Mask, Bindings), each flat.
7. **Nothing destructive without a second gesture.** Esc never quits. Blackout
   is red and large. Go-live arms then fires.

---

## D. Proposed workspace

### D1. Build space

```
┌ ● MyShow.rmap.json · saved 4 s · ⌘Z ⌘⇧Z ┃ [Layer V] [Warp W] [Mask M] [Rig R] ┃ ♩124 Tap · Cue 3/8 ▸ "Chorus" ┃ Out: BenQ 1920×1200 ✓ · Art-Net ✓ ┃ [Perform ▶] ┐
├────────────────┬──────────────────────────────────────────────────────┬──────────────────────┤
│ BROWSER        │  ┌ BenQ LU935 · 1920×1200 ─────────────────────────┐ │ INSPECTOR            │
│ ▾ Layers       │  │                                                 │ │ ▣ Back wall  (Image) │
│  ▣ Back wall   │  │      ┌──────────────┐                           │ │ ─────────────────────│
│  ▤ Logo        │  │      │  [selected]  │  ● ghosted others         │ │ Source   photo.jpg   │
│  ✦ Ripple FX   │  │      │              │                           │ │          Cover · ⊙   │
│  + Add layer ▾ │  │      └──────────────┘                           │ │ Look     Color ▸     │
│ ▾ Rig          │  │                                                 │ │          Blur  ▸     │
│  ▸ BenQ LU935  │  │                                                 │ │          + Add       │
│  ▸ Universe 1  │  └─────────────────────────────────────────────────┘ │ Geometry Warp 2×2    │
│    · Strip A   │   Layer mode — drag to move · ⇧ scale · ⌥ rotate      │          x 1738 90.5%│
│  + Patch…      │                                                      │ Mask     4 vertices  │
│ ▾ Cues         │                                                      │          feather .02 │
│  1 Intro       │                                                      │          [Edit ▸ M]  │
│  2 Verse   ●   │                                                      │ Bindings ♪ MIDI CC 7 │
│  3 Chorus  ▶   │                                                      │          + Bind…     │
├────────────────┴──────────────────────────────────────────────────────┴──────────────────────┤
│ ■ BLACKOUT B     Freeze F   Test T                  ◀ GO ▶  Space        60 fps · DMX ● · ♪ ▂▃▅ │
└────────────────────────────────────────────────────────────────────────────────────────────┘
```

- **Browser** (left, ~220 px, resizable): replaces the thumb strip. Three
  collapsible sections. Rows show a kind glyph, a *name* (inline rename), and
  state (eye / solo / mute as hover-revealed icons). Drag to reorder. `Rig`
  lists outputs and universes; strips and fixture groups nest under their
  universe. Cues are numbered rows with next (●) and live (▶) markers.
- **Stage** (centre): labelled output frame; selected object's geometry in
  accent, all other layers' masks/outlines ghosted at 25 %; mode-tinted 1 px
  frame; one-line banner under the frame. `⌘0` fit, `⌘=`/`⌘-` zoom, arrows
  nudge selected vertex 1 px (⇧ 10).
- **Inspector** (right, 360-420 px, resizable, collapsible to a 36 px rail,
  never closable): header = selection identity (glyph, name, kind, mask chip).
  Sections, flat, in this order: **Source · Look · Geometry · Mask · Bindings.**
  Look = the existing master-detail look-chain, unchanged. Global surfaces
  (Master trims, Project, Diagnostics) live behind the header when nothing is
  selected ("Show" state) — not in the per-layer scroll.
- **Perform bar** (bottom): Blackout red and 1.5× height, leftmost; Freeze /
  Test at normal weight; Outlines moves to a View menu. Centre: cue transport
  (◀ GO ▶) with `Space` = GO. Right: meters (fps, DMX activity, audio bands
  when active).

### D2. Perform space (`[Perform ▶]` in the toolbar, or `L`)

```
┌ MyShow · LIVE on BenQ · ♩124 ─────────────────────────────────── [Build ◼] ┐
│  1  Intro         in 2.0 · hold ∞ · out 1.0                                 │
│  2  Verse     ▶   LIVE                          ┌ preview ─────────┐        │
│  3  Chorus    ●   NEXT   ⟶ GO (Space)           │                  │        │
│  4  Bridge                                      │   (output feed)  │        │
│  5  Outro                                       └──────────────────┘        │
│                                                                              │
│ ■ BLACKOUT (B)    Freeze (F)                            fps 60 · DMX ● · ♪   │
└──────────────────────────────────────────────────────────────────────────────┘
```

Big rows, big GO, no editing affordances, preview thumbnail of the live output.
This is what the *control* window shows while the output is fullscreen. Today
`GoLive` only fullscreens the projector and leaves the editing UI as-is.

### D3. Rig mode (`R`) — the new surface the shift needs

Browser `Rig` section expands; the stage shows the output frame(s) with fixture
/ strip positions drawn as glyphs over the canvas (where their colour is
sampled from, once the lighting tap lands); the inspector shows a **patch
table** for the selected universe:

```
Universe 1 · Art-Net 2.0.0.10 · 44 Hz · 312 / 512 ch
┌────┬──────────────┬────────────────┬──────┬─────┬──────────┐
│ Ch │ Name         │ Personality    │ Mode │ Qty │ Sampling │
├────┼──────────────┼────────────────┼──────┼─────┼──────────┤
│  1 │ Strip A      │ WLED RGB       │ GRB  │ 100 │ Energy ▾ │
│301 │ Wash L       │ Generic RGBW   │ 4ch  │   1 │ Zone: L  │
│305 │ Wash R       │ Generic RGBW   │ 4ch  │   1 │ Zone: R  │  ⚠ overlaps 301-304? no
└────┴──────────────┴────────────────┴──────┴─────┴──────────┘
+ Add fixture ▾   + Add strip ▾              [Identify] [Blackout universe]
```

Conflict rows highlight in `WARNING`. `Identify` flashes the selected fixture.
This replaces the `DragValue` stack in `output_panel.rs:310-400`.

---

## E. Concrete changes, ranked by leverage ÷ cost

| # | Change | Files | Cost | Fixes |
|---|--------|-------|------|-------|
| E0 | **Esc must not quit.** Esc = cancel learn → deselect → leave mode. Quit stays on `Cmd-Q`. | `app.rs:5580` | XS | B8 |
| E0b | Toolbar: wrap policy or two intentional rows (file · modes · transport │ output · go-live); never let row 2 sit under row 1. | `toolbar.rs:49-430` | S | B0, B1 |
| E0c | Demo assets resolve relative to the project file in the raster worker; replace the 64×96 placeholder with real demo media. | `svg_layer/worker.rs`, `assets/demos/` | S | B0 |
| E0d | New layer of any kind: select it, focus the inspector on it, and for FX layers pick a preset first (reuse the wizard's TemplateSelect step) — never create silently. | `layer_strip.rs`, `app.rs` add-layer path | S | B0 |
| E0e | Canvas re-fits (letterbox) when side panels open/close; `⌘0` fit. | `control_panel.rs:909-1020` | S | B0, B3 |
| E0f | Add-to-chain picker: two-column grid with one-line descriptions, search field, capped height with scroll; treatments show a 96 px thumbnail (004-T2.\* already plans the cache). | `look_chain.rs:1177` | M | B0, B5 |
| E1 | Mode pills `Layer · Warp · Mask` (+ `Rig`), keys `V W M R`; wire `Edit warp` / `Edit mask` stubs to `scene.mode`. | `toolbar.rs:359`, `controls.rs:829-842` | S | B1, M3, M8 |
| E2 | Dock the inspector as a permanent right `SidePanel`; fold Output + Selection details into it. | `control_panel.rs:614-760` | M | B4, M5, M7 |
| E3 | Flatten inspector to `Source · Look · Geometry · Mask · Bindings`; move Master / Project / Diagnostics to the no-selection "Show" state; delete the legacy Effect chain section. | `controls.rs:119-745` | M | B4, B11 |
| E4 | Stage emphasis: selected layer's mask + outline in accent, others ghosted; output frame label; mode-tinted frame; persistent banner. | `scene_editor.rs:1269-1500`, `control_panel.rs:909` | S | B3, M4, I10, I11 |
| E5 | Perform bar: Blackout red / 1.5× / leftmost; Outlines → View menu; GO button + `Space`. | `show_day_strip.rs`, `macos/menu.rs` | S | B7, M1 |
| E6 | Cue states idle / next / live in strip and browser; numbered rows. | `cue_strip.rs` | S | B6, I6 |
| E7 | Browser tree replaces layer strip: kind glyph, inline rename (needs `LayerConfig.name`, schema v14 additive), drag reorder, hover-revealed eye/S/M. | `layer_strip.rs` → `browser.rs`, `schema.rs` | M-L | B2 |
| E8 | Slider row pattern: label left, value + unit right, double-click resets, value scrubbable. | `control_panel.rs:command_slider` | S | B4 |
| E9 | Bindings section per parameter: `♪ / ⌘ / OSC` chip on every modulatable row, learn on click. | `controls.rs`, `look_chain.rs`, `controls::midi_learn` | M | B4 |
| E10 | Perform space layout for the control window on `GoLive`. | new `windows/perform.rs`, `app.rs` GoLive branch | M | C4 |
| E11 | Rig mode + patch table (replaces `output_panel.rs` fixture rows); `lighting` default-on. | new `windows/rig.rs`, `Cargo.toml` | L | B9, direction |
| E12 | Launcher: "Recent shows / New show / Rig setup", venue calibration + patch persisted outside the project. | `launcher.rs`, `calibration/` | M | B10 |
| E13 | Rename pass + retire Glossary as a toolbar-level surface (keep it as `?` hover on terms). | many | S | B11 |

**Wave 1 (a weekend):** E0, E1, E4, E5, E6, E8. No schema changes, no new
surfaces; the app becomes navigable.
**Wave 2:** E2, E3, E9 — the inspector becomes the inspector.
**Wave 3:** E7, E10 — browser + perform.
**Wave 4:** E11, E12 — rig surfaces (can start when LEDs are back on the desk;
E11's *table* can be built against the existing `FixtureGroup` model without hardware).

---

## F. Three decisions only Arne can make

1. **Does `Layer` mode survive as a separate mode**, or is it the absence of
   Warp/Mask/Rig? (Proposal: it survives — moving a layer is the most common
   act and deserves a named state.)
2. **Perform space: same window or second window?** Proposal: same window,
   layout swap — two windows on one laptop screen is how the current control /
   output split already confuses focus (B8).
3. **Layer names**: additive schema field now (v14) or reuse `id` and let users
   edit it? Proposal: add `name`; `id` is referenced by mutations and cues and
   should stay immutable.
