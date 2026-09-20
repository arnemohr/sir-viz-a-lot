# 008 — CanvasSample: final review (T1.10)

Reviewed 2026-09-20 against `008-canvas-sample.md` §Verification, on one
built-in Retina display (1800×1169 pt, Apple M4 Max). Driven with
`tools/uidrive-focused.sh` against `assets/demos/led-wall.rmap.json`
(`--windowed --monitor 0 --autostart`); captures in
`specs/screenshots/2026-09-20-v5-canvas-0{1..8}-*.jpg`. T1.1–T1.9, T1.11 `[x]`.

## §Verification acceptance matrix

| Item | Verdict | Evidence |
|---|---|---|
| `make ci` + `cargo check --no-default-features --all-targets` | **pass** | fmt-check, clippy `--all-features -D warnings`, 2063 tests, 1 doctest, three runs; no-default-features clean bar the pre-existing `Clock::set_bpm` dead code |
| `make test-gpu` green; 188 / 222 / 128 asserts; ring proves no reuse while pending | **pass** | 2087 passed / 6 skipped: `canvas_tap_golden`, `..._tone_applied`, `..._ring_two_frames` (seq 2, `in_flight` 0), `..._non_srgb_source`, plus 6 pure ring tests. Goldens byte-stable across T1.11's shader rewrite |
| `perf_canvas_tap_overhead` p50 < 150 µs | **pass** | strict gate green; table below. T1.10a tightened the loose ceiling 5000 → 500 µs |
| `rig_tick_1000px_under_1ms` with a CanvasSample phase | **pass** | release: effects **145.4 µs**, CanvasSample `spread: 3` + `smoothing: 0.3` **171.4 µs**, budget 1 ms |
| v14 project + cue loads, recalls, re-saves as v15; demos audit clean | **pass after fix** | see `c33f3b3`; pinned by `tests/demo_media.rs::v14_canvas_sample_project_with_a_cue_loads_recalls_and_resaves_at_v15`, which applies the no-critical-findings bar to the v14 fixture too |
| Tour: Strip A → `Canvas sample`, stage takes the facade's colours | **pass** | `-01-live`; chip reads `tap live · 192×108`; LEDs (242,173,104) / (67,46,38) / (181,110,74) track the lit panels vs the window gaps |
| `Edge = Black` outside the frame goes dark | **pass** | `-02-edge-black`: out-of-frame LEDs **(0,0,0)**, in-frame unchanged (240,161,87) |
| `Edge = Extend` shows the edge colour | **pass** | `-03-edge-extend`: out-of-frame LEDs a constant **(67,46,38)** — the clamped right-edge colour |
| `inset 0.1` visibly shifts the sampled band | **pass** | `-04-inset` at 0.11 frame: (68,46,37)→(8,12,18), (231,170,101)→(239,154,75) |
| `gamma` / `gain` / `saturation` respond | **pass** | `-05-tone`. γ2.25: 68→**141** (predicted 141.8); gain 2×: →(255,255,219) clipped; sat 0: →(168,168,168) exactly grey |
| `smoothing 0.5` de-flickers a canvas change | **pass** | backdrop opacity 1.0 → 0.23: strip ramps 55→49→41→36→25 over ~1 s and settles, no step. Blackout release ramps 13→27→36→57. τ = 2s·s² = 0.25 s. (A saved-cue crossfade was not driven; same code path.) |
| `B` blacks out LEDs in the same frame | **pass** | `-06-blackout`: projector window fully black, every rig pixel (0,0,0), preview strip black, in one capture |
| `127.0.0.1` dest → the Art-Net bytes follow | **pass** | `-07-artnet`: `Art-Net Universe 1` chip green, `DMX 1/1 ●`, browser activity dot. Pinned by `tests/rig_blackout.rs::wire::rig_artnet_sends_canvas_sampled_colour` (T1.10e) |
| 16×16 panel on Canvas sample, orientation correct | **pass** | `-08-panel`: row 0 (239,152,73) bright, row 15 (72,47,34) dark, matching the canvas above/below — top row samples the upper part |
| Resize while live: no panic, `seq` advances, colours continue | **pass** | two output-window resizes (1280×748 → 900×520 → 1150×660): `seq` advanced ~120/s throughout, `in_flight=0 skipped=0` |

Session total: 19 min live, **136 541 taps, 0 skipped, 0 `in_flight` leaks, 0
WARN/ERROR lines**. `release-show` binary: **14 012 352 B (13.4 MiB)** stripped.

## Perf — canvas tap, GPU timestamps, p50 over 600 frames (M4 Max)

| canvas | T1.3/T1.4 single N×N pass | T1.11 reduce chain | chain |
|---|---|---|---|
| 192×108 | 32 µs | **35 µs** | one final pass |
| 640×360 | 173 µs | **43 µs** | → 192×108 |
| 1280×720 | 1010 µs | **74 µs** | → 640×360 → 192×108 |
| 1920×1080 | 1276 µs | **107 µs** | → 960×540 → 480×270 → 192×108 |

p99 at 1080p is ~270 µs (the chain's first step shares the queue with the rest
of the frame); the gate is p50. Rig tick, 1000 px, release: effects 145.4 µs →
CanvasSample at the worst `spread: 3` 171.4 µs — the sampler costs ~26 µs.

## Fixed in this task

| | |
|---|---|
| `c80b40d` T1.10a | `CANVAS_TAP_P50_SANITY_CEILING_US` 5000 → 500. T1.8 sized it for the 1010 µs single pass; after T1.11's 74 µs it left 68× of slack — wide enough to wave a return to the single-pass shape straight through. |
| `f45a97e` T1.10b | CHANGELOG `[1.2.0]` was written at T1.9, before T1.11: it called the tap a "box-filtered downsample" and never mentioned the perf gate. Added both bullets; re-worded the two pre-T1.11 descriptions. |
| `c33f3b3` T1.10c | **`restore_scene` let a cue snapshot rewind `schema_version`.** Building the §Verification fixture as a real project (led-wall wound back to v14, Strip A demoted to the bare string, plus a cue holding that same blob) exposed it: `restore_scene` replaces the project from the snapshot and then puts back the fields that are not scene state — `cues` and `crossfade_duration_s` were on that list, `schema_version` was not. Load a v14 file → recall any cue → save, and the file is stamped v14 while holding v15-shaped content. Fixed on both arms; unit + end-to-end tests; `src/project/CLAUDE.md` updated. |
| `f14abec` T1.10d | The supersession addendum in `004-phase-5-color-space-decision.md` still cited `taps_for`, a function T1.11 deleted, as the thing bounding the cost. |
| `e526547` T1.10e | `wire::rig_artnet_sends_canvas_sampled_colour`: a CanvasSample strip over a solid (200,40,90) tap, all 24 px × 3 ch on the loopback wire. Nothing previously proved a canvas-sampled fixture's bytes leave the process. |

## Open defects, ranked

1. **Cue snapshots are never migrated — only hand-patched, per step, by
   memory.** `migrate_v14_to_v15_canvas_sample_params` (`src/project/migrate.rs:957`)
   walks `cues[*].snapshot.rig.fixtures[*].content` because someone
   remembered to; it does not bump the snapshot's own `schema_version`, and
   `restore_scene` (`src/project/mod.rs:330`) never calls `migrate()`. Every
   future schema step that changes a shape reachable from a snapshot must add
   its own walk, with no compile- or test-time reminder that it exists. 008
   got this right; the next one is a coin flip. Fix: run snapshots through
   `migrate` at load and delete the per-step walks.
2. **A `Group` fixture is offered the whole Canvas sample row set.**
   `ContentSection::show` (`src/ui/inspector/content.rs:57`) branches on
   content, never on `FixtureKind`, while `pixel_positions` returns an empty
   `Vec` for `Group` (`src/rig/mapper.rs:233`) and `inward_direction` returns
   `[0,0]` (`:267`) — ten live sliders and a `tap live` chip over a fixture
   with no pixels. The Fixture section already says Groups "are not edited
   here" (`src/ui/inspector/fixture.rs:166`).
3. **`canvas_param_hover` is a hardcoded match** (`src/ui/inspector/content.rs:265`,
   `_ => ""`), so a new param renders with silently-empty hover copy. Moving
   it onto `ParamDesc` makes the one-file promise below literally true.
4. **1080p p99 ≈ 270 µs, 1.8× the p50 budget.** The gate is p50 only; on a
   1080p+ projector under load the worst frame is a measurable slice of
   16.6 ms, documented nowhere but the perf test's comment.
5. **Double-click on a `slider_row` neither reset to default nor opened the
   value for typing** — every attempt in the tour nudged the value instead
   (`src/ui/primitives.rs:209` ORs `track.double_clicked()` into the reset
   condition, which on an `egui::Slider` is also drag-to-position), while
   `drag_row`'s `DragValue` took double-click-to-type fine. **Unconfirmed**:
   possibly a synthetic-CGEvent artefact — one minute with a real mouse
   settles it before it is filed.

## Fallbacks and follow-ups

Fallbacks that remain: `MaskNode::LumaKey`/`ChromaKey` still evaluate as "no
mask" (`render/sdf.rs`) — the tap now *is* the CPU-readable frame they need,
only the wiring is missing; `CanvasSample` on `FixtureKind::Group` renders
nothing (open #2); the Perform thumbnail still ignores Blackout (007 open #4)
though a correct source now exists; 1080p p99 (open #4). The control-window
stage not blacking out under `B` is by design — projector, rig and preview do.

Spec follow-ups, not this round: on-stage sampling rectangle with handles;
multi-point curve editor; `+ Add layer ▾ → LED driver layer…`; cue thumbnail
+ Perform feed from the tap; summed-area table; Luma/Chroma from the tap.

## §11.4 recipe re-check

**New strip effect ≤ 2 files** — holds: `src/rig/effects/<name>.rs` plus one
`mod` line and one `REGISTRY` entry in `effects/mod.rs` (a slice, so no count
to get wrong). **A new `CanvasSample` param** — one file (`src/rig/tap.rs`: a
`ParamDesc`, a `CANVAS_SAMPLE_PARAMS` entry, a field in
`SampleParams::from_params`, its use in `sample_fixture`) and **zero UI
changes**, since `canvas_rows` loops the slice — except the hover string in
`content.rs` (open #3), so the row ships with blank hover copy.

## Recommended next tasks

1. **Migrate cue snapshots, don't patch them.** Closes open #1 — the one
   defect here that bites a *future* schema step rather than this one. Run
   every `cues[*].snapshot` through `migrate` on load, delete the per-step
   walks, proptest a v13 snapshot inside a v15 project.
2. **Blackout-correct Perform feed + cue thumbnails from the tap.** 007 open
   #4 waited on a CPU-readable frame; it exists now, 192×108, master tone
   applied, free every frame. A blackout invisible in your own feed gets
   double-pressed.
3. **Luma / Chroma key from the tap.** Both are hidden no-ops
   (`render/sdf.rs`); the tap unblocks them with no new GPU plumbing, and
   they are the last dead controls in the Mask section.
