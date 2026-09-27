# Changelog

All notable changes to rmap are documented here.

---

## [1.2.0] — unreleased (007 UI overhaul)

rmap becomes a **rig controller**: one show file, one window, two jobs —
projection mapping onto reflective sculptures and programming Art-Net LED
strips/panels — instead of a photo compositor with a lighting side panel.
The v2 UI and the `v3` feature flag are gone; what shipped behind `v3` is
now simply the app. See `specs/007-ui-overhaul.md` for the full spec and
`specs/007-ui-overhaul-tasks.md` for the task-by-task landing record.

### Added (011 — Pioneer Pro DJ Link)

- **Follow Pioneer players** (Show ▸ DJ Link, off by default): rmap joins the
  DJ network as a virtual player (player 4 if free, else 7+; it gives 4 up to a
  real player and never sends commands) and sees every CDJ-2000NXS / NXS2 /
  XDJ-1000 / XDJ-700 on the Link. Clock source ▸ **DJ Link** locks the show
  clock's tempo and phase to the tempo master (receive-timestamped, ~1 ms rms
  on real captures); a silent master freewheels.
- **Browser ▸ Decks**: tempo, beat, master / on-air, title and phrase per deck.
  Metadata comes from the players' database (dbserver), or from the stick over
  NFS when four players leave no free player number.
- **DJ Link cue triggers** (schema v21): track change, track match (title +
  artist, or the rekordbox track signature), on air, master change, phrase
  (intro / verse / chorus / … from rekordbox 6 phrase analysis).
- **`Modulator::DjLink`** binding source (master BPM, beat in bar, playing /
  on air per deck); `EffectInput.deck` for deck-aware effects.
- **Latency offsets** for LEDs and video (Show ▸ DJ Link ▸ Latency).

### Changed (011 M0 — clock phase continuity)

- **The beat grid is a stored accumulator.** `Clock::beats()` replaces
  `elapsed × bpm / 60` everywhere (rig effects, patterns, `Modulator::Bpm`,
  both quantise grids). A tempo change no longer makes beat-synced content jump.
- **Tap tempo no longer moves musical time.** A tap snaps the beat count to
  beat 1 of the bar; Sine / Triangle / Noise modulators keep running smoothly.
- **Clock source selector** (top bar): Internal, MIDI clock (and DJ Link once
  spec 011 M2 lands). **Behaviour change:** MIDI clock no longer overrides the
  BPM just by being connected — select it as the source. A silent selected
  source freewheels at its last tempo and shows "⚠ no signal". A tap while an
  external source is selected is ignored with a toast. Persisted in
  `rmap.toml` (`[clock] source`).

### Added

- **Rows fixture kind (schema v20)** — `FixtureKind::Rows { rows:
  Vec<RowSpan { len, reverse, x, y }> }`: several straight LED rows on one
  wire, wired in data order, sharing one pixel pitch taken from the longest
  row (so a shorter row is narrower, not stretched) and placed by `x` /
  `y` inside the fixture's placement. `+ Add ▸ Rows (booth 150/88/34)`
  seeds the wedding booth's 272-px canvas. The runtime hands each fixture's
  rows to effects as `EffectInput.rows`, derived for every kind (a strip is
  one row, a panel one row per panel row with the serpentine ones marked
  reversed), which is what the booth effects (spec 010) draw across.
  Migration is stamp-only: v19 projects and their cue snapshots load
  byte-identically.
- **Booth effects (spec 010, Phase 1)** — the wedding-booth effect lineage from
  the WLED fork, ported as warm, non-strobe, beat-locked strip effects drawn
  across a fixture's physical rows: **Aurora** (`booth_aurora`, the beat-agnostic
  quiet hour — the one that works in silence), **Comet** (`booth_comet`, a
  phosphor trail per row, counter-running wings, warm-white bloom on arrival),
  **Embers** (`booth_embers`, 24 drifting sparks cooling with age, drop bursts),
  **Strokes** (`booth_strokes`, loudness-sized blocks of paint on every Nth beat,
  downbeat chords), **Core** (`booth_core`, a radial pump from the centre of the
  longest row, optional kick pumps), **Riser** (`booth_riser`, a centre-out climb
  that reaches the row ends exactly on the phrase downbeat, then blooms and
  releases). Three palettes: `booth_festival`, `booth_nightcool`, `booth_heat`.
  These children **go dark in silence by design** — for a never-dark idle use a
  director or `Breathe`.
- **Booth directors (spec 010, Phase 2)** — two effects that *pick* among the six
  children above and cross-fade between them on the beat grid, inside one fixture's
  pixels. **VJ 2** (`booth_vj2`) rotates through Comet / Strokes / Riser / Core on a
  phrase-quantised dwell and is interrupted only by near-binary signals: a quiet room
  cuts to Aurora on the next bar, a lost kick with rising highs latches Riser, a kick
  returning into a loud room punches a drop on the next beat. **Night Arc**
  (`booth_night_arc`) is the same machine driven by the **wall clock** instead of by
  sliders: one read-head walks 20:30 → 04:30 and every lane — dwell, variety,
  cross-fade length, colour, which children are even in the pool, and the cut quantum
  — is a function of where the night is. Outside that window it holds a calm warm
  anchor (and says so in the log); `night_pos` scrubs the whole night for a bench
  rehearsal. Under either director each child runs through **its own** palette, so the
  fixture's palette setting does nothing — the inspector now says so instead of
  showing a combo that has no effect.
- **Stateful strip effects** — effects can now keep per-fixture state between
  frames (`StepEffect`); the content picker marks them `⟳`. The runtime owns one
  state slot per fixture, created lazily, reset when the effect or the pixel
  count changes, evicted when the fixture is disabled or removed. Blackout still
  *steps* such an effect and discards the frame, so trails decay and beat edges
  are consumed while dark and releasing `B` resumes a coherent picture rather
  than a burst of queued spawns. Pause freezes a trail instead of decaying it.
- **Audio onsets, spectral flux and kick detection** — the FFT worker now also
  computes half-wave-rectified spectral flux over its own AGC baseline, a bass
  envelope with a Schmitt-triggered `kick`, and onset/kick **sequence counters**
  (43 Hz analysis feeding 60 Hz frames, so a boolean would be missed or
  double-read). Effects read them off `AudioBands`. The smoothed band fold that
  drives the GPU pattern uniform and the existing audio effects is unchanged. A
  first hit after silence now *seeds* the flux baseline instead of firing a
  phantom onset about a second after start.
- **Time of day for effects** — `EffectInput.wall_clock_sod` carries local
  seconds-of-day (auto-updating time zone, so DST is folded in), for effects
  whose shape is the hour of the night. It is wall time, so it keeps advancing
  while the show clock is paused.
- **A panicking effect no longer takes the show down** — a stateful effect that
  panics blacks out that one fixture for that frame, resets its state and logs
  once. (A no-op under the `release-show` profile's `panic = "abort"`; the
  mitigation there is the per-effect contract tests.)
- **Wandering bar pattern** (`bar_wander`) — a soft vertical bar sweeping left to right forever, wrapping seamlessly from the right edge back to the left; speed or bar sync, width, edge softness, a loopable sway (`wander`), brightness; black → amber by default. One built-in `.wgsl`, no Rust changes.
- **Generative patterns (spec 009, Phase 1)** — strip effects now receive
  each fixture's stage geometry (`EffectInput.positions / frame /
  stage_aspect`), so a pattern is a 2D field evaluated at every LED. New
  shared library `rig::effects::shared` (aspect-correct coordinates,
  deterministic endless + loopable noise, loop-safe `phase` with bar sync),
  `amber` palette and `Palette::sample_clamped` for intensity ramps, and
  the first pattern, **Amber swirl** (`amber_swirl`: speed / bar sync /
  arms / twist / edge / brightness / distortion / fixture-or-stage space;
  byte-exact loop seam, true-black gaps). CPU golden
  `tests/golden/amber_swirl_panel.png`; 1000 px at distortion 0.3 ticks in
  ~130 µs release.
- **GPU pattern layers (spec 009, Phase 2)** — `LayerKind::Pattern {
  pattern_id, params, seed, palette }` (schema v17, additive): a WGSL
  `fn pattern(p: PatternIn) -> vec4<f32>` rendered full-frame into the
  layer texture, then through the FxLayer Look chain / warp / composite
  path, so LED strips on Canvas sample pick it up. `+ Add layer ▾ →
  Pattern…` opens a picker (create only after choice); the Source inspector
  has a pattern combo (switching resets params and applies the pattern's
  palette), one slider per `@param`, and a palette combo — all generated
  from the manifest. Five built-ins: **Amber swirl** (GPU port, matches the
  CPU swirl within 1/255), **Noise field** (endless fbm clouds), **Plasma**,
  **Palette orbit** (a seamless wrapping hue wheel) and **Energy swirl**
  (swells with audio `level`, breathes on an idle LFO in silence). Fixed
  binding contract (`prelude.wgsl`: 128-byte `PatternUniform` with time /
  BPM / beat / bar / audio / seed / 16 params, 256×2 sRGB palette texture)
  plus a WGSL port of `rig::effects::shared` that matches the CPU on 64
  probe points within 1e-3 (hashes bit-exact). Built-ins in
  `src/render/shaders/patterns/` are validated by `build.rs` and listed by
  a generated `include_str!` table — adding one is adding a file. Each
  layer owns its uniform + palette, so two layers on one pattern keep their
  own params; an unknown `pattern_id` renders transparent without shifting
  later layers. Scene crossfades between two layers on the same pattern
  blend params. Undoable `SetPatternLayerParams` / `SetPatternLayerPalette`.
  Public in `rmap::render::patterns`. Goldens `tests/golden/pattern_*.png`;
  four Pattern layers at 1280×720 hold p99 ≈ 15–16 ms in the frame-budget
  harness (≈ 1 ms of it is pattern shading). Glossary: *Pattern*, *LED
  gamma (transfer)*.
- **User patterns + hot reload (spec 009, Phase 3)** — drop a `.wgsl`
  pattern into `~/Library/Application Support/rmap/patterns/` (or
  `+ Add layer ▾ → Pattern… → New pattern file…`, which writes a commented
  template and opens it in your editor) and every save reloads it between
  frames. A worker thread validates each save (manifest, runtime naga
  parse + validation, and a contract check: one `fn pattern(p: PatternIn)
  -> vec4<f32>`, no bindings, no entry points) with errors mapped to the
  line and column **in your file**; the pipeline is then built inside a
  wgpu error scope. A broken save never blanks a layer — the last good
  version keeps rendering, one toast names the problem, and the Source
  inspector shows the error line. Reloads are frozen in GoLive and the
  Perform workspace and apply when you go back to Build. User ids cannot
  shadow built-ins. A per-pattern `GPU x.xx ms` chip appears when the GPU
  offers timestamp queries (amber over the 2 ms budget). Pattern layers
  store a hash of a user pattern's source (`source_hash`, additive in v17)
  and warn when the file changed since the show was saved; the audit warns
  about Pattern layers whose pattern is not installed (they render
  transparent). Scene packs bundle the user patterns their layers use and
  install them on import. Authoring guide incl. GLSL / ISF porting notes:
  `docs/patterns.md`.
- **LEDs-only layers (spec 009, Phase 4, schema v18)** — every layer has
  `outputs: { projector, leds }` (both on by default; migrated shows and
  their cue snapshots are written both-on, so nothing changes). The Source
  inspector's **Shows on: Projector · LEDs** toggles (undoable
  `SetLayerOutputs`) let a layer feed only the LED canvas — e.g. a pattern
  for the strips that the sculpture never sees — or only the projector.
  While some layer is on one output only, a second composite over the LED
  subset writes `led_rt` and the canvas tap samples that; with every layer
  on both, the frame records exactly the passes it did before. LED-only
  layers are absent from the stage image (it is the projector composite),
  so the stage draws their outline dashed and hatched with a "LEDs only"
  label; browser rows carry an `LED` / `PRJ` / `OFF` badge, and a layer on
  neither output is dimmed like a muted one. Scene crossfades snap
  `outputs` at the midpoint.
- **Show clock pause + speed (spec 009, Phase 5)** — `P` or the top bar's
  ⏸ button pauses the show clock's *musical* time: patterns (GPU and
  strip), modulators, the Look chain / FX clock and BPM-quantised recall
  hold on the frame they show, and resume from it with the bar grid intact.
  The speed menu beside it runs musical time at 0.25×–4× without a phase
  jump. Video, crossfades, tap-tempo intervals and the Art-Net send stay
  in real time; the transport now advances by the clock's musical delta
  instead of a fixed 1/60 s. Decision record:
  `specs/009-clock-time-decision.md`.
- **Bindable pattern and strip-effect params (spec 009, Phase 5, schema
  v19)** — Pattern layer params and `Effect` fixture params are
  `Modulator`s: every slider has a binding chip (LFO / BPM / audio / OSC /
  MIDI) and right-click → *Learn next MIDI CC*, the Bindings section lists
  them (and now also appears for a selected fixture), and every change is
  undoable. v18 shows and their cue snapshots are rewritten to
  `{"Static": x}`; a bare number still loads (scene packs). Parameters with
  a fixed set of values — Amber swirl's Sync and Space, the canvas tap's
  Edge, any pattern `@param … choices=a|b|c` — are dropdowns.
- **Temporal dither for LED gamma** — per-fixture opt-in (Fixture
  inspector, under LED gamma): the gamma curve keeps two fractional bits
  and an ordered offset spreads them over four frames, so the crushed low
  end of a 2.2 curve fades smoothly. Never lifts black or exceeds 255; off
  by default and not written to the file when off.
- **Frame pacing when nothing presents** — with every output occluded
  (display asleep, window on another Space) or Freeze on, the loop used to
  spin at ~200 Hz and starve the canvas-tap readback ring ("ring full",
  LED colours stalled). It now paces to 60 Hz until a surface presents
  again; LED output keeps flowing.
- **No more GPU-error aborts** — every device (app and test harnesses)
  installs an uncaptured-error handler: a stray wgpu validation error is
  logged and toasted and the frame continues, instead of wgpu's default
  panic (fatal under `release-show`'s `panic=abort`).
- **LED gamma** (schema v16) — `Patch.transfer`, a per-fixture pack-time
  curve applied just before colour order. New fixtures default to 2.2
  (WS2812-class), migrated shows keep 1.0 and identical bytes. Fixture
  inspector: "LED gamma" under Colour order. The canvas-sample `gamma`
  param is relabelled "Curve (↑ brighter)" — it was always `^(1/γ)`.
- **Runtime display picker** — the Output inspector's Monitor row is a
  combo of the *live* displays (re-enumerated every frame, so a projector
  plugged in after launch shows up without a restart). Picking one re-binds
  `OutputTarget` (index + UUID, undoable via `Mutation::SetOutputTargetMonitor`)
  and moves the output window (`UiAction::MoveOutputToMonitor` →
  `OutputWindow::move_to_monitor`), keeping windowed / simple-fullscreen mode.
- **Rig data model** — `Project.rig: Rig` (schema v14): universes, and
  fixtures (`Strip` / `Panel` / `Group`) with patch (universe, start
  channel, colour order), stage-normalised placement, and content
  (`Solid` / `Effect` / `CanvasSample`). `LayerConfig.name` for
  operator-facing display names. `AddRigFixture`, `RemoveRigFixture`,
  `SetRigFixture`, `SetFixturePlacement`, `SetFixturePatch`,
  `SetFixtureContent`, `AddUniverse`, `SetUniverse`, `RemoveUniverse`
  mutations with `ReverseStorage` + proptest round-trips. (007-T0.3,
  007-T2.1)
- **`CanvasSample` live: the GPU lighting tap (spec 008)** — a
  `FixtureContent::CanvasSample` rig fixture now takes its colour from the
  projected canvas under its stage position, not a placeholder grey pulse:
  `CanvasTapPass` (`src/render/canvas_tap.rs`) reduces the shared canvas to
  a 192×108 master-tone-mapped tap each frame and reads it back
  asynchronously through a 3-slot ring; `RigRuntime::tick` samples it per
  fixture (`src/rig/tap.rs`) with per-fixture params — `inset`, `edge`
  (Extend/Black), `offset_x/y`, `scale`, `spread`, `saturation`, `gain`,
  `gamma`, `smoothing` — rendered by the Content section's new Canvas
  sample rows with a live `tap live · 192×108` status chip. One frame of
  latency; `B` blacks out LEDs in the same frame as the projector.
  (008-T1.1 – 008-T1.7)
- **The canvas tap is a multi-pass reduce chain** — `plan_chain`
  (`src/render/canvas_tap.rs`) walks the canvas down to 192×108 in ~2×
  steps (1920×1080 → 960×540 → 480×270 → 192×108; 1280×720 → 640×360 →
  192×108), each step four compile-time bilinear taps into a linear
  `Rgba16Float` intermediate, with the master tone curve applied in the
  final step only. It replaces the original single pass, whose 192×108
  target ran a 49–64-sample dependent loop over ~20 k fragments and was
  latency-bound at p50 ≈ 1010 µs. Measured p50 on an Apple M4 Max (600
  frames): **74 µs at 720p** (was 1010 µs) and **107 µs at 1080p** (was
  1276 µs), both inside the 150 µs budget; goldens unchanged. No reduce
  step may drop below 2× — a bilinear tap straddles two source texels, so
  a sub-2× step smears the hard edges the golden pins. (008-T1.11)
- **Canvas-tap perf gate** — `perf_canvas_tap_overhead` /
  `..._strict` in `tests/perf_frame_budget.rs` measure the pass with
  `TIMESTAMP_QUERY` GPU timestamps over 600 frames at 1280×720 (wall-clock
  fallback plus a printed skip line where the feature is missing) and
  assert the spec's 150 µs p50 budget, with `perf_canvas_tap_scaling_table`
  (`#[ignore]`d, reporting only) sweeping 192×108 … 1920×1080.
  (008-T1.8, 008-T1.11)
- **Strip effect engine** (`src/rig/effects/`) — `StripEffect` trait, 8
  curated palettes, and 7 effects (Solid, Gradient, Rainbow, Chase,
  Breathe, EnergyGradient, Sparkle), each a pure deterministic function of
  time / BPM phase / optional audio bands. (007-T2.2)
- **Pixel mapper + universe packer** (`src/rig/mapper.rs`) — strip/panel
  pixel geometry (serpentine/progressive wiring, origin corner, reverse),
  multi-universe rollover (a pixel never straddles a universe boundary),
  colour-order remapping, and overlapping-patch conflict reporting.
  (007-T2.3)
- **Rig runtime** — per-frame simulate (effects → colours → frames),
  cached for the stage, sent to Art-Net per universe with a destination;
  blackout and go-live fan out to the Rig in the same frame as the
  projector; DMX activity meters. (007-T2.4)
- **Top bar** — grouped, non-wrapping: file/undo/redo, mode pills `V W M
  R`, BPM/tap/cue readout, output status chips, `Perform ▶`. (007-T1.1)
- **Browser** — replaces the old layer strip: `Layers` (glyph + name,
  inline rename, drag reorder), `Rig` (universes → fixtures, `+ Add strip
  / panel / universe`), `Cues` (numbered, idle/next/live). (007-T1.2,
  007-T2.6, 007-T1.6)
- **Docked inspector** — a permanent right panel (collapsible to a rail,
  never closable) with sections `Source · Look · Geometry · Mask ·
  Bindings` (layers), `Fixture · Content` (fixtures), `Universe`, `Cue`,
  `Output`, and `Show` (nothing selected). (007-T1.3, 007-T2.6)
- **Stage** — letterbox re-fit on panel resize, `⌘0` fit, `⌘=`/`⌘-` zoom,
  mode-tinted frame, selected object in accent with everything else
  ghosted; rig fixtures drawn with live pixel colours, drag/scale/`⌥`-
  rotate/arrow-nudge, edge snap, new fixtures spawn selected and animating.
  (007-T1.4, 007-T2.5)
- **Perform space** (`ui/perform.rs`) — a same-window layout swap (`L`,
  `⌘.`, or the top bar): numbered cue rows, a dominant GO, Blackout/
  Freeze, meters, a live output thumbnail; no editing affordances.
  (007-T4.1)
- **Perform bar** — Blackout (destructive red, 1.5× height, leftmost),
  Freeze, Test, `◀ GO ▶` cue transport on `Space`, fps/DMX/audio meters.
  (007-T1.5)
- **Unified keyboard table** (`src/ui/keymap.rs::BINDINGS`) drives both
  the control window and the projector output window from one source;
  `specs/keyboard-accelerators.md` is generated from it. (007-T1.10)
- **Bezier handle editor** on the warp overlay; Geometry section toggle
  between corner-pin and bezier. (007-T3.1b)
- **Mask graph editor** — node list in the Mask section; `+ Subtract
  polygon` / `+ Union polygon` draw directly on the stage; invert / delete
  a node; per-node vertex editing. (007-T3.2)
- **Warp ergonomics** — zoom-aware hit radius, arrow nudge with coalesced
  undo, snap guides, labelled handles, a per-output test pattern cycled
  from the Perform bar's `T`. (007-T3.3)
- **Add-layer flows** — `+ Add layer ▾` (Image / Video / SVG / FX preset),
  with a searchable, grouped FX preset picker; every new layer/fixture
  becomes the selection. (007-T1.7)
- **Look-chain add picker** — a searchable, 2-column grid with a
  description and capability chips per entry, covering both effects and
  Treatment presets in one place. (007-T1.8)
- **Show-state Art-Net settings** — a per-universe destination table in
  the Show section, plus per-universe activity meters and chips.
  (007-T2.7)
- **Launcher demos** — five bundled demos (Window Glow, Film Strip, Test
  Grid, Ripple Wash, and a new **LED Wall** demo with 2 strips + 1 panel),
  with procedurally generated 1280×800 photo media replacing the old
  64×96 placeholder. (007-T4.2)

### Changed

- **Schema v14 → v15: `CanvasSample { params }`** — the fixture-content
  variant gains a `#[serde(default)]` params map; migration rewrites both
  live `rig.fixtures[*]` and every `cues[*].snapshot.rig.fixtures[*]`
  (cue snapshots skip the normal `migrate()` path on recall, so they need
  their own walk). `RigRuntime::tick` takes a third argument,
  `tap: Option<&CanvasTap>`, threaded through every call site.
  (008-T1.1, 008-T1.2)
- **`lighting` and `audio` cargo features are default-on** — the Rig
  (Art-Net fixtures, strips, panels) is a first-class surface and
  audio-reactive LED content is table stakes, so both ship in the default
  binary. `cargo build --no-default-features` still compiles without
  either. (007-T0.4)
- **Every inspector row adopts `primitives::slider_row` / `drag_row`** —
  one row grammar (label · track · value+unit) with double-click reset,
  scrubbing, units, a glossary hover, and binding chips, replacing
  one-off `egui::Slider` calls across the sections. (007-T1.9)
- **`Space` is GO on both windows; tap tempo moved to `⇧Space`** — the
  output window's `Space` used to mean `TapTempo`, which doubled as "fire
  `transport.armed_cue`", a second cue pointer competing with
  `UiState.next_cue`. There is one pointer now
  (`EditingState::set_next_cue`); `transport.armed_cue` is kept only as
  its mirror, for the transport's own follow-chain scheduling. (007-T4.5c)
- **`+ Luma key…` / `+ Chroma key…` are hidden from the Mask section**
  — both nodes are a render no-op (they need the rendered frame, not
  geometry, and the GPU key pass isn't built), so the buttons are gone
  rather than disabled. An existing Luma/Chroma node — from a migrated or
  scripted project — still shows on its row, now with a `not rendered yet`
  warning chip instead of silently doing nothing. (007-T4.3b)
- **The Perform bar's test-pattern menu is one global action, not a
  per-output list** — T3.3 shipped a menu with a row per output, but every
  row fired the same global `CycleTestPattern`: a clickable no-op
  contradicting its own "BenQ only" label (`OutputState.test_pattern` is a
  single value). Replaced with one honest "Cycle test pattern" entry and a
  disabled hint. The button's active state is a `WARNING` outline, not
  accent — accent means selection and focus only (spec §8). (007-T4.3a)
- **Glyphs resolve through a font-fallback chain** — `theme::install_fonts`
  widens Hack into the Proportional family's chain, and
  `primitives::UI_GLYPHS` plus `every_ui_glyph_has_a_font_glyph` assert
  that every glyph the UI paints has one. The ~11 that still had none were
  replaced (✣→⌖, ∿→~, ⬡→◉, ✦→◇, ✕→×, ⌨→“Opt”, …), splitting
  colliding glyphs apart on the way (◆ meant both a warp corner and
  Content). (007-T4.3a)

### Removed

- **The v2 UI and the `v3` cargo feature** — the tabbed v2 control panel
  and every `#[cfg(feature = "v3")]` / `#[cfg(not(feature = "v3"))]` guard
  are gone; the v3 UI, state machine, command/mutation pattern, and undo
  stack are unconditional. `cargo build --no-default-features` still
  compiles. (007-T0.1)
- **Floating Controls window, Selection-details window, Output side
  panel, the legacy Effect chain section, and Advanced/Placement/Mapping**
  — superseded by the docked inspector; every control reachable before is
  reachable in ≤ 2 clicks. (007-T1.3)
- **Toolbar Glossary / `?` buttons** — the glossary is reachable from
  **Help → Glossary**; T4.3 will additionally surface it as a `?` hover on
  section headers. (007-T1.1, 007-T1.9)
- **The layer strip and the show-day strip** — replaced by the browser's
  Layers section and the Perform bar, respectively. (007-T1.2, 007-T1.5)
- **`LayerConfig.transform` UI** — the Transform rows in the Geometry
  section are gone; the field is inert (see Fixed) and kept only for file
  compatibility. (007-T3.4)

### Fixed

- **Scene-pack import zip-slip** — `ScenePackManifest::import` joined zip
  entry names onto the destination unchecked, so a crafted pack could write
  anywhere the user can (since 009-T3.5 packs also install pattern files
  into `~/Library/Application Support/rmap/patterns/`), and a crafted
  `pack_id` could point the "replace existing pack" `remove_dir_all` at any
  directory. Every entry name and the `pack_id` are now validated before
  anything is removed or written: absolute paths, `..`, drive prefixes,
  backslashes and NUL are refused (`ScenePackError::UnsafePath`) and the
  archive is not extracted at all.
- **`Esc` no longer quits the app** — it cancels an in-progress mask draw,
  then MIDI-learn, then clears the selection, then leaves a non-Layer
  mode; quitting is `⌘Q` only. (007-T0.2)
- **Corner-pin warping was render-inert since v10** — the corner drag
  wrote `warp.grid`, but the renderer had tessellated `bezier_mesh` (always
  `Some` post-v10) since the bezier-warp landing; the two representations
  had silently drifted apart. `bezier_mesh` is now render-authoritative,
  `warp.grid` its derived mirror, and every writer moves both; a
  `debug_assert!` and a proptest invariant guard the invariant going
  forward, and a load-time repair fixes drifted 1.1 saves. (007-T3.1a)
- **`LayerConfig.transform` UI was editing a field the render path never
  read** — translate/scale/rotate/anchor were wired into a Transform
  section that had no effect on output; placement is the mesh
  (`warp`/`bezier_mesh`). The UI now derives position/size/rotation
  read-outs from the mesh and drags the mesh directly. (007-T3.4)
- **`SceneRecall` never set `current_cue`** — recalling a scene changed
  what was on screen without updating which cue the browser/perform bar
  considered "live", so the next `Space` could fire the wrong cue.
  (007-T1.6)
- **Demo asset paths resolved against the process's current working
  directory**, not the project file's directory — launching rmap from a
  different folder produced black demo layers. Now project-relative.
  (007-T4.2)
- **Audio capture blocked startup** — `modulators::audio::start_default()`
  ran synchronously before any window existed, so the macOS microphone
  permission prompt stalled the whole app before the operator saw
  anything. Capture now starts on a background thread and degrades to
  silent bands (with one warning + one toast) if permission is denied or
  no input device exists. (007-T0.6)
- **`Space`/`Enter` could fire a stale focused button instead of the
  intended action** — egui 0.34 converts `Space`/`Enter` on a focused
  click widget into a synthetic click, so pressing `Space` for GO after
  clicking a mode pill could also re-click the pill. Fixed by consuming
  matched keys off the egui context before any widget renders, plus
  `surrender_focus()` on every top-bar / perform-bar button and the mode
  pills. (007-T1.10)
- **Go-live put the projector in a macOS Space of its own** —
  `Fullscreen::Borderless` is AppKit *native* fullscreen, so hitting
  `Perform ▶` moved the output window to a new Space and left the control
  window (and the Perform layout it had just switched to) behind on the
  old one; on a single-display rig the operator lost their control surface
  entirely. Fullscreen now goes through
  `WindowExtMacOS::set_simple_fullscreen` in both directions — no Space,
  no ~1 s transition animation on the projector — and entering Go-live
  raises the control window. (007-T4.5a)
- **The Source section reported every project-relative asset as "Missing
  on disk"** — it called `exists()` on the path as stored in the project
  file, which resolves against the process CWD, while the loaders resolve
  it against the project directory. Every demo showed a red "Missing on
  disk — Replace… to relink." under an image it was drawing correctly.
  `Reveal…` had the same bug and silently did nothing. (007-T4.5b)
- **Image and video layers were re-sent to the SVG rasteriser on every
  resize** — which parses its input as XML, so each resize (Go-live
  included) logged one "raster worker: skipping failed job … I/O error"
  per raster layer. Only SVG layers get a raster-job re-send now.
  (007-T4.5b)
- **Clicking the stage selected the topmost layer regardless of where it
  was** — `hit_layer` tested the *inert* `Effect::Transform` box, which
  sits at its identity default on every layer, so the hit rect was the
  whole output frame for all of them. It now hit-tests the warp mesh's
  outer corners. (007-T4.3b)
- **`make test-gpu` had been failing since 004-P0.5.2** —
  `warp_pass_golden` built `warp.wgsl` without prepending
  `sdf::SDF_HELPER_WGSL` (production does), so the test panicked compiling
  its shader rather than comparing anything; and the three `zone_*`
  goldens P3.6.2's tests assert against were never committed. Harness
  fixed, baselines recorded and inspected. The pre-existing goldens are
  byte-identical, so nothing about the render changed. (007-T4.5d)
- **The mask graph was evaluated but not rendered** — `MaskNode::Union` /
  `Subtract` combined correctly in the CPU SDF evaluator, but the GPU
  render path never baked the result into the mask texture for layers
  carrying an active `mask_graph`. `sync_from_layer` now bakes
  `bake_mask_graph_sdf` for those layers; `LumaKey`/`ChromaKey` nodes
  remain documented no-ops (they need rendered pixels, not geometry).
  (007-T3.1c)

### Architectural

- **UI shell** (`src/ui/`): regions (`shell.rs`), three per-frame-rebuilt
  registries (`InspectorSection`, `BrowserSection`, `StageOverlay`), a
  single `Selection` read/written by all three regions, and `UiAction` for
  anything the UI needs from `app.rs` (GPU, windows, threads) — a new
  capability is a new file plus one registry line, never a `shell.rs` /
  `app.rs` edit. See `src/ui/CLAUDE.md`.
- **`src/rig/`**: pure data + pure functions (schema, mapper, effects, a
  loopback-testable Art-Net transport), loaded unconditionally so
  `Project.rig` deserialises regardless of cargo features; the render/DMX
  bridge to the feature-gated `src/lighting` types is the one place that
  imports both. See `src/rig/CLAUDE.md`.
- **Schema v13 → v14**: `LayerConfig.name: Option<String>`,
  `Project.rig: Rig`. Migration is additive; existing projects load
  byte-identical in behaviour. (007-T0.3)
- **The canvas-sample seam** (spec 008) is split at `src/rig/tap.rs`
  (pure, GPU-free: `CanvasTap`, `EdgeMode`, params, `sample_fixture`) and
  `src/render/canvas_tap.rs` + `canvas_tap.wgsl` (the GPU half:
  `CanvasTapPass`, the reduce chain + master-tone shader, ring readback).
  The
  ring is a small `Free → InFlight → Mapped|Failed → Free` state machine
  per slot, tracked by a shared `Arc<AtomicU8>` the `map_buffer_on_submit`
  callback writes into — `collect()` only ever polls
  (`PollType::Poll`, never `Wait`) and only ever unmaps a slot it has
  observed `Mapped`, so a slot pending an async GPU map is never reused
  underneath itself. `CanvasSample`'s v14→v15 migration walks
  `cues[*].snapshot.rig.fixtures[*]` as well as the live rig, because
  `restore_scene` deserialises cue snapshots without going through
  `migrate()`. Superseded in part: `specs/004-phase-5-tasks.md` P5.4.1/
  P5.4.2/P5.4.5 (the lighting-thread `LightingTapPass` design) and
  `specs/004-phase-5-color-space-decision.md`'s readback strategy — see
  the addendum at the top of that decision doc.

---

## [1.1.0] — unreleased (Cleanup Phase)

Cross-cutting cleanup phase that converts stranded features (tech-demo presets, no-op effect variants, schema variants without renderers, inert sliders, placeholder UI surfaces) into shipped capabilities. Source-modifying FX, per-layer treatments, feedback / trails, and OSC parameter modulators land in v1.1. See `specs/004-phase-cleanup.md` and `specs/004-phase-cleanup-tasks.md`.

### Added

- **`Effect::Treatment(id, params)`** — per-layer treatment dispatch. Operators can now stack any of the 9 treatments (`tone_map`, `luminance_reveal`, `palette_extract`, `displacement_ripple`, `refraction`, etc.) inside a layer's effect chain, not just as a global post-composition pass. Lets you grade or warp one layer hard while the rest of the scene stays untouched. (PCleanup.1.3)
- **`Effect::Feedback { decay, offset }`** — trails / echo / motion smear on any layer. Two-pass mix + blit with a per-layer history texture. `decay = 0` is no trail, `0.95` is a long ghosting trail, `1.0` is infinite hold. Modulator-driven decay so the trail length can pulse with audio or MIDI. (PCleanup.1.4)
- **`Effect::Tint`** — three-mode colour mixing (multiply / additive / screen) with a modulator-driven amount. The variant existed since v0.5 as a no-op stub; now it actually renders. (PCleanup.4.1)
- **`FxFamily::SourceModifier`** — new FX family variant reserved for source-modifying presets. Decision doc (`specs/004-phase-cleanup-source-modifier-placement-decision.md`) re-paths the W2 sibling presets through `Effect::Treatment` instead; the variant is preserved as forward-compat for a future adjustment-layer rendering path. (PCleanup.1.1)
- **Source-modifying Treatment family (12 presets)** — all W2 siblings shipped: `fluid_warp` (mask-bounded velocity field), `fluid_warp_full` (unbounded variant), `ripple_lens` (concentric refraction rings), `edge_lens` (orbiting refraction bumps), `field_advect_source` (SDF-gradient advection), `zone_brighten` (luminance boost inside ZONE_WINDOW), `zone_lens` (UV warp at zone edge), `spotlights` (Gaussian luminance lift from drifting particles), `drift_pinholes` (particle-masked source visibility), `drift_brushstrokes` (motion-blurred brushstroke trails), `edge_sparks` (edge-spawning brief glows with lifetime fade), `collision_ripples` (GPU-resident bounce-and-ripple via per-particle state machine), `portal_warp` (ghost-through-the-room UV smear). All twelve picker-grouped under "Source-modifying" via the W2.12 separator. (PCleanup.1.2 / 2.1–2.11)
- **`palette_extract` zone-aware reimagining** — new `zone_mode` param (0=ignore default, 1=strict ZONE_WINDOW posterise, 2=dual quantisation with separate `outside_levels`). Default 0 is bit-identical to pre-8.3a output; zone modes only activate when the operator opts in. (PCleanup.8.3a)
- **`collage` kaleidoscope + mosaic modes** — new `mode` param (0=grid default, 1=kaleidoscope mirror-fold via |fract(uv×2)−0.5|×2, 2=mosaic per-tile region sampling from source with deterministic seed). Default 0 preserves the existing 2×2 grid for all projects. (PCleanup.8.3b)
- **`blur_mask` distance-driven radius mode** — new `radius_mode` param (0=edge-band default, 1=distance-driven: sharp at mask edge, blurry toward interior via smoothstep). A `distance_falloff` slider controls the gradient width in normalised units. Default 0 is bit-identical to pre-8.3c output. (PCleanup.8.3c)
- **Treatment particle SSBO infrastructure** — `src/render/treatment_particles.rs`: dedicated 16-byte std430 Particle layout (`pos / vel / age / _pad`) with double-buffered SSBOs at bind-group slot 7. Shared `new_with_shaders` helper lets sibling Treatments swap compute / fragment WGSL while reusing pipeline boilerplate. Particles seed deterministically per `LayerState.layer_id` so the visual is replay-stable. (PCleanup.2.4)
- **BPM modulator divisor preset selector** — `Modulator::Bpm` had no UI in v1; operators authored the `divisor` field as a raw `f32`. Replaced the "no UI in v1" stub with a 4-option preset combo (`1/2 (double-time)`, `1 (every beat)`, `2 (half-time)`, `4 (quarter-time)`) plus `amp` + `offset` sliders. Off-preset divisor values snap to the closest preset's label without corrupting stored bits.
- **`MaskNode::Union` and `MaskNode::Subtract`** — CPU SDF combine in the mask-graph evaluator. Union = per-pixel min of operand SDFs; Subtract = max(base, -sub). Mask-editor UI for authoring these nodes still deferred; operators hand-author in project JSON. (PCleanup.5.1)
- **OSC parameter modulator wiring** — `Modulator::OscBound` now reads live values from incoming OSC traffic. The `PROVIDER` registry was unwired (always returned 0.0); `OscSource::start` now installs a real `OscValueRegistry` that the recv thread populates. OSC command path (TapTempo, SceneRecall, CueGo, etc.) unchanged. (PCleanup.6.1)
- **Cue timing bindings wired at fire time** — `Cue.in_time_binding`, `hold_binding`, `out_time_binding` (MIDI and OSC) finally drive the live transport. Resolution order: OSC > MIDI > static. (PCleanup.3.4)
- **Bar-phase re-anchor on tap-tempo** — `Clock::tap` now snaps `started` so the tap lands on beat 1 of a new bar. BPM-quantized cues fire on-beat after every tap; the elapsed-monotonicity invariant is preserved (phase shift bounded by one bar). (PCleanup.6.2)
- **Real cue-strip scene thumbnails** — GPU readback of `warp_rt` at scene-save time, bilinear-downsampled to 192×108. The cue strip shows actual scene contents instead of name-hash gradients. Fallback to placeholder gradient when readback fails (no GPU adapter, surface-acquisition failure, etc.). (PCleanup.7.1)
- **Per-output gamma / brightness / contrast trims** — `OutputTarget` grows three optional override fields. Render-time cascade: per-output override > project-level override > project master. Operators can pull one projector to match another without touching the project-wide master tuning. UI sliders in the Output panel. (PCleanup.7.3)
- **Preview-as-projector window blit path** — the preview window (open via the toolbar) now shows live projector output. Two-pass: main render writes warp_rt, a textured-quad pipeline blits to the preview surface. (PCleanup.7.4)
- **`L` keybind** — toggles GoLive state from the output-window focus. "L for Live"; unbound elsewhere in the keymap. (PCleanup.7.5)
- **`fx_zone_light_spill` breathing-pulse slider** — the previously-unused `speed` uniform field now drives a ±15% intensity pulse at the operator-set rate. Default 0 = constant glow (bit-identical to pre-cleanup output). (PCleanup.3.3)
- **`mask_edge_wave_wash` N_WAVES exposed as `n_waves` slider** — was hardcoded to 4 crests in the shader; now operator-tunable 1–8 with default 4. (PCleanup.3.2)
- **18 glossary entries** for cleanup-phase domain terms (architectural variants + 12 sibling preset names). (PCleanup.0.1)
- **Decision doc**: `specs/004-phase-cleanup-source-modifier-placement-decision.md` documents the three-option analysis and the routing of W2 sibling presets through `Effect::Treatment` rather than the FX preset registry.

### Changed

- **`lighting` and `audio` cargo features are default-on** — the Rig (Art-Net fixtures, strips, panels) is a first-class surface and audio-reactive LED content is table stakes, so both ship in the default binary now. `cargo build --no-default-features` still compiles without either; use it for a slimmer show binary that doesn't need Art-Net or `cpal`. (007-T0.4)
- **v2 UI removed; `v3` feature flag retired** — the tabbed v2 control panel (`ControlTab`, Scene / Layers / Scenes tabs and their helpers) is deleted and every `#[cfg(feature = "v3")]` / `#[cfg(not(feature = "v3"))]` guard is gone, so the v3 UI, state machine, command/mutation pattern and undo stack are unconditional. `v3` is no longer a cargo feature; `cargo build --no-default-features` still compiles. (007-T0.1)
- **`Effect::External` no longer appears in the v2 effect picker** — the default-empty `ExternalRegistry` would create an effect that warn-and-skips at render. Operators with a real plugin still author the effect via the project JSON file. Picker entry re-introduced (gated on `registry.is_empty()`) when M7 plugins land. (PCleanup.4.2)
- **`Effect::Tint` and `Effect::Treatment` added to the v2 effect picker** — gap-fill from PCleanup.4.1 and PCleanup.1.3, which added the variants + dispatches but didn't surface them in the "Add effect" dropdown. Both default to inert-on-add. (PCleanup.4.2)
- **`LoopMode::PingPong` picker hover-tip** — explains that PingPong currently falls back to forward Loop because reverse H.264 decode needs the Phase 7 I-frame cache. Operators discover the limitation in the picker, not by debugging confused video playback. (PCleanup.5.2)
- **v1 2-projector limit documentation** — the launcher's monitor picker surfaces "v1 supports up to 2 projectors" upfront when 3+ monitors are connected (was: only shown after the operator hit the limit). Roadmap entry tightened. (PCleanup.7.6)
- **Audio feature opt-in documentation** — README "Building with audio support" section + runtime warn-toast at project-load when an audio-bound modulator project is loaded on a binary built without `--features audio`. (PCleanup.6.3)
- **Layer-strip click-to-seek scrubber** — thin click-and-drag hit zone on the bottom edge of every Video layer's thumbnail. Emits `VideoControl::SeekTo(seconds)` against the existing video-worker seek path. Hover thumbnails still deferred (needs AVAssetImageGenerator FFI). (PCleanup.7.2)

### Fixed

- **`Effect::Tint` no longer silently skips at render time** — was a `tracing::warn!` + `return false` stub since v0.5; now renders properly. Projects with Tint effects in their chains render correctly. (PCleanup.4.1)
- **`MoveBezierAnchor` undo round-trip is bit-exact** — apply propagated the anchor delta to its handles via float `+= delta`, but the reverse undid the same delta via subtraction. Float `+= / -=` doesn't round-trip exactly for f32, so the next mutation's `debug_assert!` about stale Reverse-storage fired on undo. Fixed by snapshotting pre-apply handle bits into the reverse mutation and restoring them directly on undo. Found by the v3 proptest harness while preparing the W8.1 flag flip. (PCleanup.bezier-handle-reverse)
- **Inert `mask_bounded_fluid.particle_count` slider removed** — the dispatch path is a pure velocity-field sim with no particle SSBO; the descriptor exposed a slider that did nothing. Slider returns when the particle SSBO pass ships. (PCleanup.3.1)
- **`MaskNode::Union` / `Subtract` no longer render as full-canvas positive (no-mask) fallbacks** — projects authoring these nodes in JSON were getting silently disappeared masks. Now render the standard SDF combines. (PCleanup.5.1)

### Architectural

- **Spec landing**: `specs/004-phase-cleanup.md` + `specs/004-phase-cleanup-tasks.md` document the 45-task scope, the architectural fault line (three tiers; only the FX preset tier was purely generative), and the per-effect reimagining table.
- **Schema additions** (back-compat — no version bump): `OutputTarget` gains 3 optional override fields; `Effect::Treatment` and `Effect::Feedback` variants. Existing projects load byte-identical to pre-1.1 builds via serde defaults.
- **Mutation surface grows** with `SetOutputGammaOverride`, `SetOutputBrightnessOverride`, `SetOutputContrastOverride` (PCleanup.7.3) and `ModulatorField::FeedbackDecay` (PCleanup.1.4). All follow the existing ReverseStorage whole-Option / whole-enum Reverse rules.
- **Render-graph additions**: per-layer history texture for Feedback (`PCleanup.1.4`); `warp_rt` gains `COPY_SRC` usage for thumbnail readback (PCleanup.7.1); `PreviewWindow` grows blit pipeline (PCleanup.7.4).

### Deferred to a follow-up

- 10 of 12 W2 sibling SourceModifier treatments (edge_lens, fluid_warp_full, spotlights, drift_pinholes, edge_sparks, field_advect_source, collision_ripples, zone_brighten, zone_lens, portal_warp). Each is a standalone shader-body swap following the `ripple_lens` four-file pattern; ships when operator demand warrants.
- Treatment-picker UI (PCleanup.1.3.2) for choosing a specific treatment id from a dropdown. Operators currently JSON-edit the project file. Dispatches + read-only display already in place.
- GPU goldens for `Effect::Treatment`, `Effect::Feedback`, `ripple_lens`. Requires `--features gpu-tests` and the broader treatment-golden harness.
- `v3` feature flag flip to default-on (PCleanup.8.1) — milestone-gated on M3, not on this phase.
- Mask-editor UI for authoring Union / Subtract / Inverse nodes interactively (PCleanup.5.1 ships only the SDF-combine evaluation).

---

## [Unreleased] — v1.0 (Phase 6: Show Control)

### Cuelist + Transport

rmap v1.0 adds a full show-control system: a cuelist with per-cue timing, a
transport state machine, cue navigation, and a live transport HUD.

**Cuelist**

- `Cue` struct replaces `Scene` as the tile unit, adding per-cue fields:
  `in_time_s`, `hold_time_s`, `out_time_s`, `fire_mode` (Follow / Go-on-trigger),
  `bpm_quantize` (Off / 1/2/4/8 bars), and optional `timecode_trigger` (HH:MM:SS:FF).
- Per-cue MIDI CC and OSC bindings for live-trimming timing fields (saved in
  the project schema; survive save/reload/undo).
- Cue detail panel: click any tile to expand timing spinners, fire mode picker,
  BPM-quantize selector, and timecode trigger field. All edits are Cmd-Z reversible.
- Schema migrated from v8 (scenes) → v9 (cues); old projects load without error.

**Transport state machine**

- `TransportState` holds current cue, armed-next cue, fade progress, and follow chain.
  Session-only (not serialised).
- Keyboard navigation: Space = go, ←/→ = arm next/prev, Backspace = back-cue.
- Space dual role: tap tempo (always) + cue go (when a cue is armed).
- Follow chain: Follow-mode cues auto-advance after their hold time expires.
  GoOnTrigger cues halt the chain until the operator presses go.
- BPM-quantize: `TransportState::go()` defers fire to the next n-bar boundary
  at the current BPM. Per-cue and global override (HUD selector).
- Timecode trigger: fires cues automatically when incoming MTC/LTC reaches a
  specified HH:MM:SS:FF position.

**Cue tile states**

- Three-state tile renderer: Idle (default), ArmedNext (amber ring), Live (LIVE
  badge + solid accent bottom bar).
- Live tile shows crossfade progress ring during `in_time_s` fade.

**Transport HUD**

- Persistent top-chrome widget: live BPM, tap source indicator (Space/MIDI/OSC),
  current live-cue name and index, armed-next cue in amber.
- Global BPM-quantize override selector (Off/1/2/4/8 bars) — session-only, falls
  back to per-cue settings when Off.

### Live Input Surface

**OSC transport control**

- New OSC addresses: `/rmap/cue/go`, `/rmap/cue/prev`, `/rmap/cue/next`,
  `/rmap/cue/back`, `/rmap/cue/N` (N=1..=9, fires cue N). All addresses
  documented in `src/controls/osc.rs`.

**Audio bands strip**

- Frequency-range labels (Sub/Bass/LMid/Mid/HMid/Pres/Bril/Air) below each bar.
- Collapsible: chevron button toggles between 36 px (collapsed) and 80 px
  (expanded) height. State is session-only.

### Timecode Sync

**MTC decoder**

- `src/sync/mtc.rs`: `MtcDecoder` assembles 8 MIDI quarter-frame messages (0xF1)
  into `TimecodePosition`. Wired into MIDI bus. Position flows to `TransportState`
  each frame for timecode-trigger dispatch.

**MIDI-clock BPM tracking**

- `src/sync/midi_clock.rs`: `MidiClockTracker` computes rolling BPM from 0xF8
  pulses (24 per quarter note). When active, drives `Clock::set_bpm()` directly.
  No new feature gate (part of `--features midi`).

**LTC decoder** — blocked: `libltc` and `cmake` not available in the build
environment. P6.11.x deferred. Brew install: `brew install libltc cmake`.

---

## [1.0.0] — unreleased

### Phase 7 — Professionalisation and interoperability

rmap v1.0 closes the remaining defensible gaps to established media servers
without replicating their bloat.

**What shipped in Phase 7:**

**Bezier warp (schema + CPU tessellation)**
- `BezierMesh` schema: cubic Bezier patches (anchors + tangent handles) alongside
  the legacy `WarpMesh` — both deserialize; schema v9 → v10 migration synthesises
  a `BezierMesh` from the existing grid with all handles `None`.
- CPU Coons patch tessellation at configurable subdivision (default 8×8 per cell).
  Degenerate all-`None` handles use the existing homography path — pixel-identical
  to the legacy bilinear mesh; verified by a CPU golden test.
- `MoveBezierAnchor` and `SetBezierHandle` mutations with `ReverseStorage` (undo-safe).
- `BezierHandleDir` enum (Horizontal / Vertical) for typed handle selection.

**Mask graph schema**
- `MaskGraph` + `MaskNode` schema (Polygon, Inverse, Union, Subtract, LumaKey, ChromaKey).
- Schema v10 → v11 migration: `mask_polygon` + `mask_feather` → single-node `MaskGraph::Polygon`.
- `SetLayerMaskGraph` mutation covering all node types with `ReverseStorage`.

**RGBW DMX output**
- `ChannelRole::White` and `FixturePersonality::default_rgbw()` for 4-channel fixtures.
- `RgbwConfig { enabled, w_channel_cct_k, w_scale }` on `FixtureGroup` (serde-defaulted).
- `apply_rgbw()`: CCT-aware white-point subtraction using a 61-entry `CCT_TABLE` (2000–8000 K,
  linear interpolation). `build_universe_frame` dispatches the W channel when enabled.
- Backward-compatible: existing RGB-only groups render unchanged.

**Calibration file schema**
- `CalibrationFile` + `CalibrationSurface` schema with atomic save/load
  (temp + rename; `CalibrationLoadError` typed errors).
- `WarpOrBezier` union type supports both `BezierMesh` (v2+) and legacy `WarpMesh`.
- `loaded_calibration: Option<CalibrationFile>` on `EditingState` (session-only;
  show file never modified). UUID-then-index surface matching; mismatches emit
  `AuditKind::CalibrationSurfaceUnmatched` (never hard-fail; identity fallback).

**Scene packs**
- `ScenePackManifest` + `ScenePackTemplate` schema.
- Atomic zip export (`manifest.json` + `assets/<idx>/<path>`) via `zip` 2.x.
- Import extracts to `<dest>/<pack_id>/`; same-ID re-import replaces cleanly.

**Syphon output (infrastructure only)**
- `syphon-out` cargo feature gate (off by default).
- `build.rs` emits `cargo:rustc-link-search=framework=vendor/frameworks` and
  `cargo:rustc-link-lib=framework=Syphon` when `--features syphon-out` is active.
- `vendor/frameworks/.gitkeep` placeholder; `make setup-syphon` explains how to
  obtain the BSD-licensed Syphon.framework binary.
- Default builds (`cargo build`) unaffected.

**Audit additions (Phase 7)**
- `AuditKind::CalibrationSurfaceUnmatched` — unmatched calibration surface (Warn).
- `AuditKind::BezierMeshSchemaUpgraded` — informational upgrade notice (Info).
- `AuditKind::RgbwConfigInvalid` — CCT out of valid 2000–8000 K range (Warn).
- `AuditKind::SyphonFrameworkMissing` — syphon-out feature active but no framework (Warn).

**Glossary additions (17 new terms)**
- Syphon, SyphonOutput, CalibrationFile, SurfaceSlot, VenueCalibration, BezierWarp,
  Anchor, TangentHandle, InverseMask, LumaKey, ChromaKey, Rgbw, ColourTemperature,
  Cct, ScenePack, EdgeBlendGradient, CalibrationVerify.

**Show-day checklist additions**
- 4 new Phase 7 checks: Syphon output confirm, calibration load + alignment cross,
  Bezier warp mode guard, RGBW CCT match.

---

**Planned post-v1.0 (not shipped — blocked on GPU render pipeline or interactive UI):**

- Syphon ObjC wrapper + Metal HAL (`W2.2`–`W2.4`) — framework binary required.
- Bezier handle overlay rendering + palette scaling UI (`W3.4`, `W3.5`).
- MaskGraph SDF evaluation + inverse/luma/chroma key UI (`W4.2`, `W4.3`, `W5.2`, `W6.2`).
- Calibration auto-load offer + File menu save/load (`W7.3`, `W7.4`).
- Calibration verify patterns (alignment cross, dot grid, colour bars etc.) (`W8.1`–`W8.6`).
- RGBW fixture group inspector UI (`W9.3`).
- Scene pack export/import UI (`W10.2`, `W10.3`).

---

## [0.9.0] — unreleased

### Lighting output (Phase 5)

v0.9 closes the loop between projection and physical lights — every show-critical
event (Blackout, Go-live, BPM tap) now fans out to both surfaces in the same frame.

**Transport — Art-Net via `artnet_protocol`**

- `DmxTransport` trait + `ArtNetTransport` implementation. UDP on the standard
  Art-Net port 6454. Default destination: subnet broadcast (`255.255.255.255:6454`),
  operator-configurable in the Output panel.
- Background `LightingThread` sends at ~44 Hz without blocking the render thread.
  Bounded crossbeam channel (capacity 4); render thread silently drops frames if full.
- `NullTransport` for headless tests. `cargo build --no-default-features` compiles
  without any lighting dependency.

**Fixture model**

- `FixtureGroup`: label, RGB personality (`Vec<ChannelRole>`), universe ID, base
  channel (0-indexed DMX start address), fixture count, and colour source.
- Three colour sources: `CanvasRegion` (sample a UV rectangle of the rendered
  canvas), `ManualColor` (constant RGB), `ZoneTag` (intensity from a Phase 3 zone
  role — `LightSource`, `Highlight`, etc.).
- BPM-locked chases: `FixtureChase` with `ChaseTicker` advances step index in
  lockstep with the existing `Modulator::Bpm` clock.
- Full undo/redo via `Mutation::AddFixtureGroup`, `RemoveFixtureGroup`,
  `SetFixtureGroupParams`, `AddFixtureChase`, `RemoveFixtureChase`,
  `SetFixtureChaseParams`.

**Colour-from-pixel sampling**

- `LightingTapBuffer` (64×36 RGBA8Unorm) is the downsampled canvas readback target.
- `sample_and_convert` applies `RgbDirect` or `HsvIntensityGate` colour strategy.
- `budget_samples` averages a `PixelMap` grid of UV samples (capped at 256 per group).
- `zone_activity_to_color` maps a zone's `[0, 1]` activity level to a white-wash
  `SampledColor` for zone-derived fixtures.

**Fan-out events**

- `Command::Blackout` (`B`) fans out to all `LightSubscriber`s in the same frame as
  the visual blackout. DMX zeros arrive within one 44 Hz tick (~23 ms).
- `EnterGoLive` arms lighting output; `ExitGoLive` sends a courtesy zero-universe
  packet and stops the background thread.

**Output panel**

- New collapsible "Lighting (Art-Net)" section: Art-Net destination field, fixture
  group list with per-row label/universe/base channel/fixture count editors,
  personality channel-role dropdowns, and canvas-region UV coordinate sub-panels.
  All edits route through the undo stack.

**Diagnostics**

- DMX activity LED (green while packets are sent within 2 s, grey otherwise).
- Art-Net packet-rate badge ("DMX: N pkt/s") in the Diagnostics section.

**Snapshot integration**

- `LightCueSnapshot` added to the project schema (`#[serde(default)]` for backward
  compatibility). Per-scene fixture colour overrides survive `restore_scene`.

**Tests**

- Proptest round-trips for all fixture-group and chase Mutation variants.
- Loopback packet-capture acceptance test in `tests/artnet_blackout.rs` verifies
  `ArtDmx` opcode, payload, and sequence-number advancement — no hardware required.

---

## [0.8.0] — 2026-05-13

v0.8 moves rmap from a renderer with a UI to a **scene engine**. Operators
can now select a named scene template, assign a few media assets, bind zone
roles, and confirm — a coherent immersive scene is live in under a minute.

### Scene Templates

Eight built-in scene templates ship in v0.8, each a portable recipe
combining media, zones, and FX presets:

- **Window Reveal** — soft light flows through Window-tagged zones.
- **Pixel Drift** — fine particles drift gently across source media.
- **Collage Bloom** — four-image grid with particle blooms at each edge.
- **Glow Behind Openings** — fluid light pools in Portal-tagged zones.
- **Fragmented Portrait** — portrait image shattered by mask-boundary particles.
- **Architectural Wash** — wave wash traces Edge-tagged architectural surfaces
  (upgrade of the v0.4 Architectural Wash FX preset).
- **Mask-Edge Ripple Wash (Scene)** — the classic ripple wash as a standalone
  scene; no source media required.
- **Light Spill from Windows** — light leaks outward from Window-tagged zones.

Templates are read-only recipes: they carry no warp geometry (projector-specific)
and no layer-level state. Template identity is not stored on layers — the wizard
produces ordinary `LayerConfig` entries.

### Scene Wizard

A guided five-step flow for creating a scene from a template:

1. **Template select** — scrollable grid of template cards with descriptions.
2. **Media** — assign image/video files to each template slot via native file picker.
3. **Zone binding** — bind project zone roles to the template's `zones_consumed` list.
4. **Palette & mood** — choose Warm/Cool/Neutral palette and Calm/Energetic/Ethereal mood.
5. **Tempo** — toggle BPM sync.

Navigation: Escape cancels (non-undoable rollback); ← backs one step; Return
confirms on the final step. Cancel dispatches a non-undoable `ApplyProjectSnapshot`;
Confirm dispatches an undoable `ApplyProjectSnapshot` — one Cmd-Z undoes the
entire wizard.

Access: "New scene…" button in the toolbar (Editing mode only).

### Selected-Layer Scene Card

FxLayer selected-layer cards now show FX preset parameters above the fold
(before Transform / Blend mode). A new "Advanced" disclosure wraps Placement
and Mapping — collapsed by default for wizard-produced FxLayers, expanded
for Image/Video/SVG layers.

### Capability-Availability Hints

The mode banner now shows inline hints when relevant:
- Mask mode + mask selected: "Bezier handles — Phase 7"
- Mask mode + no mask: "Fluid sim — Phase 2 preset in the FX layer menu"
- Scene Wizard: "AI scene generation — not planned (pick a template instead)"

### Audit

A new `TemplateZonesMissing` audit finding (Severity::Warn) is emitted when
a project's FxLayers use presets from a zone-consuming template but the project
has no masks tagged with the required zone roles.

---

## [0.7.0] — 2026-05-13

v0.7 adds spatial zones as first-class authored objects: operators draw a
polygon mask, tag it with a semantic role, and pick an FX preset that
responds to that role without any further configuration. Old projects
without zone tags load and render identically.

### Spatial Zones

Zones are semantic tags applied to mask polygons, drawn from a closed
seven-role palette:

- **Window** — transparent opening (window pane, glass facade).
- **Portal** — visual passageway or threshold.
- **Void** — non-emitting blank region intended to stay dark.
- **Spill** — surface that catches stray light from a nearby bright zone.
- **Edge** — perimeter or boundary of a surface feature.
- **Highlight** — surface intended to catch a key light or colour accent.
- **Light Source** — practical luminaire or architectural light emitter.

Each role is documented in the Glossary window (search "zone"). Tags live
on the mask polygon, not the layer, so future phases can support multiple
masks per layer without a schema churn.

**Schema:** `WarpMesh.zone_role` field added at schema v8. Old v7 projects
migrate automatically — every warp gains `zone_role: null` (no behaviour
change).

### Zone-Consuming FX Presets

Three new built-in FX presets that read the zone tag at runtime and output
transparent black for non-matching zones (safe fallback, no crash):

- **Light spill from window zones** (`fx_zone_light_spill`) — warm-glow
  gradient emanating inward from the mask edge for `window`-tagged layers.
- **Ripple at edge zones** (`fx_zone_edge_ripple`) — tighter, higher-
  frequency ripple along the mask boundary for `edge`-tagged layers.
- **Particle drift through portal zones** (`fx_zone_portal_drift`) —
  luminous drifting particle field inside the mask for `portal`-tagged
  layers.

Each preset is registered in the preset browser with a "— requires zone
tag" label so the operator knows to tag the mask before applying. The
`MissingZoneTag` audit finding (severity: Info) surfaces this hint
automatically.

### Zone Authoring UI

- **Zone palette in Mask mode** — a ComboBox below the mask-feather slider
  lets the operator pick one of the seven roles or clear the tag. Every
  role label wraps a Glossary `?` hover tooltip. Zone changes are undoable
  (Cmd-Z / Cmd-Shift-Z).
- **Zone badge in layer list** — tagged layers show a short `[window]` /
  `[edge]` / etc. badge in muted text below the layer ID, visible without
  entering Mask mode.
- **Preset browser zone hint** — zone-consuming presets display "— requires
  zone tag" in a muted colour so the operator knows the workflow before
  applying.

---

## v0.6.0 — 2026-05-12

v0.6 makes rmap a live FX performance tool. Operators can now pick from
14 built-in procedural presets across three families — Wave, Particle, and
Fluid — directly from an in-app browser. Every change is undoable; the
show-day frame budget is protected by hard particle-count enforcement.

### FX Preset Library

The new preset browser modal (accessible from Advanced → Selected layer →
FX Preset) lists all built-in and user-saved presets. Operators can search
by name, filter by family (Wave / Particle / Fluid / Treatment), and star
presets they use often. The three-click flow — drop a mask, open the
browser, pick a preset — is intentional: no scrubbing through a menu tree.

### Effect-Chain Reordering

The effect chain on every layer type (Image, Video, SVG, FxLayer) is now
drag-reorderable. Effects can also be added and removed with + / − buttons.
`Effect::External` is promoted to a first-class menu entry so operators can
reach custom post-processing effects without editing the project file by hand.

### Particle / Wave / Fluid Families

Fourteen built-in FX presets shipped in v0.6:

**Wave (FxLayer + Treatment)**
- `mask_edge_wave_wash` — animated wave wash along the mask polygon edge.
- `displacement_ripple` (Treatment) — time-varying per-pixel UV displacement
  for a heat-haze / ripple effect over any source layer.
- `refraction` (Treatment) — SDF-normal-based refraction that bends light
  across the mask boundary.

**Particle (FxLayer, GPU compute)**
- `mask_constrained_drift` — particles spawned inside the mask polygon,
  drifting with gentle random walk.
- `mask_edge_emission` — continuous particle emission from the mask edge,
  falling inward.
- `mask_field_flow` — flow-field driven particles; direction sampled from
  a pre-baked noise texture.
- `mask_collision_reflection` — particles bounce off the mask polygon
  boundary with configurable restitution.

**Fluid (FxLayer, GPU compute)**
- `fluid_identity` — Navier-Stokes advection with no forcing; a minimal
  identity baseline for the fluid pipeline.
- `mask_bounded_fluid` — advected velocity field constrained inside the
  mask polygon; renders as a coloured RGBA16Float velocity buffer.

### Export / Import

User-tuned presets can be exported as `.rmap-preset.json` files and
re-imported into any project. The format carries only `preset_id` and
parameter values — no media paths, no warp data — so sharing a preset
between machines requires only the single JSON file.

### Engine

- `SetFxLayerParams` mutation validates `particle_count` against each
  preset's declared `max_particle_count` and refuses to commit when
  over-budget; the UI shows an inline warning and snaps the slider back.
- `FxLayer` schema gains `seed: u64` and `t_layer_added_secs: f32` for
  deterministic particle initialisation; same seed = bit-exact pixel output
  across independent renders.
- `FxParamDescriptor` API lets presets declare parameter names, ranges, and
  defaults; the UI reads descriptors to build sliders generically.
- Project audit now emits `UnknownFxPreset` and `UnknownTreatment` findings
  for any layer whose `preset_id` is not in the registry; findings appear
  in the Diagnostics strip.
- `sample_sdf_normal` WGSL helper available to all FX shaders; returns the
  mask polygon's surface normal at any fragment coordinate.

---

## v0.5.0 — 2026-05-12

v0.5 makes rmap a real photo / video performance tool. Drop an
image or mp4, pick from six **treatment presets** (tone-map,
blur-mask, luminance-reveal, texture-overlay, palette-extract,
2×2 collage), and tune them live. Video gains in/out trim, three
loop modes, BPM-lock, and click-to-seek wiring. Every change is
undoable.

### What changed

**Treatment pipeline (W2)**

- New `TreatmentPipeline` runs *before* the effect chain on every
  layer that carries a `Treatment`. Source → treatment → effects →
  warp → compositor. Unknown preset_id falls back to the default
  blit so a half-configured layer still shows its content.
- `LayerConfig.treatment: Option<Treatment>` (non-bumping serde
  addition on v7); `Treatment { preset_id, params, overlay_path,
  collage_paths }`. Two new mutations: `SetLayerTreatment` (whole-
  Option Reverse) and `SetLayerTreatmentParams` (whole-HashMap
  Reverse). Audit emits warnings for missing assets.
- Selected-layer **Treatment picker UI** in Advanced: combobox
  lists every registered preset, per-param sliders dispatch on
  drag-release (one undo entry per gesture). Preset switch
  preserves shared param keys, falling back to descriptor
  defaults.

**Six treatment presets (W3)**

- `tone_map` — S-curve (exposure / contrast / shoulder rolloff).
  Identity at defaults.
- `luminance_reveal` — Rec. 601 luma → smoothstep threshold
  modulates alpha. Useful for cutouts on bright subjects.
- `blur_mask` — three-pass SDF-gated separable gaussian. Pixels
  near the mask edge get heavy blur, centre stays sharp. Per-
  fragment radius derived from `abs(sdf) → smoothstep`.
- `texture_overlay` — composites an external image asset over
  the source with one of four blend modes (Normal/Multiply/
  Screen/Add), offset, and opacity. Loaded via the shared
  ImageTextureCache.
- `palette_extract` — bit-depth posterise with optional ordered
  Bayer dither. Reduced colour depth. (True k-means palette
  extraction is Phase 7.)
- `collage` — fixed 2×2 grid of up to four slot textures, with
  configurable seam gap. Empty slots fall back to source.

**Video operator surface (W4)**

- Auto-play on drag-drop. Drop an mp4, it plays.
- Speed slider (0.25× — 4× log scale).
- **In/out points** (`clip_in` / `clip_out` seconds). Worker
  sets AVAssetReader `timeRange` before reading; seamless loop
  seeks back to `clip_in`.
- **Loop modes** — Once (stop on EOF) / Loop (seamless, default)
  / Ping-pong (forward-only stub until Phase 7 ships the I-frame
  cache).
- **BPM-lock** — checkbox; when on, effective speed scales with
  the show's clock BPM (120 BPM = identity).
- **Seek** — `VideoControl::SeekTo(seconds)`; worker rebuilds the
  reader at the seek point. Wired end-to-end; the thumbnail-strip
  UI that triggers it on click is deferred to Phase 7 (needs
  AVAssetImageGenerator FFI + egui texture registration).
- **Reverse playback** — falls back gracefully: negative speed is
  logged + clamped to `|speed|`. True reverse needs the same
  Phase 7 keyframe cache as PingPong's second half.

**Image / Video parity (W2.4)**

- `LayerKind::Video` gains `fit` + `focal` fields, parity with
  `Image`. The per-frame render code now honours both variants
  through one shared arm.
- `SetLayerFocal` mutation handles either variant.
- Selected-layer **Source fit** section: fit-mode read-out
  (set on import) + focal-point X/Y sliders when fit == Cover.
  Click-to-set focal on a thumbnail preview is deferred to
  Phase 7 (same texture-registration infra as the thumbnail
  strip).

**Left-rail video row anatomy (W5)**

- Loop-mode glyph (∞ / → / ⇆) overlaid on the thumbnail.
- In/out trim markers along the thumbnail's bottom edge when
  the layer is trimmed (60-second reference window).

**Drag-drop + image cache (W1)**

- `.webp` and `.gif` drops route through the image-layer path
  (GIF: first-frame only).
- `ImageTextureCache` dedupes uploads keyed on `(path, mtime)`;
  wgpu's Texture is Arc-counted, so cache hits clone cheaply.
  Cache lives at session scope.
- EXIF orientation handling: phone-portrait JPEGs land upright.
- Memory bounds (MAX_DIM = 4096) emit a `tracing::warn!` on
  downscale.

**UX fixes**

- Auto-select dropped layer — the just-added layer is the
  Selected-layer panel's target immediately.
- Treatment placeholder names the actual layer kind ("this is a
  SVG layer") with warn colour instead of plain weak text.
- Left rail width 88 → 120 + zero panel inner-margin; label
  truncation via Galley + `max_width` so long filenames don't
  overflow into adjacent rows.

**Diagnostics (W6)**

- Texture-upload drop count aggregated into the diagnostics
  widget (audio + texture-upload summed, tooltip splits the
  breakdown).

**Glossary (W1.3)**

- 13 new glossary entries cover the Phase 1 vocabulary
  (Treatment, ToneMap, BlurMask, LuminanceReveal,
  TextureOverlay, PaletteExtract, Collage, FocalPoint,
  InOutPoints, LoopMode, BpmLockedPlayback, ReversePlayback,
  ThumbnailScrub).

### Deferred to Phase 7

- True reverse playback + PingPong's reverse half — needs the
  I-frame cache.
- Thumbnail strip + click-to-scrub UI — needs
  `AVAssetImageGenerator` FFI and egui texture registration for
  live video / image frames.
- Click-to-set focal on a thumbnail preview — same blocker.
- True k-means palette extraction (operator-named palettes).
- Variable-N collage (currently fixed at 2×2).

---

## v0.4.0 — 2026-05-11

v0.4 is the first multi-projector release. It adds two-output support with
edge-blend, per-projector RGB calibration, an FX layer preset system, OSC +
MIDI binding pickers with MIDI-learn, and a texture-upload queue skeleton for
the pending video integration.

### What changed

**Multi-projector (W7)**

- Launcher multi-output picker lets you assign up to two projectors before
  opening a project; an identify-flash helps confirm which display is which.
- Schema migrated v6 → v7: `output_target` field renamed to
  `output_targets: Vec<OutputTarget>`; existing projects migrate automatically
  on load.
- Second `OutputWindow` lifecycle: per-frame render loop runs passes 1–4 once
  and passes 5–6 per output; closing the second output shrinks the vec; each
  display holds its own sleep assertion.
- Edge-blend overlap rendering: `EdgeBlendConfig` + multiply-blend WGSL let
  you dial in a clean blend across the physical overlap between two projectors.
- Alignment cross and edge-blend gradient test patterns added to the show-day
  toolkit.
- Output mode pill in the toolbar (minimum-viable toggle for windowed/fullscreen
  per output).

**Per-projector colour calibration (W8)**

- `OutputPanel` scaffold surfaces per-projector controls when two outputs are
  active.
- Per-projector RGB matrix render path: a 3×3 matrix is applied in the shader
  per output for white-point and colour-temperature correction.
- RGB matrix editing UI: 3×3 spinner grid, identity reset, non-identity state
  indicator, and a "Calibrate" stub (hardware measurement workflow — Phase 7).

**FX layers (W5)**

- `LayerKind::FxLayer { preset_id, params }` with real fields and mutations;
  SDF helper WGSL is accessible to procedural shaders.
- One preset shipped: `mask_edge_ripple_wash` — applies an animated edge-ripple
  wash against the layer's mask polygon.
- Demo project `assets/demos/fx-ripple-wash.rmap.json` bundled.

**OSC + MIDI bindings (W2)**

- `Modulator::OscBound` and `Modulator::MidiBound` with per-source value
  registries.
- `BindingPicker` + `ParameterRow` UI components; the modulator slider is
  migrated to `BindingPicker`.
- Read-only OSC bindings summary in the Advanced panel.
- MIDI-learn workflow: right-click a parameter → "Learn next MIDI CC" → first
  incoming CC is captured and bound; range-derived scale/offset; action is
  undoable.

**Live-input defaults (W1)**

- `osc` and `midi` cargo features are now default-on; no feature flag required
  to use OSC or MIDI bindings at runtime.
- Schema version bumped v6 → v7 (see Multi-projector above).
- Glossary entries added for new v0.4 domain terms.

**Diagnostics (W3)**

- Thread-safe texture-upload queue skeleton; per-instance dropped-frame counter
  surfaces in the Diagnostics section of the Advanced panel.

### Deferred from v0.4

- **Video playback** — decoder technology selected (AVFoundation via objc2,
  ships with macOS, no system dependency); integration tracking in P0.4.2.
  Schema placeholder `LayerKind::Video` exists and is forward-compatible but
  renders nothing in this release.
- **NDI input** — deferred to v0.5; decision record on file (community `ndi`
  crate). No system dependency in v0.4.
- **Automated frame-budget performance gate** — deferred until the video
  integration lands so the fixture measures the full v0.4 surface; harness
  ships alongside P0.4.2.

---

## v0.3.1 — 2026-05-10

v3.1 is a stabilisation release built on top of the v3 canvas-first editor. It
closes the four deferred audit findings from v3.0, hardens cross-machine project
portability, and ships a set of small operator-facing enhancements (native menu
bar, BPM HUD, layer solo/mute, output thumbnail, audio meter) that were scoped
out of the initial v3 launch.

### What changed

**Operator-facing**

- Native macOS menu bar (`App / File / Edit / Window / Help`) with
  `Cmd-S` / `Cmd-Shift-S` (save / save as), `Cmd-O` (open), `Cmd-Q` (quit),
  `Cmd-Z` / `Cmd-Shift-Z` (undo / redo), and a standard About panel.
- Top-chrome BPM HUD shows live BPM, tap source (Space / MIDI / OSC), and tap
  age. A quantize selector (Off / 1 / 2 / 4 / 8 bars) makes cue recalls wait
  for the next bar boundary; set to Off for immediate fire (bit-identical to
  v3.0 behaviour).
- Layer rows in the left rail gain **Solo (S)** and **Mute (M)** buttons.
  Solo'd layer renders even when also muted; state survives undo/redo and scene
  recall.
- Top-right thumbnail of projector output in the control window. Click to
  focus (or open) the preview-as-projector window. No extra GPU work — reuses
  the existing render texture.
- When an audio source is active, an 8-band FFT meter strip appears above the
  cue strip. (Drag interaction reserved for parameter binding in a future
  release.)
- Two new bundled demos: **Film Strip** (4-frame horizontal photo strip) and
  **Test Grid** (SVG alignment grid + masked image corner verifier). The
  launcher demo picker now lists all three demos.
- Cross-machine project portability: saved shows now record the projector's
  display UUID (`CGDisplayCreateUUIDFromDisplayID`). On load the loader prefers
  a UUID match, falls back to index, and falls back to display 0 with an audit
  warning. A project saved on machine A loads onto the same physical display
  when opened on machine B.

**Bug fixes (deferred from v3.0)**

- Static-value modulator now round-trips bit-exact through save/load
  (T1.36 / V31.1.1).
- `crossfade_duration_s` undo now restores the correct previous value
  (T1.37 / V31.1.2).
- `output_windowed` flip is now tracked in the undo stack (T1.39 / V31.1.3).
- Empty effects-vec snapshots are now round-trip-safe in `snapshot_parity`
  tests (T1.40 / V31.1.4). All four fixes are covered by proptest harnesses.

**Internal / refactor (no operator visibility)**

- All `Mutation` variants now implement a `ReverseStorage` trait at the type
  level. Adding a new mutation variant without specifying its undo behaviour is
  a compile error. Asymmetric exceptions (`AddLayer`/`RemoveLayer` etc.) are
  documented inline. No operator-visible change.

---

## v0.3.0 — v3 UI/UX overhaul (Spec 003)

This release replaces the v2 tabbed control panel with a canvas-first editor.
Every operator-visible change is listed below. See
[`specs/v2-to-v3-migration.md`](specs/v2-to-v3-migration.md) for an
operator-facing diff if you are upgrading from v2.

### What changed

**Canvas merge**
- The separate "control panel" concept is gone. The canvas occupies the main
  window; all controls surface as contextual panels rather than fixed tabs.

**Layer thumbnail strip (left edge)**
- Layers are listed in a vertical thumbnail strip on the left. Clicking a
  thumbnail selects the layer for editing. Drag to reorder.

**Inspector (right edge, context-sensitive)**
- Appears automatically when a layer is selected. Shows fit mode, opacity, and
  the layer's asset path.

**Advanced disclosure panel (right edge, on demand)**
- Opened via the toolbar "Advanced" button or the keyboard shortcut.
- Sections: Master (gamma / brightness / contrast), Display output (per-
  projector tone override), Selected layer (effect chain, blend mode, mapping),
  Project (output mode, save/load), Diagnostics.
- All labels carry a "?" glossary popover explaining the domain term.

**Toolbar (top)**
- Project name with dirty indicator (dot prefix when unsaved).
- Undo / Redo buttons (disabled when stack is empty).
- Save and Save as… buttons.
- Warp mode toggle.
- Preview: opens a floating secondary preview window.
- Go live / Stop: transitions to fullscreen on the projector.
- Glossary: opens the in-app term browser.
- `?`: opens the README in the default browser.

**Per-layer warp, mask, and effects (schema v4/v5)**
- Warp corners are now dragged directly on the canvas (no Mapping tab).
- Mask polygon is drawn on the canvas in Mask edit mode.
- Effects are edited in the Advanced > Selected layer > Effect chain section.

**Show-day strip (bottom)**
- Blackout, Freeze, Test Pattern, and Editor Overlay toggles are always
  visible at the bottom of the control window.
- Button colours reflect active state (accent = active, default = inactive).

**Cue strip (above show-day strip)**
- Visual row of scene tiles with thumbnails and click-to-recall.
- Active scene is highlighted; a progress bar overlays the target tile during
  a crossfade.

**Autosave + dirty tracking**
- Project is autosaved to the current file every 5 minutes when dirty.
- Dirty state is indicated by a dot in the toolbar project name.
- Undo and redo are tracked per-session; autosave does not clear the undo
  stack.

**Launcher**
- First-run window with "Try a demo", "Open a recent show", and "Open…"
  actions. No command-line flags needed to get started.
- Projector dropdown populated with human-readable display names (macOS:
  `NSScreen::localizedName`; other platforms: winit fallback).

**Project audit**
- On load, the project is audited for missing media, schema drift, and
  multi-warp consolidation needs.
- Findings surface as toasts and in the Advanced > Diagnostics section.
- Missing-media layers show a relink button in the inspector.

**Undo / Redo**
- All mutations (warp corner moves, effect changes, scene saves, layer adds)
  are tracked through an undo stack.
- `Cmd-Z` (macOS) / `Ctrl-Z` (Linux/Windows) undoes; `Cmd-Shift-Z` / `Ctrl-Shift-Z`
  redoes.

**Mode-aware editing**
- Layer mode: click to select a layer; drag to move/scale.
- Warp mode: drag individual warp mesh corners.
- Mask mode: click to add polygon vertices; drag to move.
- Inspect mode: read-only; used internally by the inspector panel.

**Glossary popovers**
- Every domain term in the Advanced panel (Warp, Mask Polygon, Modulator,
  Gamma, Blend Mode, etc.) shows a "?" icon. Hovering opens a popover
  with a 1–2 sentence explanation.

**Schema migration**
- v3 and v4 project files are migrated automatically to v5 on load. No manual
  conversion is needed.

### Known deferred items (v3.1)

Four audit findings were deferred to v3.1:
T1.36, T1.37, T1.39, T1.40. See `specs/v3-capability-scope.md` for details.

---

## v0.2.x — v2 tabbed editor

Legacy release. Tabbed control panel with Scene / Effects / Layers / Scenes
tabs. Warp editing in a separate Mapping tab. Numbered scene slots
(no thumbnails). Master gamma as a top-level slider.

No formal changelog was maintained for v0.2.x. The v2 codebase is still
buildable without `--features v3`.
