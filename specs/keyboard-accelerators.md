# rmap keyboard accelerator audit

**Task:** T4.18 (original audit), superseded by 007-T1.10 (unification).
**Status:** The table below is *generated* from `src/ui/keymap.rs`'s
`BINDINGS` array — do not hand-edit the block between the markers. Run

```
cargo test --bin rmap ui::keymap::tests::regenerate_keyboard_accelerators_doc -- --ignored
```

after changing `BINDINGS`, then commit the result.
`ui::keymap::tests::keyboard_doc_matches_table` fails CI if this file drifts
from the table.

## One table, two windows

Before 007-T1.10, keys were read in seven-plus places — `app.rs`'s output-
window `KeyboardInput` arm, `controls/keyboard.rs`, `ui/shell.rs`,
`ui/stage/mod.rs`, `ui/performbar.rs`, `ui/stage/rig.rs`,
`ui/browser/layers.rs` — each with its own idea of when a chord fires. Now
there is exactly one: `src/ui/keymap.rs`'s `BINDINGS`, resolved by the pure
`resolve(KeyInput, &KeyCtx) -> Option<KeyAction>`. Both windows build a
`KeyInput` from whatever they natively receive and call it:

- **Control window** (`ui/shell.rs::show`) — `keymap::dispatch_egui` runs
  once, at the very top of the frame, *before* the top bar, perform bar or
  stage render. It consumes every matched key off the egui `Context` before
  any widget can react to it — see "the focused-button bug" below for why
  order (not just consumption) matters — and returns the resolved
  `KeyAction`s for `apply_key_action` to carry out.
- **Output window** (`app.rs`'s `KeyboardInput` arm) — `keymap::resolve_winit`
  resolves the same table against the raw winit key + modifiers, and
  `apply_output_window_key_action` carries it out against `EditingState`
  directly (no egui surface to consume from).

So "does `B` blackout" has exactly one answer regardless of which window has
OS focus.

**`Escape` never quits.** It is the one binding scoped `Always`: cancel an
in-progress mask draw → cancel MIDI-learn → clear the selection → leave a
non-Layer mode → do nothing (`windows/scene_editor.rs::escape_action`, the
same ladder for both windows now — the control window used to only clear the
selection). Quit is `⌘Q`, via the OS app menu only.

## The focused-button bug (found by T2.5, generalised by T3.2)

egui 0.34 converts `Space`/`Enter` on a **focused** click widget into a
synthetic click (`context.rs` ~1404). A widget keeps focus after being
clicked, so clicking the `Rig` mode pill and then pressing `Space` to fire
GO also "clicked" the pill, flipping the mode back to whatever `Space`'s
target button happened to be. T3.2 hit the same thing with `Enter`: closing
a mask-draw polygon re-triggered the top bar's last-focused Undo button.

Fixed two ways, and either alone is not enough: (1) `dispatch_egui` consumes
a matched key before any widget renders this frame, and (2) every top-bar /
perform-bar button and the mode pills call `response.surrender_focus()`
right after `.clicked()`, so nothing stays focused to hijack the *next*
`Space`/`Enter` a binding doesn't happen to claim that frame.

## One cue pointer (007-T4.5c)

`Space` is **GO on both windows**. It fires `UiState.next_cue` through
`EditingState::fire_next_cue`, the same path the perform bar's GO button and
the Perform space's cue rows use.

Tap tempo is **`⇧Space`**. Before T4.5c, plain `Space` in the output window
meant `Command::TapTempo`, which *also* fired `TransportState::armed_cue` —
a second "what fires next" pointer competing with `UiState.next_cue`
(007-T1.6). The two could disagree: clicking a cue tile moved `next_cue`
only, so the transport's follow-chain fallback could auto-fire a different
cue than the one the operator saw marked NEXT.

`UiState.next_cue` is now the pointer. `transport.armed_cue` is kept as its
mirror — every write goes through `EditingState::set_next_cue` — purely so
`TransportState::tick`'s own scheduling (fire the armed cue when a Follow
cue's hold expires and the chain is empty) still works, and still fires the
cue the operator can see.

## What's *not* unified, on purpose

- **Arrows / `Delete` / `⌫` / `Enter` from the output window** fall back to
  their pre-007-T1.10 meaning (`ArrowRight`/`ArrowLeft`/`Backspace` →
  `CueArmNext`/`CueArmPrev`/`CueBackStep`, `controls/keyboard.rs`) whenever
  `KeyAction::Nudge` / `DeleteSelection` / `ResetCorner` / `ConfirmDraw`
  would otherwise apply — the output window shows the live projector feed,
  not the control window's stage handles, so nudging/deleting/confirming a
  draw with nothing to see it happen to is not a real workflow from there.

## Unified keymap (generated)

<!-- BEGIN GENERATED: ui::keymap::BINDINGS (007-T1.10, do not hand-edit) -->

| Chord | Action | Scope | Effect |
|-------|--------|-------|--------|
| `V` | `SetMode(Layer)` | Build | Layer mode |
| `W` | `SetMode(Warp)` | Build | Warp mode |
| `M` | `SetMode(Mask)` | Build | Mask mode |
| `R` | `SetMode(Rig)` | Build | Rig mode |
| `Esc` | `Escape` | Both | Cancel draw → cancel learn → deselect → Layer mode. Never quits. |
| `Space` | `FireNextCue` | Both | GO — fire the next cue |
| `⇧Space` | `TapTempo` | Both | Tap tempo |
| `P` | `ToggleClockPause` | Both | Pause / resume the show clock (patterns, strip effects, modulators, quantise) |
| `B` | `Blackout` | Both | Blackout |
| `F` | `Freeze` | Both | Freeze |
| `T` | `TestPattern` | Both | Cycle test pattern |
| `O` | `ToggleOverlay` | Both | Toggle warp/mask handles on the projector |
| `L` | `ToggleLive` | Both | Go live / stop (fullscreen on the projector) |
| `⌘.` | `TogglePerformBuild` | Both | Back to Build |
| `⌘0` | `FitStage` | Build | Fit the output frame to the stage viewport |
| `⌘=` | `ZoomIn` | Build | Zoom stage in |
| `⌘-` | `ZoomOut` | Build | Zoom stage out |
| `⌘⌫` | `ResetCorner` | Build | Reset the selected warp corner to its identity position |
| `⌘Z` | `Undo` | Both | Undo |
| `⌘⇧Z` | `Redo` | Both | Redo |
| `1` | `FireCue(1)` | Both | Fire cue 1 |
| `2` | `FireCue(2)` | Both | Fire cue 2 |
| `3` | `FireCue(3)` | Both | Fire cue 3 |
| `4` | `FireCue(4)` | Both | Fire cue 4 |
| `5` | `FireCue(5)` | Both | Fire cue 5 |
| `6` | `FireCue(6)` | Both | Fire cue 6 |
| `7` | `FireCue(7)` | Both | Fire cue 7 |
| `8` | `FireCue(8)` | Both | Fire cue 8 |
| `9` | `FireCue(9)` | Both | Fire cue 9 |
| `←` | `Nudge(Left, false)` | Build | Nudge selection left 1 px / 1% |
| `⇧←` | `Nudge(Left, true)` | Build | Nudge selection left 10 px / 5% |
| `→` | `Nudge(Right, false)` | Build | Nudge selection right 1 px / 1% |
| `⇧→` | `Nudge(Right, true)` | Build | Nudge selection right 10 px / 5% |
| `↑` | `Nudge(Up, false)` | Build | Nudge selection up 1 px / 1% |
| `⇧↑` | `Nudge(Up, true)` | Build | Nudge selection up 10 px / 5% |
| `↓` | `Nudge(Down, false)` | Build | Nudge selection down 1 px / 1% |
| `⇧↓` | `Nudge(Down, true)` | Build | Nudge selection down 10 px / 5% |
| `Delete` | `DeleteSelection` | Build | Delete the selected layer / fixture / mask vertex (undoable) |
| `⌫` | `DeleteSelection` | Build | Delete the selected layer / fixture / mask vertex (undoable) |
| `Enter` | `ConfirmDraw` | Build | Close the mask-draw polygon in progress |
<!-- END GENERATED: ui::keymap::BINDINGS -->

`Scope` "Build" bindings do not fire in the Perform space (no modes, no
stage, no selection there); "Both" bindings fire in either. `Nudge` and
`DeleteSelection` additionally require a nudgeable/deletable selection
(`ui::keymap::{nudgeable, deletable}`) — a warp corner, mask vertex, mask-
graph vertex or fixture for `Nudge`, plus a whole layer in Layer mode
(007-T3.4's whole-mesh nudge); a layer, fixture, mask vertex or mask-graph
vertex for `DeleteSelection`. Digits additionally require that many cues to
exist. `Enter` only resolves to `ConfirmDraw` while a mask-draw session
(`UiState.mask_draw`) is open; otherwise it does nothing. While a text field
has keyboard focus, only `Escape` fires — every other binding is suppressed
so typing a digit, a letter or `Space` into a rename box or a `DragValue`
never doubles as a show command.

---

## Bindings NOT yet wired as keyboard chords

The following operations exist in the UI (toolbar buttons / menu items) but
have no dedicated keyboard chord in the current codebase.

| Operation | How to invoke today | Notes |
|-----------|---------------------|-------|
| Save (in place) | Native File menu (`src/macos/menu.rs`) | No `⌘S` chord. |
| Save as… | Native File menu | No `⌘⇧S` chord. |
| Open | Launcher window; no open-in-editor chord | No `⌘O` chord. |
| Quit | `⌘Q` via the OS app menu only | Not wired in either `KeyboardInput` path. `Escape` never quits. |

---

## Conflicts: none

Every chord above is either scope-disjoint (`Build` vs `Both`, never
`Build` vs `Perform` — nothing is `Perform`-exclusive today) or `when`-
disjoint (a warp corner can't simultaneously be a fixture, so `⌘⌫`'s
`ResetCorner` and plain `⌫`'s `DeleteSelection` never both apply to the same
selection). `O` (`ToggleOverlay`) and a hypothetical `⌘O` (Open, unwired)
would occupy disjoint modifier levels if `⌘O` is ever added.

---

## Index: dispatch sites

| File | What |
|------|------|
| `src/ui/keymap.rs` | The table (`BINDINGS`), pure `resolve`, `dispatch_egui` (control window, consumes matched keys), `resolve_winit` (output window). |
| `src/ui/shell.rs` | `apply_key_action` — control-window application (`SectionCx`-based); called from `show`'s top-of-frame keyboard block. |
| `src/app.rs` | `apply_output_window_key_action` — output-window application (`EditingState`-based); called from the `KeyboardInput` arm in `handle_editing_window_event`. |
| `src/controls/keyboard.rs` | `KeyboardSource` — everything `ui::keymap` deliberately does not claim for the output window (arrow-key cue-arm, Backspace cue-back-step). |
| `src/ui/stage/mod.rs` | `handle_corner_nudge` — the nudge/coalescing state machine `KeyAction::Nudge` drives; `handle_stage_view_input` keeps only the continuous gestures outside the table (⌘+wheel zoom, space-drag/middle-drag pan). |
| `src/ui/stage/mask_draw.rs` | `confirm_draw` — what `KeyAction::ConfirmDraw` (`Enter`) calls. |
| `src/ui/topbar.rs` | `selection_for_mode` (`pub(crate)`, shared with `KeyAction::SetMode`'s application); `surrender_focus()` on mode pills / Undo / Redo / Build / Perform buttons. |
| `src/ui/performbar.rs` | `surrender_focus()` on Blackout / Freeze / Test / ◀ / GO / ▶. |
