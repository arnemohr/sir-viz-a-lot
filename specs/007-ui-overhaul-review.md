# 007 — UI overhaul: final review (T4.5)

Reviewed 2026-09-19 against `007-ui-overhaul.md` §11, on one built-in Retina
display (1800×1169 pt). Driven with `tools/uidrive-focused.sh`; captures in
`specs/screenshots/2026-09-19-v4-accept-0{1..8}-*.jpg`. All 32 tracker lines
are `[x]`.

## §11 acceptance matrix

| # | Item | Verdict | Evidence |
|---|---|---|---|
| 11.1 | Cold start with a demo: four layers visible | **pass** | `accept-02`, film-strip demo |
| 11.1 | Selected layer's controls on screen, no click | **pass after fix** | was Show state; `app::initial_selection` (T4.5g), `accept-02` |
| 11.1 | Top bar does not wrap at 1280 pt | **pass** | `accept-02`, control window resized to 1280×900 |
| 11.2 | Add an image | **pass** | native `Add image` panel driven end to end, `accept-03` |
| 11.2 | Warp it — render deforms | **pass** | `accept-04`: trapezoid on stage *and* projector, `TL 368,169 px · 14.4, 11.7 %` |
| 11.2 | Mask it (`M`, drag a vertex) | **pass** | `accept-05`: Circle template → 24 vertices, vertex 12 dragged to `0.1727, 0.5000` |
| 11.2 | Add a strip and a 16×16 panel from the browser | **pass** | `accept-06`, `+ Add ▾ → Strip (60 px) / Panel (16×16)` |
| 11.2 | Place them around the image | **pass** | `accept-06`, stage drag + placement scrub |
| 11.2 | Rainbow and Breathe | **pass** | `accept-06`: strip Rainbow, panel Breathe with Beats/Shape/Hue-drift |
| 11.2 | Save a cue | **pass** | two cues with live thumbnails, `Cue —/2` |
| 11.2 | Enter Perform (real Go-live) | **pass after fix** | `accept-07`; T4.5a — was a macOS Space, control window gone |
| 11.2 | Fire with Space | **pass after fix** | Cue 1 LIVE, pointer → Cue 2, `Cue 2/2 › Cue 2`; T4.5h — GO was dead unarmed |
| 11.2 | Blackout with B; stage and rig go black | **partial** | `accept-08`: projector + rig black, banner up — **the Perform output-feed thumbnail stays lit** (open #4) |
| 11.2 | Release, back to Build | **pass** | `accept-09` state; `B` then `L`, projector windowed again |
| 11.2 | …without opening a menu or reading docs | **partial** | true for every step above except "add an image", which is a `+ Add layer ▾` menu — by design (spec §3.2) |
| 11.3 | `Esc` never exits | **pass** | 7 presses across Warp / Mask / Rig / selected / unselected; pid alive |
| 11.3 | `make ci` green | **pass** | fmt-check, clippy `--all-features -D warnings`, 1928 tests, 1 doctest; 3 consecutive runs |
| 11.3 | Schema v13 projects load unchanged | **pass** | v13 fixture (v14 demo with `schema_version: 13`, no `name`/`rig`): same layer count, zero warnings |
| 11.4 | New inspector section touches ≤ 2 files | **pass** | `ui/inspector/<name>.rs` + one `use` and one `Box::new` in `registry.rs` |
| 11.4 | New strip effect touches ≤ 2 files | **pass after fix** | `rig/effects/<name>.rs` + `mod.rs`; `REGISTRY` is a slice now, not `[…; 7]` |

Extra gates: `make test-gpu` 1947 passed; `cargo build --no-default-features`
compiles; `cargo build --profile release-show` → **13 MB** stripped binary.

## Fixed in this task

| | |
|---|---|
| `c8c2948` T4.5a | Go-live used AppKit **native** fullscreen, so the projector moved to a Space of its own and the control window — with the Perform layout it had just switched to — stayed behind on the old one. macOS fullscreen now goes through `set_simple_fullscreen` in both directions and at window creation; `EnterGoLive` raises the control window. `fullscreen_plan` is the pure decision table. The T4.3 report's "control window collapses to 1800×39" measured AppKit's fullscreen menu-bar overlay, not the control window, which never resized. |
| `386b3aa` T4.5b | Source reported every project-relative asset "Missing on disk" — it `exists()`d the *stored* path (CWD-relative) while the loaders resolve against the project dir. `Reveal…` had the same bug. Also: `resize_m5_gpu` re-sent Image/Video layers to the *SVG* rasteriser on every resize (Go-live is a resize), one `I/O error` warning each. |
| `a815026` T4.5c | `Space` = GO on both windows; tap tempo → `⇧Space`. `transport.armed_cue` retired as the UI pointer and kept only as a mirror of `UiState.next_cue` for `TransportState::tick`'s own scheduling, via the single writer `set_next_cue`. Doc regenerated; README and "What's not unified" updated. |
| `b25113b` T4.5d | `make test-gpu` had been red since 004-P0.5.2: `warp_pass_golden` built `warp.wgsl` without `SDF_HELPER_WGSL` and panicked compiling its shader, and the three `zone_*` baselines were never committed. **No golden image changed** — with the harness fixed, `warp.png` passes as committed, and `UPDATE_GOLDEN=1` returned every pre-existing baseline byte-identical. T3.1a/T3.1c could not have moved it: that test bypasses `WarpRenderer`, emitting its own triangles with `use_mask=0`. The three new baselines were inspected before acceptance (rim / rings / drift smudges, all warm against the circular SDF). |
| `bad5b4c` T4.5e | T3.2 and T4.1 ticks restored (all 32 verified against `git log`); `src/render/CLAUDE.md` gained `Treatment`, `Feedback`, `LightTrail`; CHANGELOG gained T4.3's behaviour changes and this task's fixes. |
| `b9341dc` T4.5f | Launcher flow (771 lines, two callers) moved verbatim to `src/app/launcher.rs`. `app.rs` 8401 → 7677. |
| `92ead1f` T4.5g | §11.1: nothing was selected on load; the browser truncated every layer to `Frame …` (40 pt thumb + 58 pt of *hover-revealed* icons left ~50 pt for the name); the demos never used `LayerConfig.name`; the stage labelled layers by `id`. |
| `6431abc` T4.5h | §11.2: `Space`/GO did nothing on a freshly built show — nothing arms `next_cue`. `ui::cues::go_target` falls back to the cue after the live one, else the top of the list, no wrap. |
| `c8e9107` T4.5i | `uidrive type`; `REGISTRY` slice; `hot_reload_event_coalescing` `#[ignore]`d (below). |

## Open defects, ranked

1. **Layers created at runtime get `bezier_mesh: None`** — `schema.rs:1847`
   (`layer_from_image_path` and siblings). The Geometry section then says
   *"This layer has no bezier mesh; corner-pin only (pre-v10 project)"* about a
   layer made five seconds ago, and the Corner-pin ↔ Bezier toggle is dead for
   it. `src/project/CLAUDE.md` states `bezier_mesh` is "always `Some`
   post-v10" and T3.1 made it render-authoritative; new layers quietly opt out
   of both. Fix: build the mesh from the default placement at construction.
2. **Every new fixture patches to U0 ch 1** — the second one you add shows
   *"Channel conflict with Fixture 1 on U0 ch 1"* before you have touched
   anything (`accept-06`). The add flow (`ui/browser/rig.rs`) should start at
   the first free channel after the last patched fixture.
3. **`Panel` default placement is 2 % high** (`ui/browser/rig.rs` add flow) —
   a 16×16 panel spawns as a one-pixel-high line, not a grid, contradicting
   T2.5's "panels as grids". Geometry is correct once Height is set; only the
   default is wrong.
4. **The Perform output-feed thumbnail ignores Blackout** (`ui/perform.rs`,
   `scene_texture_id` → `warp_rt_view`, which is pre-blackout). During a
   blackout the operator's live feed still shows the lit frame; the only
   honest signal is the red banner. Show-day relevant.
5. **Perform cue rows don't show NEXT unless a cue was explicitly armed** —
   `perform.rs:235` passes `ui_state.next_cue` raw where the perform bar now
   resolves through `ui::cues::go_target`. Cosmetic, but the two surfaces
   disagree in the same window (`accept-07`).
6. **Rig browser rows lose the fixture name** — the `60 px · U0 ch 1` detail
   column squeezes the name to `…` at the 200 pt minimum, the same shape as
   the layer-row bug T4.5g fixed; `ui/browser/rig.rs` was not given the same
   treatment.
7. **`hot_reload_event_coalescing` is no longer a CI gate** — `#[ignore]`d in
   T4.5i with the reasoning in its doc comment. It asserts a wall-clock
   property of `notify`'s debounce through a real filesystem and failed about
   one `make ci` run in four after four rounds of hardening.
8. **Fixtures have no default name** — `Name` is blank on creation; the
   browser falls back to `Fixture 2` but the inspector shows an empty field.

## Documented fallbacks that remain

- **Per-output test pattern** — one global `CycleTestPattern`;
  `OutputState.test_pattern` is a single value (T4.3a replaced the fake
  per-output menu with one honest entry).
- **`MaskNode::LumaKey` / `ChromaKey`** — evaluate as "no mask"
  (`render/sdf.rs`); the `+` buttons are hidden and existing nodes carry a
  `not rendered yet` chip.
- **`dmx_packet_rate`** — one number for the whole rig (lighting thread +
  every `RigArtNet` destination summed), not per universe.
- **`FixtureKind::Group`** — `mapper::pixel_positions` returns an empty `Vec`;
  legacy Phase-5 fixture groups address channels directly through
  `build_universe_frame`, so they never appear on the stage simulator.
- **Live thumbnails** — browser layer rows paint a neutral kind-glyph block,
  not a per-layer render (needs GPU work `SectionCx` deliberately can't reach).

## Show-day risks

- Open #4: a blackout you can see on the projector but not in your own
  Perform feed is the kind of thing that gets double-pressed under pressure.
- Open #2 + #3: a rig built live is mis-patched and mis-shaped by default, so
  the first Art-Net output of a new show is wrong until someone checks.
- T4.5a changed how the projector goes fullscreen. It is better on paper (no
  Space, no 1 s transition animation in front of an audience) and was verified
  on one display; **it has not been run on a real two-projector rig.** Do that
  before the next show.

## Recommended next tasks

1. **`008-T?.1` — new layers get a real mesh.** Build `bezier_mesh` in the
   layer constructors, delete the "pre-v10 project" copy path, and extend
   `mesh_is_coherent`'s proptest to cover freshly constructed layers. Closes
   open #1 and restores the invariant `src/project/CLAUDE.md` claims.
2. **`008-T?.2` — rig defaults that are right on creation.** Next free
   channel, a square-ish default placement per kind, and a default name.
   Closes open #2, #3, #8; one file (`ui/browser/rig.rs`) plus a pure
   `next_free_channel` helper with tests.
3. **`008-T?.3` — the GPU lighting tap (P5.4.x).** ~~It is the last~~
   **Landed (spec 008, 2026-09-20).** `CanvasTapPass`
   (`src/render/canvas_tap.rs`) plus `src/rig/tap.rs` ship the projection
   → LED tap: `FixtureContent::CanvasSample` fixtures sample the composited
   canvas with master tone applied, live. This also unblocks the
   Luma/Chroma key nodes and a blackout-correct Perform thumbnail — both
   still open, now only needing the wiring, not the GPU tap itself.
