# 006 — UI direction: from photo composer to rig controller

**Status:** proposal, not ratified. Written 2026-09-18 against `main` @ `4dece42`.
**Companions:** `006-ui-review.md` (per-surface review + ranked change list E0–E13) and `006-workspace-wireframe.html` (proposed layout, four states).
**Supersedes in scope:** the open M/I/N items of `specs/roadmap.md` §6 are folded
in below by number; this doc re-frames them against a changed product goal.

## The change of goal

Until now the product statement was *"drop in a photo, warp it to the wall"*
(`README.md`, `roadmap.md` §1.1). The new goal is:

> rmap drives a **rig** — a set of physical light-emitting surfaces (projectors
> and LED fixtures/strips) — from one show file. Photos and video are *content
> sources*, not the subject.

That is a structural change, not a feature request. The current object model is
`Project → layers → one canvas`. A rig-controller's object model is
`Project → outputs (projector | universe) → surfaces/fixtures → content`.
Everything below follows from that gap.

---

## Part 1 — Why the controls are hard to find

Findings are code-anchored so they can be verified, not argued.

### 1.1 The primary work surface is a floating window behind a toggle

`control_panel.rs:648-695` mounts **Controls** as an `egui::Window`
(380×640, closable, draggable) and the comment concedes the problem:

> "The panel grew to contain Master + Display output + every per-layer control
> + Project + OSC bindings + Diagnostics, so it's **now the operator's primary
> work surface** — not an occasional 'advanced' disclosure."

Consequences: it can be closed, after which nothing on screen indicates where
layer editing lives; it floats *over* the canvas it edits; and because it owns
its own scroll, there is no layout pressure limiting how deep it nests.

### 1.2 Everything is in one scroll, ordered by implementation history

Current order inside Controls (`controls.rs`):

| # | Section | Scope |
|---|---------|-------|
| 1 | Master — gamma / brightness / contrast | project-global |
| 1b | Display output | per-output |
| 2 | Selected layer → FX params / Transform / Blend / Look chain / Source fit / Video / Effect chain / **Advanced → Placement, Mapping** | per-layer |
| 3 | Project (save/load, windowed) | file |
| 4 | OSC bindings | show-global |
| 5 | Diagnostics | global |

Per-layer work — the thing done a hundred times a session — is item 2 of 5,
below two global sections, and its own contents are 3 levels deep.

### 1.3 Depth: the mask case

Editing a mask numerically is **Controls → Selected layer → Advanced → Mapping
→ mask polygon**: four disclosures. For `FxLayer` the `Advanced` header is
*collapsed by default* (`controls.rs:619-622`) — which is exactly the layer kind
that is *born* with a mask (`schema.rs:1411` seeds a rectangle because FX
presets read the mask SDF; an empty polygon renders nothing). The one layer
kind whose mask is load-bearing is the one whose mask controls are hidden.

### 1.4 Two mode systems that disagree

- `EditMode` has four variants — `Layer / Warp / Mask / Inspect`
  (`scene_editor.rs:174-188`).
- The toolbar exposes a **binary Warp toggle** (`toolbar.rs:39-47`, `:359`).
- `EditMode::Mask` is reachable *only* by successfully hitting a 14 px vertex
  handle on the canvas (`scene_editor.rs:684`, `:1003`).
- The two buttons that look like the intended entry points — **Edit warp** /
  **Edit mask** under Advanced → Placement — are `tracing::info!` stubs that
  change nothing (`controls.rs:829-842`).

This is roadmap **M3** + **M8**, still open. It is also the single cheapest fix
in this document.

### 1.5 Duplicate and overlapping surfaces

- **Selection details** floating window (`control_panel.rs:614-643`) appears on
  warp-corner / mask-vertex selection and duplicates inspector content (**M7**, **N8**).
- **Output** opens as a *second* right-side `SidePanel` (`control_panel.rs:733`)
  competing with the floating Controls window for the same job.
- Two different effect surfaces coexist in one column: **Look chain** and
  **Effect chain**.
- Eight overlapping nouns for places: Controls, Advanced, Mapping, Placement,
  Look chain, Effect chain, FX params, Source fit.

### 1.6 The systemic cause

A pattern repeats across phases: **data model + mutation + CPU evaluation ship;
the editor is deferred.** Verified instances on `main` today:

| Capability | Model | Mutations | Editor |
|---|---|---|---|
| `BezierMesh` warp | ✅ `schema.rs:276`, Coons tessellation | ✅ `MoveBezierAnchor`, `SetBezierHandle` + proptest | ❌ none |
| `MaskGraph` Union/Subtract/Inverse | ✅ `schema.rs:609-700` | ✅ `SetLayerMaskGraph` | ❌ JSON only |
| `LumaKey` / `ChromaKey` | ✅ | ✅ | ❌ none |
| Calibration file | ✅ `src/calibration/` + menu I/O | ✅ | ❌ none |
| Treatment picker | ✅ 12 presets render | ✅ | ❌ JSON only (CHANGELOG "Deferred") |
| Fixture groups / RGBW | ✅ `src/lighting/` (2.7 kLoC) | ✅ | ⚠️ `output_panel.rs:270-400`, behind a default-off feature |

The operator-visible product is therefore much smaller than the engine. Any
direction change must start by closing this gap, or it will just add rows to
this table.

---

## Part 2 — Concrete UI adjustments

Ordered by leverage. Each is independently shippable.

### U1 — Dock the inspector; delete the floating Controls window
**Change:** mount the Controls content as a resizable right `SidePanel` that is
always present (min ~320 px, collapsible to a 36 px rail — never closable to
nothing). Fold the **Output** panel into it as a tab rather than a second
competing panel. Delete the **Selection details** floating window and render its
contents as the inspector's top card.
**Why:** removes "where did my controls go", removes canvas occlusion, and makes
one place the answer to every "where do I edit X".
**Files:** `control_panel.rs:648-760`, `inspector.rs`.
**Resolves:** M5, M7, N8.

### U2 — Real mode pills, and wire the stubs
**Change:** replace the binary Warp toggle with a segmented control
`Layer · Warp · Mask` (growing to `· Fixture · Cue`), keyboard `V / W / M`.
Point the existing `Edit warp` / `Edit mask` buttons at `scene.mode` instead of
`tracing::info!`.
**Why:** mask editing currently has no discoverable entry at all.
**Files:** `toolbar.rs:39-47,359`, `controls.rs:829-842`.
**Resolves:** M3, M8. **Cost: hours.**

### U3 — Flatten the inspector to task order, max two levels
**Proposed sections, in this order, for the selected object:**

```
┌ Inspector ───────────────────────────┐
│ ▸ Layer 2 — "Disco"        [Mask: 4] │   ← header chip enters Mask mode
│ Source      (file, fit, video ctl)   │
│ Look        (chain rows, A/B, bypass)│
│ Placement   (warp, transform, blend) │
│ Mask        (templates, feather, zone)│  ← top level, not under Advanced
│ Bindings    (MIDI / OSC / audio)     │
└──────────────────────────────────────┘
```

Global surfaces — Master, Project, OSC summary, Diagnostics — move **out** of
the per-layer scroll into a separate `Show` tab of the same panel.
**Files:** `controls.rs:119-745`.
**Resolves:** 1.2, 1.3, I5.

### U4 — Make the mask legible where it is created
When a layer carrying a non-empty polygon is selected, draw its polygon in the
mode accent and put a `Mask: n` chip in the inspector header; click = Mask mode.
Today `paint_mask_overlays` (`scene_editor.rs:1440`) paints *every* layer's mask
at the same weight, all the time — so nothing reads as "yours".
**Resolves:** M4, I11, part of 1.3.

### U5 — Panic-grade show-day row
Blackout at the same visual weight as the Outlines debug toggle is a live-show
hazard. Red, ~1.5× height, leftmost, `B` bound globally; Go-live gets an armed
ring + confirm.
**Files:** `show_day_strip.rs`, `toolbar.rs:288-334`.
**Resolves:** M1, M2. (Unchanged from roadmap §6 — still open, still #2 by leverage.)

### U6 — One hint banner per mode
`mode_banner_copy` (`scene_editor.rs:1117`) already returns per-mode copy and
`capability_hint` already returns "coming in Phase N" strings; they are not
surfaced consistently. Mount a persistent 1-line banner under the toolbar.
**Resolves:** I10, I12.

### U7 — Naming pass
`Look chain` and `Effect chain` merge under one name. `Advanced` disappears as a
container (it is a synonym for "things we did not place"). `Mapping` becomes
`Warp`; `Placement` folds into it.

---

## Part 3 — What the direction shift actually requires

### 3.1 The missing structural object: the rig

Both target uses need something the schema does not model: **a physical
surface/fixture that exists independently of any layer.** Today a "surface" is
implied by a layer's warp; a fixture exists only inside `Project.fixture_groups`
with no place in the UI hierarchy.

**Required:** a top-level `Rig` view, peer to the canvas, listing outputs →
surfaces/fixtures → their content binding. This is the *place* whose absence
makes both directions feel bolted on. Everything in Part 2 is a prerequisite for
it having somewhere to live.

### 3.2 LED direction — what is missing

The engine is much further along than the product. `src/lighting/` is 2.7 kLoC
covering universes, Art-Net transport, fixture personalities, RGBW/CCT mixing,
chases, blackout subscribers and a `PixelMap`. What blocks it being a *product*:

1. **`lighting` is a default-off cargo feature** (`Cargo.toml`). Pure Rust, no
   system deps. Flip it on — otherwise the capability does not exist for any
   operator, and neither does its only editor (`output_panel.rs:270-400`).
2. **`audio` is default-off too.** For an audio-reactive LED rig that is table
   stakes, not an opt-in. Flip it, accept the `cpal` build cost.
3. **Pixel strips: W12, 12 tasks, already specified and ratified** (2026-06-19,
   `004-phase-5-pixel-strip-transport-decision.md` + `-strip-effect-audio-decision.md`,
   tracker rows `P5.12.1-12`). This *is* the "complex LED setup" path
   (Art-Net → WLED, <1000 LEDs, mic-driven). It is the single highest-value
   unstarted block in the repo — start at `P5.12.1` ("prove the wire").
4. **The lighting tap is blocked** — `P5.4.1 / P5.4.2 / P5.4.5` (64×36 downsample
   render pass + readback) are marked DEFERRED/BLOCKED. Until they land, *"the
   LEDs take their colour from what the projector is showing"* — the actual
   differentiator — does not exist. Unblocking needs GPU render-graph wiring, not
   a decision.
5. **Patch UX**: fixture library presets, a strip wizard (count / order / segment),
   and universe/channel conflict detection. None exist.

### 3.3 Projection-mapping direction — what is missing

Here the gap is almost purely UI: the hard maths shipped and the editors did not.

1. **Bezier mesh editor** — model, Coons tessellation, mutations, and undo
   round-trip proptests are all green; there is no way to move an anchor in the
   app. This is the difference between "corner-pin tool" and "projection mapper".
2. **Mask boolean editor** — Union / Subtract / Inverse / LumaKey / ChromaKey all
   evaluate; all are JSON-only.
3. **Calibration workflow** — file schema, atomic I/O and File-menu actions are
   done; there is no on-screen calibration surface to match a measured venue.
4. **Multi-surface model + the 2-projector cap.** A mapping tool routinely drives
   3–6 outputs; v1 documents a hard limit of 2.
5. **Warp ergonomics**: zoom-aware hit areas, arrow-key nudge (N1), per-surface
   test patterns, corner-pin ↔ bezier toggle.

### 3.4 Recommendation on sequencing

**LED first.** Rationale: the engine is ~90% built and decision docs are already
ratified, the missing UI is a *list* (patch table + strip editor) rather than a
geometry editor, and it is the differentiated half — nothing else in this tool
class puts DMX and projection under one cue. Projection-mapping depth costs more
UI invention for a capability that has credible competitors.

| Wave | Content | Gate |
|---|---|---|
| 0 | U1, U2, U3 — dock the inspector, real modes, flatten | mask + warp reachable without prior knowledge |
| 1 | `lighting` + `audio` default-on; `Rig` view; W12 `P5.12.1-12` | a real WLED strip runs audio-reactive from a saved show |
| 2 | Unblock `P5.4.1/4.2/4.5` lighting tap | strip colour follows canvas content |
| 3 | U4-U7 polish; bezier + mask-graph + calibration editors | mapping depth |

### 3.5 Process rule to adopt with this shift

**No new schema variant merges without its editor in the same wave.** The table
in §1.6 is what happens otherwise: an engine that outruns its product by several
phases, and an operator who cannot find the controls because for half the
features there are none.
