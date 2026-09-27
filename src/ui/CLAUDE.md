# `src/ui/` — the workspace shell (007)

The shell decides *where* things go. What they are comes from three registries.
If you are adding a widget to `shell.rs`, you are almost certainly in the wrong file.

## Regions (spec `007-ui-overhaul.md` §3.2)

`shell.rs` claims panel edges in this order, and the order is load-bearing —
egui claims outermost-first, so the bottom bars span **under** the side panels:

1. top bar (`ui::topbar`) → 2. bottom strips (show-day, audio, cue strip) →
3. browser (left, 200–280) + inspector (right, 340–440, or a 36 px rail) →
4. stage (central).

The inspector is **always present**. Collapsible to a rail, never closable —
006 §B4: a panel you can hide is a panel you will lose.

## The three registries

| Surface | Trait | Registry | Filtered by |
|---|---|---|---|
| Inspector section | `inspector::InspectorSection` | `inspector/registry.rs` | `applies(&Selection, &Project)` |
| Browser section | `browser::BrowserSection` | `browser/registry.rs` | nothing — the tree always shows everything |
| Stage overlay | `stage::StageOverlay` | `stage::overlays()` | `active(EditMode, &Selection)` |

Registries are rebuilt each frame. Sections are zero-sized; per-widget state
belongs in egui memory keyed off `id()`, never in `self`.

## Add a section in 2 files

1. `ui/inspector/<name>.rs` — `impl InspectorSection for <Name>`.
2. one `Box::new(...)` line in `ui/inspector/registry.rs`.

Nothing else. Not `shell.rs`, not `app.rs`, not `UiState`. If you need a new
*session* capability (a window, the GPU, a thread), add a `UiAction` variant —
`app.rs`'s dispatch match is exhaustive and will refuse to compile until you
handle it.

## `SectionCx` borrowing rules

Disjoint borrows, one frame. Three rules, each of which has already cost us a bug:

1. **Never mutate `project` directly** — `cx.push_mutation(m)`. `app.rs` drains
   through `UndoStack`; a direct write is a silent undo hole (`src/project/CLAUDE.md`).
2. **Never keep your own selection** — read `cx.selection`, write `cx.select(..)`.
   `select` also applies `Selection::implies_mode` (mask vertex → Mask, fixture
   → Rig). A section with its own `selected_row` desyncs within one frame.
3. **Never touch GPU / windows / threads** — `cx.act(UiAction::…)`.

`cx.panel` (`ControlPanelState`) and `cx.scene` (`SceneEditorState`) are
**transitional**: `panel` still owns the pending-work queues, the preset
browser and the thumbnail cache; `scene` still stores the selection and the
edit mode. Reach for them only through the `SectionCx` helpers
(`push_mutation`, `toast`, `act`, `select`, `set_mode`) — a section that pokes
`panel.pending_*` or `scene.selected` directly is re-creating the grab-bag
006 §B4 flagged.

## `Selection` is the single source of truth

One value; the browser, the stage and the inspector all read and write it.
Its storage today is `SceneEditorState.selected` (not an `Option` —
`Selection::None` *is* the empty state). Derive, never duplicate:
`layer_index()` answers "which layer?" for every intra-layer variant. The
`selected_layer: usize` field that used to shadow it is gone; do not bring it back.

## Visual system

Rows, cards, chips and sliders come from `primitives.rs`; spacing is
`theme::SP_1..SP_4` and `ROW_H`, never an ad-hoc `add_space(7.0)`. Colour
*means* something (§8): accent = selection and focus **only**, red =
destructive + Blackout, green = live, violet = mask, blue = mesh.

Placement = the mesh (`warp` / `bezier_mesh`); `LayerConfig.transform` is inert — do not add UI that edits it (007-T3.4).

## Two more recipes

**Add a strip effect** (renders on fixtures, not layers — `src/rig/effects/`,
not this module): implement `StripEffect` in a new file (`src/rig/effects/
<name>.rs`), then add one entry to the `REGISTRY` array in
`src/rig/effects/mod.rs`. That's the whole cost — the Content inspector
section and the browser's preview strip both read the registry, not a
hardcoded list.

That holds for a **stateful** effect (`StepEffect`, spec 010) too — same
one file, same one registry line. Two things follow from the state living on
`RigRuntime` rather than in the effect: the Content inspector's 64-px
preview draws such an effect from the **live `rig_frame`** (the runtime's
real trail/pool/mode machine), and falls back to `render_content`'s
one-step still only when the fixture is missing from the frame — disabled,
or no tick yet; and the picker marks it `⟳`, because switching effect or
changing the pixel count resets the slot, which is a hard cut.

**Add a fixture kind**: touches more than 2 files because a kind is
geometry, not just a UI row. (1) add the `FixtureKind` variant in
`src/rig/schema.rs` with a proptest arbitrary case; (2) teach
`src/rig/mapper.rs`'s `pixel_positions` (and `pixel_count`) the new
variant's geometry; (3) add its params + a kind-picker entry in
`ui/inspector/fixture.rs`; (4) add its glyph/label/pixel-count arms in
`ui/browser/rig.rs` so the browser row and `+ Add …` flow both know about it.
