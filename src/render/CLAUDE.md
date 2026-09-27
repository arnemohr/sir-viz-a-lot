# `src/render/` — GPU lifecycle & render graph

## GPU bring-up split — `GpuContext` first, then surface, then `Renderer`

The plan-document signature `Renderer::new(surface)` is **impossible** against `OutputWindow::new`, which takes `&Instance / &Adapter / &Device` — the device must exist *before* the surface. Do not "fix" this by inverting the order; the split is the resolution.

1. **`GpuContext::new()`** — Instance + Adapter + Device + Queue. Bootstraps wgpu without a surface compatibility hint (`compatible_surface: None`); acceptable on macOS / desktop where adapters are surface-agnostic. Uses `pollster::block_on` internally — **the spec forbids tokio**.
2. **`OutputWindow::new(active_loop, monitor, &gpu.instance, &gpu.adapter, &gpu.device, windowed)`** — creates the `Surface`, picks a format, configures it.
3. **`Renderer::new(gpu, surface_format)`** — takes ownership of `GpuContext` and builds per-pass pipelines.

## Surface-acquisition outcomes (wgpu 29 `CurrentSurfaceTexture`)

- `Lost` / `Outdated` / `Suboptimal` → `RenderError::Surface{Lost, Outdated, Suboptimal}`. **Recoverable** via `OutputWindow::recreate_surface`. The App layer pattern-matches these and reconfigures.
- `Validation` → `RenderError::Surface(...)`. **Unrecoverable** at this layer (a device error scope was already raised).
- `Timeout` → log a warning, return `Ok(())`. Frame drop is fine.
- `Occluded` → trace, return `Ok(())`. Window minimized; nothing to draw.

`Suboptimal` returns `RenderError::SurfaceSuboptimal` *without* drawing — wgpu docs discourage drawing on a suboptimal surface; the next frame should come back as `Success` after reconfigure.

## Per-frame render-graph order

Per `EditingState`, every frame:

1. Each `LayerState` rasters/uploads its source (SVG via off-thread worker; image direct; FxLayer / Pattern render into `fx_texture` — see "Pattern layers" below).
2. Layer's `effects: Vec<EffectNode>` runs as a ping-pong chain (`pipeline.rs`, `RenderCtx { source_view, dst_view, intermediate_view, sdf_view, zone_role, seed, t_layer_added_secs, overlay_view, collage_views }`). The third `intermediate_view` is for multi-pass effects (currently only `Blur`). The six new fields supply per-layer context to `Effect::Treatment` nodes:
   - `sdf_view` — signed-distance-field texture view computed once by `WarpRenderer::sync_from_layer` before the loop; reused by every node.
   - `zone_role` — `Option<ZoneRole>` from `cfg.warp.zone_role`; zone-keyed presets (`zone_brighten`, `zone_lens`) use this.
   - `seed` — `layer_id.0` as `u64`; drives per-layer randomisation in particle/noise treatments.
   - `t_layer_added_secs` — seconds since layer was added; `0.0` for Image/Video (not meaningful), non-zero for generative FX layers.
   - `overlay_view` — texture view of `Effect::Treatment.overlay_path`, uploaded via `image_texture_cache.lookup_or_upload`; `None` when path absent.
   - `collage_views` — slice of texture views for `Effect::Treatment.collage_paths`; length 0-4.

   **`identity_fit_uniform` invariant:** `svg_pipeline` owns layer fit (Cover/Contain/Stretch + focal point) and writes the fitted source into the ping-pong buffer. Chain effects (including `Effect::Treatment`) always receive an identity fit uniform — they operate on the already-fitted pixels and must not re-apply Cover/Contain, which would double-apply the fit transform.
3. `Compositor` blends layers in order with their `BlendMode` and `opacity`.
4. One or more `WarpRenderer`s render into the shared `warp_rt`. **First uses `LoadOp::Clear`; subsequent use `LoadOp::Load`** so multiple non-overlapping `source_rect` regions co-exist on one projector. (Roadmap defers true multi-output until single-surface UX is mature.)
   **Outputs (009-T4.2, spec D9):** a layer with `outputs.projector == false` is left out of this composite, one with neither output is skipped before step 1 (like a muted layer).
4a. **LED composite (009-T4.2, `led_composite.rs`)** — only while `Project::led_composite_needed()` (some enabled, visible layer has `projector != leds`): a second `Compositor::composite` over the `leds` subset into `led_rt`, **on the passes-1–4 encoder, before `canvas_tap.record` and before that encoder's submit** (the pattern timestamps resolve in their own submit right after it). `LedComposite::select_tap_source` then re-points the tap at `led_rt` / back at `warp_rt` — `rebind` only when the source *changes*, never per frame. `led_rt` is allocated with `warp_rt` (`make_warp_render_target`, same size/format) and replaced with it in `resize_m5_gpu`, whose tap rebind goes to whichever source is current. With no layer differing the frame records exactly the pre-009 passes (`led_composite_gpu_tests` asserts the `Compositor::passes_recorded` delta). A layer in both subsets writes its compositor uniform twice with identical bytes — safe; don't give the two composites different per-layer opacity without separate buffers. `warp_rt` stays the projector image: stage preview, thumbnails and cue snapshots never show LED-only layers (the stage draws them as a hatched `StageOverlay`, `ui/stage/led_only.rs`).
4b. `CanvasTapPass` (spec 008, `src/render/canvas_tap.rs`) — tone-mapped 192×108 downsample of `warp_rt` (or `led_rt`, 4a) into an sRGB-matched tap texture + `copy_texture_to_buffer` into a 3-slot async readback ring (`map_buffer_on_submit`); consumed by `tick_rig` via `collect()` (`device.poll(PollType::Poll)`, never `Wait`); never `unmap` a slot that isn't `Mapped`; `rebind` on `warp_rt` resize. The downsample is a **chain** of ~2× reduce steps (`plan_chain`, T1.11 — 1080p goes `960×540 → 480×270 → 192×108`), each four compile-time bilinear taps into a linear `Rgba16Float` intermediate, master tone applied in the final step only. Do not collapse it back to one pass: a 192×108 target is too few fragments to hide a long per-fragment sample loop (measured 1010 µs → 74 µs at 720p). Do not let a reduce step drop below 2× either — a bilinear tap straddles two source texels, so a sub-2× step smears the hard edges `tests/golden/canvas_tap.png` pins.
5. `GammaPipeline` master pass.
6. Optional `OverlayPipeline` editor chrome (`O` toggles).

Effects are an **enum** (`Effect::{Color, Tint, Blur, Transform, External, Treatment, Feedback, LightTrail}` — `src/effects/mod.rs`), not trait objects. `Treatment` is the 007 Look-chain node (the six `RenderCtx` context fields above exist for it); `Feedback` is the PCleanup.1.4 trails pass; `LightTrail` is 005's SDF pass. Adding a variant without updating the renderer fails at compile time — preserve this property; do not move to dyn dispatch.

## Pattern layers (spec 009 Phase 2) — `src/render/patterns/`

`LayerKind::Pattern` is a GPU generative layer. **Authors never touch bindings**: a pattern is one WGSL function `fn pattern(p: PatternIn) -> vec4<f32>` (premultiplied, linear light) plus `// @pattern` / `@description` / `@param` / `@palette` line annotations. `assemble::assemble_pattern` concatenates `prelude.wgsl` + the file + `entry.wgsl`; the prelude owns the whole contract (`@group(0)`: 128-byte `PatternUniform` at 0, the layer's 256×2 sRGB palette at 1, sampler at 2), so validation is "does `pattern` exist with this signature".

- **Add a built-in = add a `.wgsl` file** in `src/render/shaders/patterns/`. `build.rs`'s second loop (skips `prelude`/`entry` by name) validates the assembled source with naga and writes `${OUT_DIR}/pattern_builtins.rs`; the registry test checks unique ids and that `@palette` exists; `tests/pattern_gpu.rs::builtin_pattern_goldens` fails until you run `UPDATE_GOLDEN=1` and eyeball `tests/golden/pattern_<id>.png` (add a README row). No Rust edits.
- **The prelude library is a port of `rig/effects/shared`** (`stage_uv`/`polar`/`kaleido`, `noise3`/`fbm3`/`circle_noise`, `soft_edge`, `phase`, `hash_u32`). Change one side, change both: `prelude_library_matches_cpu_on_64_points` (1e-3, hashes bit-exact) and `amber_swirl_gpu_matches_cpu` (≤ 4/255 at 192×108) pin them. `noise3` in WGSL factors the nested hash (14 hashes, not 24) and picks gradients branch-free — same values, keep it that way.
- **Uniform layout is pinned three ways**: WGSL struct ↔ `assemble::PATTERN_UNIFORM_LAYOUT` (checked by `build.rs` against naga's layout) ↔ `#[repr(C)] PatternUniform` (offset test). Add a field in all three or none.
- **Palette texture rows**: row 0 = `sample_clamped(i/255)` for `palette()` (ramps; `t = 1` is the last stop, never the wrap), row 1 = `sample(i/256)` for `palette_wrap()` (manual `textureLoad` + wrapping neighbour lerp). Sampling row 0 at `y = 0.25` with the linear sampler never bleeds row 1. Sampling decodes sRGB → linear, the sRGB target re-encodes, so a palette byte round-trips (F2); brightness multipliers are linear and not byte-equal to CPU `scale_rgb`.
- **Stateless by design**: the uniform has time, not accumulated phase. `time` is the show clock's **musical** time (009-T5.1: paused / speed-scaled / tap-anchored inside `Clock::elapsed`, re-anchored on every change, so a show-level speed change never jumps). A *per-layer* audio-driven speed still would (time · Δspeed) — drive brightness/offset with audio instead (`energy_swirl`); a per-layer accumulated phase is not in 009.
- **Params are `Modulator`s (v19, 009-T5.4a)**: `PatternDef::param_array_mod(params, frame.time, frame.bpm)` resolves them straight into the 16 slots (no allocation); `choices=` params arrive rounded.
- **Per-layer state**: `PatternPipelines` caches one pipeline per `pattern_id` (rebuilt when the registry `revision` changes — Phase 3 hot reload hooks here); `PatternLayerGpu` is per layer (uniform + palette + bind group), so two layers on one pattern never share params. The Pattern arm is `render_pattern_layer` in `app.rs`, writing `LayerState.fx_texture`, then the normal Look chain → warp → composite. Every Pattern layer gets a `LayerState` even when its id is unknown (renders transparent; F15).
- **User patterns (Phase 3, `user.rs` / `validate.rs`)**: folder → debouncer → worker thread (`validate_pattern`: manifest, naga parse of prelude+user, the F6 contract check on the IR, then full parse+validate; errors mapped to user-file lines, anything outside the user file is `contract:`) → channel → `UserPatternHost::poll/apply` on the render thread in `EditingState::tick_user_patterns`, **before** the frame. `apply` builds the pipeline first (`PatternPipelines::build_pipeline`, the one place pipelines are created: `Validation` + `Internal` error scopes, popped inner-first via `pollster`) and only then registers the def, so the registry and the cache both keep the last good version on failure. `ensure` never retries a failed revision (`EnsureError.fresh_failure`). Revisions come from one registry-wide counter — never reused, even after remove + re-add. Registry write locks are only taken outside UI/render borrows (same thread; a held read guard would deadlock). The startup scan registers user files **without** the GPU before the project audit (`ensure_user_patterns_loaded`); `prebuild` builds them on the first tick. Reloads freeze while `is_go_live || workspace == Perform` (derived per frame, F12). Nothing on this path may panic (release-show aborts).
- **Uncaptured errors (T3.0)**: `gpu_errors::install(&device)` on every device — app and every test harness. Without it wgpu's default handler panics.
- **Timing (T3.4b)**: `PatternTimer` exists only when the device has `TIMESTAMP_QUERY` (requested only if the adapter offers it); resolves in its own submit after the frame (same-encoder resolve read stale end writes on this hardware), 3-slot async ring, never waits.
- Perf: `perf_four_pattern_layers_within_budget` (four Pattern layers at 1280×720, p99 ≤ 16.6 ms). The perf gates share a single-slot nextest test group (`.config/nextest.toml`) — they measure each other when run in parallel.

## Frame pacing when nothing presents (009 Phase 5)

`Poll` + a redraw request every tick is only throttled by the swapchain. An occluded surface (display asleep, other Space, minimised) returns `Occluded` at once and Freeze acquires nothing, so the loop used to spin at ~200 Hz and starve the canvas-tap ring. `OutputWindow.acquired` (set on every `Success` acquire — `acquire_frame` and `Renderer::render_frame`; cleared by output 0 at frame start) feeds `show_day::frame_pacer::FramePacer`: when no output acquired, `about_to_wait` sets `WaitUntil(last + 16.7 ms)` instead of requesting redraws. Passes 1–4, `tick_rig` and Art-Net keep running at 60 Hz; the first successful acquire returns to vsync. A new acquire site must set `acquired`, or the pacer treats that output as dark.

## Show-day frame wrapper — do not bypass

`crate::show_day::panic_restore::run_frame_assert_unwind_safe` wraps every render frame so a panic in a layer effect or shader handler becomes `RenderError::RenderPanic` instead of unwinding the event loop. A event-day panic must drop one frame, not crash the projector. Refactors that bypass the wrapper must explicitly re-establish the invariant. The unit test `render_panic_does_not_propagate` exists specifically to catch refactors that lose this.

## `warp_rt_view` as the egui thumbnail surface (V31.8.1)

After pass 4 above, `warp_rt_view` is pixel-equivalent to projector output. `register_scene_preview` (in `src/app.rs`) registers this view with the control window's egui renderer (`FilterMode::Linear`) so egui can draw it at any size. This is **the single source of truth** for both the Scene tab and the V31.8.2 top-chrome thumbnail — no extra blit or downsampled texture is needed; egui's sampler handles downsampling at draw time. The registration is re-run after every `resize_m5_gpu` (the texture is recreated on resize).

Unlike `warp_rt` itself (pre-gamma), the `CanvasTapPass` tap (4b, above) holds *master-tone-applied* bytes — it runs the project's gamma/brightness/contrast cascade before writing its texture, so a `CanvasSample` rig fixture sees the same colours the projector will show, not the linear pre-gamma canvas. See `EditingState::scene_texture_id` for the full consumer contract.

## Build-time WGSL validation

`build.rs` runs naga `parse_str` + `Validator` over every `.wgsl` in `src/render/shaders/` during `cargo build`. A broken shader fails the build instead of crashing the renderer at startup. Editing a `.wgsl` triggers a rebuild via `cargo:rerun-if-changed`. Do not skip validation by switching to `include_str!` without naga — runtime shader-compile errors in wgpu 29 surface asynchronously via `device.on_uncaptured_error`, not as a synchronous `Result`, and would land at the worst possible moment.
