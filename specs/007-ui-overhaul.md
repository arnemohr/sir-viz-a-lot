# 007 — UI overhaul: rmap as a rig controller

**Status:** ratified 2026-09-19 (interview answers: remove v2 · Perform = same-window
layout swap · dark + warm amber refined · full on-screen LED simulator).
**Inputs:** `006-ui-direction.md`, `006-ui-review.md` (§B0 live captures), `006-workspace-wireframe.html`.
**Tasks:** `007-ui-overhaul-tasks.md`. Commit prefix `007-T<wave>.<n>`.

---

## 1. Goal

rmap becomes a tool for two jobs, from one show file, in one window:

1. **Projection mapping onto reflective sculptures** — several surfaces on one or two
   projectors, corner-pin and bezier warp, masks with boolean composition, per-surface
   looks, cues that crossfade between arrangements.
2. **Programming scenes for LED art installations** — strips and panels patched to
   Art-Net universes, placed on a 2D plan *in any arrangement*, driven by a CPU effect
   engine (and, once the GPU tap lands, by the projection itself), simulated on screen
   so the whole show can be built without hardware.

The interface must be **easy to understand** (four questions answerable at a glance:
where am I, what is selected, what can I do here, what will the rig do), **fun to use**
(direct manipulation on a stage, live previews everywhere, one keystroke per mode) and
**beautiful** (one visual system, meaning-carrying colour, calm density), and
**extensible** (new inspector sections, browser sections, stage overlays, strip effects
and fixture kinds each plug in through one registry without touching the shell).

Non-goals for 007: calibration workflow UI, Syphon/NDI, GPU lighting tap (P5.4.x),
audio DSP beyond what `audio` already provides, >2 projectors.

## 2. Object model

```
Show (Project)
├─ Outputs[]        projector targets (exist: OutputTarget)
├─ Layers[]         content on the stage (exist) + name (new)
│    ├─ Source · Look chain · Geometry (warp | bezier) · Mask graph · Bindings
├─ Rig (new)
│    ├─ Universes[]   { id, artnet: Option<dest>, label }
│    └─ Fixtures[]    { id, name, kind, patch, placement, content }
│         kind      = Strip { count, reverse } | Panel { cols, rows, wiring, origin } | Group(FixtureGroup)
│         patch     = { universe, start_channel, color_order }
│         placement = { pos: [f32;2], size: [f32;2], rotation_deg }   // stage-normalised plan coords
│         content   = Solid | Effect { id, params, palette } | CanvasSample (pending GPU tap)
└─ Cues[]           snapshots + timing (exist)
```

Schema **v13 → v14**: `LayerConfig.name: Option<String>` (display name; `id` stays
immutable and is what mutations/cues reference), `Project.rig: Rig` (default empty).
Migration is additive; existing projects load byte-identical in behaviour.

## 3. Workspace

One window, two **spaces**, five **regions**.

```
┌ TOP BAR ─ file · undo/redo ┃ Layer V · Warp W · Mask M · Rig R ┃ ♩ BPM · Tap · Cue n/N ┃ outputs ● ┃ [Perform ▶] ┐
├ BROWSER ──┬─ STAGE ──────────────────────────────────────────────┬─ INSPECTOR ─────────┤
│ Layers    │  ┌ output frame: name · WxH · Hz ────────────────┐  │ header: glyph name  │
│ Rig       │  │  selected geometry in accent, others ghosted   │  │ sections (registry) │
│ Cues      │  └────────────────────────────────────────────────┘  │                     │
│           │  banner: mode hint                                   │                     │
├ PERFORM BAR ─ ■ BLACKOUT B · Freeze F · Test T ─── ◀ GO ▶ Space ─── fps · DMX ● · ♪ ─┤
```

### 3.1 Spaces
- **Build** — everything above. Sub-modes `Layer · Warp · Mask · Rig` (segmented pills,
  keys `V W M R`, tinted 1 px stage frame, one-line banner).
- **Perform** — same window, layout swap on Go-live (or `L` / the toolbar button): cue
  rows (number, name, timing, NEXT/LIVE), a large GO, Blackout/Freeze, meters, a live
  output thumbnail. No editing affordances. `Build ◼` returns.

### 3.2 Regions
- **Top bar** — never wraps: fixed groups with separators; overflow collapses the
  transport group first. Contains no panel toggles.
- **Browser** (left, 200–280 px, resizable) — three collapsible sections: Layers, Rig,
  Cues. Rows: kind glyph · name (inline rename on double-click) · hover-revealed state
  icons (eye / S / M for layers; ● live / ▶ next for cues; universe/channel for fixtures).
  Drag to reorder layers. `+` at the bottom of each section opens the matching add flow.
- **Stage** (centre) — letterboxed output frame that re-fits when panels resize; `⌘0`
  fit, `⌘=`/`⌘-` zoom; overlays by mode (Layer: outlines; Warp: corners or bezier
  handles; Mask: polygon(s) + vertices; Rig: fixture pixels, live colours, placement
  handles). Only the selected object is drawn in accent; the rest at 25 % alpha.
- **Inspector** (right, 340–440 px, resizable, collapsible to a 36 px rail, never
  closable) — header = selection identity + chips (`Mask · 5`, `U1 ch 301`); sections
  from a registry filtered by the current `Selection`. Nothing selected → **Show**
  state: Master trims, Outputs, Art-Net, Project, Diagnostics.
- **Perform bar** (bottom) — Blackout red, 1.5× height, leftmost; Freeze / Test; cue
  transport ◀ GO ▶ with `Space`; meters right. `Outlines` moves to the View menu.

### 3.3 Selection (single source of truth)
`Selection = None | Layer(i) | WarpCorner{i,c} | BezierHandle{..} | MaskVertex{i,v} |
EffectNode{i,n} | Cue(i) | Output(i) | Fixture(id) | Universe(id)`. The browser, stage
and inspector all read and write this one value. Selecting a fixture switches to Rig
mode; selecting a mask vertex switches to Mask mode.

## 4. Inspector sections (initial registry)

| Section | Applies to | Content |
|---|---|---|
| Source | Layer | file / kind, fit + focal, video controls, blend, opacity |
| Look | Layer, EffectNode | existing master-detail look chain (unchanged), new add-picker |
| Geometry | Layer | warp kind (corner-pin ↔ bezier), corner read-outs (px · %), rows×cols, reset all, nudge |
| Mask | Layer, MaskVertex | polygon list (base + Subtract/Union nodes), feather, zone role, templates, `Edit (M)` |
| Bindings | Layer, EffectNode | every modulatable param with MIDI/OSC/audio chip + learn |
| Fixture | Fixture | name, kind params, patch (universe, start, colour order), placement |
| Content | Fixture | content source, effect picker, params, palette, preview strip |
| Universe | Universe | patch table (ch · name · kind · qty · content) with conflict highlight, Identify, Blackout universe |
| Cue | Cue | name, in/hold/out, fire mode, quantize |
| Output | Output | monitor, RGB matrix, trims, edge blend (moved here) |
| Show | None | master trims, outputs, Art-Net, project, diagnostics |

A section is `trait InspectorSection { fn id(&self) -> &'static str; fn title(&self) ->
&str; fn applies(&self, sel: &Selection, p: &Project) -> bool; fn show(&mut self, ui,
cx: &mut SectionCx) }`. Adding a section = one file + one line in `ui::inspector::REGISTRY`.
Browser sections, stage overlays and strip effects follow the same shape.

## 5. Rig

### 5.1 Simulator
Every frame (CPU): for each fixture, pixel positions come from the mapper (strip = points
along its placement line; panel = grid with serpentine/progressive wiring and origin
corner), colours from the content source, packed by `build_rig_frames` into
`UniverseFrame`s (multi-universe rollover, colour order). The stage draws the pixels at
their positions with those colours — that *is* the simulator; Art-Net sends the same
frames when a universe has a destination. Blackout zeroes in-frame via the existing
`LightSubscriber` path.

### 5.2 Strip effects (registry)
> **See `009-generative-patterns.md`** — effects now receive per-pixel stage geometry (`EffectInput.positions/frame/stage_aspect`), share `rig::effects::shared`, and LED gamma is a per-fixture pack-time `Patch.transfer` (schema v16).

`trait StripEffect { id, name, params(): &[ParamDesc], render(&self, t, bpm_phase,
audio: Option<&Bands>, n: usize, palette, out: &mut [Rgb]) }`. Initial set: Solid,
Gradient, Rainbow, Chase, Breathe, EnergyGradient (audio-reactive, slow-LFO idle when
silent), Sparkle. Palettes: curated 8 + custom. All parameters are `Modulator`s so
BPM/MIDI/OSC/audio bind uniformly.

### 5.3 Rig mode on the stage
Add strip / panel from the browser `+`. New fixtures spawn selected, at stage centre,
with a default content (Rainbow) so they are visible immediately. Drag to move, corner
handles to scale, `⌥`-drag to rotate, arrows to nudge. Snap to other fixtures' edges.

## 6. Mapping depth
- **Bezier**: Geometry section toggles corner-pin ↔ bezier (existing `BezierMesh`);
  Warp mode then shows anchors + tangent handles; existing mutations + proptests cover undo.
- **Mask graph**: Mask section lists nodes; `+ Subtract polygon` / `+ Union polygon`
  start a draw-polygon interaction on the stage (click to add vertices, double-click to
  close); nodes can be inverted or deleted. Evaluation already exists (`render::sdf`).
- **Ergonomics**: zoom-aware hit radius, arrow nudge (1 px, ⇧ 10 px), reset all
  corners with confirm, per-output test pattern from the Perform bar.

## 7. Keyboard (both windows, one table)
`V W M R` modes · `Esc` cancel learn → deselect → Layer mode (never quits) · `Space` GO ·
`B` Blackout · `F` Freeze · `T` test pattern · `L` Perform/Build · `⌘0` fit · `⌘=`/`⌘-`
zoom · arrows nudge · `⌘Z/⌘⇧Z` · `⌘S/⌘⇧S/⌘O` (menu) · `1–9` fire cue n · `Delete`
remove selected (with undo). Quit only via `⌘Q`.

## 8. Visual system
Tokens stay (`theme.rs`): deep/panel/raised, text 1/2/3, accent amber, semantic
warning/destructive/success. **Meaning rules:** accent = selection and focus only; red =
destructive and Blackout; green = live/OK; violet = mask; blue = mesh; amber ring = solo.
Spacing scale 4/8/12/16; section cards on `BG_DEEP` inside `BG_PANEL`; row height 26;
slider rows `label · track · value+unit`, double-click resets, value scrubbable; glyphs
from the system font (no icon font). Empty states carry the next action in copy.
Glossary stays as data; it is surfaced as `?` hover on section headers, not a window.

## 9. Resolume — what we borrow, what we don't
Borrow: live thumbnails for layers and cues; numbered cue rows with a dominant GO;
BPM-locked everything; an "advanced output" idea split into Outputs (projectors) and
Rig (pixels); a fixture editor where pixels are placed spatially. Don't: clip/column
grid as the primary composition model (our unit is the cue, not the clip), plug-in
shader authoring, dual-deck crossfader.

## 10. Extensibility contract
New capability ⇒ (a) schema variant with migration and proptest, (b) mutation(s) with
Reverse storage, (c) an inspector section and/or browser section and/or stage overlay
registered in `src/ui/*/registry`, (d) glossary entry. **No variant merges without (c).**
This is the rule that stops the engine outrunning the product again (006 §1.6).

## 11. Acceptance (whole overhaul)
1. Cold start with a demo: all four layers visible, the selected layer's controls are on
   screen without any click, the top bar does not wrap at 1280 pt.
2. A new operator can: add an image, warp it, mask it, add a strip and a 16×16 panel,
   place them around the image, give them a Rainbow and a Breathe, save a cue, enter
   Perform, fire it with Space, Blackout with B, return to Build — all without opening
   a menu or reading docs. Verified by a scripted driven tour + screenshots.
3. `Esc` never exits the app. `make ci` green. Schema v13 projects load unchanged.
4. Adding a new inspector section or strip effect touches ≤ 2 files.
