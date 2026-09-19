# 007 — UI overhaul: task breakdown

Companion to `007-ui-overhaul.md`. One commit per task, message `007-T<w>.<n>: <title>`.
**Model:** `S` = Sonnet (well-bounded, pattern-following), `O` = Opus (architecture,
cross-cutting, app.rs wiring, review). Tick `[x]` with the commit hash on landing.
Every task: `cargo check --all-targets`, `cargo nextest run`, rustfmt on touched files.
No task leaves the workspace compile-broken (pre-commit runs `cargo check`).

## Wave 0 — Foundations (sequential; everything depends on these)

- [x] **007-T0.1 (O)** Remove the v2 UI and the `v3` cargo feature. Delete every
  `#[cfg(not(feature = "v3"))]` branch (53 sites) and drop every `#[cfg(feature = "v3")]`
  / `cfg_attr(feature = "v3", …)` guard (410 sites) so the v3 path is unconditional.
  Remove `v3` from `Cargo.toml` `[features]` + `default`; update CLAUDE.md, README
  build notes, `windows/mod.rs`. Accept: `cargo build --no-default-features` and default
  build both compile; `make test` green; no `v3` string left in `src/` or `Cargo.toml`.
- [x] **007-T0.2 (S)** Esc never quits. `app.rs` output-window `Escape`: cancel MIDI-learn
  → clear selection → `EditMode::Layer`; never `event_loop.exit()`. Update
  `keyboard-accelerators.md` (A.1 + the Quit row). Accept: unit test on a pure
  `escape_transition(state) -> EscapeAction` helper; grep shows no `exit()` on Escape.
- [x] **007-T0.3 (S)** Schema v14: `LayerConfig.name: Option<String>` +
  `LayerConfig::display_name()`, `Project.rig: Rig` (types in new `src/rig/schema.rs`:
  `Rig`, `UniverseConfig`, `RigFixture`, `FixtureKind{Strip,Panel,Group}`, `Wiring`,
  `PanelOrigin`, `ColorOrder`, `Patch`, `Placement`, `FixtureContent`, `RigFixtureId`),
  `migrate_v13_to_v14` (additive), tests + proptest round-trip of `Rig`. Accept: v13
  fixture loads with empty rig and `name: None`; `CURRENT_SCHEMA_VERSION == 14`.
- [x] **007-T0.4 (S)** Flip `lighting` and `audio` to default-on in `Cargo.toml`; keep the
  cfg gates; `cargo build --no-default-features` must still compile. Update README
  "Building with audio support" and CHANGELOG. Accept: default build links artnet + cpal.
- [x] **007-T0.5 (O)** UI architecture skeleton `src/ui/`: `mod.rs` (Workspace{Build,Perform},
  `UiState` consolidating `controls_open/output_panel_open/glossary_open/selected_cue/…`
  from `ControlPanelState`), `selection.rs` (unified `Selection` per spec §3.3, replacing
  `scene_editor::Selection` + `selected_layer`), `action.rs` (`UiAction` superseding
  `ControlPanelAction`), `inspector/{mod,registry}.rs` (`InspectorSection` trait +
  `REGISTRY`), `browser/{mod,registry}.rs` (`BrowserSection`), `stage/{mod,overlay}.rs`
  (`StageOverlay`), `primitives.rs` (section card, row, slider row `label · track ·
  value+unit` with double-click reset + scrub, chip, kbd hint), `theme` additions
  (spacing scale, `MESH`, `MASK`, `LIVE` semantic consts). Wire `control_panel::show` to
  call the new shell with the *existing* content mounted as placeholder sections so the
  app still runs. Accept: app boots and edits as before; `cargo doc` renders the traits;
  doc comment in `src/ui/mod.rs` explains how to add a section (≤ 2 files).

- [x] **007-T0.6 (S)** Audio capture must not block startup. `crate::modulators::audio::start_default()`
  is called synchronously in `init_running_app` (`app.rs:~1960`); with `audio` default-on
  the macOS microphone TCC prompt appears before any window exists and the app stalls.
  Start capture on a background thread, install the provider when ready, degrade to
  silent bands with one `warn` + one toast if permission is denied or no input device
  exists; add `NSMicrophoneUsageDescription` to the bundle plist (`cargo bundle` metadata
  in `Cargo.toml`). Accept: window appears before the prompt; denying the prompt leaves
  the app fully usable.

## Wave 1 — Build workspace (T1.1–T1.3 sequential; T1.4–T1.10 may run in parallel after T1.3)

- [x] **007-T1.1 (S)** Top bar per spec §3.2: fixed groups `file · undo/redo ┃ mode pills
  V/W/M/R ┃ BPM · Tap · Quantize · Cue n/N ┃ output chips ┃ Perform ▶`; no panel toggles;
  never wraps (transport group collapses to a menu below 1100 pt). Mode pills write
  `EditMode`. Accept: driven capture at 1280 and 1800 pt shows one row.
- [x] **007-T1.2 (S)** Browser replaces `layer_strip.rs`: `ui/browser/layers.rs` — kind glyph,
  `display_name()`, double-click inline rename (→ `Mutation::SetLayerName`, new), drag
  reorder (→ existing reorder mutation), hover-revealed eye/S/M, selected row accent bar,
  `+ Add layer ▾`. Accept: rename/undo round-trip test; strip file deleted.
- [x] **007-T1.3 (O)** Docked inspector: `ui/inspector/*` as a permanent right `SidePanel`
  (340–440, collapsible rail). Sections `source.rs`, `look.rs` (wraps `look_chain`),
  `geometry.rs`, `mask.rs`, `bindings.rs` (initial: read-only list of bound params +
  learn button), `output.rs` (moves `output_panel.rs` content incl. edge blend),
  `show.rs` (Master, Outputs, Art-Net dest, Project, Diagnostics). Delete floating
  Controls window, `inspector.rs` Selection-details window, the bottom `Selected:` band,
  the `Output` SidePanel, the legacy `Effect chain` section and `Advanced/Placement/Mapping`.
  Accept: every control reachable before is reachable in ≤ 2 clicks; no `egui::Window`
  remains except toasts and modals.
- [x] **007-T1.4 (S)** Stage: letterbox re-fit on any panel resize, `⌘0` fit, `⌘=`/`⌘-`
  zoom; output-frame label (name · W×H · Hz); mode-tinted frame; persistent banner using
  `mode_banner_copy`; selected geometry in accent, others ghosted 25 %; masks only
  drawn for selected layer unless in Mask mode. Accept: driven captures in each mode.
- [x] **007-T1.5 (S)** Perform bar: Blackout `DESTRUCTIVE`, 1.5× height, leftmost; Freeze,
  Test; ◀ GO ▶ (Space) wired to next-cue fire; meters (fps, DMX ●, audio bands mini);
  `Outlines` → native View menu item. Accept: capture; `Space` fires next cue.
- [x] **007-T1.6 (S)** Cue model UX: `UiState.next_cue`, idle/next/live states in browser
  Cues section and cue strip tiles (numbered); `1–9` fire cue n from either window; cue
  detail becomes inspector `cue.rs`. Accept: state test for next-pointer advance.
- [x] **007-T1.7 (S)** Add flows: `+ Add layer ▾` (Image… / Video… / SVG… / FX preset…);
  FX opens a modal picker (reuse `preset_browser` grid) — create only after choice;
  every new layer/fixture becomes the selection and the inspector scrolls to top.
  Accept: driven capture after Add FX shows selection on the new layer.
- [x] **007-T1.8 (S)** Look-chain add picker: 2-column grid, one-line description per
  entry, group headers, search box, max-height with scroll, capability hint inline.
  Accept: picker fits a 700 pt window.
- [x] **007-T1.9 (S)** Adopt `primitives::slider_row` / `drag_row` across all inspector
  sections (label left, value+unit right, double-click reset, scrub). Accept: no raw
  `egui::Slider::new(..).text(..)` left in `src/ui`.
- [x] **007-T1.10 (S)** Keyboard unification: one `keymap.rs` table consumed by both windows
  (`V W M R Esc Space B F T L ⌘0 ⌘= ⌘- arrows 1–9 Delete`); `keyboard-accelerators.md`
  regenerated from the table via a test that asserts the doc lists every binding.
  `dispatch_egui` consumes matched keys before any widget renders (fixes the Space/Enter
  focused-button fake-click bug T2.5 and T3.2 both hit); mode pills / top-bar / perform-bar
  buttons `surrender_focus()` on click as the belt half. Output window's `Space` and
  arrows/`Delete`/`⌫`/`Enter` deliberately keep their pre-existing `KeyboardSource` /
  cue-nav meaning (see `ui::keymap`'s module doc) rather than adopting `next_cue`/nudge/
  delete/confirm-draw blind, with no stage handles visible on the projector feed.

## Wave 2 — Rig (T2.1→T2.3 sequential; T2.4 after; T2.5/T2.6/T2.7 parallel)

- [x] **007-T2.1 (S)** Rig mutations: `AddRigFixture`, `RemoveRigFixture`,
  `SetRigFixture{params}`, `SetFixturePlacement`, `SetFixturePatch`, `SetFixtureContent`,
  `AddUniverse`, `SetUniverse`, `RemoveUniverse` with Reverse storage per
  `src/project/CLAUDE.md`; proptest round-trips. Accept: proptest green.
- [x] **007-T2.2 (S)** Strip effect engine `src/rig/effects/`: `StripEffect` trait,
  `ParamDesc`, `REGISTRY`, palettes (8 curated + custom), effects Solid, Gradient,
  Rainbow, Chase, Breathe, EnergyGradient (audio optional, LFO idle), Sparkle; pure
  functions, deterministic per seed; unit tests per effect (length, range, determinism).
- [x] **007-T2.3 (S)** Pixel mapper + packer `src/rig/mapper.rs`: strip/panel pixel positions
  (serpentine/progressive, origin corner, reverse), `build_rig_frames(rig, colors) ->
  Vec<UniverseFrame>` (colour order, 170-px universe rollover, conflicts report).
  Tests: 16×16 serpentine ordering, rollover at 512 ch, GRB swap.
- [x] **007-T2.4 (O)** Rig runtime in `app.rs`: per-frame `RigFrame` compute (effects →
  colours → frames), cached for the stage; send to `LightingThread` for universes with a
  dest; blackout/go-live via `LightSubscriber`; DMX activity counter for meters. Accept:
  frame cost < 1 ms for 1000 px in release; `tests/artnet_blackout.rs` extended.
- [x] **007-T2.5 (S)** Rig stage overlay `ui/stage/rig.rs`: draw fixtures at placement with
  live colours (pixels as rounded rects, panels as grids); select on click; drag move,
  corner scale, ⌥ rotate, arrow nudge, edge snap; new fixtures spawn selected at centre
  with Rainbow. Accept: driven capture with strip + panel visibly animating.
- [x] **007-T2.6 (S)** Rig inspector + browser: sections `fixture.rs`, `content.rs`
  (effect picker + params + palette + 1-row preview), `universe.rs` (patch table with
  conflict highlight, Identify, Blackout universe); browser `rig.rs` section (universes →
  fixtures, `+ Add strip / panel / universe`). Accept: table shows a red row for an
  overlapping patch; Identify flashes white for 1 s.
- [x] **007-T2.7 (S)** Show-state Art-Net settings (per-universe dest, rate) + DMX meter in
  Perform bar; `docs/show-day-checklist.md` LED section. Accept: dest change persists.

## Wave 3 — Mapping depth (parallel)

- [x] **007-T3.1 (O)** Bezier editor: Geometry section toggle corner-pin ↔ bezier
  (`BezierMesh` from corner quad; back-conversion with confirm); Warp-mode overlay draws
  anchors + tangent handles; drag → existing `MoveBezierAnchor` / `SetBezierHandle`.
  Accept: undo round-trip proptests still green; driven capture.
  Landed in three commits. **T3.1a — mesh coherence.** T3.4 found corner-pin warping was
  a visual no-op: the drag wrote `warp.grid` while `WarpRenderer::sync_from_layer` renders
  `bezier_mesh` (always `Some` post-v10). `bezier_mesh` is now the single render-authoritative
  mesh and `warp.grid` its derived mirror; `LayerConfig::set_mesh_corner` writes both, the
  whole-mesh mutations carry both sides of their Reverse, `Project::mesh_is_coherent` backs a
  `debug_assert!` in every mesh `apply` and a proptest invariant, and
  `migrate_v14_fixup_mesh_coherence` repairs drifted 1.1 saves at load (no schema bump — see
  `src/project/CLAUDE.md`). **T3.1b — the editor.** Warp kind is *derived*
  (`BezierMesh::is_straight`), not stored; → Bezier arms a session flag, → Corner-pin confirms
  and pushes a `straighten()`ed `TransformLayerMesh`. **T3.1c — mask graph drives the render**
  (coordinator scope-add): `sync_from_layer` bakes `bake_mask_graph_sdf` for layers with an
  active `mask_graph`, closing the `P7.4.2-gpu` gap T3.2 reported. Luma / Chroma key nodes
  remain documented no-ops — they need the rendered pixels, not geometry.
- [x] **007-T3.2 (S)** Mask graph editor: Mask section lists nodes; `+ Subtract polygon`
  / `+ Union polygon` start a stage draw interaction (click adds vertex, double-click
  closes → `SetLayerMaskGraph`); invert / delete node; vertex nudge. Accept: a subtract
  polygon visibly cuts a hole in the demo layer.
- [x] **007-T3.3 (S)** Warp ergonomics: zoom-aware hit radius, `Reset all corners` with
  confirm, arrow nudge for corners, per-output test pattern from Perform bar `T` cycles
  outputs. Accept: unit test for hit radius scaling.

- [x] **007-T3.4 (S)** `LayerConfig.transform` is render-inert (found in T4.2: nothing in the
  render path reads translate/scale/rotate; placement is `warp`/`bezier_mesh`). Remove the
  Transform rows from the Geometry section and any other UI that edits `transform`; make
  Layer-mode drag / ⇧-scale / ⌥-rotate and arrow-nudge operate on the mesh (they may already —
  verify) and show position/size/rotation **derived from the mesh** as read-outs with drag
  rows that move the whole mesh. Keep the schema field for compatibility with a doc note.
  Also fix `test-grid.rmap.json`'s transform-only corner layer. Accept: no UI writes
  `transform`; a unit test asserts mesh-derived read-outs round-trip a translation.

## Wave 4 — Perform, launcher, polish, docs

- [x] **007-T4.1 (S)** Perform space `ui/perform.rs`: layout swap on GoLive / `L` / toolbar;
  cue rows (number, name, timing, NEXT/LIVE), large GO, Blackout/Freeze, meters, live
  output thumbnail; `Build ◼` returns. Accept: driven capture; Space fires; Esc does nothing.
- [x] **007-T4.2 (S)** Launcher + demos: Recent / New show / Demos; copy rig-first; fix
  relative asset resolution in the raster worker (project-dir relative); replace the
  64×96 placeholder with procedurally generated 1280×800 demo media
  (`examples/gen_demo_photo.rs`); add a `led-wall` demo with 2 strips + 1 panel. Accept:
  all demos render non-black on launch.
- [x] **007-T4.3 (S)** Visual polish pass: glyph set, spacing, hover/pressed states, empty
  states with next action, chips, section cards; glossary becomes `?` hover on section
  headers; remove toolbar Glossary/`?`; audit accent usage against §8 meaning rules.
  Accept: driven tour screenshots saved to `specs/screenshots/2026-09-*-v4-*.jpg`.
- [x] **007-T4.4 (S)** Docs: README (workspace, Rig, keyboard), CHANGELOG `1.2.0`,
  `keyboard-accelerators.md`, CLAUDE.md (ui/ module guide), `src/ui/CLAUDE.md`
  (how to add a section/overlay/effect).
- [x] **007-T4.5 (O)** Final review: `make ci`, `make test-gpu` (report), full driven tour
  against spec §11 acceptance, fix findings, tick tracker.
  Report: `specs/007-ui-overhaul-review.md` (matrix, fixes, open defects,
  show-day risks, next tasks). Landed as T4.5a–i: Go-live simple fullscreen
  (the "control window collapses" report was a macOS Space, not a resize);
  Source's missing-on-disk false positive; `Space` = GO on both windows with
  tap tempo on `⇧Space` and one cue pointer; the GPU goldens (harness bug +
  three never-committed baselines — no image changed); tracker/CLAUDE.md/
  CHANGELOG hygiene; the launcher out of `app.rs` (8401 → 7677 lines); §11.1's
  cold-start selection and browser name truncation; §11.2's dead GO on an
  unarmed cue list; tour tooling.
