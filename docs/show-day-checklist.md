# Show-day operator checklist

Use this top-to-bottom before doors; aim for under five minutes once you know your machine.

## macOS — fewer surprises during the set

1. **Do Not Disturb / Focus** — Turn on so notifications do not flash over the output or steal focus.
2. **Hot Corners & gestures** — Disable Hot Corners; reduce or disable Mission Control / App Expose gestures so accidental trackpad swipes do not rearrange spaces mid-show.
3. **Energy / sleep** — On the machine driving the projector, disable or lengthen **display sleep** for the session. `rmap` requests a display-sleep assertion on macOS; still verify below.
4. **Lock screen** — Decide policy for long dinners/ceremonies (disable auto-lock vs. accepting a brief blackout if the operator steps away).

## Hardware path

5. **Projector** — Correct input selected; firmware/menu familiarity (blanking, eco modes).
6. **Video chain** — Prefer a known-good USB-C / HDMI adapter and cable length; plug order: laptop awake → then projector input if fussy.

## Verify display-sleep prevention (macOS)

7. With `rmap` running and the output window up, in Terminal:

   ```bash
   pmset -g assertions
   ```

   Look for an assertion that indicates **display sleep is prevented** (wording varies by OS version). If nothing holds the display, treat sleep policy as **not** guaranteed by software alone—fall back to System Settings.

## Application

8. **Monitor matching** — rmap matches the saved projector display by UUID
   automatically; on the same physical projector, no `--monitor` flag is
   needed. Use `rmap --list-monitors` to inspect available displays, and
   `rmap --monitor N` to override — useful for first-time setup or when
   migrating a `.rmap.json` between machines where the UUID doesn't match.
9. **Output thumbnail** — press `L` (or `⌘.` to return) to enter the
   **Perform** space; its right column shows a live thumbnail of the
   projector output plus Art-Net summary. Build mode's top bar has no
   thumbnail of its own — the stage itself is the live preview there.
10. **Autostart** — `rmap path/to/show.rmap.json --autostart` loads the file and uses saved monitor selection unless `--monitor` overrides.
11. **Project file** — Keep a backup `.rmap.json`; save again from the UI **Project file** panel after edits.
12. **Test-grid alignment check** — open the test-grid demo from the launcher to verify warp before your content loads. The grid lines make keystone and corner errors obvious.

## During show

13. **Blackout / freeze / test** — `B` / `F` / `T` from either window,
    always visible as the leftmost group of the **Perform bar** (Blackout
    is red and 1.5× the height of its neighbours — it is meant to be
    un-missable, not merely present). `Space` fires the next cue (◀ GO ▶);
    `L` or `⌘.` swaps between **Build** and **Perform**. Rehearse the whole
    group once on the actual rig, not just in Build.
14. **Hot reload** — SVG saves and JPG/PNG saves on disk refresh layers that watch those paths; avoid editing paths mid-cue without a fallback cue.
14a. **Pattern reloads are frozen during the show** (009) — saves to user pattern files (`~/Library/Application Support/rmap/patterns/`) do **not** reload in GoLive or the Perform workspace; they queue (the Source inspector says "Reload queued") and apply when you go back to Build. Finish pattern edits in Build, check every Pattern layer renders (no red error line under its pattern combo, no "not installed" note), then go live. A broken save never blanks a layer — it keeps its last good version.
15. **Layer mute / solo** — Hover any layer row in the browser's **Layers**
    section for its **M** (mute, drop from output silently mid-cue) and
    **S** (solo one layer at a time, project-scoped) buttons. Both survive
    undo and cue recall, so they're safe for subbing content in or out
    before committing to a cue save.
16. **BPM readout** — If your show uses tempo-driven cues, verify the top
    bar's BPM readout shows the expected tempo. Tap Space a few times; the
    readout should converge within ~3 taps. If your tap source is MIDI Note 60
    (C4) or OSC `/rmap/tap`, confirm the source label updates to "MIDI" or
    "OSC" accordingly. Set the quantize selector to lock cue firing to a bar
    boundary.

## Live editor

17. **Drop targets** — Drag SVG / PNG / JPG files onto the **stage** or the
    browser's **Layers** section to add a layer. Dropping on the projector
    output window does nothing (intentional: the drop target is unambiguous).
18. **Layer manipulation** — Select a layer in the browser's Layers section
    (or click it on the stage in `V` mode); drag it as a whole object to
    move/scale, or press `W` and drag its warp corners directly on the
    stage. Solo (S) or mute (M) from the layer row as needed.
19. **Mask zones** — Press `M` to enter Mask mode and draw the polygon
    directly on the stage: click to place vertices, double-click to close,
    double-click an edge to insert a vertex, right-click a vertex to
    remove (won't drop below 3). Tag its zone role (window / portal / void
    / spill / edge / highlight / light source) from the inspector's
    **Mask** section.

## Two-projector setup (v0.4)

20. **Monitor identification** — In the launcher's output picker, click
    **Identify** next to each output; a full-screen flash confirms which
    physical display is which before you assign it.
21. **Display-sleep assertions** — With both output windows active, run:

    ```bash
    pmset -g assertions
    ```

    Confirm there is one sleep-prevention assertion per display (two total).
    If either is missing, verify the output window for that display is fully
    initialised before go-live.
22. **Edge-blend calibration** — Enable the **edge-blend gradient test
    pattern** from the show-day strip. Physically inspect the overlap on the
    wall: the gradient should fall off smoothly and the summed brightness
    across the seam should look even (approximately 1.0 combined). Adjust
    the overlap width in the OutputPanel until the seam is invisible at show
    distance.
22a. **Per-projector gamma trims (v1.1)** — If the two projectors are not
    perfectly matched (one slightly brighter / cooler than the other), use
    the **Per-projector trims** sliders in each Output sub-card (Gamma /
    Brightness / Contrast) to pull them into alignment. The cascade is
    `output override > project override > project master`, so per-output
    trims override the project-level tuning for that one projector only.
    Set during setup; verify with a flat-grey test image before doors.

## MIDI controller (v0.4)

23. **Controller visibility** — Open the binding picker (right-click any
    parameter row) and confirm your MIDI controller appears in the source
    list. If it doesn't, check that the controller is plugged in and
    recognised by macOS before launching rmap.
24. **MIDI-learn smoke** — Right-click a parameter, choose **Learn next MIDI
    CC**, send a CC from the controller; confirm the binding appears and the
    parameter responds. This should be done before the show — not during it.

## OSC sender (v0.4)

25. **Binding summary** — Open the Advanced panel's OSC section. Confirm
    every expected OSC address appears in the read-only bindings summary.
    Send a test value from your patch; verify the bound parameter moves.
    Check this before going to go-live.
25a. **OSC parameter modulators (v1.1)** — `Modulator::OscBound` now reads
    live values from incoming OSC traffic. Send a known value to a bound
    address and confirm the slider moves before the show. If the slider
    stays at zero, the OSC datagram isn't reaching rmap (firewall? wrong
    port?) — debug with the macOS `nc -u -l <port>` listener.

## Pioneer DJ Link (011)

Skip if the booth has no Pioneer players on a network cable to the Mac.
rmap joins the DJ network as a *virtual player* — it announces itself and
listens; it never sends a command to a player.

25b. **Cabling** — The players and the Mac must be on one switch (or the
    DJM's LAN ports). An Allen & Heath Xone mixer is *not* on the Link:
    the players still need their own switch. rekordbox must **not** run on
    this Mac (it holds ports 50000–50002).
25c. **Enable** — Show ▸ DJ Link ▸ *Follow Pioneer players*. On first run
    macOS may ask to allow incoming network connections — allow it, or status
    packets (tempo master, track, on-air) never arrive. Within ~5 s the rows
    show the network interface (`en…  169.254.x.x`) and `rmap: player 4`
    (or `player 7+` if 4 is taken by a real player — rmap gives 4 up to a
    player that boots as 4).
25d. **Decks** — Every player appears in Browser ▸ Decks. Play a
    rekordbox-analysed track: ▶, BPM, beat pips 1–4 and `M` on the tempo
    master. The title appears after a second or two (dbserver; with four real
    players it comes from the stick over NFS instead). Unanalysed tracks and
    CDs send no beats — the clock then freewheels.
25e. **Clock** — Top bar clock source ▸ *DJ Link*. `♩` follows the master's
    BPM; Show ▸ DJ Link ▸ *Clock lock* shows `CDJ n · x ms rms` (≤ 5 ms is
    healthy). Taps are ignored with a toast while DJ Link drives the clock.
    Pull the master's Ethernet: the clock keeps its tempo and phase and the
    top bar shows `⚠ no signal`; plug back in and it re-locks.
25f. **Latency** — Show ▸ DJ Link ▸ *Latency*: tune the **LED** offset until
    strip beats land on the kick in the room, then the **video** offset for the
    projector. Positive values sample the grid ahead. Saved in `rmap.toml`.
25g. **Cue triggers** — A cue with a DJ Link trigger (Cue inspector ▸ DJ
    Link: track change / track match / on air / master change / phrase) fires
    on the event; its Quantize still applies. *On air* needs a DJM on the
    Link; *Phrase* needs a rekordbox 6+ export with phrase analysis.

## Audio feature (v1.1)

25b. **Audio feature compiled in?** — `audio` is default-on (007-T0.4), so
    a normal `cargo build` includes it. If your show binds any parameter
    to `Modulator::Audio { band, .. }` and the operator binary was built
    with `--no-default-features` (and `audio` not added back), the
    feature is missing. The launcher emits a one-shot warn-toast at
    project load if audio modulators exist but the feature is compiled
    out; if you see that toast, rebuild with `--features audio` before
    doors.

## FX layer presets (v0.4)

26. **Preset render check** — If the show includes an FX layer using the
    `mask_edge_ripple_wash` preset, confirm it renders against the correct
    mask polygon before doors. A misconfigured or empty mask polygon produces
    a blank layer; fix the mask in the inspector and save before go-live.

## Treatment presets + video grammar (v0.5)

27. **Identity-at-defaults sanity** — for any layer carrying a treatment,
    confirm the preset's default-parameter pass is visually transparent
    (drop the slider to its leftmost / default value and verify no change
    against the source). All six v0.5 presets are bit-exact identity at
    default; if you see a shift, the project file may carry hand-edited
    params from an older draft — reset to default before doors.

28. **External assets exist** — for `texture_overlay` and `collage` layers,
    confirm each `overlay_path` / `collage_paths` entry points at a file
    that's actually on disk in the show machine's filesystem. Missing
    assets log a `treatment_overlay_load_failed` / `treatment_collage_load_failed`
    warn and fall back to source for the affected slot — operator gets
    no visible toast, so check the trace before doors.

29. **Video trim sanity** — if any Video layer uses `clip_in` / `clip_out`,
    scrub through the trim range in Advanced and confirm playback honours
    it. The decoder's `timeRange` is set on each reader rebuild
    (next-EOF or pause+play); a stale trim set mid-set won't take effect
    until then.

30. **BPM-lock test** — if any Video layer has BPM-lock on, tap a tempo
    in the top chrome and confirm the layer's playback rate scales with
    it. 120 BPM = identity; halving the BPM should halve the rate. If
    the rate doesn't change, the `pending_video_controls` channel may
    be dropping `SetSpeed` messages — restart the layer.

31. **Loop-mode glyph audit** — the left-rail Video row shows a glyph
    (∞ / → / ⇆) overlaid on the thumbnail. Confirm each video layer's
    glyph matches the operator's intent — `→` (Once) is a common
    surprise on show night because the playhead pauses on the last
    frame after the clip.

## FX preset library + particles (v0.6)

32. **Particle budget** — If using particle presets (`mask_constrained_drift`,
    `mask_edge_emission`, `mask_field_flow`, `mask_collision_reflection`),
    verify each FxLayer's particle count is within budget. No inline warning
    should be visible in the control panel; a warning means the mutation was
    refused and the slider snapped back — reset the value before going live.

33. **Preset library audit** — Confirm all FX presets load without
    `UnknownFxPreset` audit warnings in the diagnostics strip (Advanced →
    Diagnostics). An unknown-preset finding means the project file references
    a `preset_id` not in the registry; re-link or remove the affected layer
    before doors.

34. **Effect-chain order** — Confirm the effect-chain order on each layer
    matches your saved scene (Advanced → Selected layer → Effect chain). Check
    that the undo stack is clear before going live — a non-empty stack means
    unsaved edits are in flight.

## Frame-budget perf gate (P0.9.5)

### How to run

```bash
# Full gpu-tests suite (includes golden-image tests):
make test-gpu

# Just the perf gate:
cargo nextest run --features gpu-tests -E 'test(/perf_frame_budget/)'
```

The test renders 600 frames (10 seconds at 60 Hz) through the production render
graph against headless wgpu targets. No window or projector is required.

### What the printed output means

```
=== P0.9.5 Frame-Budget Gate Results ===
  Frames rendered:  600          — total frames in the run
  Min frame time:   X.XX ms     — fastest single frame
  p50 frame time:   X.XX ms     — median frame time (typical case)
  p99 frame time:   X.XX ms     — 99th-percentile frame time (worst 1%)
  Max frame time:   X.XX ms     — single worst frame (often cold-start)
  Texture drops:    0            — upload-queue overflows (must be 0)
  Panic count:      0            — frame panics caught by catch_unwind (must be 0)
```

### CI assertion vs. show-day target

| Threshold | Value | Purpose |
|-----------|-------|---------|
| **CI gate** | p99 < 100 ms | Regression guard; passes on any CI runner with a GPU adapter |
| **Show-day acceptance** | p99 ≤ 16.6 ms | Full 60 Hz budget; verify on the actual projector machine |

### Recording your show-day baseline

On the first run on your actual show hardware, note the p99 value here:

> **Show-day baseline (your machine):** ___ ms  _(record date + hardware)_

If p99 on show hardware exceeds 16.6 ms, investigate before go-live:
- Check `RUST_LOG=rmap=debug` for any per-frame warnings.
- Verify the GPU is not throttled (power settings, thermal state).
- Try `make build-show` (release-show profile with LTO + strip) for the
  live binary — debug builds are deliberately slower.

### Fixture note (v0.4)

The fixture uses 4 FxLayer (ripple wash) layers + edge-blend across 2 simulated
outputs. It substitutes for the spec's "4 video layers + 1 NDI input" because:
- No fixture mp4 was available at P0.4.2 time (no `ffmpeg` to encode one).
- NDI is deferred to v0.5.

When a fixture mp4 and NDI land, the fixture in `tests/perf_frame_budget.rs` can
be grown to match the original spec. The threshold strategy and harness shape stay
the same.

---

## External dependencies (v0.4)

No Homebrew packages or external system libraries are required beyond the
toolchain managed by `mise install`. Specifically:

- **Video** — the decoder will use AVFoundation (ships with macOS); no
  Homebrew install is needed. Video integration tracking in P0.4.2.
- **NDI** — deferred to v0.5; the NewTek/Vizrt NDI SDK will be required
  when that integration lands.

Run `mise install` once per checkout (`make setup`) to ensure the pinned
Rust toolchain and cargo subcommands (nextest, cargo-bundle) are available.

---

## Phase 2 acceptance smoke test

Run once against the v0.6 release-candidate build; record pass/fail per step
in a commit comment when the script lands. Target: under five minutes against
a debug build with the demo project.

1. **Three-click acceptance**
   - [ ] Open a fresh project (no layers).
   - [ ] Draw a polygon mask on the canvas.
   - [ ] Open Advanced → Selected layer → FX Preset browser. (click 1)
   - [ ] Select the `mask_edge_wave_wash` preset ("Mask-edge ripple wash"). (click 2)
   - [ ] Confirm the preset is running on the canvas — the animated edge wash
         is visible. (click 3)
   - **Pass:** preset running after at most three clicks from fresh project.
   - _Traces to `specs/004-phase-2.md` §Acceptance criteria, criterion 1:_
     _"An operator can drop a polygon mask, pick 'mask-edge ripple wash' from_
     _the preset library, and see it run within three clicks."_

2. **Particle budget enforcement**
   - [ ] Add a particle FxLayer and pick `mask_constrained_drift`.
   - [ ] In Advanced → FX Params, drag the `particle_count` slider past its
         declared `max_particle_count` limit.
   - [ ] Confirm: the mutation is refused, an inline warning appears in the
         control panel, the slider snaps back to the previous value, and the
         project state is unchanged (verify via undo stack depth).
   - **Pass:** mutation refuses and slider snaps back; no project-state change.
   - _Traces to `specs/004-phase-2.md` §Acceptance criteria, criterion 2:_
     _"Particle counts per layer are enforced to keep the show-day frame_
     _budget; over-budget configurations refuse to commit with an inline warning."_

3. **Scene recall preserves FxLayer state**
   - [ ] With a particle FxLayer active (e.g. `mask_constrained_drift`,
         any seed), save the current state as a scene slot (Cue strip → Save).
   - [ ] Modify the layer (change a parameter) so the state visually differs.
   - [ ] Recall the saved scene. Confirm the particles render identically to
         the saved state — same visual output, same seed.
   - **Pass:** recalled scene renders bit-identically to the saved state.
   - _Traces to `specs/004-phase-2.md` §Acceptance criteria, criterion 3:_
     _"FX layer state survives scene recall and undo (proptest harness in_
     _`src/project/` extended to cover FX layer mutations)."_

4. **Effect-chain reorder + undo**
   - [ ] Select an Image layer that has both Blur and Color effects in its
         chain.
   - [ ] In Advanced → Selected layer → Effect chain, drag the Blur effect
         above the Color effect.
   - [ ] Confirm the render order changes (Blur applies before Color).
   - [ ] Press Cmd-Z (undo). Confirm the effect order is restored to the
         pre-drag state.
   - **Pass:** drag changes order; undo restores; no crash.
   - _Traces to `specs/004-phase-2.md` §Effect-chain reordering ("resolves_
     _UX item M7")._

5. **Preset export / import**
   - [ ] Open a project with a tuned particle preset (custom parameter values).
   - [ ] Use Advanced → FX Preset → Export preset. A `.rmap-preset.json` file
         is written to disk.
   - [ ] Open a fresh project. Use Advanced → FX Preset → Import preset and
         select the exported file.
   - [ ] Confirm: the preset appears in the browser with the same `preset_id`
         and parameter values. Verify the exported file contains no media paths
         or warp data (open the JSON and inspect).
   - **Pass:** `preset_id` + params round-trip identically; file contains no
     media or warp fields.
   - _Traces to `specs/004-phase-2.md` §Acceptance criteria, criterion 4:_
     _"The preset library exports a single `.rmap-preset.json` per preset that_
     _can be shared across projects without media or warp data."_

> **Note:** run this script once against the v0.6 release-candidate build and
> record pass/fail per step in a commit comment when the script lands.

---

## Phase 3 acceptance smoke test (v0.7) — manual

Run against the v0.7 release-candidate build (`make build-release`).
Traces to `specs/004-phase-3.md` acceptance criteria.

6. **Zone palette in Mask mode**
   - [ ] Create a new FxLayer and enter Mask mode (edit mode pill → Mask).
   - [ ] Below the mask-feather slider, confirm the Zone Tag combobox is
         visible with "None" selected.
   - [ ] Draw a polygon (≥ 3 vertices). Open the Zone Tag picker; select
         "Window". Confirm the combobox updates to "Window".
   - [ ] Close Mask mode. Confirm the layer row shows a "[window]" badge in
         muted text below the layer ID.
   - [ ] Press Cmd-Z (undo). Confirm the zone role reverts to None and the
         badge disappears.
   - [ ] Press Cmd-Shift-Z (redo). Confirm it comes back.
   - [ ] Hover a role name inside the combobox; confirm the Glossary popover
         appears describing the role.
   - **Pass:** palette visible in Mask mode; selection changes role; undo/redo
     works; badge appears; glossary tooltip shown.

7. **Zone-consuming FX preset — light spill**
   - [ ] Apply "Light spill from window zones" preset to the window-tagged
         layer. Confirm the effect renders a warm glow inside the mask.
   - [ ] Apply the same preset to an untagged layer. Confirm transparent output
         (no visible effect, no crash).
   - [ ] In the preset browser, confirm "Light spill from window zones" shows
         a "— requires zone tag" supplemental label.
   - **Pass:** glow renders for window tag; transparent for None; browser label
     present.

8. **Old project backward compatibility**
   - [ ] Load a v0.6 project file (pre-zone-tags). Confirm it opens without
         errors, all layers render identically, and no zone-related audit
         findings appear (UnknownZoneRole / MissingZoneTag should NOT fire for
         non-zone-consuming presets).
   - **Pass:** project opens and renders identically; no spurious audit toasts.

9. **Glossary coverage**
   - [ ] Open the Glossary window (Help → Glossary, or from the control panel).
   - [ ] Search "window" — confirm a "Zone Role: Window" entry appears.
   - [ ] Search "zone" — confirm "Zone Tag" and "Zone-Aware Shader" entries
         appear.
   - **Pass:** all zone-role glossary terms are reachable and have meaningful
     definitions.

10. **GPU zone-tag dispatch tests** (developer-only)
    - [ ] Run `make test-gpu` (requires a Metal GPU adapter).
    - [ ] Confirm `zone_light_spill_window_tag_golden`,
          `zone_edge_ripple_edge_tag_golden`, and
          `zone_portal_drift_portal_tag_golden` all pass.
    - [ ] Confirm `zone_light_spill_window_tag_golden` verifies ZONE_NONE →
          transparent black (bit-exact).
    - **Pass:** all three GPU golden tests pass; no tolerance violations.

---

## Phase 4 — Scene template validation (v0.8)

11. **Scene template audit: no TemplateZonesMissing warnings**
    - [ ] Run the project audit (File → Audit, or load the project file and watch
          for orange toast banners).
    - [ ] If any `TemplateZonesMissing` Warn finding appears, either:
          (a) add the required zone tags to the relevant masks in Mask mode, or
          (b) confirm the template will render without zones (the operator
          intentionally skipped zone binding).
    - **Pass:** no `TemplateZonesMissing` warnings, or each one is acknowledged
      and the operator accepts degraded (non-zoned) output.

12. **Scene template media slots: all slots assigned**
    - [ ] For each layer produced by a scene template wizard, confirm its media
          path is set and the file exists on disk.
    - [ ] If a layer has an empty path (no media assigned in the wizard), assign
          it now via the Selected-Layer card → FX params → file picker, or return
          to Editing and add a media layer manually.
    - **Pass:** no layers with empty `path` fields that the operator intended
      to fill.

13. **BPM-synced templates: clock running before go-live**
    - [ ] If any template was created with "Sync to project BPM" enabled, confirm
          the BPM is set (tap the BPM strip or enter a value) and the clock is
          running before pressing Go live.
    - [ ] A BPM of 0 or an uninitialised clock will produce no animation; test
          the animation looks correct at show pace before doors open.
    - **Pass:** animation speed matches the musical tempo; no stalled presets.

> **Note:** record pass/fail per step as a commit comment when this script is
> run against the v0.8 release-candidate build.

---

## Lighting output — Art-Net / DMX pre-show checks (v0.9)

Phase 5 adds DMX light output via Art-Net. If your show does NOT use DMX fixtures, skip this section.

14. **Art-Net destination reachable**
    - [ ] Open the Output panel → Lighting section. Confirm the Art-Net destination
          IP:port is set correctly (default `255.255.255.255:6454` for subnet broadcast).
    - [ ] Using a network packet capture (e.g. Wireshark on UDP port 6454) or your
          fixture controller's "DMX monitor", confirm Art-Net packets arrive when
          rmap is in Go-live mode.
    - [ ] Cap: Phase 5 supports up to **16 universes**. If you have more, verify
          the first 16 are correct and the remainder are out of scope.
    - **Pass:** Art-Net node / controller shows incoming DMX traffic.

15. **DMX activity LED — green during Go-live**
    - [ ] In the rmap control window, open the inspector's **Show** section
          (Selection = None) and find Diagnostics. (Historical note: this
          was "Advanced disclosure panel" pre-007; that panel is gone —
          see the LED rig block below for the current perform-bar meter.)
    - [ ] Press Go live. Confirm the DMX activity LED (small circle) is **green**.
    - [ ] Press Exit GoLive. Within ~2 seconds, confirm the LED goes **grey**.
    - **Pass:** LED tracks output activity correctly.

16. **Blackout kills both projector and fixtures**
    - [ ] While in Go-live with DMX active, press **B** (Blackout).
    - [ ] Confirm the projector output goes black AND fixtures go dark in the
          same frame (visible simultaneously on the network monitor).
    - [ ] Press **B** again to release blackout; both surfaces should recover.
    - **Pass:** visual blackout and DMX zeros arrive within 23 ms of each other
      (one Art-Net tick; verified with Wireshark if precise).

17. **Fixture colour follows canvas region**
    - [ ] Open the Output panel → Lighting section. Select a fixture group with
          a CanvasRegion source.
    - [ ] Change the background colour or load a brightly coloured image. Observe
          that fixture output colour tracks the canvas region.
    - [ ] Operator target: from zero configuration to watching a fixture follow
          the canvas within **5 minutes** on a fresh setup.
    - **Pass:** fixture colour is visually correlated with the sampled canvas region.

17a. **LED gamma matches the node** (009)
    - [ ] Each fixture's `LED gamma` (Fixture inspector, under Colour order) is **2.2** for WS2812-class strips, unless the node applies its own gamma — WLED ships with realtime gamma *disabled*, so rmap's 2.2 is the right one; set rmap to **1.0** only if you tick WLED's gamma on.
    - [ ] Side-by-side check: a warm amber on the stage simulator reads warm amber on the strip, not pale yellow-white. Shows migrated from v15 keep 1.0 until you change it.

17b. **Pattern GPU time** (009) — on a machine whose GPU offers timestamp queries, each Pattern layer's Source inspector shows a `GPU x.xx ms` chip; amber means over the 2 ms per-pattern budget. With several heavy patterns, check the chips (and the fps badge) on the show machine, not the laptop you authored on. No chip = the adapter has no timestamp queries; judge by the fps badge.

17c. **Show clock running at 1×** (009) — the top bar's clock button shows ⏸ (running), not an accent ▶ (paused), and the speed menu reads `1×`. `P` pauses patterns, strip effects, modulators and quantised cues; an armed quantised cue waits while paused. If strips show visible low-end steps at LED gamma 2.2, turn on **Temporal dither** for those fixtures and check the fade on the strip for flicker.

17d. **Display sleep keeps the LEDs running** (009) — with the projector display asleep or the output window hidden, the log shows `frame pacing: no output presented … pacing to 60 Hz` once and no `canvas tap: readback ring full` warning; the strips keep animating. Waking the display logs `back to vsync`.

17e. **Booth effects** (010) — for the 272-px booth run on a `Rows` fixture:
    - [ ] Patching is by **universe + start channel**, not per row. One `Rows [150, 88, 34]` fixture is 272 px on one wire: at start universe `N` channel 1 that is **universe `N` ch 1..510** (170 px) **+ universe `N+1` ch 1..306** (the remaining 102 px). A pixel never straddles the boundary. The rows describe where the wire went; data order *is* wire order.
    - [ ] For an A/B against the WLED node, set the fixture's `Transfer` **LED gamma to 1.0** and leave WLED's realtime gamma off too. Two gamma stages are the one thing that makes a correct port look wrong. For the show itself, 2.2 with no node gamma (17a).
    - [ ] **20:30 — confirm the log shows `night arc: running p=0.00`** (not `night arc: standby`) if a fixture is running `booth_night_arc`. Standby is *silent on the strip* — it holds a calm warm anchor, which looks like a working arc — so the log is the only tell. If it says standby: check the laptop's time zone, the fixture's `window_start_min` / `window_end_min`, and that `night_pos` is **0** (anything above 0 is a manual scrub, which logs `night arc: manual scrub`).
    - [ ] With **no audio device**, `booth_embers` and `booth_strokes` are **dark by design** — they spawn on level, and the level is zero. That is not a fault. For a never-dark idle use a director (its QUIET interrupt cuts to Aurora) or `Breathe`; `booth_aurora` also runs in silence.

18. **Show-day frame budget — 16 universes active**
    - [ ] With 16 DMX universes configured and active (or as many as your show
          uses), open the Diagnostics section and check the fps badge.
    - [ ] The diagnostics "DMX: N pkt/s" rate badge should show approximately
          44 pkt/s per universe (44 Hz × number of universes).
    - [ ] The render fps badge should remain at 60 Hz (vsync) with no frame drops.
    - **Pass:** frame budget unchanged; fps steady at show pace.

> **Note:** record pass/fail per step as a commit comment when this script is
> run against the v0.9 release-candidate build.

### LED rig (007) — skip if Show ▸ Art-Net's table is empty

- **Dest reachability** — `ping` each configured universe's destination; for
  WLED nodes also hit `http://<ip>/json/info` and confirm `state.on`.
- **Universe count vs controller limit** — check each universe's `used / 512`
  bar (Universe inspector) against your controller's per-universe channel cap.
- **Rate** — 44 Hz is the default; only raise a universe's rate once its
  fixture firmware is confirmed to keep up.
- **Blackout test** — press **B**; every strip/panel must go dark in the same
  frame as the projector.
- **Identify each fixture** — before doors, select each physical fixture in
  the browser's Rig section and click **Identify** to confirm wiring order.
- **Rows fixtures** — a `Rows` fixture (Kind → Rows) is one wire split into
  several runs; the row lengths and their order in the list **are the wire**
  (the booth default is 150 / 88 / 34 = centre, bottom, top). Identify it
  before doors: if a row lights out of order, fix the row list, not the
  patch.
- **Perform-bar meter** — the `DMX n/m` chip (n = universes sent within the
  last 2 s, m = universes configured) is your at-a-glance activity check
  once you're live; it should read `m/m` within a couple of frames of GO.

---

## Phase 6 show-control verification (cuelist + transport)

Run these checks after the Phase 5 steps above. Requires at least one cue saved.

19. **MIDI controller binding — before going live**
    - [ ] Right-click a parameter row (e.g. Blur radius) → "Learn next MIDI CC".
    - [ ] Twist a CC knob on the controller.
    - [ ] Verify the binding tag appears on the row (e.g. "MIDI CC 21 ch 1").
    - [ ] Save the project. Reload it. Verify the binding tag is still present.
    - [ ] Cmd-Z the binding. Verify it reverts to unbound. Cmd-Shift-Z: verify it returns.
    - **Pass:** MIDI CC binding survives save/reload/undo.

20. **Audio bands strip — active audio source**
    - [ ] Start an audio input source (e.g. system microphone or loopback).
    - [ ] Verify the audio bands strip appears above the show-day strip.
    - [ ] Click the chevron (▸/▾) to toggle collapsed (36 px) / expanded (80 px).
    - [ ] Verify 8 labelled bars (Sub through Air) animate with the audio input.
    - **Pass:** strip visible, bands animate, collapse/expand works.

21. **Cue strip dry-run (arm + fire each cue once)**
    - [ ] Build a project with at least 3 cues.
    - [ ] Press → to arm cue 2 (amber ring visible on tile 2).
    - [ ] Press Space to fire cue 2 (LIVE badge appears on tile 2).
    - [ ] Press → to arm cue 3. Press Space. Repeat through all cues.
    - [ ] Press Backspace to back-step one cue. Verify it fires the previous cue.
    - **Pass:** all cues fire on Space, back-step works, LIVE badge tracks correctly.

22. **Cue timing and fire mode**
    - [ ] Click a cue tile to open the detail panel.
    - [ ] Set in-time = 2 s, hold = 3 s, fire mode = Follow.
    - [ ] Fire the cue. Verify the LIVE tile shows a 2-second crossfade progress ring.
    - [ ] After 3 seconds in hold, verify the next cue auto-fires (follow chain).
    - **Pass:** fade animates for in-time duration; follow chain advances automatically.

23. **BPM quantize**
    - [ ] Set global quantize to 4 bars in the transport HUD.
    - [ ] Press → to arm a cue. Press Space.
    - [ ] Verify the cue does NOT fire immediately — the armed tile stays amber.
    - [ ] After the 4-bar boundary, verify the cue fires automatically.
    - **Pass:** cue defers to bar boundary; fires on the downbeat.

24. **Timecode trigger — synthetic MTC**
    - [ ] Connect a DAW (or MIDI test tool) sending MTC to a MIDI port rmap sees.
    - [ ] Click a cue tile. Enable timecode trigger. Set a position 10 seconds ahead.
    - [ ] Verify the cue fires when the DAW reaches that position.
    - [ ] (Alternative) use a software MTC generator; any source of 0xF1 messages works.
    - **Pass:** timecode trigger fires the cue at the specified position (±1 frame).

25. **MIDI Clock BPM sync**
    - [ ] Connect a DAW sending MIDI clock (0xF8) to a port rmap sees.
    - [ ] Verify the BPM HUD updates to match the DAW's tempo within ~1 second.
    - [ ] Change the DAW BPM. Verify the HUD tracks the change.
    - **Pass:** BPM HUD follows MIDI Clock within ±1 BPM.

### Phase 7 capability checks

26. **Syphon output** *(requires OBS + Syphon plugin)*
    - [ ] Enable Syphon out in the Output panel; confirm OBS sees the source.

27. **Venue calibration** *(requires a saved `.rmap-calibration.json`)*
    - [ ] Load venue calibration; verify alignment cross on surface.

28. **Bezier warp** *(if using Bezier mesh layers)*
    - [ ] Confirm Bezier handles are not accidentally engaged (warp mode = Anchor).

29. **RGBW fixtures** *(if using RGBW fixture groups)*
    - [ ] Fixture group CCT setting matches physical fixture spec.

### Recovery steps

- **MIDI learn times out (30 s):** The binding is not applied. Right-click the row
  again and choose "Learn next MIDI CC" to re-arm. Check that the controller is
  connected and sending CC messages on the correct channel.
- **LTC signal lost mid-show:** Timecode-triggered cues will stop firing automatically.
  The operator must advance manually with Space until the LTC source is restored.
  Add a back-up timecode trigger at the next cue's position in case of brief dropouts.
- **Cue order confusion:** Press Backspace to step back one cue, or click the tile
  directly to select it; then press Space to fire it manually.

> **Note:** record pass/fail per step as a commit comment when this script is
> run against the v1.0 release-candidate build.
