# `src/project/` — schema, scene snapshots, v3 mutations

Load-bearing invariants live here. These are silent-corruption traps, not stylistic preferences — read this before editing.

## Scene snapshots (`mod.rs`)

- `Project::save` writes via temp file + atomic `rename` (Unix-atomic; a future Windows port will need `MoveFileExW` with `MOVEFILE_REPLACE_EXISTING`).
- `snapshot(&project)` is the lossless `serde_json::Value` form used for scene slots.
- **`restore_scene` ≠ `restore`.** `restore_scene` preserves `project.scenes`, `project.crossfade_duration_s` and `project.schema_version`; `restore` overwrites them. The first two are session-level state — a naïve restore wipes the slot list and surprises the operator mid-show. `schema_version` describes the *file*: a cue snapshot is a whole-project blob frozen at the version it was saved at, and `restore_scene` never migrates it (see the v14 → v15 note below), so letting the snapshot's stamp win rewinds the live project's version number and the operator's next save writes an old version onto current-shaped content (008-T1.10). Regression tests guard all three: `recall_preserves_other_slots`, `restore_scene_preserves_crossfade_duration`, `restore_scene_preserves_schema_version`, plus the end-to-end `tests/demo_media.rs::v14_canvas_sample_project_with_a_cue_loads_recalls_and_resaves_at_v15`. Do not "simplify" by collapsing the two functions.
- `interpolate(a, b, t)` blends snapshots field-by-field: numbers blend linearly, equal-length arrays/objects recurse, everything else snaps at `t = 0.5` (so categorical changes like `BlendMode::Normal -> Add` flip cleanly).
- `interpolate` is only safe when **`snapshots_share_layer_topology(a, b)` returns true**. Structural mismatches (different layer counts, different `kind` per index) must snap instantly so per-layer GPU state stays consistent with `project.layers`. Any new code path that interpolates between snapshots must gate on this function.

## v3: typed mutations + undo (`command.rs`, `undo.rs`)

**V31.3.2 (landed) — all `Mutation` variants use `ReverseStorage`**. Pattern (A) — enum-of-structs: each `Mutation` variant has a payload struct implementing the `ReverseStorage` trait (see `command.rs`). The three rules below are now enforced at the type level — a new symmetric variant won't compile until its `impl ReverseStorage` is written. A `compile_fail` doctest on `ReverseStorage` itself (in `command.rs`) demonstrates the trait-bound enforcement using the real symbol (run with `cargo test --doc`).

**Asymmetric exception:** `AddLayer`, `RemoveLayer`, `AddLayerMaskVertex`, and `RemoveLayerMaskVertex` are intentionally kept as inline match arms in `Mutation::apply` (not wrapped in `ReverseStorage` structs). Their Reverse crosses variant boundaries (e.g. `AddLayer`'s reverse is `RemoveLayer`), making `fn apply(self, …) -> Self` impossible without changing the trait signature to return `Mutation`, which would defeat the per-variant compile-time guarantee. These four are the documented exceptions.

The undo system has three **mandatory Reverse-storage rules**. Get them wrong and projects silently corrupt on undo. The proptest harness (`project::command::tests::proptest_round_trip`) is the runtime safety net, but it cannot enumerate every future variant — adding a new `Mutation` variant means re-applying these rules by hand:

1. **Whole-enum Reverse.** Variant replacements (`Modulator`, `BlendMode`, `Effect`, `LayerKind`, `FitMode`) store the *full* old enum value, not just the field that "looks" different. Variant-replacement loses unrelated fields silently otherwise.

2. **Effects-Vec Reverse.** Anything touching `LayerConfig.effects` snapshots the entire `Vec<EffectNode>`, not just the changed node. Reason: the `mutate_transform_effect` helper in `windows/scene_editor.rs` *appends* `EffectNode { enabled: true, effect: Effect::Transform {…} }` to layers that don't have one — a per-field Reverse would leave a stray node on undo.

3. **Snapshot Reverse.** Scene recall and crossfade tick replace the entire project from a `serde_json::Value`. They emit `Mutation::ApplyProjectSnapshot { new, old, non_undoable }`. Crossfade ticks fire ~60×/s and **must** set `non_undoable: true` so they never enter the user-facing undo stack.

Every `Mutation::apply` opens with a `debug_assert!` that the carried `old` value matches the project's *current* state — stale Reverse panics in test/debug builds, compiles out in release. Use `Project::set_*_mutation(...)` constructors when migrating UI call sites (T-003-T1.18+); they capture `old` automatically so contributors can't forget to snapshot the pre-mutation state.

## Mesh coherence — `warp.grid` mirrors `bezier_mesh.anchors` (007-T3.1)

A layer's placement exists in **two representations**, and only one of them renders:

- **`bezier_mesh` is render-authoritative.** `WarpRenderer::sync_from_layer` (`src/render/warp.rs`) tessellates `bezier_mesh` whenever it is `Some` — which is *always*, post-`migrate_v9_to_v10`.
- **`warp.grid` is a derived mirror.** Legacy readers still consult it: mask hit-testing, `snapshots_share_layer_topology`, `project::audit`'s `DegenerateLayerWarp`, thumbnails, the stage overlay's grid lines.

Between v10 and 007-T3.1 they drifted: the corner-pin drag wrote `warp.grid` only, so **corner-pin warping was a visual no-op**. Every writer must now move both. The rules:

1. **Per-corner writes go through `LayerConfig::set_mesh_corner(r, c, pos)`.** It writes `warp.grid[r][c]` *and* `bezier_mesh.anchors[r][c]`. Used by the live drag (`windows/scene_editor.rs`), the arrow nudge (`ui/stage/mod.rs`), and `SetLayerWarpCorner::apply`. `MoveBezierAnchor::apply` mirrors the same way (it additionally propagates that anchor's tangent handles rigidly).
2. **Whole-mesh replacements carry both sides in their Reverse.** `ResetLayerWarpMesh` and `SetLayerWarpDimensions` carry `new_bezier` / `old_bezier`; `ResetLayerBezierMesh` carries `new_warp` / `old_warp`; `TransformLayerMesh` carries a whole `MeshSnapshot` (both). **Do not derive the counterpart inside `apply`** — a derived redo would rebuild a mesh whose handles the operator may have authored since, breaking bit-exact round-trips.
3. **`Project::mesh_is_coherent(layer_idx)` is the invariant.** Every mesh mutation's `apply` closes with a `debug_assert!` on it, and the proptest harness (`every_mutation_leaves_the_mesh_coherent`) re-checks every layer after every generated mutation *and* every undo.

**Index correspondence.** `migrate_v9_to_v10_bezier_mesh` copies `warp.grid` verbatim into `anchors` and sets `rows`/`cols` identically, so the correspondence is the identity map at every index — `anchors[r][c] == grid[r][c]` for all `r`, `c`, interior points included. There is no resampling in either direction.

**Load-time repair.** `migrate::migrate_v14_fixup_mesh_coherence(&mut Project)` runs from `Project::load` *after* deserialisation, on every version including the `v == CURRENT_SCHEMA_VERSION` fast path — this repair is a typed post-deserialise fixup, not a JSON-level migration step, so it isn't tied to any particular schema number and keeps running unconditionally regardless of later version bumps (see the v14 → v15 bullet below for the kind of change that *does* need a JSON-level step). Idempotent. Two branches — a *straight* stale mesh loses to the dragged grid (`BezierMesh::from_grid`), authored curvature wins and mirrors itself into the grid.

## Derived warp kind — there is no `warp_kind` field

`BezierMesh::is_straight()` decides corner-pin vs Bezier: a mesh whose tangent handles are all `None`, or all within `STRAIGHT_EPS` of their straight positions, *is* a corner-pin mesh (the Coons patch degenerates to bilinear — see `build_bezier_vertices`'s `cell_degenerate` fast path). `LayerConfig::warp_kind()` returns that as a `WarpKind`.

A stored `warp_kind` field was deliberately rejected: it could only ever disagree with the geometry it claims to describe, which is the same class of bug as the `warp.grid` / `anchors` drift above. The Geometry section's `Corner-pin ↔ Bezier` toggle is therefore asymmetric — *to Bezier* only arms a session flag (`SceneEditorState::bezier_edit`), *to Corner-pin* confirms and then pushes a `TransformLayerMesh` holding a `straighten()`ed mesh.

**Handle-slot semantics (a trap).** `handles_h[r][c]` serves *two* roles: the outbound (`P1`) control point of the edge `c → c+1` **and** the inbound (`P2`) control point of the edge `c-1 → c`. For an interior column these two straight positions differ, so `BezierMesh::straight_h` defines the canonical value by the outbound role (falling back to inbound at the last column) and `straighten()` writes `None`, which the tessellator reads as straight in *both* roles. Prefer `None` over an explicit straight coordinate anywhere you can.

## Command vs Mutation — do not collapse

`controls::Command` (an input event from keyboard / MIDI / OSC) and `project::command::Mutation` (a typed project state transition) are **deliberately separate** during the v3 migration. Input events are session-scoped side-effects; mutations are project-scoped reversible state changes. They will converge in a later refactor — do not pre-empt it without a written plan.

## Schema additions

- Numeric fields default through serde; if a new optional field is added with a non-zero "identity" value (e.g. scale = 1.0, not 0.0), set the serde default explicitly. The repo has been bitten by `transform.scale = [0.0, 0.0]` collapsing layers to invisible; defaults need to round-trip to identity, not zero.
- Bump `CURRENT_SCHEMA_VERSION` and add a step to `migrate.rs` for any breaking change. Old projects must continue to load.
- **v5 → v6 (V31.2.1):** Replaced `output_monitor_index: usize` with `output_target: OutputTarget { uuid: Option<String>, fallback_index: usize }` for portable monitor matching. UUID capture lands in V31.2.3; loader UUID-then-index resolution lands in V31.2.2. All call sites currently read `output_target.fallback_index`, preserving v5 behaviour.
- **v14 → v15 (008-T1.2):** `FixtureContent::CanvasSample` gained a `params: HashMap<String, f32>` payload (LED tap tone/geometry controls), so its externally-tagged JSON form changed from the bare string `"CanvasSample"` to the object `{"CanvasSample": {"params": {...}}}`. `migrate_v14_to_v15_canvas_sample_params` rewrites both `rig.fixtures[*].content` **and** every `cues[*].snapshot.rig.fixtures[*].content` — cue snapshots are whole-project JSON blobs that `restore_scene` deserialises directly, without running `migrate()` (see "Scene snapshots" above), so a snapshot saved under the old string form would otherwise fail to deserialise forever once the typed enum stops accepting it. Idempotent (object-shaped content is left alone); `Solid`/`Effect` were never bare strings, so they're untouched.
