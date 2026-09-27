//! Schema-version migration registry. Even when only v1 exists, the entry
//! point exists so v2 is a one-function add, not a refactor.

use serde_json::Value;

use super::ProjectError;
use super::schema::CURRENT_SCHEMA_VERSION;

/// Side-channel signal returned alongside the migrated value so callers
/// can populate `Project.transient_audit_signals` after deserialise.
/// Migration runs on `serde_json::Value` (before typed-deserialise) so
/// the side-channel can't be embedded in the typed struct itself.
#[derive(Debug, Default, Clone)]
pub struct MigrationOutcome {
    /// Number of `Project.warps` entries the v3 → v4 step consolidated
    /// onto per-layer warps. `0` for v4-native projects; `1` for the
    /// common case (no audit finding); `> 1` triggers the
    /// `MultipleWarpsConsolidated` finding (T3.0d).
    pub previous_warp_count: usize,
}

/// Whether the v15 → v16 step migrates cue snapshots through the chain.
/// `Migrate` for a real project file; `Skip` for a snapshot being migrated
/// on behalf of its parent, so the walk stops at depth 1 (a snapshot's own
/// nested `cues` are never restored — `restore_scene` keeps the live list —
/// and they grow with every save).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum SnapshotPolicy {
    Migrate,
    Skip,
}

pub fn migrate(value: Value) -> Result<(Value, MigrationOutcome), ProjectError> {
    migrate_with(value, SnapshotPolicy::Migrate)
}

fn migrate_with(
    mut value: Value,
    snapshots: SnapshotPolicy,
) -> Result<(Value, MigrationOutcome), ProjectError> {
    let version = value
        .get("schema_version")
        .and_then(|v| v.as_u64())
        .unwrap_or(0) as u32;
    let mut outcome = MigrationOutcome::default();

    // P1.4.2 — always-on field normalisation. Runs before the
    // version-gated migrations and on the no-migration-needed path so
    // saves that already match `CURRENT_SCHEMA_VERSION` but were
    // written with an older field name (here: Video.loop_seamless) get
    // converted to the new field name (Video.loop_mode) before serde
    // parses the typed struct. This avoids bumping the schema version
    // for a strictly additive rename.
    normalize_video_loop_mode(&mut value);

    match version {
        v if v == CURRENT_SCHEMA_VERSION => Ok((value, outcome)),
        // v0 (no field) and v1 are bit-compatible with v2 — only difference is
        // additive `Effect::External` (T-M7-07) which old files don't use.
        // v2 → v3 needs structural migration: each layer's flat `svg_path`
        // field becomes nested under `kind: { Svg: { svg_path } }` (T-M8-01).
        // v3 → v4 (T3.0a) copies the project-level `warps[0]` onto each
        // layer's new `warp` field. `Project.warps` is preserved during
        // T3.0a so the renderer + audit + mutations keep compiling; T3.0b
        // deletes it once the render graph reads per-layer warps.
        0..=20 => {
            if version <= 2 {
                migrate_v2_to_v3_layers(&mut value);
            }
            if version <= 3 {
                migrate_v3_to_v4_per_layer_warp(&mut value, &mut outcome);
            }
            if version <= 4 {
                migrate_v4_to_v5_warp_as_placement(&mut value);
            }
            if version <= 5 {
                migrate_v5_to_v6_output_target(&mut value);
            }
            // v6 → v7 (P0.1.2 + P0.7.1):
            //   • Adds `OutputTarget.rgb_matrix` (identity default via serde).
            //   • Adds `LayerKind::Video / FxLayer / Ndi` placeholder
            //     variants for W4 / W5 / W6.
            //   • **Renames `output_target: OutputTarget` →
            //     `output_targets: Vec<OutputTarget>`.** Wraps the
            //     prior singular value into a single-element vec so
            //     v6 projects load with a non-empty vec — the schema
            //     invariant `Project::primary_output_target()` relies
            //     on. Defensive: if `output_target` is missing, the
            //     serde default for `output_targets` populates a
            //     fresh single-element vec.
            if version <= 6 {
                migrate_v6_to_v7_output_targets(&mut value);
            }
            // v7 → v8 (P3.2.2):
            //   • Adds `WarpMesh.zone_role: null` to every layer's warp
            //     object that lacks it. Technically a no-op for serde
            //     (the field defaults to None), but the explicit migration
            //     step lets audit tooling report "migrated from v7" and
            //     future phases reason about when zone_role first appeared.
            if version <= 7 {
                migrate_v7_to_v8_zone_role(&mut value);
            }
            // v8 → v9 (P6.2.3):
            //   • Renames `scenes` → `cues` in the JSON object.
            //   • Injects identity defaults for all new Cue timing fields:
            //     `in_time_s: 0.0`, `hold_time_s: null`, `out_time_s: 0.0`,
            //     `fire_mode: "GoOnTrigger"`, `bpm_quantize: "Off"`,
            //     `timecode_trigger: null`, and all binding fields: null.
            //   • Projects saved with v9's `cues` key load correctly via
            //     the `#[serde(alias = "scenes")]` attribute without this
            //     migration; the step is present so saved files are written
            //     with `cues` going forward and future tooling can detect
            //     the version where cuelist timing was first supported.
            if version <= 8 {
                migrate_v8_to_v9_scenes_to_cues(&mut value);
            }
            // v9 → v10 (P7.3.1):
            //   • Adds `LayerConfig.bezier_mesh` by converting each layer's
            //     existing `warp` grid into a `BezierMesh` with all handles
            //     `None` (bilinear-equivalent). Existing `warp` field is
            //     preserved for backward-compat rendering; `bezier_mesh` is
            //     `Some` for migrated projects and drives the Bezier render
            //     path once P7.3.2 wires it.
            if version <= 9 {
                migrate_v9_to_v10_bezier_mesh(&mut value);
            }
            // v10 → v11 (P7.4.1):
            //   • Adds `LayerConfig.mask_graph` by converting each layer's
            //     `bezier_mesh.mask_polygon` + `bezier_mesh.mask_feather`
            //     (or `warp.mask_polygon` + `warp.mask_feather` for layers
            //     without a `bezier_mesh`) into a single-node `MaskGraph`.
            //   • `bezier_mesh.mask_polygon` and `bezier_mesh.mask_feather`
            //     are left in place for backward compat but are superseded
            //     by `mask_graph` for rendering.
            if version <= 10 {
                migrate_v10_to_v11_mask_graph(&mut value);
            }
            // v11 → v12 (004-T1.3/T1.4):
            //   • Drops `LayerConfig.treatment` — the optional Treatment
            //     object is folded into the per-layer `effects` chain as the
            //     first element (if `preset_id` is non-empty).
            //   • Each existing `effects[i]` plain-effect is wrapped in
            //     `{"enabled": true, "effect": <old>}` (EffectNode shape).
            if version <= 11 {
                migrate_v11_to_v12_fold_treatment_into_effects(&mut value);
            }
            // v12 → v13 (005-T2.1):
            //   • No structural change. The version step is reserved for the
            //     upcoming `Effect::LightTrail` variant (005-T2.2+) so that
            //     future readers can detect when LightTrail first appeared.
            //   • No data transformation needed: projects without a
            //     `LightTrail` effect node are fully compatible with v13.
            if version <= 12 {
                migrate_v12_to_v13_noop(&mut value);
            }
            // v13 → v14 (007-T0.3):
            //   • Adds `Project.rig: Rig { universes: [], fixtures: [] }` when
            //     absent — the new LED-rig data model (spec §2, §5). Purely
            //     additive: `LayerConfig.name: Option<String>` also lands at
            //     this version but needs no migration step (missing key
            //     deserialises to `None` via `#[serde(default)]`).
            if version <= 13 {
                migrate_v13_to_v14_rig(&mut value);
            }
            // v14 → v15 (008-T1.2):
            //   • `FixtureContent::CanvasSample` gained a `params` payload,
            //     so its externally-tagged JSON form changed from the bare
            //     string `"CanvasSample"` to the object
            //     `{"CanvasSample": {"params": {}}}`. Rewrites both the
            //     live rig and every cue snapshot (see the function doc —
            //     `restore_scene` never calls `migrate()`).
            if version <= 14 {
                migrate_v14_to_v15_canvas_sample_params(&mut value);
            }
            // v15 → v16 (009-T1.5):
            //   • `Patch.transfer: Transfer { gamma }` — LED transfer curve
            //     at pack time. Written as identity (`gamma 1.0`) on every
            //     existing fixture so migrated shows keep their exact DMX
            //     bytes; only fixtures created afterwards get 2.2.
            //   • First step whose cue-snapshot half runs through the chain
            //     itself instead of a hand patch (008-T1.10's open defect).
            if version <= 15 {
                migrate_v15_to_v16_patch_transfer(&mut value, snapshots);
            }
            // v16 → v17 (009-T2.3): `LayerKind::Pattern` — a new variant
            // of an externally-tagged enum, so no existing JSON changes
            // shape and there is nothing to rewrite (live layers or cue
            // snapshots). The step exists so a v17 file is refused by an
            // older build (`UnsupportedVersion`) instead of failing deep in
            // serde on the unknown `Pattern` tag.
            // v17 → v18 (009-T4.1, spec D9): `LayerConfig.outputs:
            //   LayerOutputs { projector, leds }`, written as both-on
            //   (identity) on every layer of the live project and of every
            //   cue snapshot (through the chain, depth 1, like v16).
            if version <= 17 {
                migrate_v17_to_v18_layer_outputs(&mut value, snapshots);
            }
            // v18 → v19 (009-T5.4a): `LayerKind::Pattern.params` and
            //   `FixtureContent::Effect.params` become `Modulator` maps —
            //   every bare number is rewritten `{"Static": x}`, on the live
            //   project and every cue snapshot (through the chain, depth 1).
            if version <= 18 {
                migrate_v18_to_v19_modulator_params(&mut value, snapshots);
            }
            // v19 → v20 (010-T0.3, spec 010 §A2): `FixtureKind::Rows` — a
            // new variant of an externally-tagged enum, so no existing JSON
            // changes shape and there is nothing to rewrite (live fixtures
            // or cue snapshots). Stamp-only, exactly like v16 → v17: the
            // step exists so an older build refuses a v20 file with
            // `UnsupportedVersion` instead of failing deep in serde on the
            // unknown `Rows` tag.
            // v20 → v21 (011-T3.2): `Cue.djlink_trigger` — a new
            //   `#[serde(default)]` field (`None`), live cues and cue
            //   snapshots alike. Stamp-only, for the same reason.
            value["schema_version"] = serde_json::json!(CURRENT_SCHEMA_VERSION);
            Ok((value, outcome))
        }
        v => Err(ProjectError::UnsupportedVersion(v)),
    }
}

/// 007-T3.1 — repair `warp.grid` ↔ `bezier_mesh.anchors` drift.
///
/// **No schema bump.** v14 stays v14: the drift is a *data* bug, not a
/// shape change, and projects written by an older 1.1 build carry the
/// current version number already — bumping to v15 would leave exactly
/// the affected files unmigrated. So this runs on the typed `Project`
/// after deserialisation, from `Project::load`, on every version
/// including the no-migration-needed fast path. It is idempotent: a
/// second run finds every layer coherent and changes nothing.
///
/// ## Which side wins
///
/// Between v10 and 007-T3.1, `WarpRenderer::sync_from_layer` rendered
/// `bezier_mesh` whenever it was `Some` (always, post-v10) while the
/// corner-pin drag wrote only `warp.grid`. So a drifted project has a
/// `warp.grid` the operator dragged and a `bezier_mesh` that never
/// moved. Two branches:
///
/// 1. **`bezier_mesh.is_straight()`** — the mesh carries no authored
///    curvature, so it holds no information the grid doesn't. The
///    operator's visible intent was the drag: rebuild `bezier_mesh`
///    from `warp.grid` via [`BezierMesh::from_grid`], preserving the
///    mask fields.
/// 2. **Otherwise** — the operator authored curvature through the
///    Bezier path; that is the richer, render-authoritative value.
///    Mirror `bezier_mesh.anchors` back into `warp.grid`.
///
/// Returns the number of layers repaired (`0` for a coherent project),
/// so tests and the audit can assert on it.
pub fn migrate_v14_fixup_mesh_coherence(project: &mut crate::project::schema::Project) -> usize {
    use crate::project::schema::BezierMesh;
    let mut repaired = 0usize;
    for layer in project.layers.iter_mut() {
        if layer.mesh_is_coherent() {
            continue;
        }
        let Some(bm) = layer.bezier_mesh.as_ref() else {
            continue;
        };
        if bm.is_straight() {
            // Branch 1 — the drag wins.
            let mut rebuilt = BezierMesh::from_grid(&layer.warp);
            // Mask data lives on the Bezier mesh from v10 onwards; keep
            // whatever the stale mesh carried rather than the warp's copy.
            rebuilt.mask_polygon = bm.mask_polygon.clone();
            rebuilt.mask_feather = bm.mask_feather;
            rebuilt.zone_role = bm.zone_role;
            layer.bezier_mesh = Some(rebuilt);
        } else {
            // Branch 2 — authored curvature wins.
            let bm = bm.clone();
            bm.mirror_into_grid(&mut layer.warp);
        }
        repaired += 1;
        debug_assert!(
            layer.mesh_is_coherent(),
            "migrate_v14_fixup_mesh_coherence left a layer incoherent",
        );
    }
    debug_assert!(
        (0..project.layers.len()).all(|i| project.mesh_is_coherent(i)),
        "migrate_v14_fixup_mesh_coherence must leave every layer coherent",
    );
    if repaired > 0 {
        tracing::info!(
            layers = repaired,
            "repaired warp.grid / bezier_mesh.anchors drift on load (007-T3.1)"
        );
    }
    repaired
}

/// P1.4.2 — convert the legacy `LayerKind::Video.loop_seamless: bool`
/// field to `loop_mode: "Loop" | "Once"`. Walks every layer; on any
/// Video variant that carries `loop_seamless`, the field is removed
/// and `loop_mode` is set to the matching enum variant. Idempotent
/// (subsequent calls find no `loop_seamless` and do nothing).
fn normalize_video_loop_mode(value: &mut Value) {
    let Some(layers) = value.get_mut("layers").and_then(|v| v.as_array_mut()) else {
        return;
    };
    for layer in layers.iter_mut() {
        let Some(kind) = layer.get_mut("kind") else {
            continue;
        };
        let Some(video) = kind.get_mut("Video").and_then(|v| v.as_object_mut()) else {
            continue;
        };
        if let Some(old) = video.remove("loop_seamless") {
            let variant = if old.as_bool().unwrap_or(true) {
                "Loop"
            } else {
                "Once"
            };
            // Don't overwrite a `loop_mode` that's already present
            // (some hand-edited project might carry both during a
            // half-applied edit; trust the new field).
            video
                .entry("loop_mode")
                .or_insert(Value::String(variant.into()));
        }
    }
}

// ---------------------------------------------------------------------------
// P6.2.3 — v8 → v9: rename `scenes` → `cues`, inject timing defaults.
// ---------------------------------------------------------------------------

/// P6.2.3 — Rename the `scenes` key to `cues` in the JSON object and
/// inject identity defaults for all Phase 6 timing fields that are absent.
///
/// The `#[serde(alias = "scenes")]` on `Project.cues` means old files still
/// load without this migration — the migration step ensures files saved after
/// v9 use `cues` and lets future tooling detect the version boundary.
fn migrate_v8_to_v9_scenes_to_cues(value: &mut Value) {
    let Some(obj) = value.as_object_mut() else {
        return;
    };
    // Rename `scenes` → `cues` if present.
    if let Some(scenes_val) = obj.remove("scenes") {
        obj.insert("cues".to_string(), scenes_val);
    }
    // Inject identity timing defaults into each cue entry.
    if let Some(Value::Array(cues)) = obj.get_mut("cues") {
        for cue in cues.iter_mut() {
            let Some(cue_obj) = cue.as_object_mut() else {
                continue;
            };
            cue_obj
                .entry("in_time_s")
                .or_insert(Value::Number(serde_json::Number::from_f64(0.0).unwrap()));
            cue_obj.entry("hold_time_s").or_insert(Value::Null);
            cue_obj
                .entry("out_time_s")
                .or_insert(Value::Number(serde_json::Number::from_f64(0.0).unwrap()));
            cue_obj
                .entry("fire_mode")
                .or_insert(Value::String("GoOnTrigger".into()));
            cue_obj
                .entry("bpm_quantize")
                .or_insert(Value::String("Off".into()));
            cue_obj.entry("timecode_trigger").or_insert(Value::Null);
            cue_obj.entry("in_time_binding").or_insert(Value::Null);
            cue_obj.entry("hold_binding").or_insert(Value::Null);
            cue_obj.entry("out_time_binding").or_insert(Value::Null);
            cue_obj.entry("in_time_osc").or_insert(Value::Null);
            cue_obj.entry("hold_osc").or_insert(Value::Null);
            cue_obj.entry("out_time_osc").or_insert(Value::Null);
        }
    }
}

// ---------------------------------------------------------------------------
// P7.3.1 — v9 → v10: add `bezier_mesh` from existing `warp` grid.
// ---------------------------------------------------------------------------

// ---------------------------------------------------------------------------
// P7.4.1 — v10 → v11: add `mask_graph` from existing mask_polygon fields.
// ---------------------------------------------------------------------------

/// P7.4.1 — For every layer, convert `bezier_mesh.mask_polygon` +
/// `bezier_mesh.mask_feather` (or `warp.mask_polygon` + `warp.mask_feather`
/// for layers without a `bezier_mesh`) into a single-node `MaskGraph`.
///
/// Idempotent: layers that already have a non-null `mask_graph` are skipped.
///
/// ## MaskGraph JSON layout
/// ```json
/// {
///   "nodes": [
///     { "kind": "Polygon", "points": <mask_polygon>, "feather": <mask_feather> }
///   ]
/// }
/// ```
fn migrate_v10_to_v11_mask_graph(value: &mut Value) {
    let Some(obj) = value.as_object_mut() else {
        return;
    };
    let Some(Value::Array(layers)) = obj.get_mut("layers") else {
        return;
    };
    for layer in layers.iter_mut() {
        let Some(layer_obj) = layer.as_object_mut() else {
            continue;
        };
        // Skip layers that already have a mask_graph (idempotent).
        if layer_obj.contains_key("mask_graph") && layer_obj["mask_graph"] != Value::Null {
            continue;
        }
        // Prefer mask data from `bezier_mesh` (populated by v9→v10); fall
        // back to `warp` for layers that somehow lack a `bezier_mesh`.
        let (mask_polygon, mask_feather) =
            if let Some(bm) = layer_obj.get("bezier_mesh").and_then(|v| v.as_object()) {
                (
                    bm.get("mask_polygon")
                        .cloned()
                        .unwrap_or(Value::Array(vec![])),
                    bm.get("mask_feather")
                        .cloned()
                        .unwrap_or(serde_json::json!(0.02)),
                )
            } else if let Some(warp) = layer_obj.get("warp").and_then(|v| v.as_object()) {
                (
                    warp.get("mask_polygon")
                        .cloned()
                        .unwrap_or(Value::Array(vec![])),
                    warp.get("mask_feather")
                        .cloned()
                        .unwrap_or(serde_json::json!(0.02)),
                )
            } else {
                (Value::Array(vec![]), serde_json::json!(0.02))
            };

        let mask_graph = serde_json::json!({
            "nodes": [
                {
                    "kind": "Polygon",
                    "points": mask_polygon,
                    "feather": mask_feather
                }
            ]
        });
        layer_obj.insert("mask_graph".to_string(), mask_graph);
    }
}

/// P7.3.1 — For every layer that has a `warp` object but no `bezier_mesh`,
/// synthesise a `BezierMesh` JSON value from the warp grid with all handles
/// `None`.  The existing `warp` field is preserved so the bilinear render path
/// keeps working; `bezier_mesh` becomes `Some` and the Bezier render path
/// (P7.3.2) dispatches on its presence.
///
/// ## BezierMesh JSON layout
/// ```json
/// {
///   "rows": <same as warp.rows>,
///   "cols": <same as warp.cols>,
///   "anchors": <same as warp.grid>,
///   "handles_h": <(rows+1) × (cols+1) nulls>,
///   "handles_v": <(rows+1) × (cols+1) nulls>,
///   "mask_polygon": <same as warp.mask_polygon>,
///   "mask_feather": <same as warp.mask_feather>,
///   "zone_role": <same as warp.zone_role>
/// }
/// ```
fn migrate_v9_to_v10_bezier_mesh(value: &mut Value) {
    let Some(obj) = value.as_object_mut() else {
        return;
    };
    let Some(Value::Array(layers)) = obj.get_mut("layers") else {
        return;
    };
    for layer in layers.iter_mut() {
        let Some(layer_obj) = layer.as_object_mut() else {
            continue;
        };
        // Skip layers that already have a bezier_mesh (idempotent).
        if layer_obj.contains_key("bezier_mesh") && layer_obj["bezier_mesh"] != Value::Null {
            continue;
        }
        // Only migrate layers that have a `warp` object.
        let Some(warp) = layer_obj.get("warp").cloned() else {
            continue;
        };
        let Some(warp_obj) = warp.as_object() else {
            continue;
        };

        let rows = warp_obj.get("rows").and_then(|v| v.as_u64()).unwrap_or(1) as usize;
        let cols = warp_obj.get("cols").and_then(|v| v.as_u64()).unwrap_or(1) as usize;
        let grid = warp_obj
            .get("grid")
            .cloned()
            .unwrap_or(Value::Array(vec![]));
        let mask_polygon = warp_obj
            .get("mask_polygon")
            .cloned()
            .unwrap_or(Value::Array(vec![]));
        let mask_feather = warp_obj
            .get("mask_feather")
            .cloned()
            .unwrap_or(serde_json::json!(0.02));
        let zone_role = warp_obj.get("zone_role").cloned().unwrap_or(Value::Null);

        // Build all-None handles: (rows+1) × (cols+1) nulls.
        let null_row: Vec<Value> = vec![Value::Null; cols + 1];
        let handles: Vec<Value> = vec![Value::Array(null_row); rows + 1];

        let bezier_mesh = serde_json::json!({
            "rows": rows,
            "cols": cols,
            "anchors": grid,
            "handles_h": handles.clone(),
            "handles_v": handles,
            "mask_polygon": mask_polygon,
            "mask_feather": mask_feather,
            "zone_role": zone_role,
        });
        layer_obj.insert("bezier_mesh".to_string(), bezier_mesh);
    }
}

/// Synthesize `LayerKind::Svg { svg_path }` for every v2 layer, removing the
/// old top-level `svg_path` field. v0/v1 layers also flow through this path:
/// at v0/v1 the same flat field existed, so the migration is identical.
/// Copy `Project.warps[0]` (or an identity warp) onto each layer's new
/// `warp` field, then drop the top-level `warps` array. Records the
/// original warp count in `outcome` so the audit pass (T3.0d) can fire
/// `MultipleWarpsConsolidated` exactly once when the migration was lossy
/// (M > 1 warps consolidated to N layers).
///
/// Also strips the per-warp `source_rect` field on copied warps —
/// schema v4 dropped it; serde silently ignores unknown fields, but
/// scrubbing keeps the migration output minimal.
fn migrate_v3_to_v4_per_layer_warp(value: &mut Value, outcome: &mut MigrationOutcome) {
    let Some(obj) = value.as_object_mut() else {
        return;
    };

    let mut template_warp: Value = obj
        .get("warps")
        .and_then(|w| w.as_array())
        .map(|warps| {
            outcome.previous_warp_count = warps.len();
            warps.first().cloned().unwrap_or_else(default_identity_warp)
        })
        .unwrap_or_else(default_identity_warp);
    if let Some(t) = template_warp.as_object_mut() {
        t.remove("source_rect");
    }

    if let Some(layers) = obj.get_mut("layers").and_then(|v| v.as_array_mut()) {
        for layer in layers.iter_mut() {
            let Some(layer_obj) = layer.as_object_mut() else {
                continue;
            };
            // Preserve a hand-edited per-layer warp if one is already present
            // (someone may have written a v4-shaped file by hand and tagged
            // it `schema_version: 3`).
            if !layer_obj.contains_key("warp") {
                layer_obj.insert("warp".into(), template_warp.clone());
            } else if let Some(w) = layer_obj.get_mut("warp").and_then(|v| v.as_object_mut()) {
                w.remove("source_rect");
            }
        }
    }

    obj.remove("warps");
}

/// JSON form of `WarpMesh::identity()` — kept inline so migrate doesn't
/// have to depend on serde-deriving the typed struct.
fn default_identity_warp() -> Value {
    serde_json::json!({
        "rows": 1,
        "cols": 1,
        "grid": [
            [[0.0, 0.0], [1.0, 0.0]],
            [[0.0, 1.0], [1.0, 1.0]]
        ],
        "mask_polygon": [],
        "mask_feather": 0.02,
    })
}

/// 003-T3.29 — migrate v4 projects to the warp-as-placement model.
///
/// Pre-v5: warp grid corners were in projector [0, 1]² space and the
/// layer's `Effect::Transform` did the placement. New layers default
/// to a full-canvas warp (corners at the projector edges) and the
/// operator sized them via the Transform effect — leaving the warp
/// handles disconnected from the visible layer.
///
/// Post-v5: the warp grid IS the layer's placement on the projector.
/// New layers default to a half-size centered quad. Existing v4
/// projects migrate by reading each layer's first `Effect::Transform`
/// and synthesising warp corners that reproduce the same on-screen
/// quad, then resetting the Transform's `translate`/`scale_*` to
/// identity. `rotate_deg` is preserved on the Transform because
/// rotating the warp's four corners introduces a small visual delta
/// (the corners rotate but the layer image inside still rotates via
/// the Transform); leaving rotate alone keeps the migration visually
/// stable.
///
/// Three cases (per the T3.29 spec):
///   1. Identity grid + non-identity translate / scale (all-static
///      modulators) → synthesise corners; reset translate / scale.
///   2. Identity grid + identity translate / scale → replace grid
///      with the half-size centered default so the operator sees
///      the new model immediately.
///   3. Non-identity grid OR animated translate / scale → leave
///      unchanged. Either the operator authored a custom warp
///      already, or the layer is animation-driven; either way we
///      don't second-guess.
fn migrate_v4_to_v5_warp_as_placement(value: &mut Value) {
    let Some(layers) = value
        .as_object_mut()
        .and_then(|o| o.get_mut("layers"))
        .and_then(|v| v.as_array_mut())
    else {
        return;
    };

    for layer in layers.iter_mut() {
        let Some(layer_obj) = layer.as_object_mut() else {
            continue;
        };
        if !warp_grid_is_full_canvas(layer_obj.get("warp")) {
            continue;
        }

        let placement = read_static_transform_placement(layer_obj.get("effects"));
        let new_grid = match placement {
            // Case 1: scaled / translated → synthesise from the placement.
            Some(p) if !p.is_identity() => placement_to_grid(p),
            // Case 2: identity transform → centered half-size default.
            _ => default_placement_grid(),
        };

        if let Some(warp_obj) = layer_obj.get_mut("warp").and_then(|v| v.as_object_mut()) {
            warp_obj.insert("grid".into(), new_grid);
        }

        // Reset translate + scale on the first static Effect::Transform.
        // Only when we actually consumed a placement (case 1) — case 2
        // leaves Transform alone (it was already identity).
        if matches!(placement, Some(p) if !p.is_identity()) {
            reset_transform_placement(layer_obj.get_mut("effects"));
        }
    }
}

/// `true` when the warp's grid is the full-canvas identity quad
/// `[[0,0],[1,0]],[[0,1],[1,1]]`. We tolerate float jitter at 1e-4
/// because v3 → v4 wrote integer corners.
fn warp_grid_is_full_canvas(warp: Option<&Value>) -> bool {
    let Some(grid) = warp.and_then(|w| w.get("grid")).and_then(|g| g.as_array()) else {
        return false;
    };
    if grid.len() != 2 {
        return false;
    }
    let expected: [[(f64, f64); 2]; 2] = [[(0.0, 0.0), (1.0, 0.0)], [(0.0, 1.0), (1.0, 1.0)]];
    for (r, row) in grid.iter().enumerate() {
        let Some(row_arr) = row.as_array() else {
            return false;
        };
        if row_arr.len() != 2 {
            return false;
        }
        for (c, vert) in row_arr.iter().enumerate() {
            let Some(arr) = vert.as_array() else {
                return false;
            };
            if arr.len() != 2 {
                return false;
            }
            let x = arr[0].as_f64().unwrap_or(f64::NAN);
            let y = arr[1].as_f64().unwrap_or(f64::NAN);
            let (ex, ey) = expected[r][c];
            if (x - ex).abs() > 1e-4 || (y - ey).abs() > 1e-4 {
                return false;
            }
        }
    }
    true
}

/// Static placement read off the first `Effect::Transform` in a layer's
/// effects array. `None` when the effect is absent or any modulator is
/// non-static (animation case — leave alone per the T3.29 spec).
#[derive(Clone, Copy)]
struct StaticPlacement {
    translate: [f32; 2],
    scale_x: f32,
    scale_y: f32,
}

impl StaticPlacement {
    fn is_identity(&self) -> bool {
        self.translate[0].abs() < 1e-6
            && self.translate[1].abs() < 1e-6
            && (self.scale_x - 1.0).abs() < 1e-6
            && (self.scale_y - 1.0).abs() < 1e-6
    }
}

fn read_static_transform_placement(effects: Option<&Value>) -> Option<StaticPlacement> {
    let effects = effects?.as_array()?;
    for eff in effects {
        let Some(t) = eff.get("Transform") else {
            continue;
        };
        // translate is `[f32; 2]` (not a Modulator) — read directly.
        let translate = t
            .get("translate")
            .and_then(|v| v.as_array())
            .and_then(|a| Some([a.first()?.as_f64()? as f32, a.get(1)?.as_f64()? as f32]))?;
        // scale_x / scale_y are Modulator enums; we only handle Static.
        let scale_x = static_modulator_value(t.get("scale_x"))?;
        let scale_y = static_modulator_value(t.get("scale_y"))?;
        return Some(StaticPlacement {
            translate,
            scale_x,
            scale_y,
        });
    }
    None
}

/// Read a `Static` modulator's f32 value. Returns `None` for any
/// non-Static variant so the migration falls through to "leave alone."
fn static_modulator_value(m: Option<&Value>) -> Option<f32> {
    let m = m?;
    // Modulator serializes as `{ "Static": <f32> }`. Other variants
    // serialize with their own keys (e.g. `{ "Sine": { … } }`).
    let s = m.get("Static")?;
    Some(s.as_f64()? as f32)
}

/// Convert `Effect::Transform`'s placement to a 2×2 warp grid.
/// `translate` is in the schema convention `[-1, 1]` (±1 = full screen
/// width/height); the layer's resulting bounding box in projector
/// `[0, 1]²` coords is `(0.5 + tx*0.5 ± 0.5*scale_x, 0.5 + ty*0.5 ±
/// 0.5*scale_y)`.
fn placement_to_grid(p: StaticPlacement) -> Value {
    let cx = 0.5 + p.translate[0] * 0.5;
    let cy = 0.5 + p.translate[1] * 0.5;
    let half_w = 0.5 * p.scale_x;
    let half_h = 0.5 * p.scale_y;
    let l = cx - half_w;
    let r = cx + half_w;
    let t = cy - half_h;
    let b = cy + half_h;
    serde_json::json!([[[l, t], [r, t]], [[l, b], [r, b]],])
}

/// JSON form of `WarpMesh::default_placement().grid` — half-size
/// centered quad used for case 2 of the migration.
fn default_placement_grid() -> Value {
    serde_json::json!([[[0.25, 0.25], [0.75, 0.25]], [[0.25, 0.75], [0.75, 0.75]],])
}

/// Reset the first `Effect::Transform`'s `translate` to `[0, 0]` and
/// `scale_x` / `scale_y` to `Static(1.0)`. `rotate_deg` is preserved.
/// No-op when no Transform effect is present or modulators are non-
/// static (the caller is expected to have gated on `read_static_…`).
fn reset_transform_placement(effects: Option<&mut Value>) {
    let Some(effects) = effects.and_then(|v| v.as_array_mut()) else {
        return;
    };
    for eff in effects.iter_mut() {
        let Some(t) = eff.get_mut("Transform") else {
            continue;
        };
        let Some(t_obj) = t.as_object_mut() else {
            continue;
        };
        t_obj.insert("translate".into(), serde_json::json!([0.0, 0.0]));
        t_obj.insert("scale_x".into(), serde_json::json!({ "Static": 1.0 }));
        t_obj.insert("scale_y".into(), serde_json::json!({ "Static": 1.0 }));
        return;
    }
}

/// P0.7.1 — migrate v6 projects to v7: replace the singular
/// `output_target: OutputTarget` with `output_targets:
/// Vec<OutputTarget>` (single-element wrap).
///
/// Defensive: if `output_target` is missing (already on v7 by some
/// other path, or malformed v6), serde's `default_output_targets`
/// populates a single default-target vec on deserialise.
fn migrate_v6_to_v7_output_targets(value: &mut Value) {
    let Some(obj) = value.as_object_mut() else {
        return;
    };
    let Some(legacy) = obj.remove("output_target") else {
        return;
    };
    obj.insert("output_targets".into(), Value::Array(vec![legacy]));
}

/// P3.2.2 — migrate v7 projects to v8: ensure every layer's `warp` object
/// has a `zone_role: null` key.
///
/// This migration is technically a no-op for serde — the `#[serde(default)]`
/// attribute on `WarpMesh.zone_role` already maps an absent key to `None`.
/// The explicit migration step ensures the audit log can report "migrated
/// from v7" and future tooling can reason about which version introduced
/// `zone_role`.
fn migrate_v7_to_v8_zone_role(value: &mut Value) {
    let Some(layers) = value.get_mut("layers").and_then(|v| v.as_array_mut()) else {
        return;
    };
    for layer in layers.iter_mut() {
        let Some(layer_obj) = layer.as_object_mut() else {
            continue;
        };
        let Some(warp) = layer_obj.get_mut("warp").and_then(|w| w.as_object_mut()) else {
            continue;
        };
        warp.entry("zone_role").or_insert(Value::Null);
    }
}

/// V31.2.1 — migrate v5 projects to v6: replace `output_monitor_index: usize`
/// with `output_target: { uuid: null, fallback_index: <prior index> }`.
///
/// Defensive: if `output_monitor_index` is missing (malformed v5 save),
/// defaults `fallback_index` to 0 and leaves the project loadable.
fn migrate_v5_to_v6_output_target(value: &mut Value) {
    let Some(obj) = value.as_object_mut() else {
        return;
    };
    let fallback_index = obj
        .remove("output_monitor_index")
        .and_then(|v| v.as_u64())
        .unwrap_or(0) as usize;
    obj.insert(
        "output_target".into(),
        serde_json::json!({
            "uuid": null,
            "fallback_index": fallback_index,
        }),
    );
}

fn migrate_v2_to_v3_layers(value: &mut Value) {
    let Some(layers) = value.get_mut("layers").and_then(|v| v.as_array_mut()) else {
        return;
    };
    for layer in layers.iter_mut() {
        let Some(obj) = layer.as_object_mut() else {
            continue;
        };
        // Already migrated (someone hand-edited a v3 file with `schema_version: 2`).
        if obj.contains_key("kind") {
            continue;
        }
        if let Some(svg_path) = obj.remove("svg_path") {
            obj.insert(
                "kind".into(),
                serde_json::json!({ "Svg": { "svg_path": svg_path } }),
            );
        }
    }
}

// ---------------------------------------------------------------------------
// 004-T1.4 — v11 → v12: fold `treatment` into `effects` as the first node
// ---------------------------------------------------------------------------

/// 004-T1.4 — Migrate a project from schema v11 to v12.
///
/// For each layer:
///   1. Read `treatment` (default `null`) and `effects` (default `[]`).
///   2. If `treatment` is an object with a non-empty `preset_id`, prepend
///      `{"enabled": true, "effect": {"Treatment": {"id": <preset_id>,
///      "params": <params or {}>, "overlay_path": <overlay_path or null>,
///      "collage_paths": <collage_paths or []>}}}` to the new effects vec.
///   3. Wrap each existing effect as `{"enabled": true, "effect": <existing>}`.
///   4. Replace `layer["effects"]` with the new vec; remove `layer["treatment"]`.
///
/// The migrator is disk-blind: it does not read any files referenced by
/// `overlay_path` or `collage_paths`. Missing or invalid paths are carried
/// verbatim into the EffectNode and will surface as audit findings at load time.
///
/// Idempotent on v12 input (effects already have the `enabled`/`effect` shape;
/// `treatment` key is absent; the step is a no-op).
fn migrate_v11_to_v12_fold_treatment_into_effects(value: &mut Value) {
    let Some(layers) = value.get_mut("layers").and_then(|v| v.as_array_mut()) else {
        return;
    };
    for layer in layers.iter_mut() {
        let Some(obj) = layer.as_object_mut() else {
            continue;
        };

        // Extract treatment (may be null, absent, or an object).
        let treatment = obj.remove("treatment").unwrap_or(Value::Null);

        // Extract existing effects array (may be absent → treat as empty).
        let old_effects = obj
            .remove("effects")
            .and_then(|v| if v.is_array() { Some(v) } else { None })
            .unwrap_or_else(|| Value::Array(vec![]));
        let old_effects_arr = old_effects.as_array().expect("checked above");

        let mut new_effects: Vec<Value> = Vec::new();

        // Step 2 — prepend Treatment node if treatment.preset_id is non-empty.
        if let Some(t_obj) = treatment.as_object() {
            let preset_id = t_obj
                .get("preset_id")
                .and_then(|v| v.as_str())
                .unwrap_or("");
            if !preset_id.is_empty() {
                let params = t_obj
                    .get("params")
                    .cloned()
                    .unwrap_or_else(|| serde_json::json!({}));
                let overlay_path = t_obj.get("overlay_path").cloned().unwrap_or(Value::Null);
                let collage_paths = t_obj
                    .get("collage_paths")
                    .cloned()
                    .unwrap_or_else(|| serde_json::json!([]));
                new_effects.push(serde_json::json!({
                    "enabled": true,
                    "effect": {
                        "Treatment": {
                            "id": preset_id,
                            "params": params,
                            "overlay_path": overlay_path,
                            "collage_paths": collage_paths
                        }
                    }
                }));
            }
        }

        // Step 3 — wrap each existing effect as EffectNode.
        // Skip effects that already look like EffectNode (have "enabled" + "effect" keys)
        // so the migration is idempotent on v12 projects that happen to round-trip through
        // this path.
        for eff in old_effects_arr {
            if eff.get("enabled").is_some() && eff.get("effect").is_some() {
                // Already in EffectNode shape — copy verbatim (idempotent path).
                new_effects.push(eff.clone());
            } else {
                new_effects.push(serde_json::json!({
                    "enabled": true,
                    "effect": eff
                }));
            }
        }

        obj.insert("effects".into(), Value::Array(new_effects));
        // `treatment` was already removed by obj.remove("treatment") above.
    }
}

// ---------------------------------------------------------------------------
// 005-T2.1 — v12 → v13: no-op version bump (reserved for LightTrail effect)
// ---------------------------------------------------------------------------

/// 005-T2.1 — No structural change.  The step registers the version boundary
/// so that `schema_version: 13` in a saved file unambiguously means "this
/// project was saved after the `Effect::LightTrail` variant was introduced
/// (005-T2.2+)".  Old v12 projects with no `LightTrail` nodes load without
/// any data transformation.
fn migrate_v12_to_v13_noop(_value: &mut Value) {
    // Intentionally empty.  The `schema_version` field is updated by the
    // caller (`migrate()`) after all step functions return.
}

/// 007-T0.3 — v13 → v14: adds `Project.rig` when absent.
///
/// Additive only: inserts `"rig": {"universes": [], "fixtures": []}` if the
/// key is missing (it always is, for any pre-v14 save). `LayerConfig.name`
/// needs no equivalent step here — it's `#[serde(default)]` on the typed
/// struct, so a missing `name` key on any layer object simply deserialises
/// to `None`, and `serde_json::Value` doesn't need to know about it.
fn migrate_v13_to_v14_rig(value: &mut Value) {
    let Some(obj) = value.as_object_mut() else {
        return;
    };
    obj.entry("rig")
        .or_insert_with(|| serde_json::json!({"universes": [], "fixtures": []}));
}

/// 008-T1.2 — v14 → v15: `FixtureContent::CanvasSample` gained a
/// `params: HashMap<String, f32>` payload (the LED tap's tone/geometry
/// controls), so its externally-tagged JSON form changed from the bare
/// string `"CanvasSample"` (unit variant) to the object
/// `{"CanvasSample": {"params": {}}}` (struct variant with a defaulted
/// field). `Solid` / `Effect` content was never a bare string — untouched.
///
/// Walks both:
///   - `rig.fixtures[*].content` (the live project), and
///   - `cues[*].snapshot.rig.fixtures[*].content` (every cue's whole-project
///     JSON snapshot).
///
/// The second walk is load-bearing: `restore_scene` (`src/project/mod.rs`)
/// deserialises a cue's snapshot `Value` directly, without ever calling
/// `migrate()` (scene snapshots are session-level, lossless serde_json
/// blobs — see `src/project/CLAUDE.md`). A snapshot saved before this
/// migration would otherwise still carry the bare string form forever and
/// fail to deserialise once the typed enum stops accepting it.
///
/// Idempotent: object-shaped content (already migrated, or freshly
/// authored) is left untouched by construction — only the bare-string form
/// matches.
fn migrate_v14_to_v15_canvas_sample_params(value: &mut Value) {
    rewrite_canvas_sample_fixtures(value);
    if let Some(cues) = value.get_mut("cues").and_then(Value::as_array_mut) {
        for cue in cues.iter_mut() {
            if let Some(snapshot) = cue.get_mut("snapshot") {
                rewrite_canvas_sample_fixtures(snapshot);
            }
        }
    }
}

/// 009-T1.5 — write `transfer: {"gamma": 1.0}` into every fixture's patch
/// that lacks one (live rig), and bring every top-level cue snapshot up to
/// date.
///
/// A snapshot that carries a `schema_version` runs through the real chain
/// ([`migrate_with`] with [`SnapshotPolicy::Skip`], so its own nested cues
/// are left alone); one without the field — or one the chain refuses (a
/// future version) — gets the same hand patch as the live rig, which is
/// what every earlier step did. Idempotent: a present `transfer` is kept.
fn migrate_v15_to_v16_patch_transfer(value: &mut Value, snapshots: SnapshotPolicy) {
    add_legacy_transfer(value);
    if snapshots == SnapshotPolicy::Skip {
        return;
    }
    let Some(cues) = value.get_mut("cues").and_then(Value::as_array_mut) else {
        return;
    };
    for cue in cues.iter_mut() {
        let Some(snapshot) = cue.get_mut("snapshot") else {
            continue;
        };
        if snapshot
            .get("schema_version")
            .and_then(Value::as_u64)
            .is_some()
        {
            let original = snapshot.clone();
            match migrate_with(snapshot.take(), SnapshotPolicy::Skip) {
                Ok((migrated, _)) => *snapshot = migrated,
                Err(_) => {
                    *snapshot = original;
                    add_legacy_transfer(snapshot);
                }
            }
        } else {
            add_legacy_transfer(snapshot);
        }
    }
}

/// 009-T4.1 — schema v17 → v18: write `outputs = {"projector": true,
/// "leds": true}` on every layer that lacks it, on the live project and on
/// every top-level cue snapshot.
///
/// The serde default is the same identity, so this is belt-and-braces for
/// the typed load; it exists so a saved v18 file states the field and so
/// cue snapshots carry the same shape as the live layers they will replace
/// (`restore_scene` deserialises them without `migrate()`). Snapshot
/// handling mirrors v15 → v16: a versioned snapshot runs through
/// `migrate_with(.., Skip)` (depth 1 — its own nested cues are left
/// alone), an unversioned one or one the chain refuses gets the hand
/// patch. Idempotent; an authored `outputs` object is never touched.
fn migrate_v17_to_v18_layer_outputs(value: &mut Value, snapshots: SnapshotPolicy) {
    add_default_layer_outputs(value);
    if snapshots == SnapshotPolicy::Skip {
        return;
    }
    let Some(cues) = value.get_mut("cues").and_then(Value::as_array_mut) else {
        return;
    };
    for cue in cues.iter_mut() {
        let Some(snapshot) = cue.get_mut("snapshot") else {
            continue;
        };
        if snapshot
            .get("schema_version")
            .and_then(Value::as_u64)
            .is_some()
        {
            let original = snapshot.clone();
            match migrate_with(snapshot.take(), SnapshotPolicy::Skip) {
                Ok((migrated, _)) => *snapshot = migrated,
                Err(_) => {
                    *snapshot = original;
                    add_default_layer_outputs(snapshot);
                }
            }
        } else {
            add_default_layer_outputs(snapshot);
        }
    }
}

/// 009-T5.4a — schema v18 → v19: every bare-number value in a Pattern
/// layer's `params` and in a strip effect's (`FixtureContent::Effect`)
/// `params` becomes `{"Static": x}` — the externally-tagged
/// `Modulator::Static` — on the live project and on every top-level cue
/// snapshot.
///
/// The typed load also accepts a bare number (`mod_params_serde`), so this
/// is the canonicalising half: a saved v19 file and its cue snapshots carry
/// one shape, and `interpolate` blends `{"Static": a}` → `{"Static": b}`
/// like any number. Written as an `f64` JSON number so an integer-looking
/// v18 value (`2`) still blends instead of snapping. Snapshot handling
/// mirrors v15 → v16 / v17 → v18 (versioned → `migrate_with(.., Skip)`, else
/// hand patch). Idempotent: object-shaped values are left alone, and so is
/// every other params map (`FxLayer`, `Treatment`, `CanvasSample` stay
/// plain `f32`).
fn migrate_v18_to_v19_modulator_params(value: &mut Value, snapshots: SnapshotPolicy) {
    wrap_static_params(value);
    if snapshots == SnapshotPolicy::Skip {
        return;
    }
    let Some(cues) = value.get_mut("cues").and_then(Value::as_array_mut) else {
        return;
    };
    for cue in cues.iter_mut() {
        let Some(snapshot) = cue.get_mut("snapshot") else {
            continue;
        };
        if snapshot
            .get("schema_version")
            .and_then(Value::as_u64)
            .is_some()
        {
            let original = snapshot.clone();
            match migrate_with(snapshot.take(), SnapshotPolicy::Skip) {
                Ok((migrated, _)) => *snapshot = migrated,
                Err(_) => {
                    *snapshot = original;
                    wrap_static_params(snapshot);
                }
            }
        } else {
            wrap_static_params(snapshot);
        }
    }
}

/// `{"k": 0.5}` → `{"k": {"Static": 0.5}}` for one params object.
fn wrap_static_map(params: &mut Value) {
    let Some(map) = params.as_object_mut() else {
        return;
    };
    for v in map.values_mut() {
        if let Some(x) = v.as_f64() {
            *v = serde_json::json!({ "Static": x });
        }
    }
}

/// Apply [`wrap_static_map`] to every Pattern layer's and every
/// `Effect`-content fixture's params in one project-shaped JSON value.
fn wrap_static_params(project_value: &mut Value) {
    if let Some(layers) = project_value
        .get_mut("layers")
        .and_then(Value::as_array_mut)
    {
        for layer in layers.iter_mut() {
            if let Some(params) = layer
                .get_mut("kind")
                .and_then(|k| k.get_mut("Pattern"))
                .and_then(|p| p.get_mut("params"))
            {
                wrap_static_map(params);
            }
        }
    }
    if let Some(fixtures) = project_value
        .get_mut("rig")
        .and_then(|rig| rig.get_mut("fixtures"))
        .and_then(Value::as_array_mut)
    {
        for fixture in fixtures.iter_mut() {
            if let Some(params) = fixture
                .get_mut("content")
                .and_then(|c| c.get_mut("Effect"))
                .and_then(|e| e.get_mut("params"))
            {
                wrap_static_map(params);
            }
        }
    }
}

/// Insert `outputs = {"projector": true, "leds": true}` on every layer of
/// one project-shaped JSON value that lacks it.
fn add_default_layer_outputs(project_value: &mut Value) {
    let Some(layers) = project_value
        .get_mut("layers")
        .and_then(Value::as_array_mut)
    else {
        return;
    };
    for layer in layers.iter_mut() {
        if let Some(obj) = layer.as_object_mut() {
            obj.entry("outputs")
                .or_insert_with(|| serde_json::json!({"projector": true, "leds": true}));
        }
    }
}

/// Insert `patch.transfer = {"gamma": 1.0}` on every fixture of one
/// project-shaped JSON value that lacks it (creating an empty `patch`
/// object if the fixture has none, whose other fields serde-default).
fn add_legacy_transfer(project_value: &mut Value) {
    let Some(fixtures) = project_value
        .get_mut("rig")
        .and_then(|rig| rig.get_mut("fixtures"))
        .and_then(Value::as_array_mut)
    else {
        return;
    };
    for fixture in fixtures.iter_mut() {
        let Some(obj) = fixture.as_object_mut() else {
            continue;
        };
        let patch = obj.entry("patch").or_insert_with(|| serde_json::json!({}));
        if let Some(patch) = patch.as_object_mut() {
            patch
                .entry("transfer")
                .or_insert_with(|| serde_json::json!({"gamma": 1.0}));
        }
    }
}

/// Rewrite `rig.fixtures[*].content == "CanvasSample"` (bare string) into
/// `{"CanvasSample": {"params": {}}}` in place, for one project-shaped
/// JSON value (either the top-level project or a cue's snapshot — both
/// have the same `rig.fixtures[*].content` shape).
fn rewrite_canvas_sample_fixtures(project_value: &mut Value) {
    let Some(fixtures) = project_value
        .get_mut("rig")
        .and_then(|rig| rig.get_mut("fixtures"))
        .and_then(Value::as_array_mut)
    else {
        return;
    };
    for fixture in fixtures.iter_mut() {
        let Some(content) = fixture.get_mut("content") else {
            continue;
        };
        if content.as_str() == Some("CanvasSample") {
            *content = serde_json::json!({"CanvasSample": {"params": {}}});
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{migrate, migrate_v14_fixup_mesh_coherence};
    use crate::project::Project;
    use crate::project::schema::CURRENT_SCHEMA_VERSION;

    #[test]
    fn project_v0_migrate() {
        let v = serde_json::json!({});
        let (out, _) = migrate(v).expect("migrate");
        let p: Project = serde_json::from_value(out).expect("deserialize");
        assert_eq!(p.schema_version, CURRENT_SCHEMA_VERSION);
    }

    #[test]
    fn project_v1_migrate_to_current() {
        let v = serde_json::json!({"schema_version": 1});
        let (out, _) = migrate(v).expect("migrate");
        let p: Project = serde_json::from_value(out).expect("deserialize");
        assert_eq!(p.schema_version, CURRENT_SCHEMA_VERSION);
    }

    #[test]
    fn project_unsupported_future_version_errors() {
        let v = serde_json::json!({"schema_version": 999});
        let err = migrate(v).unwrap_err();
        assert!(matches!(
            err,
            crate::project::ProjectError::UnsupportedVersion(999)
        ));
    }

    #[test]
    fn project_v2_migrate_synthesizes_layer_kind() {
        let v = serde_json::json!({
            "schema_version": 2,
            "layers": [
                {
                    "id": "a",
                    "svg_path": "/tmp/a.svg",
                    "enabled": true,
                    "transform": { "translate": [0.0, 0.0], "rotate_deg": 0.0, "scale": [1.0, 1.0], "anchor": [0.0, 0.0] },
                    "effects": [],
                    "blend_mode": "Normal",
                    "opacity": 1.0
                }
            ]
        });
        let (out, _) = migrate(v).expect("migrate");
        let p: Project = serde_json::from_value(out).expect("deserialize as current");
        assert_eq!(p.schema_version, CURRENT_SCHEMA_VERSION);
        match &p.layers[0].kind {
            crate::project::schema::LayerKind::Svg { svg_path } => {
                assert_eq!(svg_path.to_str().unwrap(), "/tmp/a.svg");
            }
            other => panic!("expected Svg kind, got {other:?}"),
        }
    }

    fn v3_layer(id: &str) -> serde_json::Value {
        serde_json::json!({
            "id": id,
            "kind": { "Svg": { "svg_path": "/tmp/x.svg" } },
            "enabled": true,
            "transform": { "translate": [0.0, 0.0], "rotate_deg": 0.0, "scale": [1.0, 1.0], "anchor": [0.0, 0.0] },
            "effects": [],
            "blend_mode": "Normal",
            "opacity": 1.0,
        })
    }

    /// T3.0a — v3 with a single warp: every layer ends up carrying a
    /// copy of `warps[0]`; outcome reports `previous_warp_count == 1`
    /// (no audit finding fires for the common case).
    #[test]
    fn migrate_v3_warps_copy_single_warp_to_each_layer() {
        let custom_warp = serde_json::json!({
            "rows": 2,
            "cols": 2,
            "grid": [
                [[0.0, 0.0], [0.5, 0.0], [1.0, 0.0]],
                [[0.0, 0.5], [0.5, 0.5], [1.0, 0.5]],
                [[0.0, 1.0], [0.5, 1.0], [1.0, 1.0]],
            ],
            "mask_polygon": [[0.1, 0.1], [0.9, 0.1], [0.9, 0.9], [0.1, 0.9]],
            "mask_feather": 0.07,
        });
        let v = serde_json::json!({
            "schema_version": 3,
            "layers": [v3_layer("a"), v3_layer("b")],
            "warps": [custom_warp],
        });
        let (out, outcome) = migrate(v).expect("migrate");
        let p: Project = serde_json::from_value(out).expect("deserialize as v4");
        assert_eq!(p.schema_version, CURRENT_SCHEMA_VERSION);
        assert_eq!(outcome.previous_warp_count, 1);
        assert_eq!(p.layers.len(), 2);
        for layer in &p.layers {
            assert_eq!(layer.warp.rows, 2);
            assert_eq!(layer.warp.cols, 2);
            assert!((layer.warp.mask_feather - 0.07).abs() < 1e-6);
            assert_eq!(layer.warp.mask_polygon.len(), 4);
        }
    }

    /// T3.0a — v3 with multiple warps: `warps[0]` is consolidated onto
    /// every layer; outcome reports `previous_warp_count > 1` so the
    /// audit pass (T3.0d) can emit `MultipleWarpsConsolidated`.
    #[test]
    fn migrate_v3_warps_consolidate_per_layer_with_signal() {
        let v = serde_json::json!({
            "schema_version": 3,
            "layers": [v3_layer("a"), v3_layer("b"), v3_layer("c")],
            "warps": [
                serde_json::json!({
                    "rows": 2, "cols": 2,
                    "grid": [
                        [[0.0, 0.0], [0.5, 0.0], [1.0, 0.0]],
                        [[0.0, 0.5], [0.5, 0.5], [1.0, 0.5]],
                        [[0.0, 1.0], [0.5, 1.0], [1.0, 1.0]],
                    ],
                    "mask_polygon": [], "mask_feather": 0.05,
                }),
                serde_json::json!({
                    "rows": 1, "cols": 1,
                    "grid": [[[0.0, 0.0], [1.0, 0.0]], [[0.0, 1.0], [1.0, 1.0]]],
                    "mask_polygon": [], "mask_feather": 0.01,
                }),
            ],
        });
        let (out, outcome) = migrate(v).expect("migrate");
        // Top-level `warps` field is dropped from the migrated value.
        assert!(
            out.as_object()
                .map(|o| !o.contains_key("warps"))
                .unwrap_or(false)
        );
        let p: Project = serde_json::from_value(out).expect("deserialize as v4");
        assert_eq!(p.schema_version, CURRENT_SCHEMA_VERSION);
        assert_eq!(outcome.previous_warp_count, 2);
        // Every layer received warps[0] (rows=2, feather=0.05 — not 1/0.01).
        for layer in &p.layers {
            assert_eq!(layer.warp.rows, 2);
            assert!((layer.warp.mask_feather - 0.05).abs() < 1e-6);
        }
    }

    /// T3.0a — v3 with zero warps: each layer ends up with the identity
    /// warp; outcome reports `previous_warp_count == 0` (no audit
    /// finding).
    #[test]
    fn migrate_v3_warps_zero_warps_seeds_identity() {
        let v = serde_json::json!({
            "schema_version": 3,
            "layers": [v3_layer("a")],
            "warps": [],
        });
        let (out, outcome) = migrate(v).expect("migrate");
        let p: Project = serde_json::from_value(out).expect("deserialize as v4");
        assert_eq!(outcome.previous_warp_count, 0);
        assert_eq!(p.layers[0].warp.rows, 1);
        assert_eq!(p.layers[0].warp.cols, 1);
        assert!(p.layers[0].warp.mask_polygon.is_empty());
    }

    /// T3.0a / T3.29 — v4-native projects flow through the v4 → v5 → v6
    /// steps. Empty-layers project bumps schema_version to 6 with no
    /// other changes; outcome reports `previous_warp_count == 0` so
    /// the audit finding never fires for fresh projects.
    #[test]
    fn migrate_v4_native_passes_through() {
        let v = serde_json::json!({
            "schema_version": 4,
            "layers": [],
            "warps": [],
        });
        let (out, outcome) = migrate(v).expect("migrate");
        assert_eq!(
            out["schema_version"],
            serde_json::json!(CURRENT_SCHEMA_VERSION)
        );
        assert_eq!(outcome.previous_warp_count, 0);
    }

    /// T3.29 — a v4 layer with full-canvas warp + scaled / translated
    /// `Effect::Transform` migrates to a quad warp matching the
    /// pre-migration on-screen placement, with the Transform's
    /// translate / scale reset to identity.
    #[test]
    fn migrate_v4_to_v5_synthesises_grid_from_static_transform() {
        // Layer scaled to half-size, no translate. Expected: warp
        // grid corners at (0.25 … 0.75) and Transform reset.
        let v = serde_json::json!({
            "schema_version": 4,
            "layers": [{
                "id": "scaled",
                "kind": { "Image": { "path": "/tmp/x.png", "fit": "Cover", "focal": [0.5, 0.5] } },
                "enabled": true,
                "transform": {
                    "translate": [0.0, 0.0], "rotate_deg": 0.0,
                    "scale": [1.0, 1.0], "anchor": [0.5, 0.5]
                },
                "effects": [
                    { "Transform": {
                        "translate": [0.0, 0.0],
                        "rotate_deg": { "Static": 0.0 },
                        "scale_x": { "Static": 0.5 },
                        "scale_y": { "Static": 0.5 }
                    }}
                ],
                "blend_mode": "Normal",
                "opacity": 1.0,
                "warp": {
                    "rows": 1, "cols": 1,
                    "grid": [[[0.0, 0.0], [1.0, 0.0]], [[0.0, 1.0], [1.0, 1.0]]],
                    "mask_polygon": [],
                    "mask_feather": 0.02
                }
            }]
        });
        let (out, _) = migrate(v).expect("migrate");
        let p: Project = serde_json::from_value(out).expect("deserialize migrated project");
        assert_eq!(p.schema_version, CURRENT_SCHEMA_VERSION);

        // Synthesised quad: corners at (0.25 … 0.75) for scale 0.5.
        let g = &p.layers[0].warp.grid;
        let approx = |a: f32, b: f32| (a - b).abs() < 1e-4;
        assert!(approx(g[0][0][0], 0.25) && approx(g[0][0][1], 0.25));
        assert!(approx(g[0][1][0], 0.75) && approx(g[0][1][1], 0.25));
        assert!(approx(g[1][0][0], 0.25) && approx(g[1][0][1], 0.75));
        assert!(approx(g[1][1][0], 0.75) && approx(g[1][1][1], 0.75));

        // Transform's translate / scale reset to identity; the rest
        // (rotate, anchor) preserved.
        let eff = &p.layers[0].effects[0].effect;
        let crate::effects::Effect::Transform {
            translate,
            scale_x,
            scale_y,
            ..
        } = eff
        else {
            panic!("expected Effect::Transform after migration, got {eff:?}");
        };
        assert_eq!(*translate, [0.0, 0.0]);
        match scale_x {
            crate::modulators::Modulator::Static(v) => assert!(approx(*v, 1.0)),
            other => panic!("scale_x should be Static(1.0), got {other:?}"),
        }
        match scale_y {
            crate::modulators::Modulator::Static(v) => assert!(approx(*v, 1.0)),
            other => panic!("scale_y should be Static(1.0), got {other:?}"),
        }
    }

    /// T3.29 — a v4 layer with full-canvas warp + identity Transform
    /// gets the half-size centered default warp so the new model is
    /// immediately visible to the operator.
    #[test]
    fn migrate_v4_to_v5_identity_transform_gets_default_placement() {
        let v = serde_json::json!({
            "schema_version": 4,
            "layers": [{
                "id": "fresh",
                "kind": { "Image": { "path": "/tmp/x.png", "fit": "Cover", "focal": [0.5, 0.5] } },
                "enabled": true,
                "transform": {
                    "translate": [0.0, 0.0], "rotate_deg": 0.0,
                    "scale": [1.0, 1.0], "anchor": [0.5, 0.5]
                },
                "effects": [
                    { "Transform": {
                        "translate": [0.0, 0.0],
                        "rotate_deg": { "Static": 0.0 },
                        "scale_x": { "Static": 1.0 },
                        "scale_y": { "Static": 1.0 }
                    }}
                ],
                "blend_mode": "Normal",
                "opacity": 1.0,
                "warp": {
                    "rows": 1, "cols": 1,
                    "grid": [[[0.0, 0.0], [1.0, 0.0]], [[0.0, 1.0], [1.0, 1.0]]],
                    "mask_polygon": [],
                    "mask_feather": 0.02
                }
            }]
        });
        let (out, _) = migrate(v).expect("migrate");
        let p: Project = serde_json::from_value(out).expect("deserialize as v5");
        let g = &p.layers[0].warp.grid;
        let approx = |a: f32, b: f32| (a - b).abs() < 1e-4;
        assert!(approx(g[0][0][0], 0.25) && approx(g[0][0][1], 0.25));
        assert!(approx(g[1][1][0], 0.75) && approx(g[1][1][1], 0.75));
    }

    // --- V31.2.1 migration tests ---

    fn minimal_v5_json(output_monitor_index: u64) -> serde_json::Value {
        serde_json::json!({
            "schema_version": 5,
            "layers": [],
            "output_monitor_index": output_monitor_index,
        })
    }

    /// V31.2.1 — v5 project with `output_monitor_index: 2` migrates to
    /// `output_target: { uuid: null, fallback_index: 2 }` at v6.
    #[test]
    fn v5_output_monitor_index_migrates_to_output_target_with_null_uuid() {
        let v = minimal_v5_json(2);
        let (out, _) = migrate(v).expect("migrate");
        let p: Project = serde_json::from_value(out).expect("deserialize as v6");
        assert_eq!(p.schema_version, CURRENT_SCHEMA_VERSION);
        assert_eq!(p.primary_output_target().uuid, None);
        assert_eq!(p.primary_output_target().fallback_index, 2);
    }

    /// V31.2.1 — v5 project with `output_monitor_index: 0` migrates correctly.
    #[test]
    fn v5_with_index_zero_migrates_correctly() {
        let v = minimal_v5_json(0);
        let (out, _) = migrate(v).expect("migrate");
        let p: Project = serde_json::from_value(out).expect("deserialize as v6");
        assert_eq!(p.schema_version, CURRENT_SCHEMA_VERSION);
        assert_eq!(p.primary_output_target().uuid, None);
        assert_eq!(p.primary_output_target().fallback_index, 0);
    }

    /// P0.7.1 — v6 → v7 migration wraps the singular `output_target`
    /// into a `output_targets` single-element vec.
    #[test]
    fn v6_to_v7_wraps_output_target_into_vec() {
        let v = serde_json::json!({
            "schema_version": 6,
            "layers": [],
            "output_target": {
                "uuid": "TEST-UUID",
                "fallback_index": 1,
            },
        });
        let (out, _) = migrate(v).expect("migrate");
        // Raw JSON form: `output_target` is gone, `output_targets`
        // is a single-element array carrying the prior values.
        assert!(out.get("output_target").is_none(), "singular field removed");
        let arr = out
            .get("output_targets")
            .and_then(|v| v.as_array())
            .expect("output_targets is an array");
        assert_eq!(arr.len(), 1, "single-element wrap");
        assert_eq!(arr[0]["uuid"], "TEST-UUID");
        assert_eq!(arr[0]["fallback_index"], 1);
    }

    /// P0.7.1 — defensive: v6 project with `output_target` missing
    /// (malformed save) loads via the serde default (single default
    /// target), preserving the schema invariant
    /// `output_targets` is non-empty.
    #[test]
    fn v6_with_missing_output_target_falls_back_to_default() {
        let v = serde_json::json!({
            "schema_version": 6,
            "layers": [],
            // deliberately omit output_target
        });
        let (out, _) = migrate(v).expect("migrate");
        let p: Project = serde_json::from_value(out).expect("deserialize");
        assert_eq!(p.output_targets.len(), 1, "default populates one target");
    }

    /// V31.2.1 — a v6 project with `output_target` already present is
    /// migrated to v7 by the migration chain (P0.1.2). The output_target
    /// data is preserved verbatim; the new `rgb_matrix` field is
    /// populated with the identity matrix via serde's default.
    #[test]
    fn v6_with_output_target_migrates_to_v7() {
        let v = serde_json::json!({
            "schema_version": 6,
            "layers": [],
            "output_target": {
                "uuid": null,
                "fallback_index": 3,
            },
        });
        let (out, _) = migrate(v).expect("migrate");
        let p: Project = serde_json::from_value(out).expect("deserialize as v7");
        assert_eq!(p.schema_version, CURRENT_SCHEMA_VERSION);
        assert_eq!(p.primary_output_target().uuid, None);
        assert_eq!(p.primary_output_target().fallback_index, 3);
        assert_eq!(
            p.primary_output_target().rgb_matrix,
            crate::project::schema::rgb_matrix_identity(),
            "v6 → v7 migration must default rgb_matrix to identity",
        );
    }

    /// P0.1.2 — a v7 project with all three new `LayerKind` variants
    /// round-trips through the migration chain unchanged.
    #[test]
    fn v7_with_new_layer_kinds_round_trips() {
        let v = serde_json::json!({
            "schema_version": 7,
            "layers": [
                {
                    "id": "vid",
                    "kind": { "Video": { "path": "/tmp/clip.mp4" } },
                    "enabled": true,
                    "transform": {
                        "translate": [0.0, 0.0],
                        "rotate_deg": 0.0,
                        "scale": [1.0, 1.0],
                        "anchor": [0.5, 0.5],
                    },
                    "effects": [],
                    "blend_mode": "Normal",
                    "opacity": 1.0,
                    "warp": {
                        "rows": 1,
                        "cols": 1,
                        "grid": [[[0.0, 0.0], [1.0, 0.0]], [[0.0, 1.0], [1.0, 1.0]]],
                    },
                },
                {
                    "id": "fx",
                    "kind": { "FxLayer": { "preset_id": "ripple_wash" } },
                    "enabled": true,
                    "transform": {
                        "translate": [0.0, 0.0],
                        "rotate_deg": 0.0,
                        "scale": [1.0, 1.0],
                        "anchor": [0.5, 0.5],
                    },
                    "effects": [],
                    "blend_mode": "Normal",
                    "opacity": 1.0,
                    "warp": {
                        "rows": 1,
                        "cols": 1,
                        "grid": [[[0.0, 0.0], [1.0, 0.0]], [[0.0, 1.0], [1.0, 1.0]]],
                    },
                },
                {
                    "id": "ndi",
                    "kind": { "Ndi": { "source_name": "OBS-NDI" } },
                    "enabled": true,
                    "transform": {
                        "translate": [0.0, 0.0],
                        "rotate_deg": 0.0,
                        "scale": [1.0, 1.0],
                        "anchor": [0.5, 0.5],
                    },
                    "effects": [],
                    "blend_mode": "Normal",
                    "opacity": 1.0,
                    "warp": {
                        "rows": 1,
                        "cols": 1,
                        "grid": [[[0.0, 0.0], [1.0, 0.0]], [[0.0, 1.0], [1.0, 1.0]]],
                    },
                },
            ],
        });
        let (out, _) = migrate(v).expect("migrate");
        let p: Project = serde_json::from_value(out).expect("deserialize as v7");
        assert_eq!(p.schema_version, CURRENT_SCHEMA_VERSION);
        assert_eq!(p.layers.len(), 3);
        assert!(matches!(
            p.layers[0].kind,
            crate::project::schema::LayerKind::Video { .. }
        ));
        assert!(matches!(
            p.layers[1].kind,
            crate::project::schema::LayerKind::FxLayer { .. }
        ));
        assert!(matches!(
            p.layers[2].kind,
            crate::project::schema::LayerKind::Ndi { .. }
        ));
        // asset_path semantics: Video has one, FxLayer + Ndi do not.
        assert!(p.layers[0].kind.asset_path().is_some());
        assert!(p.layers[1].kind.asset_path().is_none());
        assert!(p.layers[2].kind.asset_path().is_none());
    }

    /// V31.2.1 — defensive: a malformed v5 project missing `output_monitor_index`
    /// defaults to `fallback_index: 0`.
    #[test]
    fn v5_missing_output_monitor_index_defaults_to_zero() {
        let v = serde_json::json!({
            "schema_version": 5,
            "layers": [],
            // deliberately omit output_monitor_index
        });
        let (out, _) = migrate(v).expect("migrate");
        let p: Project = serde_json::from_value(out).expect("deserialize as v6");
        assert_eq!(p.schema_version, CURRENT_SCHEMA_VERSION);
        assert_eq!(p.primary_output_target().uuid, None);
        assert_eq!(p.primary_output_target().fallback_index, 0);
    }

    /// T3.29 — a v4 layer with a custom (non-identity) warp grid is
    /// left alone — operator already authored a placement.
    #[test]
    fn migrate_v4_to_v5_custom_grid_left_alone() {
        let custom_grid = serde_json::json!([[[0.1, 0.1], [0.9, 0.1]], [[0.1, 0.9], [0.9, 0.9]]]);
        let v = serde_json::json!({
            "schema_version": 4,
            "layers": [{
                "id": "authored",
                "kind": { "Image": { "path": "/tmp/x.png", "fit": "Cover", "focal": [0.5, 0.5] } },
                "enabled": true,
                "transform": {
                    "translate": [0.0, 0.0], "rotate_deg": 0.0,
                    "scale": [1.0, 1.0], "anchor": [0.5, 0.5]
                },
                "effects": [],
                "blend_mode": "Normal",
                "opacity": 1.0,
                "warp": {
                    "rows": 1, "cols": 1,
                    "grid": custom_grid.clone(),
                    "mask_polygon": [],
                    "mask_feather": 0.02
                }
            }]
        });
        let (out, _) = migrate(v).expect("migrate");
        let p: Project = serde_json::from_value(out).expect("deserialize as v5");
        let g = &p.layers[0].warp.grid;
        assert!((g[0][0][0] - 0.1).abs() < 1e-4);
        assert!((g[1][1][0] - 0.9).abs() < 1e-4);
    }

    /// P1.4.2 — a v7 save written before the loop_seamless → loop_mode
    /// rename loads with the correct enum variant (always-on
    /// normalisation pass; no schema-version bump).
    #[test]
    fn loop_seamless_true_normalises_to_loop_mode_loop() {
        let v = serde_json::json!({
            "schema_version": CURRENT_SCHEMA_VERSION,
            "layers": [{
                "id": "v0",
                "kind": { "Video": { "path": "/tmp/x.mp4", "speed": 1.0, "loop_seamless": true } },
                "enabled": true,
                "transform": {
                    "translate": [0.0, 0.0], "rotate_deg": 0.0,
                    "scale": [1.0, 1.0], "anchor": [0.5, 0.5]
                },
                "effects": [],
                "blend_mode": "Normal",
                "opacity": 1.0,
                "warp": {
                    "rows": 1, "cols": 1,
                    "grid": [[[0.0, 0.0], [1.0, 0.0]], [[0.0, 1.0], [1.0, 1.0]]],
                    "mask_polygon": [], "mask_feather": 0.02
                }
            }]
        });
        let (out, _) = migrate(v).expect("migrate");
        let p: Project = serde_json::from_value(out).expect("deserialize");
        match &p.layers[0].kind {
            crate::project::schema::LayerKind::Video { loop_mode, .. } => {
                assert_eq!(
                    *loop_mode,
                    crate::project::schema::LoopMode::Loop,
                    "loop_seamless: true should normalise to LoopMode::Loop"
                );
            }
            _ => panic!("expected Video layer"),
        }
    }

    /// P1.4.2 — `loop_seamless: false` normalises to `LoopMode::Once`.
    #[test]
    fn loop_seamless_false_normalises_to_loop_mode_once() {
        let v = serde_json::json!({
            "schema_version": CURRENT_SCHEMA_VERSION,
            "layers": [{
                "id": "v0",
                "kind": { "Video": { "path": "/tmp/x.mp4", "speed": 1.0, "loop_seamless": false } },
                "enabled": true,
                "transform": {
                    "translate": [0.0, 0.0], "rotate_deg": 0.0,
                    "scale": [1.0, 1.0], "anchor": [0.5, 0.5]
                },
                "effects": [],
                "blend_mode": "Normal",
                "opacity": 1.0,
                "warp": {
                    "rows": 1, "cols": 1,
                    "grid": [[[0.0, 0.0], [1.0, 0.0]], [[0.0, 1.0], [1.0, 1.0]]],
                    "mask_polygon": [], "mask_feather": 0.02
                }
            }]
        });
        let (out, _) = migrate(v).expect("migrate");
        let p: Project = serde_json::from_value(out).expect("deserialize");
        match &p.layers[0].kind {
            crate::project::schema::LayerKind::Video { loop_mode, .. } => {
                assert_eq!(
                    *loop_mode,
                    crate::project::schema::LoopMode::Once,
                    "loop_seamless: false should normalise to LoopMode::Once"
                );
            }
            _ => panic!("expected Video layer"),
        }
    }

    // --- P3.2.2 schema migration v7 → v8 tests ---

    /// 010-T0.3 — `CURRENT_SCHEMA_VERSION == 20` (bumped from 19 by
    /// `FixtureKind::Rows`).
    #[test]
    fn current_schema_version_is_21() {
        assert_eq!(
            CURRENT_SCHEMA_VERSION, 21,
            "CURRENT_SCHEMA_VERSION must be 21 after 011-T3.2"
        );
    }

    /// P3.2.2 — a v7 project JSON (without `zone_role` keys) migrates cleanly
    /// to v8 with `zone_role: null` on every warp.
    #[test]
    fn migrate_v7_to_v8_adds_zone_role_null() {
        let v7_json = serde_json::json!({
            "schema_version": 7u32,
            "layers": [
                {
                    "id": "img0",
                    "kind": {"Image": {"path": "/tmp/photo.jpg", "fit": "Cover", "focal": [0.5, 0.5]}},
                    "enabled": true,
                    "transform": {"translate": [0.0, 0.0], "rotate_deg": 0.0, "scale": [1.0, 1.0], "anchor": [0.0, 0.0]},
                    "effects": [],
                    "blend_mode": "Normal",
                    "opacity": 1.0,
                    "warp": {
                        "rows": 1, "cols": 1,
                        "grid": [[[0.0, 0.0], [1.0, 0.0]], [[0.0, 1.0], [1.0, 1.0]]],
                        "mask_polygon": [], "mask_feather": 0.02
                    }
                },
                {
                    "id": "fx0",
                    "kind": {"FxLayer": {"preset_id": "mask_edge_ripple_wash", "params": {}}},
                    "enabled": true,
                    "transform": {"translate": [0.0, 0.0], "rotate_deg": 0.0, "scale": [1.0, 1.0], "anchor": [0.0, 0.0]},
                    "effects": [],
                    "blend_mode": "Normal",
                    "opacity": 1.0,
                    "warp": {
                        "rows": 1, "cols": 1,
                        "grid": [[[0.0, 0.0], [1.0, 0.0]], [[0.0, 1.0], [1.0, 1.0]]],
                        "mask_polygon": [[0.2, 0.2], [0.8, 0.2], [0.8, 0.8], [0.2, 0.8]],
                        "mask_feather": 0.02
                    }
                }
            ],
            "output_targets": [{"fallback_index": 0, "rgb_matrix": [[1.0,0.0,0.0],[0.0,1.0,0.0],[0.0,0.0,1.0]]}]
        });

        let (migrated, _) = migrate(v7_json).expect("migrate v7 → v9");

        // schema_version must be CURRENT_SCHEMA_VERSION (9).
        assert_eq!(migrated["schema_version"], CURRENT_SCHEMA_VERSION);

        // Every warp must have zone_role: null.
        for layer in migrated["layers"].as_array().unwrap() {
            let zone_role = &layer["warp"]["zone_role"];
            assert!(
                zone_role.is_null(),
                "zone_role must be null after v7→v8 migration, got {zone_role}"
            );
        }
    }

    /// P3.2.2 — a v8 project JSON with an explicit `zone_role: "window"` on
    /// one layer round-trips through `migrate()` unchanged.
    #[test]
    fn migrate_v8_with_zone_role_unchanged() {
        let v8_json = serde_json::json!({
            "schema_version": 8u32,
            "layers": [
                {
                    "id": "img0",
                    "kind": {"Image": {"path": "/tmp/photo.jpg", "fit": "Cover", "focal": [0.5, 0.5]}},
                    "enabled": true,
                    "transform": {"translate": [0.0, 0.0], "rotate_deg": 0.0, "scale": [1.0, 1.0], "anchor": [0.0, 0.0]},
                    "effects": [],
                    "blend_mode": "Normal",
                    "opacity": 1.0,
                    "warp": {
                        "rows": 1, "cols": 1,
                        "grid": [[[0.0, 0.0], [1.0, 0.0]], [[0.0, 1.0], [1.0, 1.0]]],
                        "mask_polygon": [], "mask_feather": 0.02,
                        "zone_role": "window"
                    }
                }
            ],
            "output_targets": [{"fallback_index": 0, "rgb_matrix": [[1.0,0.0,0.0],[0.0,1.0,0.0],[0.0,0.0,1.0]]}]
        });

        // v8 projects are migrated to v10 (cascading through v9 + v10 steps).
        let (migrated, _) = migrate(v8_json).expect("migrate v8 → v10 (cascade)");
        assert_eq!(migrated["schema_version"], CURRENT_SCHEMA_VERSION);
        assert_eq!(
            migrated["layers"][0]["warp"]["zone_role"], "window",
            "zone_role must not be modified by the migration chain"
        );
    }

    // --- P3.6.3 old-project regression test ---

    /// P3.6.3 — A v7 project without any `zone_role` keys migrates to v8
    /// identically: `zone_role = None` on all layers, schema_version == 8,
    /// and no zone-related audit findings. CPU-only test (no GPU).
    #[test]
    fn old_v7_project_loads_identically_after_migration() {
        use crate::project::audit::{AuditEnv, AuditKind, ProjectAudit};
        use crate::project::schema::{CURRENT_SCHEMA_VERSION, Project};

        // Construct a minimal v7 project JSON: one Image layer, one FxLayer,
        // no `zone_role` keys anywhere — simulates a pre-P3 saved project.
        let v7_json = serde_json::json!({
            "schema_version": 7u32,
            "layers": [
                {
                    "id": "img0",
                    "kind": {"Image": {"path": "/tmp/photo.jpg", "fit": "Cover", "focal": [0.5, 0.5]}},
                    "enabled": true,
                    "transform": {"translate": [0.0, 0.0], "rotate_deg": 0.0, "scale": [1.0, 1.0], "anchor": [0.0, 0.0]},
                    "effects": [],
                    "blend_mode": "Normal",
                    "opacity": 1.0,
                    "warp": {
                        "rows": 1, "cols": 1,
                        "grid": [[[0.0, 0.0], [1.0, 0.0]], [[0.0, 1.0], [1.0, 1.0]]],
                        "mask_polygon": [], "mask_feather": 0.02
                    }
                },
                {
                    "id": "fx0",
                    "kind": {"FxLayer": {"preset_id": "mask_edge_ripple_wash", "params": {}}},
                    "enabled": true,
                    "transform": {"translate": [0.0, 0.0], "rotate_deg": 0.0, "scale": [1.0, 1.0], "anchor": [0.0, 0.0]},
                    "effects": [],
                    "blend_mode": "Normal",
                    "opacity": 1.0,
                    "warp": {
                        "rows": 1, "cols": 1,
                        "grid": [[[0.0, 0.0], [1.0, 0.0]], [[0.0, 1.0], [1.0, 1.0]]],
                        "mask_polygon": [[0.2, 0.2], [0.8, 0.2], [0.8, 0.8], [0.2, 0.8]],
                        "mask_feather": 0.02
                    }
                }
            ],
            "output_targets": [{"fallback_index": 0, "rgb_matrix": [[1.0,0.0,0.0],[0.0,1.0,0.0],[0.0,0.0,1.0]]}]
        });

        // Migrate the v7 project to v9 (passes through v8 and v9 migration steps).
        let (migrated, _) = migrate(v7_json).expect("migrate v7 → v9");

        // Assertion 1: schema_version == CURRENT_SCHEMA_VERSION (9).
        assert_eq!(
            migrated["schema_version"], CURRENT_SCHEMA_VERSION,
            "migrated project must have schema_version == {CURRENT_SCHEMA_VERSION}"
        );

        // Assertion 2: every warp.zone_role is null.
        for (i, layer) in migrated["layers"].as_array().unwrap().iter().enumerate() {
            let zone_role = &layer["warp"]["zone_role"];
            assert!(
                zone_role.is_null(),
                "layer {i}: zone_role must be null after v7→v8 migration, got {zone_role}"
            );
        }

        // Assertion 3: deserialized project has zone_role = None on all layers.
        let project: Project =
            serde_json::from_value(migrated).expect("deserialize migrated project");
        for (i, layer) in project.layers.iter().enumerate() {
            assert_eq!(
                layer.warp.zone_role, None,
                "layer {i}: zone_role must be None in typed struct after migration"
            );
        }

        // Assertion 4: audit produces no zone-related findings.
        let findings = ProjectAudit::run(&project, &AuditEnv::default());
        let zone_findings: Vec<_> = findings
            .iter()
            .filter(|f| {
                matches!(
                    f.kind,
                    AuditKind::UnknownZoneRole { .. } | AuditKind::MissingZoneTag { .. }
                )
            })
            .collect();
        assert!(
            zone_findings.is_empty(),
            "v7 project with non-zone-consuming preset must produce no zone findings; got: {zone_findings:?}"
        );
    }

    // ---------------------------------------------------------------------------
    // P6.2.3 — v8 → v9 migration tests
    // ---------------------------------------------------------------------------

    /// P6.2.3 — A v8 project saved with a `scenes` key migrates correctly:
    /// - `scenes` key is renamed to `cues`
    /// - Cue name and snapshot are preserved
    /// - Timing fields default correctly (in_time_s = 0.0, hold_time_s = null,
    ///   out_time_s = 0.0, fire_mode = GoOnTrigger, bpm_quantize = Off)
    #[test]
    fn migrate_v8_to_v9_scenes_renamed_to_cues() {
        use crate::project::schema::{BpmQuantize, CueFireMode, Project};

        let v8_json = serde_json::json!({
            "schema_version": 8,
            "layers": [],
            "scenes": [
                {
                    "name": "my intro scene",
                    "snapshot": {"layers": []},
                    "thumbnail": null
                }
            ],
            "output_targets": [{"fallback_index": 0, "rgb_matrix": [[1.0,0.0,0.0],[0.0,1.0,0.0],[0.0,0.0,1.0]]}]
        });

        let (migrated, _) = migrate(v8_json).expect("migrate v8 → v10 (cascading)");

        // schema_version must be CURRENT_SCHEMA_VERSION (10 after P7.3.1).
        assert_eq!(
            migrated["schema_version"], CURRENT_SCHEMA_VERSION,
            "must be CURRENT_SCHEMA_VERSION"
        );

        // `scenes` key must be absent; `cues` key must be present.
        assert!(
            migrated.get("scenes").is_none(),
            "migrated output must not have `scenes` key"
        );
        assert!(
            migrated.get("cues").is_some(),
            "migrated output must have `cues` key"
        );

        // Deserialize and verify typed struct.
        let project: Project =
            serde_json::from_value(migrated).expect("deserialize migrated v9 project");

        assert_eq!(project.cues.len(), 1, "one cue must be present");
        assert_eq!(
            project.cues[0].name, "my intro scene",
            "cue name must be preserved"
        );
        // Timing fields must have identity defaults.
        assert_eq!(
            project.cues[0].in_time_s, 0.0,
            "in_time_s must default to 0.0"
        );
        assert_eq!(
            project.cues[0].hold_time_s, None,
            "hold_time_s must default to None"
        );
        assert_eq!(
            project.cues[0].out_time_s, 0.0,
            "out_time_s must default to 0.0"
        );
        assert_eq!(
            project.cues[0].fire_mode,
            CueFireMode::GoOnTrigger,
            "fire_mode must default to GoOnTrigger"
        );
        assert_eq!(
            project.cues[0].bpm_quantize,
            BpmQuantize::Off,
            "bpm_quantize must default to Off"
        );
        assert_eq!(
            project.cues[0].timecode_trigger, None,
            "timecode_trigger must default to None"
        );
        assert_eq!(
            project.cues[0].in_time_binding, None,
            "in_time_binding must default to None"
        );
    }

    /// P6.2.3 — A v9 project (native `cues` key) survives a save/reload
    /// round-trip with timing fields preserved.
    #[test]
    fn migrate_v9_cues_round_trip() {
        use crate::project::schema::{BpmQuantize, Cue, CueFireMode, Project};

        // Build a v9 project with non-default timing.
        let mut project = Project::default();
        let mut cue = Cue::new("cue-alpha", serde_json::json!({"layers": []}), None);
        cue.in_time_s = 2.5;
        cue.hold_time_s = Some(10.0);
        cue.out_time_s = 1.0;
        cue.fire_mode = CueFireMode::Follow;
        cue.bpm_quantize = BpmQuantize::Bars(4);
        project.cues.push(cue);

        // Serialize → migrate (should be a no-op for v9) → deserialize.
        let json_value = serde_json::to_value(&project).expect("serialize v9 project");
        let (migrated, _) = migrate(json_value).expect("migrate v9 project");
        let restored: Project = serde_json::from_value(migrated).expect("deserialize v9 project");

        assert_eq!(restored.cues.len(), 1, "one cue must survive round-trip");
        assert_eq!(restored.cues[0].name, "cue-alpha");
        assert!(
            (restored.cues[0].in_time_s - 2.5).abs() < 1e-6,
            "in_time_s must survive round-trip"
        );
        assert_eq!(restored.cues[0].hold_time_s, Some(10.0));
        assert!(
            (restored.cues[0].out_time_s - 1.0).abs() < 1e-6,
            "out_time_s must survive round-trip"
        );
        assert_eq!(restored.cues[0].fire_mode, CueFireMode::Follow);
        assert_eq!(restored.cues[0].bpm_quantize, BpmQuantize::Bars(4));
    }

    /// P7.3.1 — A v9 project with a per-layer `warp` field migrates to v10
    /// with `bezier_mesh: Some(...)` present on each layer.  The `anchors`
    /// array must equal the original `grid` verbatim.  All handles must be
    /// `None`.  The `mask_polygon`, `mask_feather`, and `zone_role` are
    /// preserved.
    #[test]
    fn migrate_v9_to_v10_adds_bezier_mesh() {
        use crate::project::schema::Project;

        let v9_json = serde_json::json!({
            "schema_version": 9,
            "layers": [
                {
                    "id": "layer-1",
                    "kind": {"Svg": {"svg_path": "test.svg"}},
                    "enabled": true,
                    "transform": {"translate": [0.0, 0.0], "rotate_deg": 0.0, "scale": [1.0, 1.0], "anchor": [0.0, 0.0]},
                    "effects": [],
                    "blend_mode": "Normal",
                    "opacity": 1.0,
                    "warp": {
                        "rows": 1,
                        "cols": 1,
                        "grid": [[[0.25, 0.25], [0.75, 0.25]], [[0.25, 0.75], [0.75, 0.75]]],
                        "mask_polygon": [[0.1, 0.2], [0.8, 0.2], [0.8, 0.8]],
                        "mask_feather": 0.05,
                        "zone_role": "window"
                    }
                }
            ],
            "output_targets": [{"fallback_index": 0, "rgb_matrix": [[1.0,0.0,0.0],[0.0,1.0,0.0],[0.0,0.0,1.0]]}]
        });

        let (migrated, _) = migrate(v9_json).expect("migrate v9 → v11 (cascades through v10)");

        assert_eq!(
            migrated["schema_version"], CURRENT_SCHEMA_VERSION,
            "must be CURRENT_SCHEMA_VERSION (v10 → v11)"
        );

        let layer = &migrated["layers"][0];
        let bm = &layer["bezier_mesh"];
        assert!(!bm.is_null(), "bezier_mesh must be present after migration");

        // anchors == original grid
        assert_eq!(
            bm["anchors"], layer["warp"]["grid"],
            "anchors must equal original grid verbatim"
        );
        // rows / cols preserved
        assert_eq!(bm["rows"], 1_u64, "rows must be 1");
        assert_eq!(bm["cols"], 1_u64, "cols must be 1");
        // All handles_h are null (2×2 grid → 2×2 handle array)
        let handles_h = bm["handles_h"].as_array().expect("handles_h is array");
        assert_eq!(handles_h.len(), 2, "handles_h has rows+1 = 2 rows");
        for row in handles_h {
            for cell in row.as_array().expect("inner row is array") {
                assert!(cell.is_null(), "every handle_h entry must be null");
            }
        }
        // mask_polygon, mask_feather, zone_role preserved
        assert_eq!(
            bm["mask_polygon"],
            serde_json::json!([[0.1, 0.2], [0.8, 0.2], [0.8, 0.8]])
        );
        assert!((bm["mask_feather"].as_f64().unwrap() - 0.05).abs() < 1e-6);
        assert_eq!(bm["zone_role"], "window");

        // Full round-trip through typed struct
        let project: Project =
            serde_json::from_value(migrated).expect("deserialize migrated v10 project");
        let lc = &project.layers[0];
        let mesh = lc.bezier_mesh.as_ref().expect("bezier_mesh must be Some");
        assert_eq!(mesh.rows, 1);
        assert_eq!(mesh.cols, 1);
        assert_eq!(mesh.anchors.len(), 2); // rows+1
        assert_eq!(mesh.anchors[0].len(), 2); // cols+1
        assert!(
            mesh.handles_h.iter().flatten().all(|h| h.is_none()),
            "all handles_h must be None"
        );
        assert!(
            mesh.handles_v.iter().flatten().all(|h| h.is_none()),
            "all handles_v must be None"
        );
        // BezierMesh::from_warp_mesh / to_warp_mesh_lossless round-trip
        let warp_mesh = lc.warp.clone();
        let from_warp = crate::project::schema::BezierMesh::from_warp_mesh(&warp_mesh);
        let recovered = from_warp
            .to_warp_mesh_lossless()
            .expect("lossless round-trip");
        assert_eq!(
            warp_mesh.grid, recovered.grid,
            "from_warp_mesh → to_warp_mesh_lossless must be lossless for all-None handles"
        );
    }

    /// P7.4.1 — A v10 project with `bezier_mesh.mask_polygon` + `mask_feather`
    /// migrates to v11 with `mask_graph: Some(...)` containing a single Polygon
    /// node.  `mask_polygon` and `mask_feather` must be preserved in the Polygon
    /// node.
    #[test]
    fn migrate_v10_to_v11_adds_mask_graph() {
        use crate::project::schema::{MaskGraph, MaskNode, Project};

        // Build a v10 project with a warp that has a non-empty mask_polygon.
        let v10_json = serde_json::json!({
            "schema_version": 10,
            "layers": [
                {
                    "id": "layer-1",
                    "kind": {"Svg": {"svg_path": "test.svg"}},
                    "enabled": true,
                    "transform": {"translate": [0.0, 0.0], "rotate_deg": 0.0, "scale": [1.0, 1.0], "anchor": [0.0, 0.0]},
                    "effects": [],
                    "blend_mode": "Normal",
                    "opacity": 1.0,
                    "warp": {
                        "rows": 1,
                        "cols": 1,
                        "grid": [[[0.0, 0.0], [1.0, 0.0]], [[0.0, 1.0], [1.0, 1.0]]],
                        "mask_polygon": [[0.1, 0.2], [0.9, 0.2], [0.9, 0.8], [0.1, 0.8]],
                        "mask_feather": 0.03,
                        "zone_role": null
                    },
                    "bezier_mesh": {
                        "rows": 1,
                        "cols": 1,
                        "anchors": [[[0.0, 0.0], [1.0, 0.0]], [[0.0, 1.0], [1.0, 1.0]]],
                        "handles_h": [[null, null], [null, null]],
                        "handles_v": [[null, null], [null, null]],
                        "mask_polygon": [[0.1, 0.2], [0.9, 0.2], [0.9, 0.8], [0.1, 0.8]],
                        "mask_feather": 0.03,
                        "zone_role": null
                    }
                }
            ],
            "output_targets": [{"fallback_index": 0, "rgb_matrix": [[1.0,0.0,0.0],[0.0,1.0,0.0],[0.0,0.0,1.0]]}]
        });

        let (migrated, _) = migrate(v10_json).expect("migrate v10 → v11");
        assert_eq!(
            migrated["schema_version"], CURRENT_SCHEMA_VERSION,
            "must be CURRENT_SCHEMA_VERSION (v11)"
        );

        let layer = &migrated["layers"][0];
        let mg = &layer["mask_graph"];
        assert!(!mg.is_null(), "mask_graph must be present after migration");

        let nodes = mg["nodes"].as_array().expect("nodes is array");
        assert_eq!(nodes.len(), 1, "single-node MaskGraph after migration");
        assert_eq!(nodes[0]["kind"], "Polygon", "node kind must be Polygon");
        assert_eq!(
            nodes[0]["points"],
            serde_json::json!([[0.1, 0.2], [0.9, 0.2], [0.9, 0.8], [0.1, 0.8]])
        );
        assert!((nodes[0]["feather"].as_f64().unwrap() - 0.03).abs() < 1e-6);

        // Full round-trip through typed struct.
        let project: Project =
            serde_json::from_value(migrated).expect("deserialize migrated v11 project");
        let lc = &project.layers[0];
        let mask_graph = lc.mask_graph.as_ref().expect("mask_graph must be Some");
        assert_eq!(mask_graph.nodes.len(), 1);
        if let MaskNode::Polygon { points, feather } = &mask_graph.nodes[0] {
            assert_eq!(points.len(), 4, "four polygon vertices");
            assert!((feather - 0.03).abs() < 1e-6);
        } else {
            panic!("expected Polygon node, got {:?}", mask_graph.nodes[0]);
        }

        // MaskGraph::from_polygon + identity check.
        let identity = MaskGraph::identity();
        assert_eq!(identity.nodes.len(), 1);
        if let MaskNode::Polygon { points, .. } = &identity.nodes[0] {
            assert!(points.is_empty(), "identity mask has empty polygon");
        } else {
            panic!("identity must have a Polygon node");
        }
    }

    // ---------------------------------------------------------------------------
    // 004-T1.4 — v11 → v12 migration tests
    // ---------------------------------------------------------------------------

    /// 004-T1.4 test 1 — a v11 layer with `treatment: {preset_id: "tone_map", …}`
    /// and two raw effects migrates to 3 EffectNodes, treatment first, all enabled.
    #[test]
    fn migrate_v11_to_v12_folds_treatment_in_front_of_effects() {
        let v11 = serde_json::json!({
            "schema_version": 11,
            "layers": [{
                "id": "a",
                "kind": { "Svg": { "svg_path": "/tmp/a.svg" } },
                "enabled": true,
                "transform": { "translate": [0.0, 0.0], "rotate_deg": 0.0, "scale": [1.0, 1.0], "anchor": [0.0, 0.0] },
                "blend_mode": "Normal",
                "opacity": 1.0,
                // v11 effects are plain Effect objects (not EffectNode)
                "effects": [
                    { "Color": { "hue": { "Static": 0.0 }, "saturation": { "Static": 1.0 }, "brightness": { "Static": 0.0 }, "contrast": { "Static": 1.0 } } },
                    { "Blur": { "radius_px": { "Static": 0.0 } } }
                ],
                "treatment": {
                    "preset_id": "tone_map",
                    "params": { "exposure": 0.5 },
                    "overlay_path": null,
                    "collage_paths": []
                }
            }]
        });

        let (migrated, _) = migrate(v11).expect("migrate v11 → v12");
        let effects = &migrated["layers"][0]["effects"];
        let arr = effects.as_array().expect("effects must be an array");
        assert_eq!(arr.len(), 3, "3 nodes: Treatment + Color + Blur");

        // First node: Treatment
        let first = &arr[0];
        assert_eq!(
            first["enabled"],
            serde_json::json!(true),
            "enabled must be true"
        );
        let treatment_variant = &first["effect"]["Treatment"];
        assert!(
            treatment_variant.is_object(),
            "first effect must be Treatment"
        );
        assert_eq!(treatment_variant["id"], serde_json::json!("tone_map"));
        assert!((treatment_variant["params"]["exposure"].as_f64().unwrap() - 0.5).abs() < 1e-6);

        // Second and third nodes: Color and Blur — all enabled.
        assert_eq!(arr[1]["enabled"], serde_json::json!(true));
        assert!(
            arr[1]["effect"].get("Color").is_some(),
            "second must be Color"
        );
        assert_eq!(arr[2]["enabled"], serde_json::json!(true));
        assert!(arr[2]["effect"].get("Blur").is_some(), "third must be Blur");

        // Full typed deserialise must succeed at v12.
        let _project: crate::project::Project =
            serde_json::from_value(migrated).expect("deserialize migrated v11");
    }

    /// 004-T1.4 test 2 — feeding a v12 value (already migrated) is idempotent:
    /// the output is byte-equal to the input (no double-wrap).
    #[test]
    fn migrate_v11_to_v12_idempotent_on_v12() {
        // Build a v12 project (post-migration shape): effects already have EffectNode form.
        let v12 = serde_json::json!({
            "schema_version": 12,
            "layers": [{
                "id": "b",
                "kind": { "Svg": { "svg_path": "/tmp/b.svg" } },
                "enabled": true,
                "transform": { "translate": [0.0, 0.0], "rotate_deg": 0.0, "scale": [1.0, 1.0], "anchor": [0.0, 0.0] },
                "blend_mode": "Normal",
                "opacity": 1.0,
                "effects": [
                    { "enabled": true, "effect": { "Color": { "hue": { "Static": 0.0 }, "saturation": { "Static": 1.0 }, "brightness": { "Static": 0.0 }, "contrast": { "Static": 1.0 } } } }
                ]
            }]
        });

        let (migrated, _) = migrate(v12.clone()).expect("migrate v12");
        // schema_version is updated to CURRENT (also 12) — that's fine.
        // The effects array must be unchanged: still 1 node, not double-wrapped.
        let effects = &migrated["layers"][0]["effects"];
        let arr = effects.as_array().expect("effects must be array");
        assert_eq!(arr.len(), 1, "idempotent: still 1 node after re-migration");
        assert_eq!(arr[0]["enabled"], serde_json::json!(true));
        assert!(
            arr[0]["effect"].get("Color").is_some(),
            "Color node preserved"
        );
    }

    // ---------------------------------------------------------------------------
    // 005-T2.1 — v12 → v13 migration tests
    // ---------------------------------------------------------------------------

    /// 005-T2.1 — A v12 project migrates to v13 with no semantic change:
    /// all layer data is preserved byte-for-byte; only schema_version changes.
    #[test]
    fn migrate_v12_to_v13_no_semantic_change() {
        let v12 = serde_json::json!({
            "schema_version": 12,
            "layers": [{
                "id": "a",
                "kind": { "Svg": { "svg_path": "/tmp/a.svg" } },
                "enabled": true,
                "transform": { "translate": [0.0, 0.0], "rotate_deg": 0.0, "scale": [1.0, 1.0], "anchor": [0.0, 0.0] },
                "blend_mode": "Normal",
                "opacity": 1.0,
                "effects": [
                    { "enabled": true, "effect": { "Color": { "hue": { "Static": 0.0 }, "saturation": { "Static": 1.0 }, "brightness": { "Static": 0.0 }, "contrast": { "Static": 1.0 } } } }
                ]
            }]
        });

        let (migrated, _) = migrate(v12).expect("migrate v12 → v13");
        assert_eq!(
            migrated["schema_version"],
            serde_json::json!(CURRENT_SCHEMA_VERSION),
            "schema_version must be bumped to CURRENT_SCHEMA_VERSION (15)"
        );

        // Layer data must be semantically unchanged.
        let layer = &migrated["layers"][0];
        assert_eq!(layer["id"], "a");
        assert_eq!(layer["blend_mode"], "Normal");
        let effects = layer["effects"].as_array().expect("effects is array");
        assert_eq!(effects.len(), 1, "still 1 effect after no-op migration");
        assert_eq!(effects[0]["enabled"], serde_json::json!(true));
        assert!(
            effects[0]["effect"].get("Color").is_some(),
            "Color effect preserved"
        );

        // Full typed round-trip.
        let project: crate::project::Project =
            serde_json::from_value(migrated).expect("deserialize migrated v12 project");
        assert_eq!(project.schema_version, CURRENT_SCHEMA_VERSION);
        assert_eq!(project.layers.len(), 1);
    }

    /// 008-T1.2 — Saving a default project produces `schema_version: 15`.
    #[test]
    fn new_project_saves_with_current_schema_version() {
        use crate::project::Project;

        let project = Project::default();
        let json_value = serde_json::to_value(&project).expect("serialize project");
        assert_eq!(
            json_value["schema_version"],
            serde_json::json!(CURRENT_SCHEMA_VERSION),
            "a freshly created project must serialize with the current schema_version"
        );
    }

    /// 004-T1.4 test 3 — treatment with `overlay_path` pointing to a non-existent
    /// file migrates without reading the filesystem: the path is carried verbatim.
    #[test]
    fn migrate_v11_to_v12_byte_for_byte_with_missing_overlay() {
        let nonexistent = "/nonexistent/does/not/exist/overlay.png";
        let v11 = serde_json::json!({
            "schema_version": 11,
            "layers": [{
                "id": "c",
                "kind": { "Svg": { "svg_path": "/tmp/c.svg" } },
                "enabled": true,
                "transform": { "translate": [0.0, 0.0], "rotate_deg": 0.0, "scale": [1.0, 1.0], "anchor": [0.0, 0.0] },
                "blend_mode": "Normal",
                "opacity": 1.0,
                "effects": [],
                "treatment": {
                    "preset_id": "texture_overlay",
                    "params": {},
                    "overlay_path": nonexistent,
                    "collage_paths": []
                }
            }]
        });

        // Must not panic, must not try to open the file.
        let (migrated, _) = migrate(v11).expect("migrate v11 with missing overlay — must succeed");
        let effects = &migrated["layers"][0]["effects"];
        let arr = effects.as_array().expect("effects must be array");
        assert_eq!(arr.len(), 1, "one EffectNode (the Treatment)");
        let treatment = &arr[0]["effect"]["Treatment"];
        assert_eq!(treatment["id"], serde_json::json!("texture_overlay"));
        // overlay_path carried verbatim — no filesystem access.
        assert_eq!(
            treatment["overlay_path"].as_str().unwrap(),
            nonexistent,
            "overlay_path must be preserved byte-for-byte"
        );
    }

    // ---------------------------------------------------------------------------
    // 007-T0.3 — v13 → v14 migration tests
    // ---------------------------------------------------------------------------

    /// 007-T0.3 — a v13 project (no `rig` key, no layer `name` key) migrates to
    /// v14 with an empty `rig` and `layers[0].name == None`; every other byte
    /// of layer data is unchanged.
    #[test]
    fn migrate_v13_to_v14_adds_empty_rig() {
        let v13 = serde_json::json!({
            "schema_version": 13,
            "layers": [{
                "id": "a",
                "kind": { "Svg": { "svg_path": "/tmp/a.svg" } },
                "enabled": true,
                "transform": { "translate": [0.0, 0.0], "rotate_deg": 0.0, "scale": [1.0, 1.0], "anchor": [0.0, 0.0] },
                "blend_mode": "Normal",
                "opacity": 1.0,
                "effects": [
                    { "enabled": true, "effect": { "Color": { "hue": { "Static": 0.0 }, "saturation": { "Static": 1.0 }, "brightness": { "Static": 0.0 }, "contrast": { "Static": 1.0 } } } }
                ]
            }]
        });

        let (migrated, _) = migrate(v13).expect("migrate v13 → v14");
        assert_eq!(
            migrated["schema_version"],
            serde_json::json!(CURRENT_SCHEMA_VERSION),
            "schema_version must be bumped to CURRENT_SCHEMA_VERSION (15)"
        );
        assert_eq!(
            migrated["rig"],
            serde_json::json!({"universes": [], "fixtures": []}),
            "v13 → v14 must insert an empty rig"
        );
        // No `name` key was injected on the layer — the typed struct's
        // `#[serde(default)]` handles that, not the JSON migration step.
        assert!(
            migrated["layers"][0].get("name").is_none(),
            "migration must not inject a layer name key"
        );

        // Layer data is otherwise byte-for-byte unchanged.
        let layer = &migrated["layers"][0];
        assert_eq!(layer["id"], "a");
        assert_eq!(layer["blend_mode"], "Normal");
        let effects = layer["effects"].as_array().expect("effects is array");
        assert_eq!(effects.len(), 1, "effects unchanged by rig migration");

        // Full typed round-trip: layers[0].name is None, rig is empty.
        let project: crate::project::Project =
            serde_json::from_value(migrated).expect("deserialize migrated v13 project");
        assert_eq!(project.schema_version, CURRENT_SCHEMA_VERSION);
        assert_eq!(project.layers[0].name, None);
        assert_eq!(project.rig, crate::rig::schema::Rig::default());
    }

    /// 007-T0.3 — the migration is idempotent: feeding a v14 value (already
    /// carrying a non-empty `rig`) through `migrate` leaves it untouched.
    #[test]
    fn migrate_v13_to_v14_idempotent_on_v14() {
        let v14 = serde_json::json!({
            "schema_version": 14,
            "layers": [],
            "rig": {
                "universes": [{"id": 0, "label": "u0", "artnet_dest": null, "rate_hz": 44}],
                "fixtures": []
            }
        });
        let (migrated, _) = migrate(v14.clone()).expect("migrate v14 (no-op)");
        assert_eq!(
            migrated["rig"], v14["rig"],
            "an already-v14 project's rig must be left untouched"
        );
    }

    // ── 008-T1.2: v14 → v15 CanvasSample-params migration ──────────────

    /// A v14 project with a bare-string `"CanvasSample"` fixture migrates
    /// to v15 with the object form, and the typed `Project` deserialises
    /// it as `CanvasSample { params: {} }`.
    #[test]
    fn migrate_v14_to_v15_rewrites_string_canvas_sample() {
        let v14 = serde_json::json!({
            "schema_version": 14,
            "layers": [],
            "rig": {
                "universes": [],
                "fixtures": [
                    { "id": 1, "name": "strip-1", "content": "CanvasSample" }
                ]
            }
        });
        let (migrated, _) = migrate(v14).expect("migrate v14 → v15");
        assert_eq!(
            migrated["schema_version"],
            serde_json::json!(CURRENT_SCHEMA_VERSION)
        );
        assert_eq!(
            migrated["rig"]["fixtures"][0]["content"],
            serde_json::json!({"CanvasSample": {"params": {}}}),
            "bare string form must become the object form"
        );

        let project: crate::project::Project =
            serde_json::from_value(migrated).expect("deserialize migrated v15 project");
        assert_eq!(
            project.rig.fixtures[0].content,
            crate::rig::schema::FixtureContent::CanvasSample {
                params: std::collections::HashMap::new()
            }
        );
    }

    /// The v14 → v15 step must also walk `cues[*].snapshot.rig.fixtures[*]`
    /// — a cue's snapshot is a whole-project JSON blob that `restore_scene`
    /// (`src/project/mod.rs`) deserialises directly, without ever calling
    /// `migrate()`. If the nested snapshot were left with the bare-string
    /// form, `restore_scene` on a pre-v15 cue would fail to deserialise
    /// forever once the typed enum stops accepting it.
    #[test]
    fn migrate_v14_to_v15_walks_cue_snapshots() {
        let snapshot_fixture = serde_json::json!({ "id": 7, "content": "CanvasSample" });
        let v14 = serde_json::json!({
            "schema_version": 14,
            "layers": [],
            "rig": { "universes": [], "fixtures": [] },
            "cues": [
                {
                    "name": "cue-1",
                    "snapshot": {
                        "schema_version": 14,
                        "layers": [],
                        "rig": { "universes": [], "fixtures": [snapshot_fixture] }
                    }
                }
            ]
        });
        let (migrated, _) = migrate(v14).expect("migrate v14 → v15");
        assert_eq!(
            migrated["cues"][0]["snapshot"]["rig"]["fixtures"][0]["content"],
            serde_json::json!({"CanvasSample": {"params": {}}}),
            "the cue snapshot's nested fixture content must be rewritten too"
        );

        let project: crate::project::Project =
            serde_json::from_value(migrated).expect("deserialize migrated v15 project");
        assert_eq!(project.cues.len(), 1);

        // The load-bearing check: `restore_scene` deserialises the cue's
        // snapshot Value directly, with no `migrate()` call of its own.
        let mut restored = project.clone();
        crate::project::restore_scene(&mut restored, &project.cues[0].snapshot)
            .expect("restore_scene must succeed on the migrated snapshot");
        assert_eq!(
            restored.rig.fixtures[0].content,
            crate::rig::schema::FixtureContent::CanvasSample {
                params: std::collections::HashMap::new()
            }
        );
    }

    /// Idempotent: object-shaped `CanvasSample` content (already migrated,
    /// or freshly authored with non-empty params) is left byte-for-byte
    /// untouched by a second pass through `migrate`.
    #[test]
    fn migrate_v14_to_v15_idempotent_on_object_form() {
        let v15 = serde_json::json!({
            "schema_version": 15,
            "layers": [],
            "rig": {
                "universes": [],
                "fixtures": [
                    { "id": 1, "content": {"CanvasSample": {"params": {"inset": 0.1}}} }
                ]
            }
        });
        let before = v15["rig"]["fixtures"][0]["content"].clone();
        let (migrated, _) = migrate(v15).expect("migrate v15");
        // Only the content is this step's business; v15 → v16 adds
        // `patch.transfer` alongside it.
        assert_eq!(
            migrated["rig"]["fixtures"][0]["content"], before,
            "object-shaped CanvasSample content must be left untouched"
        );
    }

    /// `Solid` / `Effect` content was never a bare string, so it must be
    /// untouched by the v14 → v15 step.
    #[test]
    fn migrate_v14_to_v15_leaves_solid_and_effect_untouched() {
        let v14 = serde_json::json!({
            "schema_version": 14,
            "layers": [],
            "rig": {
                "universes": [],
                "fixtures": [
                    { "id": 1, "content": {"Solid": {"rgb": [1, 2, 3]}} },
                    {
                        "id": 2,
                        "content": {
                            "Effect": {
                                "effect_id": "chase",
                                "params": {},
                                "palette": "sunset"
                            }
                        }
                    }
                ]
            }
        });
        let before: Vec<_> = v14["rig"]["fixtures"]
            .as_array()
            .unwrap()
            .iter()
            .map(|f| f["content"].clone())
            .collect();
        let (migrated, _) = migrate(v14).expect("migrate v14 → current");
        let after: Vec<_> = migrated["rig"]["fixtures"]
            .as_array()
            .unwrap()
            .iter()
            .map(|f| f["content"].clone())
            .collect();
        assert_eq!(
            after, before,
            "Solid/Effect content must be untouched by the CanvasSample migration"
        );
    }

    // ── 007-T3.1: mesh-coherence fixup ──────────────────────────────────

    /// A layer whose `warp.grid` and `bezier_mesh.anchors` disagree —
    /// exactly what a 1.1 build wrote after a corner drag.
    fn drifted_project(bow_the_bezier: bool) -> Project {
        use crate::project::schema::{BezierMesh, WarpMesh};
        let mut p = Project::default();
        p.layers.push(crate::project::schema::layer_from_image_path(
            "l1",
            std::path::PathBuf::from("a.png"),
        ));
        let layer = &mut p.layers[0];
        layer.warp = WarpMesh::default_placement();
        layer.bezier_mesh = Some(BezierMesh::from_grid(&layer.warp));
        if bow_the_bezier {
            let bm = layer.bezier_mesh.as_mut().unwrap();
            bm.handles_h[0][0] = Some([0.4, 0.05]);
        }
        // The operator's drag: only the legacy grid moved.
        layer.warp.grid[0][0] = [0.01, 0.02];
        assert!(!p.layers[0].mesh_is_coherent(), "fixture must be drifted");
        p
    }

    #[test]
    fn fixup_rebuilds_a_straight_bezier_from_the_dragged_grid() {
        let mut p = drifted_project(false);
        assert_eq!(migrate_v14_fixup_mesh_coherence(&mut p), 1);
        assert!(p.layers[0].mesh_is_coherent());
        assert_eq!(
            p.layers[0].bezier_mesh.as_ref().unwrap().anchors[0][0],
            [0.01, 0.02],
            "a straight mesh carries no information the grid doesn't — the drag wins"
        );
        assert_eq!(p.layers[0].warp.grid[0][0], [0.01, 0.02]);
    }

    #[test]
    fn fixup_keeps_authored_curvature_and_mirrors_it_into_the_grid() {
        let mut p = drifted_project(true);
        let anchor = p.layers[0].bezier_mesh.as_ref().unwrap().anchors[0][0];
        assert_eq!(migrate_v14_fixup_mesh_coherence(&mut p), 1);
        assert!(p.layers[0].mesh_is_coherent());
        assert_eq!(
            p.layers[0].warp.grid[0][0], anchor,
            "the curved mesh is authoritative — the grid mirror follows it"
        );
        assert_eq!(
            p.layers[0].bezier_mesh.as_ref().unwrap().handles_h[0][0],
            Some([0.4, 0.05]),
            "authored curvature must survive the fixup"
        );
    }

    #[test]
    fn fixup_is_idempotent_and_a_no_op_on_a_coherent_project() {
        let mut p = drifted_project(false);
        assert_eq!(migrate_v14_fixup_mesh_coherence(&mut p), 1);
        let before = serde_json::to_value(&p).expect("serialize");
        assert_eq!(
            migrate_v14_fixup_mesh_coherence(&mut p),
            0,
            "a second pass must find nothing to repair"
        );
        let after = serde_json::to_value(&p).expect("serialize");
        assert_eq!(before, after);
    }

    #[test]
    fn fixup_leaves_a_pre_v10_layer_alone() {
        let mut p = drifted_project(false);
        p.layers[0].bezier_mesh = None;
        assert_eq!(migrate_v14_fixup_mesh_coherence(&mut p), 0);
    }

    // ── 009-T1.5 — v15 → v16: Patch.transfer ─────────────────────────────

    fn v15_with_cue() -> serde_json::Value {
        let fixtures = serde_json::json!([
            { "id": 1, "patch": {"universe": 1, "start_channel": 1, "color_order": "Rgb"} },
            { "id": 2 }
        ]);
        serde_json::json!({
            "schema_version": 15,
            "layers": [],
            "rig": { "universes": [], "fixtures": fixtures.clone() },
            "cues": [
                { "name": "versioned", "snapshot": {
                    "schema_version": 15,
                    "layers": [],
                    "rig": { "universes": [], "fixtures": fixtures.clone() },
                    "cues": [ { "name": "nested", "snapshot": {
                        "schema_version": 15, "layers": [],
                        "rig": { "universes": [], "fixtures": fixtures.clone() }
                    } } ]
                } },
                { "name": "unversioned", "snapshot": {
                    "layers": [],
                    "rig": { "universes": [], "fixtures": fixtures }
                } }
            ]
        })
    }

    #[test]
    fn migrate_v15_to_v16_writes_identity_transfer_everywhere_it_matters() {
        let (m, _) = migrate(v15_with_cue()).expect("migrate v15 → v16");
        assert_eq!(
            m["schema_version"],
            serde_json::json!(CURRENT_SCHEMA_VERSION)
        );
        for fx in m["rig"]["fixtures"].as_array().unwrap() {
            assert_eq!(fx["patch"]["transfer"]["gamma"], serde_json::json!(1.0));
        }
        // Versioned snapshot: ran through the chain (re-stamped) and patched.
        let snap = &m["cues"][0]["snapshot"];
        assert_eq!(
            snap["schema_version"],
            serde_json::json!(CURRENT_SCHEMA_VERSION)
        );
        assert_eq!(
            snap["rig"]["fixtures"][0]["patch"]["transfer"]["gamma"],
            serde_json::json!(1.0)
        );
        // …but its own nested cues are left alone (depth 1 only).
        let nested = &snap["cues"][0]["snapshot"];
        assert!(
            nested["rig"]["fixtures"][0]["patch"]
                .get("transfer")
                .is_none()
        );
        assert_eq!(nested["schema_version"], serde_json::json!(15));
        // Unversioned snapshot: hand-patched fallback.
        let un = &m["cues"][1]["snapshot"];
        assert_eq!(
            un["rig"]["fixtures"][1]["patch"]["transfer"]["gamma"],
            serde_json::json!(1.0)
        );
    }

    #[test]
    fn migrate_v15_to_v16_is_idempotent_and_keeps_authored_transfer() {
        let mut v = v15_with_cue();
        v["rig"]["fixtures"][0]["patch"]["transfer"] = serde_json::json!({"gamma": 2.4});
        let (once, _) = migrate(v).unwrap();
        assert_eq!(
            once["rig"]["fixtures"][0]["patch"]["transfer"]["gamma"],
            serde_json::json!(2.4)
        );
        let mut again_in = once.clone();
        again_in["schema_version"] = serde_json::json!(15);
        let (twice, _) = migrate(again_in).unwrap();
        assert_eq!(twice["rig"], once["rig"]);
    }

    #[test]
    fn migrated_v15_project_deserialises_with_legacy_transfer() {
        let (m, _) = migrate(v15_with_cue()).unwrap();
        let p: crate::project::Project = serde_json::from_value(m).expect("typed load");
        for fx in &p.rig.fixtures {
            assert_eq!(fx.patch.transfer, crate::rig::schema::Transfer::LEGACY);
        }
        // New fixtures in the app get the LED default instead.
        assert_eq!(
            crate::rig::schema::Patch::default().transfer,
            crate::rig::schema::Transfer::LED
        );
    }

    // --- 009-T2.3 schema v16 → v17 (LayerKind::Pattern) ---

    /// v16 → v17 is additive: nothing but the stamp changes, on the live
    /// project and on its cue snapshots (which keep their own stamp — the
    /// step never walks them, and `restore_scene` keeps the live version).
    #[test]
    fn migrate_v16_to_v17_is_additive() {
        let (v16, _) = migrate(v15_with_cue()).unwrap();
        let mut v16 = v16;
        v16["schema_version"] = serde_json::json!(16);
        let before = v16.clone();
        let (m, _) = migrate(v16).expect("migrate v16 → v17");
        assert_eq!(
            m["schema_version"],
            serde_json::json!(CURRENT_SCHEMA_VERSION)
        );
        let mut m_unstamped = m.clone();
        m_unstamped["schema_version"] = serde_json::json!(16);
        assert_eq!(m_unstamped, before, "only the version stamp changes");
        let (again, _) = migrate(m.clone()).unwrap();
        assert_eq!(again, m, "idempotent at the current version");
    }

    // --- 009-T4.1 schema v17 → v18 (LayerConfig.outputs) ---

    fn v17_with_layers_and_cues() -> serde_json::Value {
        let layers = serde_json::json!([
            { "id": "a", "kind": {"Svg": {"svg_path": "a.svg"}} },
            { "id": "b", "kind": {"Svg": {"svg_path": "b.svg"}},
              "outputs": {"projector": false, "leds": true} }
        ]);
        serde_json::json!({
            "schema_version": 17,
            "layers": layers.clone(),
            "cues": [
                { "name": "versioned", "snapshot": {
                    "schema_version": 17,
                    "layers": layers.clone(),
                    "cues": [ { "name": "nested", "snapshot": {
                        "schema_version": 17, "layers": layers.clone()
                    } } ]
                } },
                { "name": "unversioned", "snapshot": { "layers": layers } }
            ]
        })
    }

    #[test]
    fn migrate_v17_to_v18_writes_both_on_outputs_on_layers_and_cue_snapshots() {
        let both = serde_json::json!({"projector": true, "leds": true});
        let authored = serde_json::json!({"projector": false, "leds": true});
        let (m, _) = migrate(v17_with_layers_and_cues()).expect("migrate v17 → v18");
        assert_eq!(
            m["schema_version"],
            serde_json::json!(CURRENT_SCHEMA_VERSION)
        );
        assert_eq!(m["layers"][0]["outputs"], both);
        assert_eq!(m["layers"][1]["outputs"], authored, "authored value kept");
        let snap = &m["cues"][0]["snapshot"];
        assert_eq!(
            snap["schema_version"],
            serde_json::json!(CURRENT_SCHEMA_VERSION)
        );
        assert_eq!(snap["layers"][0]["outputs"], both);
        assert_eq!(snap["layers"][1]["outputs"], authored);
        // Depth 1 only: the snapshot's own nested cue is left alone.
        let nested = &snap["cues"][0]["snapshot"];
        assert!(nested["layers"][0].get("outputs").is_none());
        assert_eq!(nested["schema_version"], serde_json::json!(17));
        // Unversioned snapshot: hand-patched.
        assert_eq!(m["cues"][1]["snapshot"]["layers"][0]["outputs"], both);
        // Idempotent.
        let mut again = m.clone();
        again["schema_version"] = serde_json::json!(17);
        let (twice, _) = migrate(again).unwrap();
        assert_eq!(twice["layers"], m["layers"]);
        assert_eq!(twice["cues"][0]["snapshot"]["layers"], snap["layers"]);
    }

    /// A v15 file reaches v18 through the whole chain: its cue snapshot is
    /// migrated once by the v16 step (to current) and left alone by the
    /// v18 step's fast path, and ends up with both-on outputs.
    #[test]
    fn migrate_v15_file_with_layer_cue_reaches_v18_outputs() {
        let mut v = v15_with_cue();
        let layer = serde_json::json!({"id": "a", "kind": {"Svg": {"svg_path": "a.svg"}}});
        v["layers"] = serde_json::json!([layer.clone()]);
        v["cues"][0]["snapshot"]["layers"] = serde_json::json!([layer]);
        let (m, _) = migrate(v).unwrap();
        let both = serde_json::json!({"projector": true, "leds": true});
        assert_eq!(m["layers"][0]["outputs"], both);
        assert_eq!(m["cues"][0]["snapshot"]["layers"][0]["outputs"], both);
    }

    // --- 009-T5.4a schema v18 → v19 (Modulator params) ---

    fn v18_with_params_and_cues() -> serde_json::Value {
        let layers = serde_json::json!([
            { "id": "p", "kind": {"Pattern": {"pattern_id": "amber_swirl",
                "params": {"speed": 0.5, "arms": 3, "twist": {"Sine": {
                    "period_s": 2.0, "amp": 1.0, "phase": 0.0, "offset": 0.0}}}}}},
            { "id": "f", "kind": {"FxLayer": {"preset_id": "x", "params": {"a": 1.0}}}}
        ]);
        let rig = serde_json::json!({"universes": [], "fixtures": [
            { "id": 1, "kind": {"Strip": {"count": 4}},
              "content": {"Effect": {"effect_id": "chase", "params": {"speed": 2.0}}} },
            { "id": 2, "kind": {"Strip": {"count": 4}},
              "content": {"CanvasSample": {"params": {"gain": 1.5}}} }
        ]});
        serde_json::json!({
            "schema_version": 18,
            "layers": layers.clone(),
            "rig": rig.clone(),
            "cues": [
                { "name": "versioned", "snapshot": {
                    "schema_version": 18, "layers": layers.clone(), "rig": rig.clone(),
                    "cues": [ { "name": "nested", "snapshot": {
                        "schema_version": 18, "layers": layers.clone()
                    } } ]
                } },
                { "name": "unversioned", "snapshot": { "layers": layers, "rig": rig } }
            ]
        })
    }

    #[test]
    fn migrate_v18_to_v19_wraps_pattern_and_strip_params_incl_cue_snapshots() {
        let (m, _) = migrate(v18_with_params_and_cues()).expect("migrate v18 → v19");
        assert_eq!(
            m["schema_version"],
            serde_json::json!(CURRENT_SCHEMA_VERSION)
        );
        let check = |p: &serde_json::Value, what: &str| {
            let params = &p["layers"][0]["kind"]["Pattern"]["params"];
            assert_eq!(
                params["speed"],
                serde_json::json!({"Static": 0.5}),
                "{what}"
            );
            assert_eq!(params["arms"], serde_json::json!({"Static": 3.0}), "{what}");
            assert!(
                params["arms"]["Static"].is_f64(),
                "{what}: f64, so it blends"
            );
            assert!(
                params["twist"].get("Sine").is_some(),
                "{what}: modulator kept"
            );
            // FxLayer / CanvasSample maps stay plain f32.
            assert_eq!(
                p["layers"][1]["kind"]["FxLayer"]["params"]["a"], 1.0,
                "{what}"
            );
            if p.get("rig").is_some() {
                let fx = &p["rig"]["fixtures"];
                assert_eq!(
                    fx[0]["content"]["Effect"]["params"]["speed"],
                    serde_json::json!({"Static": 2.0}),
                    "{what}"
                );
                assert_eq!(
                    fx[1]["content"]["CanvasSample"]["params"]["gain"], 1.5,
                    "{what}"
                );
            }
        };
        check(&m, "live");
        let snap = &m["cues"][0]["snapshot"];
        check(snap, "versioned snapshot");
        assert_eq!(
            snap["schema_version"],
            serde_json::json!(CURRENT_SCHEMA_VERSION)
        );
        check(&m["cues"][1]["snapshot"], "unversioned snapshot");
        // Depth 1 only.
        let nested = &snap["cues"][0]["snapshot"];
        assert_eq!(
            nested["layers"][0]["kind"]["Pattern"]["params"]["speed"],
            0.5
        );
        // Idempotent.
        let mut again = m.clone();
        again["schema_version"] = serde_json::json!(18);
        let (twice, _) = migrate(again).unwrap();
        assert_eq!(twice["layers"], m["layers"]);
        assert_eq!(twice["rig"], m["rig"]);
        assert_eq!(twice["cues"][0]["snapshot"]["layers"], snap["layers"]);
        // The migrated kind loads typed.
        let kind: crate::project::schema::LayerKind =
            serde_json::from_value(m["layers"][0]["kind"].clone()).expect("v19 kind loads");
        let crate::project::schema::LayerKind::Pattern { params, .. } = &kind else {
            panic!("pattern layer")
        };
        assert_eq!(params["speed"], crate::modulators::Modulator::Static(0.5));
    }

    /// The lenient reader: an unmigrated v18-shaped params map (scene-pack
    /// template, hand edit) still deserialises, bare numbers as `Static`,
    /// and a v19 map round-trips byte-identically.
    #[test]
    fn modulator_params_accept_bare_numbers_and_round_trip() {
        use crate::modulators::Modulator;
        use crate::rig::schema::FixtureContent;
        let c: FixtureContent = serde_json::from_value(serde_json::json!(
            {"Effect": {"effect_id": "chase", "params": {"speed": 2, "width": {"Static": 0.25}}}}
        ))
        .unwrap();
        let FixtureContent::Effect { params, .. } = &c else {
            panic!()
        };
        assert_eq!(params["speed"], Modulator::Static(2.0));
        assert_eq!(params["width"], Modulator::Static(0.25));
        let v = serde_json::to_value(&c).unwrap();
        assert_eq!(
            v["Effect"]["params"]["speed"],
            serde_json::json!({"Static": 2.0})
        );
        let back: FixtureContent = serde_json::from_value(v).unwrap();
        assert_eq!(back, c);
    }

    /// Serde identity: a layer with no `outputs` key, or a partial one,
    /// deserialises to both-on for the missing half.
    #[test]
    fn layer_outputs_serde_defaults_are_identity() {
        use crate::project::schema::LayerOutputs;
        let o: LayerOutputs = serde_json::from_value(serde_json::json!({})).unwrap();
        assert_eq!(o, LayerOutputs::BOTH);
        let o: LayerOutputs =
            serde_json::from_value(serde_json::json!({"projector": false})).unwrap();
        assert_eq!(o, LayerOutputs::LEDS_ONLY);
        // A real layer saved before v18 (no `outputs` key) loads both-on.
        let layer = crate::project::schema::layer_from_svg_path("a", "a.svg".into());
        let mut json = serde_json::to_value(&layer).unwrap();
        json.as_object_mut().unwrap().remove("outputs");
        let back: crate::project::schema::LayerConfig = serde_json::from_value(json).unwrap();
        assert_eq!(back.outputs, LayerOutputs::BOTH);
        assert_eq!(
            serde_json::to_value(LayerOutputs::default()).unwrap(),
            serde_json::json!({"projector": true, "leds": true})
        );
    }

    /// A v17 Pattern layer round-trips through serde, and a minimal
    /// hand-written one (`pattern_id` only) loads with empty params,
    /// seed 0 and the pattern's own palette (`""`).
    #[test]
    fn pattern_layer_kind_round_trips_and_defaults() {
        use crate::project::schema::LayerKind;
        let k = LayerKind::Pattern {
            pattern_id: "amber_swirl".into(),
            params: crate::modulators::statics([("speed", 0.25_f32)]),
            seed: u64::MAX,
            palette: "fire".into(),
            source_hash: "00ff00ff00ff00ff".into(),
        };
        let v = serde_json::to_value(&k).unwrap();
        assert_eq!(v["Pattern"]["source_hash"], "00ff00ff00ff00ff");
        assert_eq!(v["Pattern"]["seed"], serde_json::json!(u64::MAX));
        let back: LayerKind = serde_json::from_value(v.clone()).unwrap();
        assert_eq!(serde_json::to_value(&back).unwrap(), v);

        let min: LayerKind =
            serde_json::from_value(serde_json::json!({"Pattern": {"pattern_id": "plasma"}}))
                .unwrap();
        let LayerKind::Pattern {
            pattern_id,
            params,
            seed,
            palette,
            source_hash,
        } = min
        else {
            panic!("expected Pattern");
        };
        assert_eq!(
            (pattern_id.as_str(), params.len(), seed, palette.as_str()),
            ("plasma", 0, 0, "")
        );
        assert_eq!(
            source_hash, "",
            "009-T3.5: absent hash = built-in / unknown"
        );
        // An empty hash is not written, so built-in layers' JSON is unchanged.
        let v = serde_json::to_value(LayerKind::Pattern {
            pattern_id: "plasma".into(),
            params: Default::default(),
            seed: 0,
            palette: String::new(),
            source_hash: String::new(),
        })
        .unwrap();
        assert!(v["Pattern"].get("source_hash").is_none());
    }

    /// A v16 file carrying a Pattern layer (a hand edit, or a file saved by
    /// a pre-release build) still migrates and loads.
    #[test]
    fn v16_file_with_a_pattern_layer_loads() {
        let mut p = crate::project::Project::default();
        p.layers.push(crate::project::schema::layer_from_pattern(
            "pat",
            "amber_swirl",
            Default::default(),
            7,
            "",
        ));
        let mut v = serde_json::to_value(&p).unwrap();
        v["schema_version"] = serde_json::json!(16);
        let (m, _) = migrate(v).unwrap();
        let loaded: crate::project::Project = serde_json::from_value(m).unwrap();
        assert_eq!(loaded.schema_version, CURRENT_SCHEMA_VERSION);
        assert!(matches!(
            &loaded.layers.last().unwrap().kind,
            crate::project::schema::LayerKind::Pattern { seed: 7, .. }
        ));
    }

    // --- 010-T0.3 schema v19 → v20 (FixtureKind::Rows) ---

    /// v19 → v20 is additive, exactly like v16 → v17: a new variant of an
    /// externally-tagged enum changes no existing JSON, so nothing but the
    /// stamp moves — live rig, cue snapshots and all.
    #[test]
    fn migrate_v19_to_v20_is_additive() {
        let fixtures = serde_json::json!([
            { "id": 1, "kind": {"Strip": {"count": 60, "reverse": false}} },
            { "id": 2, "kind": {"Panel": {"cols": 8, "rows": 4,
                                          "wiring": "Serpentine", "origin": "TopLeft"}} }
        ]);
        let v19 = serde_json::json!({
            "schema_version": 19,
            "layers": [],
            "rig": { "universes": [], "fixtures": fixtures.clone() },
            "cues": [
                { "name": "versioned", "snapshot": {
                    "schema_version": 19, "layers": [],
                    "rig": { "universes": [], "fixtures": fixtures.clone() }
                } },
                { "name": "unversioned", "snapshot": {
                    "layers": [], "rig": { "universes": [], "fixtures": fixtures }
                } }
            ]
        });
        let before = v19.clone();
        let (m, _) = migrate(v19).expect("migrate v19 → v20");
        assert_eq!(
            m["schema_version"],
            serde_json::json!(CURRENT_SCHEMA_VERSION)
        );
        let mut unstamped = m.clone();
        unstamped["schema_version"] = serde_json::json!(19);
        assert_eq!(unstamped, before, "only the version stamp changes");
        let (again, _) = migrate(m.clone()).unwrap();
        assert_eq!(again, m, "idempotent at the current version");
    }

    // --- 011-T3.2 schema v20 → v21 (Cue.djlink_trigger) ---

    /// v20 → v21 is additive: cues without the field load with `None`, only
    /// the stamp moves, and a v21 trigger round-trips.
    #[test]
    fn migrate_v20_to_v21_is_additive_and_trigger_round_trips() {
        let v20 = serde_json::json!({
            "schema_version": 20,
            "layers": [],
            "cues": [ { "name": "drop", "snapshot": { "schema_version": 20, "layers": [] } } ]
        });
        let before = v20.clone();
        let (m, _) = migrate(v20).expect("migrate v20 → v21");
        assert_eq!(
            m["schema_version"],
            serde_json::json!(CURRENT_SCHEMA_VERSION)
        );
        let mut unstamped = m.clone();
        unstamped["schema_version"] = serde_json::json!(20);
        assert_eq!(unstamped, before, "only the version stamp changes");
        let p: crate::project::Project = serde_json::from_value(m).expect("typed load");
        assert_eq!(p.cues[0].djlink_trigger, None);

        let mut cue = p.cues[0].clone();
        cue.djlink_trigger = Some(crate::project::schema::DjTrigger::TrackMatch {
            deck: crate::modulators::djlink::DeckSel::Master,
            title: "Strobe".into(),
            artist: "deadmau5".into(),
            signature: None,
        });
        let j = serde_json::to_value(&cue).unwrap();
        let back: crate::project::schema::Cue = serde_json::from_value(j).unwrap();
        assert_eq!(back.djlink_trigger, cue.djlink_trigger);
    }

    /// A v20 file carrying a `Rows` fixture loads, keeps every `RowSpan`
    /// field, and re-serialises to the same JSON.
    #[test]
    fn v20_rows_fixture_round_trips() {
        use crate::rig::schema::{FixtureKind, RowSpan};

        let mut p = crate::project::Project::default();
        let id = p.rig.next_fixture_id();
        p.rig.fixtures.push(crate::rig::schema::RigFixture {
            id,
            name: "booth".into(),
            kind: FixtureKind::booth_rows(),
            patch: Default::default(),
            placement: Default::default(),
            content: Default::default(),
            enabled: true,
        });
        let v = serde_json::to_value(&p).unwrap();
        assert_eq!(
            v["schema_version"],
            serde_json::json!(CURRENT_SCHEMA_VERSION)
        );
        let (m, _) = migrate(v.clone()).unwrap();
        assert_eq!(m, v, "already current: nothing to migrate");
        let loaded: crate::project::Project = serde_json::from_value(m).unwrap();
        assert_eq!(loaded.rig.fixtures[0].kind, FixtureKind::booth_rows());
        assert_eq!(loaded.rig.fixtures[0].pixel_count(), 272);

        // An authored span with every field non-default survives too.
        let odd = FixtureKind::Rows {
            rows: vec![RowSpan {
                len: 7,
                reverse: true,
                x: -0.25,
                y: None,
            }],
        };
        let back: FixtureKind =
            serde_json::from_value(serde_json::to_value(&odd).unwrap()).unwrap();
        assert_eq!(back, odd);
    }

    /// A cue snapshot holding a `Rows` fixture survives `restore_scene`,
    /// which deserialises the snapshot `Value` directly with no `migrate()`
    /// call of its own (`src/project/CLAUDE.md`, "Scene snapshots").
    #[test]
    fn v20_cue_snapshot_with_rows_survives_restore_scene() {
        use crate::rig::schema::FixtureKind;

        let mut p = crate::project::Project::default();
        let id = p.rig.next_fixture_id();
        p.rig.fixtures.push(crate::rig::schema::RigFixture {
            id,
            name: "booth".into(),
            kind: FixtureKind::booth_rows(),
            patch: Default::default(),
            placement: Default::default(),
            content: Default::default(),
            enabled: true,
        });
        let snapshot = crate::project::snapshot(&p);

        // The live project has forgotten the fixture; the cue brings it back.
        let mut live = p.clone();
        live.rig.fixtures.clear();
        crate::project::restore_scene(&mut live, &snapshot)
            .expect("restore_scene must accept a Rows fixture");
        assert_eq!(live.rig.fixtures.len(), 1);
        assert_eq!(live.rig.fixtures[0].kind, FixtureKind::booth_rows());
        assert_eq!(
            live.schema_version, CURRENT_SCHEMA_VERSION,
            "restore_scene keeps the live version stamp"
        );
    }
}
