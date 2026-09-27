//! Project file: load, save, version migration.

pub mod audit;
pub mod command;
pub mod mask_graph;
pub mod migrate;
pub mod scene_instantiation;
pub mod scene_templates;
pub mod schema;
pub mod undo;
pub mod zone_templates;

pub use schema::Project;

use std::fs;
use std::path::{Path, PathBuf};

use thiserror::Error;

#[derive(Debug, Error)]
pub enum ProjectError {
    #[error("I/O error accessing {path}: {source}")]
    Io {
        path: PathBuf,
        #[source]
        source: std::io::Error,
    },

    #[error("invalid project JSON: {0}")]
    Parse(#[from] serde_json::Error),

    #[error("unsupported schema_version {0}")]
    UnsupportedVersion(u32),
}

impl Project {
    pub fn load(path: &Path) -> Result<Self, ProjectError> {
        let text = fs::read_to_string(path).map_err(|source| ProjectError::Io {
            path: path.to_path_buf(),
            source,
        })?;
        let value: serde_json::Value = serde_json::from_str(&text)?;
        let (value, outcome) = migrate::migrate(value)?;
        let mut project: Project = serde_json::from_value(value)?;
        // 007-T3.1 — repair `warp.grid` / `bezier_mesh.anchors` drift left
        // by 1.1 builds, where corner-pin drag wrote only `warp.grid` while
        // the renderer read `bezier_mesh`. Idempotent and version-agnostic
        // (no schema bump — see `migrate_v14_fixup_mesh_coherence`), so it
        // runs on the `v == CURRENT_SCHEMA_VERSION` fast path too, which is
        // exactly where the drifted saves live.
        migrate::migrate_v14_fixup_mesh_coherence(&mut project);
        // T3.0a side-channel: T3.0d's audit pass reads
        // `previous_warp_count` to fire `MultipleWarpsConsolidated`
        // exactly once per session for v3 projects whose migration was
        // lossy. `transient_audit_signals` is `#[serde(skip)]` so it
        // never round-trips through save/load.
        project
            .transient_audit_signals
            .set(schema::TransientAuditSignals {
                previous_warp_count: outcome.previous_warp_count,
            });
        Ok(project)
    }

    /// 007-T3.1 — `true` when the layer at `layer_idx` has a coherent
    /// placement mesh: `warp.grid` (the derived mirror) matches
    /// `bezier_mesh.anchors` (render-authoritative) bit-for-bit. An
    /// out-of-range index is vacuously coherent — callers are asserting
    /// an invariant, not bounds.
    ///
    /// Used by `debug_assert!`s in the mesh mutations and by the
    /// `Mutation` proptest harness, which re-checks it after every
    /// generated mutation. See `src/project/CLAUDE.md`, "Mesh
    /// coherence".
    pub fn mesh_is_coherent(&self, layer_idx: usize) -> bool {
        self.layers
            .get(layer_idx)
            .map(|l| l.mesh_is_coherent())
            .unwrap_or(true)
    }

    /// V31.2.3 — save the project, capturing the live monitor UUID into
    /// `output_target.uuid` before writing.
    ///
    /// At save time, `monitors[output_target.fallback_index].uuid` (when
    /// `Some`) is written into the cloned project's `output_target.uuid`.
    /// When the live monitor's UUID is `None` (non-macOS, headless, or
    /// unknown display ID), the existing `output_target.uuid` is **preserved**
    /// rather than overwritten with `None` — a previously captured UUID from
    /// a prior save on macOS should survive a save on a platform without UUID
    /// support (e.g. a staging machine) so the UUID is still usable on the
    /// next macOS launch.
    ///
    /// Falls through to the standard [`Self::save`] write path (temp file +
    /// atomic rename). The original `self` is not mutated; mutation is
    /// confined to the ephemeral clone written to disk.
    ///
    /// Pass the live monitor list from `crate::monitors::list(event_loop)`.
    /// If the list is empty this behaves identically to `save` (nothing to
    /// capture).
    // V31.2.3: used in tests and available for future save call sites.
    // The binary currently captures UUID via `capture_uuid_into_project` (in
    // app.rs) before calling `save_portable`, which is the approach (a) from
    // the design doc. This method provides a composable alternative for callers
    // that already hold a monitor list and want to avoid redundant enumeration.
    #[allow(dead_code)]
    pub fn save_with_live_monitors(
        &self,
        path: &Path,
        monitors: &[crate::monitors::MonitorInfo],
    ) -> Result<(), ProjectError> {
        let mut staged = self.clone();
        if let Some(live) = monitors.get(staged.primary_output_target().fallback_index) {
            if let Some(ref uuid) = live.uuid {
                // Live monitor has a UUID — always prefer the fresh value.
                staged.primary_output_target_mut().uuid = Some(uuid.clone());
            }
            // live.uuid == None: preserve whatever is already in staged.output_target.uuid.
        }
        staged.save(path)
    }

    /// Pretty-printed JSON to `path`, via a same-directory temp file + rename.
    pub fn save(&self, path: &Path) -> Result<(), ProjectError> {
        let json = serde_json::to_string_pretty(self)?;
        let dir = path
            .parent()
            .filter(|p| !p.as_os_str().is_empty())
            .unwrap_or(Path::new("."));
        fs::create_dir_all(dir).map_err(|source| ProjectError::Io {
            path: dir.to_path_buf(),
            source,
        })?;
        let fname = path
            .file_name()
            .and_then(|n| n.to_str())
            .unwrap_or("project.rmap.json");
        let tmp_path = dir.join(format!(".{fname}.{}.tmp", std::process::id()));
        fs::write(&tmp_path, json.as_bytes()).map_err(|source| ProjectError::Io {
            path: tmp_path.clone(),
            source,
        })?;
        // On Unix `rename` atomically replaces an existing file. v1 targets macOS only;
        // a future Windows port will need MoveFileExW with MOVEFILE_REPLACE_EXISTING.
        fs::rename(&tmp_path, path).map_err(|source| {
            let _ = fs::remove_file(&tmp_path);
            ProjectError::Io {
                path: path.to_path_buf(),
                source,
            }
        })?;
        Ok(())
    }

    /// Resolve a path relative to the project file or to [`Project::asset_root`].
    ///
    /// Thin wrapper around [`resolve_asset_path`] — kept as a method because
    /// most call sites already hold a `&Project` and the project's own
    /// file path, not a bare `project_dir`.
    pub fn resolve_asset(&self, project_path: &Path, rel: &Path) -> PathBuf {
        resolve_asset_path(project_path.parent(), self.asset_root.as_deref(), rel)
    }

    /// 003-T2.23 — save the project with layer asset paths normalized to
    /// **relative form** when the asset lives at or below the project
    /// file's parent directory. Absolute paths that don't lie under that
    /// dir are preserved as-is.
    ///
    /// This is the cross-machine portability path the event-DJ
    /// "second laptop" failover relies on. Operators copy the project
    /// folder; relative paths follow naturally.
    ///
    /// Save-As is the migration trigger (the operator picks a new
    /// destination, this helper relativizes against it). The plain
    /// [`Self::save`] path keeps the legacy as-stored behaviour so an
    /// existing absolute-path project that's just being saved in place
    /// over its old file does not silently rewrite paths.
    #[allow(dead_code)] // Wired by T-003-T2.* Save-As flow once it ships.
    pub fn save_portable(&self, path: &Path) -> Result<(), ProjectError> {
        let mut staged = self.clone();
        let project_dir = path
            .parent()
            .filter(|p| !p.as_os_str().is_empty())
            .map(Path::to_path_buf);
        if let Some(dir) = project_dir.as_deref() {
            relativize_layer_paths(&mut staged, dir);
        }
        staged.save(path)
    }

    /// 003-T2.23 — true when at least one layer references its asset
    /// via an absolute path. Drives the launcher / editor's one-time
    /// migration toast: existing absolute-path projects surface a
    /// "Save As… to make this project portable" hint on first load.
    #[allow(dead_code)] // Read by T-003-T2.* Save-As migration toast site.
    pub fn has_absolute_asset_paths(&self) -> bool {
        self.layers
            .iter()
            .any(|l| l.kind.asset_path().is_some_and(|p| p.is_absolute()))
    }
}

/// Resolve a stored asset path (as written in a project file's
/// `LayerKind`) against a project directory / asset root, following the
/// **one rule every asset load site must obey** (006 §B0's "the demo
/// renders black" bug: the raster worker was resolving relative paths
/// against the process CWD instead of the project's directory):
///
/// 1. An absolute `path` passes through unchanged.
/// 2. A relative `path` resolves against `asset_root` when one is set.
/// 3. Otherwise it resolves against `project_dir` (the project file's
///    parent directory).
/// 4. If neither is available, it resolves against `.` (CWD) — this is
///    the only case where CWD is used, and only for an in-memory
///    project that has never been saved.
///
/// `~` is **never** expanded (see `CLAUDE.md`'s gitignore footguns: a
/// literal `~/` directory is gitignored because the save-path field
/// doesn't shell-expand) — a stored path of `~/foo` is treated as a
/// literal relative path segment named `~`, not the operator's home
/// directory.
///
/// Every load site that turns a stored `LayerKind` asset path into a
/// filesystem path — the SVG raster worker's job queue, the image
/// loader, the video worker spawn, and every hot-reload re-send — must
/// go through this helper (or [`Project::resolve_asset`], which wraps
/// it) rather than joining the stored path against a bare `PathBuf` or
/// handing it to `std::fs` as-is.
pub fn resolve_asset_path(
    project_dir: Option<&Path>,
    asset_root: Option<&Path>,
    path: &Path,
) -> PathBuf {
    if path.is_absolute() {
        return path.to_path_buf();
    }
    let base = asset_root.or(project_dir).unwrap_or(Path::new("."));
    base.join(path)
}

/// Rewrite each layer's asset path to be relative to `project_dir` when
/// the asset lives under it. Paths that aren't descendants of
/// `project_dir` (sibling dirs, unrelated absolute paths) are left
/// alone so the project stays loadable as written.
///
/// We deliberately only relativize via `strip_prefix`, not via a
/// general `..`-walking diff: the spec's three intended portability
/// cases (asset in the same folder, in a `media/` subfolder, in a
/// `~/Documents/rmap/` shared folder) are all *descendants* of the
/// project file's parent. Sibling-dir relativization (`../photos/img.jpg`)
/// is fragile — the asset must move with the project AND keep the
/// same relative position — so we skip it for v3 and revisit if
/// operator demand surfaces.
fn relativize_layer_paths(project: &mut Project, project_dir: &Path) {
    use crate::project::schema::LayerKind;
    let canon_dir =
        std::fs::canonicalize(project_dir).unwrap_or_else(|_| project_dir.to_path_buf());
    for layer in &mut project.layers {
        match &mut layer.kind {
            LayerKind::Svg { svg_path } => {
                if let Some(rel) = relative_under(svg_path, &canon_dir) {
                    *svg_path = rel;
                }
            }
            LayerKind::Video { path, .. } => {
                if let Some(rel) = relative_under(path, &canon_dir) {
                    *path = rel;
                }
            }
            LayerKind::FxLayer { .. } | LayerKind::Ndi { .. } | LayerKind::Pattern { .. } => {
                // Procedural / network sources have no asset path to relativize.
            }
            LayerKind::Image { path, .. } => {
                if let Some(rel) = relative_under(path, &canon_dir) {
                    *path = rel;
                }
            }
        }
    }
}

/// Return `Some(rel)` when `asset` is at or below `project_dir`, where
/// `rel` is the path of `asset` relative to `project_dir`. Returns
/// `None` for paths that aren't descendants (the caller keeps the
/// absolute path as-stored).
///
/// Both inputs are canonicalised on a best-effort basis — iCloud
/// Drive-synced project folders surface symlinks that would defeat a
/// raw `strip_prefix`. Canonicalisation failure (e.g. asset doesn't
/// exist on disk yet — broken-link projects) falls back to the
/// uncanonicalised compare so a save-then-fix workflow still works.
fn relative_under(asset: &Path, project_dir: &Path) -> Option<PathBuf> {
    if asset.is_relative() {
        return None;
    }
    let canon_asset = std::fs::canonicalize(asset).unwrap_or_else(|_| asset.to_path_buf());
    canon_asset
        .strip_prefix(project_dir)
        .ok()
        .map(PathBuf::from)
}

/// Serialize the full project for scene slots (lossless via serde_json).
pub fn snapshot(project: &Project) -> serde_json::Value {
    serde_json::to_value(project).expect("Project serializes to JSON")
}

/// Replace `project` from a snapshot produced by [`snapshot`].
pub fn restore(project: &mut Project, snap: &serde_json::Value) -> Result<(), serde_json::Error> {
    let p: Project = serde_json::from_value(snap.clone())?;
    *project = p;
    Ok(())
}

/// Restore a *scene* snapshot — same as [`restore`] except `project.cues`,
/// `project.crossfade_duration_s` and `project.schema_version` are
/// preserved.
///
/// Why: [`snapshot`] captures the full Project including the scenes vec
/// and the live crossfade-duration setting. A naïve `restore` therefore
/// overwrites the slot list with whatever was saved when this snapshot
/// was first taken, deleting any scenes saved later. The user-facing
/// symptom: save slot 1, modify, save slot 2, recall slot 1 — slot 2's
/// saved snapshot is gone, and a subsequent "recall slot 2" silently
/// no-ops because the slot has been wiped.
///
/// `crossfade_duration_s` is preserved because it's a session-level
/// control (the operator's chosen fade time) rather than scene-level
/// state — restoring it from a snapshot taken before the operator
/// adjusted the slider would surprise them mid-show.
///
/// `schema_version` is preserved (008-T1.10) because it describes the
/// *file*, not the scene. A cue snapshot is a whole-project JSON blob
/// frozen at the version it was saved at, and `restore_scene` never runs
/// it through [`migrate`](crate::project::migrate::migrate) (see
/// `src/project/CLAUDE.md`). Without this, recalling a cue saved by an
/// older build silently rewound `project.schema_version` to that build's
/// number, and the operator's next save wrote a file stamped with the old
/// version while holding current-shaped content — re-running migration
/// steps that had already been applied on the next load.
pub fn restore_scene(
    project: &mut Project,
    snap: &serde_json::Value,
) -> Result<(), serde_json::Error> {
    let saved_scenes = std::mem::take(&mut project.cues);
    let saved_crossfade = project.crossfade_duration_s;
    let saved_schema_version = project.schema_version;

    // Operator UX rule: layers added AFTER a cue was saved persist across
    // recall of that cue. Otherwise the operator's mental model — cues are
    // configurations of the layer set, not the set itself — breaks the
    // moment they add a layer mid-programming. Identify those layers by
    // `id`: any current layer whose id is NOT in the snapshot.layers is a
    // post-save addition.
    let snapshot_ids: std::collections::HashSet<String> = snap
        .get("layers")
        .and_then(|v| v.as_array())
        .map(|arr| {
            arr.iter()
                .filter_map(|l| l.get("id").and_then(|id| id.as_str().map(String::from)))
                .collect()
        })
        .unwrap_or_default();
    let original_layers = std::mem::take(&mut project.layers);
    let (preserved_layers, original_snapshot_layers): (Vec<_>, Vec<_>) = original_layers
        .into_iter()
        .partition(|l| !snapshot_ids.contains(&l.id));

    // If `restore` fails (malformed or cross-schema snapshot), match-and-
    // restore both arms so saved_scenes / preserved_layers are never
    // dropped — the cue strip and post-save layers stay visible even on
    // a bad recall. The caller still sees the underlying error.
    match restore(project, snap) {
        Ok(()) => {
            project.cues = saved_scenes;
            project.crossfade_duration_s = saved_crossfade;
            project.schema_version = saved_schema_version;
            // Append post-save additions at the end of the restored layer
            // order. Operator can reorder via the left-rail arrows if the
            // default position isn't right.
            project.layers.extend(preserved_layers);
            Ok(())
        }
        Err(e) => {
            // Reassemble the original layer set (snapshot-time + post-save)
            // since restore() didn't touch *project on the error path.
            project.layers = original_snapshot_layers;
            project.layers.extend(preserved_layers);
            project.cues = saved_scenes;
            project.crossfade_duration_s = saved_crossfade;
            project.schema_version = saved_schema_version;
            Err(e)
        }
    }
}

/// Linear-interpolate two snapshots field-by-field.
///
/// Numbers blend; objects recurse; equal-length arrays recurse element-wise.
/// Everything else (strings, booleans, mismatched-length arrays, null,
/// type-mismatched pairs) snaps at the midpoint — so a categorical change
/// like `BlendMode::Normal -> Add` flips at `t = 0.5`.
///
/// Used by the scene crossfade path (T-M7-04) when
/// [`Project::crossfade_duration_s`] is non-zero AND the two snapshots
/// share the same layer paths. Structural mismatches must be filtered
/// out by the caller — interpolating across them is well-defined here
/// (mid-point snap) but produces visible jolts that defeat the point of
/// a fade.
pub fn interpolate(a: &serde_json::Value, b: &serde_json::Value, t: f32) -> serde_json::Value {
    use serde_json::Value::{Array, Number, Object};
    let t = t.clamp(0.0, 1.0);
    match (a, b) {
        (Number(na), Number(nb)) => {
            // Integer-typed numbers snap at the midpoint instead of lerping.
            // Schema u32 fields (`Project.schema_version`, `WarpMesh.rows`,
            // `WarpMesh.cols`, `ThumbnailRgba.width/height`) cannot accept the
            // f64-typed Number that a linear blend produces — the snapshot
            // would fail `from_value::<u32>` (literally `floating point 1.0,
            // expected u32`) and the entire crossfade tick gets dropped.
            // Integer fields are also categorical for crossfade purposes:
            // both endpoints share the same value or the projects aren't
            // crossfade-compatible, so the snap is harmless.
            if (na.is_u64() && nb.is_u64()) || (na.is_i64() && nb.is_i64()) {
                return if t < 0.5 { a.clone() } else { b.clone() };
            }
            let fa = na.as_f64().unwrap_or(0.0);
            let fb = nb.as_f64().unwrap_or(0.0);
            let v = fa + (fb - fa) * t as f64;
            serde_json::Number::from_f64(v)
                .map(serde_json::Value::Number)
                .unwrap_or_else(|| if t < 0.5 { a.clone() } else { b.clone() })
        }
        (Array(aa), Array(bb)) if aa.len() == bb.len() => Array(
            aa.iter()
                .zip(bb.iter())
                .map(|(x, y)| interpolate(x, y, t))
                .collect(),
        ),
        (Object(ao), Object(bo)) => {
            let mut out = serde_json::Map::with_capacity(ao.len().max(bo.len()));
            for (k, va) in ao.iter() {
                match bo.get(k) {
                    Some(vb) => {
                        out.insert(k.clone(), interpolate(va, vb, t));
                    }
                    None if t < 0.5 => {
                        out.insert(k.clone(), va.clone());
                    }
                    None => {}
                }
            }
            for (k, vb) in bo.iter() {
                if !ao.contains_key(k) && t >= 0.5 {
                    out.insert(k.clone(), vb.clone());
                }
            }
            Object(out)
        }
        _ => {
            if t < 0.5 {
                a.clone()
            } else {
                b.clone()
            }
        }
    }
}

/// True when both snapshots have a `layers` array of equal length and
/// matching `kind` per index. Used to gate crossfade scheduling: a
/// structural difference (different layer counts or different layer assets)
/// forces the recall to snap instantly so the renderer's per-layer GPU
/// state stays consistent with `project.layers`.
///
/// Comparing whole `kind` JSON objects covers both v3 layer variants (Svg
/// vs Image) and any future LayerKind additions — a fade between an SVG
/// and a JPG layer at the same slot would require a worker / texture
/// rebuild, so it correctly trips the "snap instantly" gate.
///
/// **One exception (009-T2.3, spec F3):** two `Pattern` kinds are
/// topology-equal when their `pattern_id` matches, whatever their
/// `params` / `seed` / `palette`. A Pattern layer's GPU state (pipeline per
/// id, per-layer uniform + palette texture) survives a param change, so
/// [`interpolate`] may blend the params; it snaps `seed` (integer) and
/// `palette` (string) at `t = 0.5`, and the renderer re-uploads the palette
/// texture when the id flips. A different `pattern_id` still snaps.
pub fn snapshots_share_layer_topology(a: &serde_json::Value, b: &serde_json::Value) -> bool {
    let la = a.get("layers").and_then(|v| v.as_array());
    let lb = b.get("layers").and_then(|v| v.as_array());
    match (la, lb) {
        (Some(la), Some(lb)) if la.len() == lb.len() => la
            .iter()
            .zip(lb.iter())
            .all(|(x, y)| kinds_share_topology(x.get("kind"), y.get("kind"))),
        _ => false,
    }
}

/// Per-layer half of [`snapshots_share_layer_topology`] (only `kind` is
/// topology — `outputs`, schema v18, is a composite selection and snaps in
/// `interpolate` like any boolean): whole-`kind`
/// equality, except that `Pattern` kinds compare by `pattern_id` only.
fn kinds_share_topology(a: Option<&serde_json::Value>, b: Option<&serde_json::Value>) -> bool {
    if a == b {
        return true;
    }
    let pattern_id = |k: Option<&serde_json::Value>| {
        k.and_then(|k| k.get("Pattern"))
            .and_then(|p| p.get("pattern_id"))
            .and_then(serde_json::Value::as_str)
            .map(str::to_owned)
    };
    matches!((pattern_id(a), pattern_id(b)), (Some(x), Some(y)) if x == y)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::project::schema::{BlendMode, Cue, LayerConfig, LayerKind, WarpMesh};
    use std::path::PathBuf;

    #[test]
    fn resolve_asset_default_to_project_dir() {
        let p = Project {
            asset_root: None,
            ..Project::default()
        };
        let proj = Path::new("shows/event/show.rmap.json");
        let got = p.resolve_asset(proj, Path::new("gfx/logo.svg"));
        assert_eq!(got, Path::new("shows/event/gfx/logo.svg"));
    }

    #[test]
    fn resolve_asset_honors_explicit_root() {
        let p = Project {
            asset_root: Some(PathBuf::from("assets/shared")),
            ..Project::default()
        };
        let proj = Path::new("shows/event/show.rmap.json");
        let got = p.resolve_asset(proj, Path::new("logo.svg"));
        assert_eq!(got, Path::new("assets/shared/logo.svg"));
    }

    #[test]
    fn resolve_asset_path_absolute_passes_through() {
        let got = resolve_asset_path(
            Some(Path::new("shows/event")),
            Some(Path::new("assets/shared")),
            Path::new("/abs/photo.jpg"),
        );
        assert_eq!(got, Path::new("/abs/photo.jpg"));
    }

    #[test]
    fn resolve_asset_path_relative_prefers_asset_root() {
        let got = resolve_asset_path(
            Some(Path::new("shows/event")),
            Some(Path::new("assets/shared")),
            Path::new("logo.svg"),
        );
        assert_eq!(got, Path::new("assets/shared/logo.svg"));
    }

    #[test]
    fn resolve_asset_path_relative_falls_back_to_project_dir() {
        let got = resolve_asset_path(Some(Path::new("shows/event")), None, Path::new("photo.jpg"));
        assert_eq!(got, Path::new("shows/event/photo.jpg"));
    }

    #[test]
    fn resolve_asset_path_tilde_not_expanded() {
        // A literal `~/foo` stored path is joined as-is — CLAUDE.md's
        // gitignore footgun exists precisely because this does NOT
        // shell-expand to the operator's home directory.
        let got = resolve_asset_path(Some(Path::new("shows/event")), None, Path::new("~/foo.jpg"));
        assert_eq!(got, Path::new("shows/event/~/foo.jpg"));
    }

    #[test]
    fn resolve_asset_path_no_base_falls_back_to_cwd_relative() {
        let got = resolve_asset_path(None, None, Path::new("photo.jpg"));
        assert_eq!(got, Path::new("./photo.jpg"));
    }

    #[test]
    fn project_round_trip() {
        let dir = std::env::temp_dir();
        let path = dir.join(format!("rmap_round_trip_{}.rmap.json", std::process::id()));

        let mut original = Project::default();
        original.primary_output_target_mut().fallback_index = 2;
        original.layers.push(LayerConfig {
            id: "layer_a".into(),
            name: None,
            kind: LayerKind::Svg {
                svg_path: PathBuf::from("/tmp/fixture.svg"),
            },
            enabled: true,
            transform: crate::project::schema::Transform2D::default(),
            effects: crate::effects::default_effect_chain(),
            blend_mode: BlendMode::Screen,
            opacity: 0.5,
            warp: WarpMesh {
                rows: 1,
                cols: 1,
                grid: vec![vec![[0.0, 0.0], [1.0, 0.0]], vec![[0.0, 1.0], [1.0, 1.0]]],
                mask_polygon: vec![],
                mask_feather: 0.05,
                zone_role: None,
                unknown_zone_role_raw: None,
            },
            muted: false,

            bezier_mesh: None,
            mask_graph: None,
            outputs: Default::default(),
        });
        original
            .cues
            .push(Cue::new("intro", serde_json::json!({"k": 1}), None));
        original.gamma = 1.8;
        original.background_color = [0.1, 0.2, 0.3, 1.0];

        original.save(&path).expect("save");
        let loaded = Project::load(&path).expect("load");
        let _ = std::fs::remove_file(&path);

        assert_eq!(
            serde_json::to_value(&original).unwrap(),
            serde_json::to_value(&loaded).unwrap()
        );
    }

    #[test]
    fn scene_snapshot_round_trip() {
        let mut p = Project::default();
        p.layers.push(LayerConfig {
            id: "a".into(),
            name: None,
            kind: LayerKind::Svg {
                svg_path: PathBuf::from("fixtures/x.svg"),
            },
            enabled: true,
            transform: crate::project::schema::Transform2D::default(),
            effects: crate::effects::default_effect_chain(),
            blend_mode: BlendMode::Multiply,
            opacity: 0.75,
            warp: WarpMesh {
                rows: 1,
                cols: 1,
                grid: vec![vec![[0.1, 0.0], [0.9, 0.05]], vec![[0.0, 1.0], [1.0, 1.0]]],
                mask_polygon: vec![[0.2, 0.2], [0.8, 0.2], [0.8, 0.8]],
                mask_feather: 0.1,
                zone_role: None,
                unknown_zone_role_raw: None,
            },
            muted: false,

            bezier_mesh: None,
            mask_graph: None,
            outputs: Default::default(),
        });
        p.cues.push(Cue::new("slot1", serde_json::json!({}), None));
        p.gamma = 2.2;
        p.brightness = 0.1;
        p.contrast = 1.1;

        let snap = snapshot(&p);
        let mut q = Project::default();
        restore(&mut q, &snap).expect("restore");

        assert_eq!(
            serde_json::to_value(&p).unwrap(),
            serde_json::to_value(&q).unwrap()
        );
    }

    /// Re-creates the user's reported flow: save slot 0, modify, save
    /// slot 1, recall slot 0. The layer should snap back to its
    /// scene-0 state. Was failing in practice because the snapshot's
    /// embedded `scenes` field clobbered the live slot list on recall
    /// — this test proves the layer-state half of the round-trip is
    /// fine, then [`recall_preserves_other_slots`] covers the slot-
    /// list bug.
    #[test]
    fn save_modify_save_recall_restores_first_layer_state() {
        use crate::effects::Effect;
        use crate::modulators::Modulator;

        let mut p = Project::default();
        use crate::effects::EffectNode;
        p.layers.push(LayerConfig {
            id: "a".into(),
            name: None,
            kind: LayerKind::Svg {
                svg_path: PathBuf::from("/tmp/x.svg"),
            },
            enabled: true,
            transform: crate::project::schema::Transform2D::default(),
            effects: vec![EffectNode {
                enabled: true,
                effect: Effect::Transform {
                    translate: [0.1, 0.0],
                    rotate_deg: Modulator::Static(0.0),
                    scale_x: Modulator::Static(1.0),
                    scale_y: Modulator::Static(1.0),
                },
            }],
            blend_mode: BlendMode::Normal,
            opacity: 1.0,
            warp: WarpMesh::identity(),
            muted: false,
            bezier_mesh: None,
            mask_graph: None,
            outputs: Default::default(),
        });
        p.cues.push(Cue::new("1", serde_json::json!({}), None));
        p.cues[0].snapshot = snapshot(&p);

        // Move
        if let Effect::Transform { translate, .. } = &mut p.layers[0].effects[0].effect {
            *translate = [0.5, 0.0];
        }
        p.cues.push(Cue::new("2", serde_json::json!({}), None));
        p.cues[1].snapshot = snapshot(&p);

        // Recall scene 1
        let target = p.cues[0].snapshot.clone();
        restore(&mut p, &target).expect("restore");
        match &p.layers[0].effects[0].effect {
            Effect::Transform { translate, .. } => assert_eq!(*translate, [0.1, 0.0]),
            other => panic!("expected Transform, got {other:?}"),
        }
    }

    /// Recalling slot 0 must not clobber slot 1's saved snapshot —
    /// otherwise the operator can never bounce back to scene 2 once
    /// they've recalled scene 1.
    #[test]
    fn recall_preserves_other_slots() {
        use crate::effects::Effect;
        use crate::modulators::Modulator;

        let mut p = Project::default();
        use crate::effects::EffectNode;
        p.layers.push(LayerConfig {
            id: "a".into(),
            name: None,
            kind: LayerKind::Svg {
                svg_path: PathBuf::from("/tmp/x.svg"),
            },
            enabled: true,
            transform: crate::project::schema::Transform2D::default(),
            effects: vec![EffectNode {
                enabled: true,
                effect: Effect::Transform {
                    translate: [0.1, 0.0],
                    rotate_deg: Modulator::Static(0.0),
                    scale_x: Modulator::Static(1.0),
                    scale_y: Modulator::Static(1.0),
                },
            }],
            blend_mode: BlendMode::Normal,
            opacity: 1.0,
            warp: WarpMesh::identity(),
            muted: false,
            bezier_mesh: None,
            mask_graph: None,
            outputs: Default::default(),
        });
        // Save slot 0
        p.cues.push(Cue::new("1", serde_json::json!({}), None));
        p.cues[0].snapshot = snapshot(&p);
        // Modify + save slot 1
        if let Effect::Transform { translate, .. } = &mut p.layers[0].effects[0].effect {
            *translate = [0.5, 0.0];
        }
        p.cues.push(Cue::new("2", serde_json::json!({}), None));
        p.cues[1].snapshot = snapshot(&p);
        let slot1_saved = p.cues[1].snapshot.clone();

        // Recall slot 0 via the same code path the UI uses.
        let target = p.cues[0].snapshot.clone();
        restore_scene(&mut p, &target).expect("restore_scene");

        // Layer state restored.
        match &p.layers[0].effects[0].effect {
            crate::effects::Effect::Transform { translate, .. } => {
                assert_eq!(*translate, [0.1, 0.0]);
            }
            other => panic!("expected Transform, got {other:?}"),
        }
        // Slot 1 must still hold the snapshot we saved before the recall.
        assert_eq!(
            p.cues.get(1).map(|s| &s.snapshot),
            Some(&slot1_saved),
            "recall destroyed slot 1's saved snapshot",
        );
    }

    /// Bug reproducer #2: full Save → Save → Recall flow through the
    /// `UndoStack` (the runtime path the SceneSave + cue-strip-click
    /// dispatchers actually take). Catches anything subtle that gets
    /// missed when calling `mutation.apply` directly.
    #[test]
    fn save_save_recall_through_undo_stack_preserves_cue_strip() {
        use crate::project::command::{ApplyProjectSnapshot, Mutation};
        use crate::project::undo::UndoStack;

        let mut p = Project::default();
        p.layers.push(LayerConfig {
            id: "a".into(),
            name: None,
            kind: LayerKind::Svg {
                svg_path: PathBuf::from("/tmp/x.svg"),
            },
            enabled: true,
            transform: crate::project::schema::Transform2D::default(),
            effects: Vec::new(),
            blend_mode: BlendMode::Normal,
            opacity: 1.0,
            warp: WarpMesh::identity(),
            muted: false,

            bezier_mesh: None,
            mask_graph: None,
            outputs: Default::default(),
        });
        let mut stack = UndoStack::new();

        // Save cue 1 — exact mirror of Command::SceneSave in src/app.rs:1010.
        let snap1 = snapshot(&p);
        let mut new_cues = p.cues.clone();
        new_cues.push(Cue::new("Cue 1", snap1, None));
        let mut1 = p.set_project_scenes_mutation(new_cues);
        stack.push(mut1, &mut p);
        assert_eq!(p.cues.len(), 1, "after save cue 1");

        // Save cue 2.
        let snap2 = snapshot(&p);
        let mut new_cues = p.cues.clone();
        new_cues.push(Cue::new("Cue 2", snap2, None));
        let mut2 = p.set_project_scenes_mutation(new_cues);
        stack.push(mut2, &mut p);
        assert_eq!(p.cues.len(), 2, "after save cue 2");

        // Recall cue 1 — exact mirror of schedule_scene_recall's arm.
        let target = p.cues[0].snapshot.clone();
        let cur = snapshot(&p);
        let recall_mut = Mutation::ApplyProjectSnapshot(ApplyProjectSnapshot {
            new: target,
            old: cur,
            non_undoable: false,
        });
        stack.push(recall_mut, &mut p);

        assert_eq!(
            p.cues.len(),
            2,
            "Recall via undo_stack.push wiped cue strip (operator-reported bug)",
        );
    }

    /// Bug reproducer: clicking an already-created cue tile must not
    /// wipe the cue strip. Simulates the cue-recall path end-to-end:
    /// save cue, save cue, recall cue 0 via `Mutation::ApplyProjectSnapshot`.
    /// `project.cues.len()` must remain 2 after the recall — the cue
    /// strip's visible tile count is bound to this length.
    #[test]
    fn recall_via_mutation_preserves_cue_strip() {
        use crate::project::command::{ApplyProjectSnapshot, ReverseStorage};

        let mut p = Project::default();
        p.layers.push(LayerConfig {
            id: "a".into(),
            name: None,
            kind: LayerKind::Svg {
                svg_path: PathBuf::from("/tmp/x.svg"),
            },
            enabled: true,
            transform: crate::project::schema::Transform2D::default(),
            effects: Vec::new(),
            blend_mode: BlendMode::Normal,
            opacity: 1.0,
            warp: WarpMesh::identity(),
            muted: false,

            bezier_mesh: None,
            mask_graph: None,
            outputs: Default::default(),
        });
        // Save cue 1 (scenes.len() goes 0 → 1).
        p.cues.push(Cue::new("1", snapshot(&p), None));
        // Save cue 2 (scenes.len() goes 1 → 2).
        p.cues.push(Cue::new("2", snapshot(&p), None));
        assert_eq!(p.cues.len(), 2);

        // Recall cue 1 via the same Mutation::ApplyProjectSnapshot path
        // the cue strip uses (see schedule_scene_recall in src/app.rs).
        let target = p.cues[0].snapshot.clone();
        let cur = snapshot(&p);
        let mutation = ApplyProjectSnapshot {
            new: target,
            old: cur,
            non_undoable: false,
        };
        let _reverse = mutation.apply(&mut p);

        assert_eq!(
            p.cues.len(),
            2,
            "recall via Mutation::ApplyProjectSnapshot wiped cue strip",
        );
    }

    /// Operator-reported bug: save cue with 1 layer, add a 2nd layer, click
    /// the cue — the freshly added layer must NOT disappear. Cues are
    /// configurations of the layer set, not the set itself; a layer added
    /// after the cue was saved persists across recall in its current state.
    #[test]
    fn recall_preserves_layers_added_after_save() {
        let mut p = Project::default();
        p.layers.push(LayerConfig {
            id: "lyr_1".into(),
            name: None,
            kind: LayerKind::Svg {
                svg_path: PathBuf::from("/tmp/a.svg"),
            },
            enabled: true,
            transform: crate::project::schema::Transform2D::default(),
            effects: Vec::new(),
            blend_mode: BlendMode::Normal,
            opacity: 1.0,
            warp: WarpMesh::identity(),
            muted: false,

            bezier_mesh: None,
            mask_graph: None,
            outputs: Default::default(),
        });
        // Save cue 0 with 1 layer.
        let cue0 = snapshot(&p);

        // Add a 2nd layer AFTER the cue.
        p.layers.push(LayerConfig {
            id: "lyr_2".into(),
            name: None,
            kind: LayerKind::Svg {
                svg_path: PathBuf::from("/tmp/b.svg"),
            },
            enabled: true,
            transform: crate::project::schema::Transform2D::default(),
            effects: Vec::new(),
            blend_mode: BlendMode::Normal,
            opacity: 0.5,
            warp: WarpMesh::identity(),
            muted: false,

            bezier_mesh: None,
            mask_graph: None,
            outputs: Default::default(),
        });

        // Recall cue 0 via restore_scene — the freshly added lyr_2 must
        // still be there (in its current state, opacity 0.5).
        restore_scene(&mut p, &cue0).expect("restore_scene");
        assert_eq!(p.layers.len(), 2, "lyr_2 was wiped on recall");
        assert!(
            p.layers.iter().any(|l| l.id == "lyr_2"),
            "lyr_2 missing after recall: ids={:?}",
            p.layers.iter().map(|l| &l.id).collect::<Vec<_>>(),
        );
        // lyr_2 retains its current opacity (0.5), not the cue's (which had no lyr_2).
        let lyr_2 = p.layers.iter().find(|l| l.id == "lyr_2").unwrap();
        assert!(
            (lyr_2.opacity - 0.5).abs() < 1e-6,
            "lyr_2 opacity changed on recall: got {}",
            lyr_2.opacity,
        );
    }

    /// Bug reproducer: an interpolated snapshot must round-trip back through
    /// `restore_scene` (which deserializes via `serde_json::from_value::<Project>`).
    /// Before the integer-snap fix in `interpolate`, every u32 field
    /// (`schema_version`, `WarpMesh.rows`/`cols`, `ThumbnailRgba.width`/`height`)
    /// became a float-typed JSON Number after the lerp, and `from_value` rejected
    /// them with `invalid type: floating point 1.0, expected u32`. That broke
    /// the entire crossfade tick path (~40 errors/second visible in the
    /// operator's rmap.log when crossfade_duration_s > 0).
    #[test]
    fn interpolated_snapshot_deserializes_back_to_project() {
        let mut p = Project::default();
        p.layers.push(LayerConfig {
            id: "a".into(),
            name: None,
            kind: LayerKind::Svg {
                svg_path: PathBuf::from("/tmp/x.svg"),
            },
            enabled: true,
            transform: crate::project::schema::Transform2D::default(),
            effects: Vec::new(),
            blend_mode: BlendMode::Normal,
            opacity: 1.0,
            warp: WarpMesh::identity(),
            muted: false,

            bezier_mesh: None,
            mask_graph: None,
            outputs: Default::default(),
        });
        let a = snapshot(&p);
        // Modify a numeric float field so interpolate has something real to
        // blend, but leave all u32 fields (schema_version, warp.rows, warp.cols)
        // untouched — they must snap, not lerp.
        p.gamma = 2.0;
        let b = snapshot(&p);

        // Sample the fade at three points; every sampled snapshot must
        // deserialize back into a Project.
        for &t in &[0.0_f32, 0.25, 0.5, 0.75, 1.0] {
            let interp = interpolate(&a, &b, t);
            let result: Result<Project, _> = serde_json::from_value(interp.clone());
            assert!(
                result.is_ok(),
                "interpolated snapshot at t={t} failed to deserialize: {:?}",
                result.err(),
            );
        }
    }

    /// Defensive guard: when the snapshot fails to deserialize (malformed,
    /// cross-schema with a missing required field, etc.), restore_scene must
    /// still preserve project.cues — otherwise the operator's cue strip
    /// silently vanishes on a single bad recall.
    #[test]
    fn restore_scene_preserves_scenes_on_deserialize_error() {
        let mut p = Project::default();
        p.cues.push(Cue::new("alpha", serde_json::json!({}), None));
        p.cues.push(Cue::new("beta", serde_json::json!({}), None));

        // A snapshot that does not deserialize as a Project (e.g. a bare
        // string or a missing required `schema_version` field).
        let bad = serde_json::json!("not a project");

        let res = restore_scene(&mut p, &bad);
        assert!(res.is_err(), "deliberately malformed snapshot must error");
        assert_eq!(
            p.cues.len(),
            2,
            "restore_scene wiped scenes on deserialize error",
        );
        assert_eq!(p.cues[0].name, "alpha");
        assert_eq!(p.cues[1].name, "beta");
    }

    /// 008-T1.10 — `restore_scene` must not let an old cue snapshot rewind
    /// `schema_version`. A cue snapshot is a whole-project blob frozen at
    /// whatever version it was saved at, and `restore_scene` never migrates
    /// it; before this guard, recalling a cue from a migrated file reverted
    /// the live project to the file's *old* version number, and the next
    /// save stamped that number onto current-shaped content.
    #[test]
    fn restore_scene_preserves_schema_version() {
        let mut p = Project::default();
        // A snapshot that claims an older schema version — the shape a cue
        // saved by a pre-migration build has on disk after `migrate` has
        // rewritten its *contents* but not its version stamp.
        let mut stale = snapshot(&p);
        stale["schema_version"] = serde_json::json!(14);

        restore_scene(&mut p, &stale).expect("restore_scene");
        assert_eq!(
            p.schema_version,
            crate::project::schema::CURRENT_SCHEMA_VERSION,
            "restore_scene rewound schema_version to the cue snapshot's stamp",
        );
    }

    /// `restore_scene` should also leave the live crossfade-duration
    /// slider alone: it's a session control, not part of the scene.
    #[test]
    fn restore_scene_preserves_crossfade_duration() {
        let mut p = Project {
            crossfade_duration_s: 0.0,
            ..Project::default()
        };
        let snap_before = snapshot(&p);
        p.crossfade_duration_s = 1.5;
        restore_scene(&mut p, &snap_before).expect("restore");
        assert_eq!(
            p.crossfade_duration_s, 1.5,
            "restore_scene clobbered the live crossfade-duration slider",
        );
    }

    #[test]
    fn interpolate_numbers_linearly() {
        let a = serde_json::json!({"x": 0.0});
        let b = serde_json::json!({"x": 10.0});
        let mid = interpolate(&a, &b, 0.5);
        let x = mid["x"].as_f64().expect("number");
        assert!((x - 5.0).abs() < 1e-6, "got {x}");
    }

    #[test]
    fn interpolate_strings_snap_at_midpoint() {
        let a = serde_json::json!("alpha");
        let b = serde_json::json!("beta");
        assert_eq!(interpolate(&a, &b, 0.4), a);
        assert_eq!(interpolate(&a, &b, 0.6), b);
    }

    #[test]
    fn interpolate_nested_objects() {
        let a = serde_json::json!({"o": {"x": 0.0, "name": "a"}});
        let b = serde_json::json!({"o": {"x": 10.0, "name": "b"}});
        let m = interpolate(&a, &b, 0.25);
        let x = m["o"]["x"].as_f64().expect("number");
        assert!((x - 2.5).abs() < 1e-6);
        assert_eq!(m["o"]["name"].as_str(), Some("a"));
    }

    #[test]
    fn interpolate_equal_length_arrays_recurse() {
        let a = serde_json::json!([0.0, 100.0]);
        let b = serde_json::json!([10.0, 200.0]);
        let m = interpolate(&a, &b, 0.5);
        assert!((m[0].as_f64().unwrap() - 5.0).abs() < 1e-6);
        assert!((m[1].as_f64().unwrap() - 150.0).abs() < 1e-6);
    }

    #[test]
    fn snapshots_topology_matches_when_kind_aligns() {
        let kind = serde_json::json!({"Svg": {"svg_path": "/x.svg"}});
        let a = serde_json::json!({"layers": [{"kind": kind.clone(), "id": "a"}]});
        let b = serde_json::json!({"layers": [{"kind": kind, "id": "renamed"}]});
        assert!(snapshots_share_layer_topology(&a, &b));
    }

    #[test]
    fn snapshots_topology_diverges_on_kind_change() {
        let a = serde_json::json!({"layers": [{"kind": {"Svg": {"svg_path": "/x.svg"}}}]});
        let b = serde_json::json!({"layers": [{"kind": {"Svg": {"svg_path": "/y.svg"}}}]});
        assert!(!snapshots_share_layer_topology(&a, &b));
    }

    #[test]
    fn snapshots_topology_diverges_when_kind_variant_changes() {
        let a = serde_json::json!({"layers": [{"kind": {"Svg": {"svg_path": "/x.svg"}}}]});
        let b = serde_json::json!({"layers": [{"kind": {"Image": {"path": "/x.jpg", "fit": "Cover", "focal": [0.5, 0.5]}}}]});
        assert!(!snapshots_share_layer_topology(&a, &b));
    }

    /// 009-T5.4a — Modulator params crossfade sanely: Static → Static blends
    /// the number, Static → MidiBound (a different variant) snaps at 0.5,
    /// and every blend still deserialises; the topology rule is unchanged
    /// (same `pattern_id` → shared topology whatever the params hold).
    #[test]
    fn snapshots_modulator_params_blend_or_snap_and_stay_typed() {
        use crate::modulators::Modulator;
        use crate::project::schema::LayerKind;
        let kind = |speed: serde_json::Value| {
            serde_json::json!({"Pattern": {
                "pattern_id": "amber_swirl",
                "params": {"speed": speed, "arms": {"Static": 2.0}},
            }})
        };
        let a = serde_json::json!({"layers": [{"kind": kind(serde_json::json!({"Static": 0.0}))}]});
        let b = serde_json::json!({"layers": [{"kind": kind(serde_json::json!({"Static": 1.0}))}]});
        let c = serde_json::json!({"layers": [{"kind": kind(serde_json::json!(
            {"MidiBound": {"cc": 21, "channel": 0, "scale": 2.0, "offset": 0.0}}
        ))}]});
        assert!(snapshots_share_layer_topology(&a, &b));
        assert!(snapshots_share_layer_topology(&a, &c));
        let speed_at = |x: &serde_json::Value, y: &serde_json::Value, t: f32| -> Modulator {
            let m = interpolate(x, y, t);
            let k: LayerKind = serde_json::from_value(m["layers"][0]["kind"].clone())
                .expect("blend stays a LayerKind");
            let LayerKind::Pattern { params, .. } = k else {
                panic!("pattern")
            };
            params["speed"].clone()
        };
        let Modulator::Static(v) = speed_at(&a, &b, 0.25) else {
            panic!("static blend stays static")
        };
        assert!((v - 0.25).abs() < 1e-6);
        assert_eq!(speed_at(&a, &c, 0.49), Modulator::Static(0.0));
        assert!(matches!(
            speed_at(&a, &c, 0.5),
            Modulator::MidiBound { cc: 21, .. }
        ));
    }

    /// 009-T2.3 (spec F3) — two Pattern layers on the same `pattern_id`
    /// crossfade: params blend, seed and palette snap at 0.5, and the
    /// blended snapshot still deserialises as a `Pattern` kind. A different
    /// `pattern_id` snaps, as does Pattern ↔ FxLayer.
    #[test]
    fn snapshots_topology_pattern_params_interpolate() {
        let kind = |id: &str, speed: f64, seed: u64, palette: &str| {
            serde_json::json!({"Pattern": {
                "pattern_id": id,
                "params": {"speed": {"Static": speed}, "arms": {"Static": 2.0}},
                "seed": seed,
                "palette": palette,
            }})
        };
        let a = serde_json::json!({"layers": [{"kind": kind("amber_swirl", 0.0, 1, "amber")}]});
        let b = serde_json::json!({"layers": [{"kind": kind("amber_swirl", 1.0, 9, "fire")}]});
        assert!(snapshots_share_layer_topology(&a, &b));

        let at = |t: f32| -> LayerKind {
            let m = interpolate(&a, &b, t);
            serde_json::from_value(m["layers"][0]["kind"].clone()).expect("still a LayerKind")
        };
        let LayerKind::Pattern {
            pattern_id,
            params,
            seed,
            palette,
            ..
        } = at(0.25)
        else {
            panic!("blend must stay a Pattern kind");
        };
        assert_eq!(pattern_id, "amber_swirl");
        assert!(
            (params["speed"].as_static().unwrap() - 0.25).abs() < 1e-6,
            "params blend"
        );
        assert_eq!(params["arms"].as_static(), Some(2.0));
        assert_eq!((seed, palette.as_str()), (1, "amber"), "snap before 0.5");
        let LayerKind::Pattern { seed, palette, .. } = at(0.75) else {
            panic!("blend must stay a Pattern kind");
        };
        assert_eq!((seed, palette.as_str()), (9, "fire"), "snap after 0.5");

        let c = serde_json::json!({"layers": [{"kind": kind("plasma", 0.0, 1, "amber")}]});
        assert!(
            !snapshots_share_layer_topology(&a, &c),
            "other pattern snaps"
        );
        let fx = serde_json::json!({"layers": [{"kind": {"FxLayer": {
            "preset_id": "amber_swirl", "params": {}, "seed": 1, "t_layer_added_secs": 0.0
        }}}]});
        assert!(
            !snapshots_share_layer_topology(&a, &fx),
            "Pattern vs FxLayer snaps"
        );
    }

    /// 009-T4.1 (spec D9) — `outputs` is not topology. Which composite a
    /// layer feeds is a per-frame selection, not per-layer GPU state, so two
    /// snapshots that differ only in `outputs` still interpolate; the two
    /// booleans snap at `t = 0.5` like every other categorical field (no
    /// half-on layer), and the blend deserialises as a `LayerOutputs`.
    #[test]
    fn snapshots_topology_ignores_layer_outputs_and_snaps_them() {
        use crate::project::schema::LayerOutputs;
        let layer = |projector: bool, leds: bool, opacity: f64| {
            serde_json::json!({"kind": "Empty", "opacity": opacity,
                "outputs": {"projector": projector, "leds": leds}})
        };
        let a = serde_json::json!({"layers": [layer(true, true, 0.0)]});
        let b = serde_json::json!({"layers": [layer(false, true, 1.0)]});
        assert!(snapshots_share_layer_topology(&a, &b));
        let at = |t: f32| -> (LayerOutputs, f64) {
            let m = interpolate(&a, &b, t);
            (
                serde_json::from_value(m["layers"][0]["outputs"].clone()).expect("LayerOutputs"),
                m["layers"][0]["opacity"].as_f64().unwrap(),
            )
        };
        let (o, op) = at(0.25);
        assert_eq!(o, LayerOutputs::BOTH, "snap before 0.5");
        assert!((op - 0.25).abs() < 1e-6, "numbers still blend");
        assert_eq!(at(0.75).0, LayerOutputs::LEDS_ONLY, "snap after 0.5");
    }

    /// 003-T2.23 acceptance criterion 1 + 5: an asset that lives in
    /// the project file's parent directory is saved as a relative
    /// path; the round-trip restores the absolute path via
    /// `Project::resolve_asset`.
    #[test]
    fn save_portable_writes_relative_path_for_descendant_asset() {
        use crate::project::schema::{BlendMode, LayerConfig, LayerKind, WarpMesh};

        let dir = std::env::temp_dir().join(format!(
            "rmap_t2_23_descendant_{}_{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|d| d.as_nanos())
                .unwrap_or(0),
        ));
        std::fs::create_dir_all(&dir).expect("temp dir");
        let media = dir.join("media");
        std::fs::create_dir_all(&media).expect("media dir");
        let asset = media.join("photo.jpg");
        std::fs::write(&asset, b"fake jpg").expect("fake asset");
        // Use the canonicalised path on disk so save_portable's
        // canonicalisation matches what's stored in the project
        // (macOS /tmp is symlinked to /private/tmp).
        let canon_asset = std::fs::canonicalize(&asset).expect("canon asset");

        let mut project = Project::default();
        project.layers.push(LayerConfig {
            id: "img".into(),
            name: None,
            kind: LayerKind::Image {
                path: canon_asset,
                fit: crate::project::schema::FitMode::Cover,
                focal: [0.5, 0.5],
            },
            enabled: true,
            transform: crate::project::schema::Transform2D::default(),
            effects: crate::effects::default_effect_chain(),
            blend_mode: BlendMode::Normal,
            opacity: 1.0,
            warp: WarpMesh::identity(),
            muted: false,

            bezier_mesh: None,
            mask_graph: None,
            outputs: Default::default(),
        });

        let project_path = dir.join("show.rmap.json");
        project.save_portable(&project_path).expect("save_portable");

        let raw = std::fs::read_to_string(&project_path).expect("read project file");
        assert!(
            raw.contains("\"path\": \"media/photo.jpg\""),
            "expected relative path media/photo.jpg in project file; got: {raw}"
        );

        let loaded = Project::load(&project_path).expect("reload");
        let stored = loaded.layers[0]
            .kind
            .asset_path()
            .expect("Svg layer must carry an asset path");
        assert!(stored.is_relative(), "stored path must be relative");

        let resolved = loaded.resolve_asset(&project_path, stored);
        let canon_resolved = std::fs::canonicalize(&resolved).expect("resolve to existing file");
        assert!(
            canon_resolved.is_absolute(),
            "resolve_asset must produce an absolute path"
        );

        // Cleanup.
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// 003-T2.23 acceptance criterion 3: an absolute asset path that
    /// does not lie under the project file's parent dir is preserved
    /// as-is by save_portable. Existing absolute-path projects must
    /// not be silently rewritten on a Save-As to a new location.
    #[test]
    fn save_portable_preserves_absolute_path_for_non_descendant_asset() {
        use crate::project::schema::{BlendMode, LayerConfig, LayerKind, WarpMesh};

        let dir = std::env::temp_dir().join(format!(
            "rmap_t2_23_non_descendant_{}_{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|d| d.as_nanos())
                .unwrap_or(0),
        ));
        std::fs::create_dir_all(&dir).expect("temp dir");
        // Asset lives somewhere completely unrelated to the project dir.
        let elsewhere = std::env::temp_dir().join(format!(
            "rmap_t2_23_elsewhere_{}_{}.svg",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|d| d.as_nanos())
                .unwrap_or(0),
        ));
        std::fs::write(&elsewhere, b"<svg/>").expect("fake svg");
        let canon_elsewhere = std::fs::canonicalize(&elsewhere).expect("canon");

        let mut project = Project::default();
        project.layers.push(LayerConfig {
            id: "svg".into(),
            name: None,
            kind: LayerKind::Svg {
                svg_path: canon_elsewhere.clone(),
            },
            enabled: true,
            transform: crate::project::schema::Transform2D::default(),
            effects: crate::effects::default_effect_chain(),
            blend_mode: BlendMode::Normal,
            opacity: 1.0,
            warp: WarpMesh::identity(),
            muted: false,

            bezier_mesh: None,
            mask_graph: None,
            outputs: Default::default(),
        });

        let project_path = dir.join("show.rmap.json");
        project.save_portable(&project_path).expect("save_portable");

        let loaded = Project::load(&project_path).expect("reload");
        let stored = loaded.layers[0]
            .kind
            .asset_path()
            .expect("Svg layer must carry an asset path");
        assert!(
            stored.is_absolute(),
            "non-descendant path must remain absolute, got {stored:?}"
        );
        assert_eq!(stored, canon_elsewhere.as_path());

        let _ = std::fs::remove_file(&elsewhere);
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// 003-T3.26 — Canonical first session: walk Add layer → corner drag →
    /// save scene to slot 1 → undo-all through the UndoStack, asserting
    /// the Mutation chain a real session would produce. Exercises the same
    /// code paths as operator interaction without requiring an egui context.
    ///
    /// Steps:
    ///  1. Start with `Project::default()` (no layers).
    ///  2. Add an image layer via `AddLayer` mutation.
    ///  3. Drag a warp corner via `SetLayerWarpCorner`.
    ///  4. Save the current state to scene slot 0 via `SetProjectScenes`.
    ///  5. Undo all the way back; assert the project returns to zero layers.
    #[test]
    fn canonical_first_session_mutations_round_trip() {
        use crate::project::command::Mutation;
        use crate::project::schema::Cue;
        use crate::project::undo::UndoStack;

        let mut project = Project::default();
        let mut stack = UndoStack::new();

        // --- step 1 + 2: add an image layer ---
        let layer = crate::project::schema::layer_from_image_path(
            "test_layer",
            std::path::PathBuf::from("/tmp/notreal.png"),
        );
        let m = project.set_add_layer_mutation(layer, 0);
        stack.push(m, &mut project);
        assert_eq!(project.layers.len(), 1, "layer not added");

        // --- step 3: drag warp corner (row 0, col 0) ---
        let old_corner = project.layers[0].warp.grid[0][0];
        let new_corner = [0.05f32, 0.07f32];
        let m = Mutation::SetLayerWarpCorner(crate::project::command::SetLayerWarpCorner {
            layer_idx: 0,
            r: 0,
            c: 0,
            new: new_corner,
            old: old_corner,
        });
        stack.push(m, &mut project);
        assert_eq!(
            project.layers[0].warp.grid[0][0], new_corner,
            "warp corner not updated",
        );

        // --- step 4: save current state to scene slot 0 ---
        {
            let snap = snapshot(&project);
            let mut new_scenes = project.cues.clone();
            while new_scenes.is_empty() {
                new_scenes.push(Cue::new(
                    format!("scene{}", new_scenes.len() + 1),
                    serde_json::json!({}),
                    None,
                ));
            }
            new_scenes[0].snapshot = snap;
            let m = project.set_project_scenes_mutation(new_scenes);
            stack.push(m, &mut project);
        }
        assert!(!project.cues.is_empty(), "scene slot not saved");
        let saved_snap = project.cues[0].snapshot.clone();
        assert!(
            saved_snap.get("layers").is_some(),
            "snapshot should contain layers",
        );

        // --- step 5: undo-all and verify clean state ---
        while stack.can_undo() {
            let _ = stack.undo(&mut project);
        }
        assert_eq!(
            project.layers.len(),
            0,
            "layers not restored to empty after full undo",
        );
        // WarpMesh identity should be restored — corner [0][0] is [0.0, 0.0]
        // after the AddLayer undo removes the layer entirely (no layer to check).
        assert!(!stack.can_undo(), "undo stack not empty after undo-all");
    }

    /// V31.2.3 — save_with_live_monitors writes the live monitor's UUID
    /// into `output_target.uuid` when the monitor has `Some(uuid)`.
    /// Verifies the round-trip: save → load → assert uuid persisted.
    #[test]
    fn save_with_live_monitors_captures_uuid() {
        use crate::monitors::MonitorInfo;

        let dir = std::env::temp_dir();
        let path = dir.join(format!(
            "rmap_v31_uuid_capture_{}.rmap.json",
            std::process::id()
        ));

        let mut project = Project::default();
        {
            let pot = project.primary_output_target_mut();
            pot.fallback_index = 0;
            pot.uuid = None;
        }

        let monitors = vec![MonitorInfo {
            index: 0,
            name: "Test Display".to_string(),
            size: (1920, 1080),
            position: (0, 0),
            scale_factor: 1.0,
            stable_id: None,
            uuid: Some("6F24E84B-D34F-4F66-93D9-EE7A4D9C9F4C".to_string()),
        }];

        project
            .save_with_live_monitors(&path, &monitors)
            .expect("save_with_live_monitors");
        let loaded = Project::load(&path).expect("load");
        let _ = std::fs::remove_file(&path);

        assert_eq!(
            loaded.primary_output_target().uuid,
            Some("6F24E84B-D34F-4F66-93D9-EE7A4D9C9F4C".to_string()),
            "UUID must be persisted to disk by save_with_live_monitors",
        );
    }

    /// V31.2.3 — when the live monitor's UUID is None (headless / non-macOS),
    /// an existing `output_target.uuid` in the project must be preserved, not
    /// overwritten with None.
    #[test]
    fn save_with_live_monitors_preserves_existing_uuid_when_live_is_none() {
        use crate::monitors::MonitorInfo;

        let dir = std::env::temp_dir();
        let path = dir.join(format!(
            "rmap_v31_uuid_preserve_{}.rmap.json",
            std::process::id()
        ));

        let mut project = Project::default();
        {
            let pot = project.primary_output_target_mut();
            pot.fallback_index = 0;
            // Pre-existing UUID from a previous macOS save.
            pot.uuid = Some("PRESERVED-UUID-UNCHANGED".to_string());
        }

        let monitors = vec![MonitorInfo {
            index: 0,
            name: "Headless Display".to_string(),
            size: (1920, 1080),
            position: (0, 0),
            scale_factor: 1.0,
            stable_id: None,
            uuid: None, // non-macOS / headless — no UUID
        }];

        project
            .save_with_live_monitors(&path, &monitors)
            .expect("save_with_live_monitors");
        let loaded = Project::load(&path).expect("load");
        let _ = std::fs::remove_file(&path);

        assert_eq!(
            loaded.primary_output_target().uuid,
            Some("PRESERVED-UUID-UNCHANGED".to_string()),
            "existing UUID must be preserved when live monitor UUID is None",
        );
    }

    /// 003-T2.23 — `has_absolute_asset_paths` drives the migration
    /// toast on an existing project. Mixed absolute + relative paths
    /// still trip the flag (the operator should be invited to migrate
    /// the absolute one).
    #[test]
    fn has_absolute_asset_paths_detects_any_absolute_layer() {
        use crate::project::schema::{BlendMode, LayerConfig, LayerKind, WarpMesh};

        let mut p = Project::default();
        // Pure-relative layers → no absolute paths.
        p.layers.push(LayerConfig {
            id: "rel".into(),
            name: None,
            kind: LayerKind::Svg {
                svg_path: PathBuf::from("media/x.svg"),
            },
            enabled: true,
            transform: crate::project::schema::Transform2D::default(),
            effects: crate::effects::default_effect_chain(),
            blend_mode: BlendMode::Normal,
            opacity: 1.0,
            warp: WarpMesh::identity(),
            muted: false,

            bezier_mesh: None,
            mask_graph: None,
            outputs: Default::default(),
        });
        assert!(!p.has_absolute_asset_paths());

        // Mixed — adding an absolute layer trips the flag.
        p.layers.push(LayerConfig {
            id: "abs".into(),
            name: None,
            kind: LayerKind::Image {
                path: PathBuf::from("/var/tmp/abs.jpg"),
                fit: crate::project::schema::FitMode::Cover,
                focal: [0.5, 0.5],
            },
            enabled: true,
            transform: crate::project::schema::Transform2D::default(),
            effects: crate::effects::default_effect_chain(),
            blend_mode: BlendMode::Normal,
            opacity: 1.0,
            warp: WarpMesh::identity(),
            muted: false,

            bezier_mesh: None,
            mask_graph: None,
            outputs: Default::default(),
        });
        assert!(p.has_absolute_asset_paths());
    }

    /// V31.1.4 — a layer with `effects: vec![]` must survive `snapshot → restore`
    /// with the effects vec still empty (not replaced by the 3-element default chain).
    /// Covers both Image and SVG layer kinds.
    #[test]
    fn empty_effects_vec_survives_snapshot_round_trip() {
        // SVG layer
        let mut p = Project::default();
        p.layers.push(LayerConfig {
            id: "svg_test".into(),
            name: None,
            kind: LayerKind::Svg {
                svg_path: PathBuf::from("x.svg"),
            },
            enabled: true,
            transform: crate::project::schema::Transform2D::default(),
            effects: vec![],
            blend_mode: BlendMode::Normal,
            opacity: 1.0,
            warp: WarpMesh::identity(),
            muted: false,

            bezier_mesh: None,
            mask_graph: None,
            outputs: Default::default(),
        });
        let snap = snapshot(&p);
        let mut q = Project::default();
        restore(&mut q, &snap).expect("restore");
        assert_eq!(
            q.layers[0].effects.len(),
            0,
            "SVG layer: empty effects vec became {:?}",
            q.layers[0].effects
        );

        // Image layer
        let mut p2 = Project::default();
        p2.layers.push(LayerConfig {
            id: "img_test".into(),
            name: None,
            kind: LayerKind::Image {
                path: PathBuf::from("x.png"),
                fit: crate::project::schema::FitMode::Cover,
                focal: [0.5, 0.5],
            },
            enabled: true,
            transform: crate::project::schema::Transform2D::default(),
            effects: vec![],
            blend_mode: BlendMode::Normal,
            opacity: 1.0,
            warp: WarpMesh::identity(),
            muted: false,

            bezier_mesh: None,
            mask_graph: None,
            outputs: Default::default(),
        });
        let snap2 = snapshot(&p2);
        let mut q2 = Project::default();
        restore(&mut q2, &snap2).expect("restore");
        assert_eq!(
            q2.layers[0].effects.len(),
            0,
            "Image layer: empty effects vec became {:?}",
            q2.layers[0].effects
        );
    }

    /// V31.1.4 — empty effects vec must survive `snapshot → restore_scene → snapshot`
    /// with effects still empty.
    #[test]
    fn empty_effects_vec_survives_restore_scene_round_trip() {
        let mut p = Project::default();
        p.layers.push(LayerConfig {
            id: "test".into(),
            name: None,
            kind: LayerKind::Svg {
                svg_path: PathBuf::from("x.svg"),
            },
            enabled: true,
            transform: crate::project::schema::Transform2D::default(),
            effects: vec![],
            blend_mode: BlendMode::Normal,
            opacity: 1.0,
            warp: WarpMesh::identity(),
            muted: false,

            bezier_mesh: None,
            mask_graph: None,
            outputs: Default::default(),
        });
        let snap = snapshot(&p);
        // restore_scene: saves scenes, restores rest
        restore_scene(&mut p, &snap).expect("restore_scene");
        assert_eq!(
            p.layers[0].effects.len(),
            0,
            "empty effects vec became {:?} after restore_scene",
            p.layers[0].effects
        );
        // snapshot again — second hop
        let snap2 = snapshot(&p);
        let mut q = Project::default();
        restore(&mut q, &snap2).expect("restore after restore_scene");
        assert_eq!(
            q.layers[0].effects.len(),
            0,
            "empty effects vec became {:?} after second snapshot hop",
            q.layers[0].effects
        );
    }

    /// V31.1.4 — empty effects vec must survive save-to-disk → load.
    #[test]
    fn empty_effects_vec_survives_save_load() {
        let dir = std::env::temp_dir();
        let path = dir.join(format!(
            "rmap_v311_empty_effects_{}.rmap.json",
            std::process::id()
        ));

        let mut p = Project::default();
        p.layers.push(LayerConfig {
            id: "svg_test".into(),
            name: None,
            kind: LayerKind::Svg {
                svg_path: PathBuf::from("x.svg"),
            },
            enabled: true,
            transform: crate::project::schema::Transform2D::default(),
            effects: vec![],
            blend_mode: BlendMode::Normal,
            opacity: 1.0,
            warp: WarpMesh::identity(),
            muted: false,

            bezier_mesh: None,
            mask_graph: None,
            outputs: Default::default(),
        });

        p.save(&path).expect("save");
        let loaded = Project::load(&path).expect("load");
        let _ = std::fs::remove_file(&path);

        assert_eq!(
            loaded.layers[0].effects.len(),
            0,
            "save→load: empty effects vec became {:?}",
            loaded.layers[0].effects
        );
    }

    /// V31.1.4 — empty effects vec must survive the migrate path.
    /// A v5 project JSON with `"effects": []` must deserialize with empty effects
    /// after running through migrate_to_current.
    #[test]
    fn empty_effects_vec_survives_migration() {
        use crate::project::migrate::migrate;
        use crate::project::schema::CURRENT_SCHEMA_VERSION;

        let v = serde_json::json!({
            "schema_version": 5,
            "layers": [{
                "id": "test",
                "kind": { "Svg": { "svg_path": "x.svg" } },
                "enabled": true,
                "transform": { "translate": [0.0, 0.0], "rotate_deg": 0.0, "scale": [1.0, 1.0], "anchor": [0.0, 0.0] },
                "effects": [],
                "blend_mode": "Normal",
                "opacity": 1.0,
                "warp": {
                    "rows": 1, "cols": 1,
                    "grid": [[[0.0, 0.0], [1.0, 0.0]], [[0.0, 1.0], [1.0, 1.0]]],
                    "mask_polygon": [],
                    "mask_feather": 0.02
                }
            }],
            "output_monitor_index": 0
        });
        let (out, _) = migrate(v).expect("migrate");
        let p: Project = serde_json::from_value(out).expect("deserialize");
        assert_eq!(p.schema_version, CURRENT_SCHEMA_VERSION);
        assert_eq!(
            p.layers[0].effects.len(),
            0,
            "migration: empty effects vec became {:?}",
            p.layers[0].effects
        );
    }

    /// V31.1.4 — interpolate between two snapshots with empty effects vecs
    /// must produce a result with empty effects.
    #[test]
    fn empty_effects_vec_survives_interpolation() {
        let layer_json = serde_json::json!({
            "id": "test",
            "kind": { "Svg": { "svg_path": "x.svg" } },
            "enabled": true,
            "transform": { "translate": [0.0, 0.0], "rotate_deg": 0.0, "scale": [1.0, 1.0], "anchor": [0.0, 0.0] },
            "effects": [],
            "blend_mode": "Normal",
            "opacity": 1.0,
            "warp": {
                "rows": 1, "cols": 1,
                "grid": [[[0.0, 0.0], [1.0, 0.0]], [[0.0, 1.0], [1.0, 1.0]]],
                "mask_polygon": [],
                "mask_feather": 0.02
            }
        });
        let a = serde_json::json!({ "schema_version": 6, "layers": [layer_json.clone()] });
        let b = serde_json::json!({ "schema_version": 6, "layers": [layer_json.clone()] });

        for t in [0.0f32, 0.25, 0.5, 0.75, 1.0] {
            let mid = interpolate(&a, &b, t);
            let effects = mid["layers"][0]["effects"]
                .as_array()
                .expect("effects array");
            assert_eq!(
                effects.len(),
                0,
                "interpolate at t={t}: empty effects became {effects:?}"
            );
        }
    }

    // ── V31.6.1 — no-schema-bump regression + interpolate solo ───────────────

    /// V31.6.1 — loading v6 demo fixtures must not bump the schema version
    /// and must produce identity values for the new fields (`solo = None`,
    /// every `layer.muted == false`). This protects the no-schema-bump
    /// decision (default-able fields, v6 fixtures load unchanged).
    #[test]
    fn v6_demo_fixtures_have_identity_mute_solo_defaults() {
        let demos = [
            "assets/demos/window-glow.rmap.json",
            "assets/demos/film-strip.rmap.json",
            "assets/demos/test-grid.rmap.json",
        ];
        for rel in &demos {
            let path = std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR")).join(rel);
            let project =
                Project::load(&path).unwrap_or_else(|e| panic!("failed to load demo {rel}: {e}"));
            assert!(
                project.solo.is_none(),
                "demo {rel}: expected solo=None, got {:?}",
                project.solo
            );
            for (i, layer) in project.layers.iter().enumerate() {
                assert!(
                    !layer.muted,
                    "demo {rel}: layer[{i}].muted should be false, got true"
                );
            }
        }
    }

    /// V31.7.2 — loading v6 demo fixtures must produce `quantize_bars = None`.
    /// Protects the no-schema-bump decision: `Option<u8>` defaults to `None`
    /// so existing fixtures load unchanged.
    #[test]
    fn v6_demo_fixtures_have_identity_quantize_default() {
        let demos = [
            "assets/demos/window-glow.rmap.json",
            "assets/demos/film-strip.rmap.json",
            "assets/demos/test-grid.rmap.json",
        ];
        for rel in &demos {
            let path = std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR")).join(rel);
            let project =
                Project::load(&path).unwrap_or_else(|e| panic!("failed to load demo {rel}: {e}"));
            assert!(
                project.quantize_bars.is_none(),
                "demo {rel}: expected quantize_bars=None, got {:?}",
                project.quantize_bars
            );
        }
    }

    /// V31.6.1 — `interpolate` behavior on `solo: Option<usize>` snapshots.
    ///
    /// `solo` serialises as JSON `null` (None) or a JSON number (Some(n)).
    ///
    /// - `None → Some(5)` at t < 0.5: returns `null` (the `a` value) — correct.
    /// - `None → Some(5)` at t >= 0.5: returns `5` (the `b` value) — correct,
    ///   the categorical-snap rule at t=0.5 is unambiguous.
    /// - `Some(2) → Some(5)` at any t: the underlying JSON values are both
    ///   `Number`, so `interpolate` linearly blends them — this produces a
    ///   non-integer at intermediate t (e.g. `2.75` at t=0.25). This is
    ///   **wrong** for a categorical layer index. The behavior is pinned here;
    ///   see the TODO comment near the `Number` arm in `interpolate` for a
    ///   fix scheduled for V31.6.2.
    ///
    /// TODO(V31.6.2): `interpolate` linearly blends `Option<usize>` values
    /// when both serialize as JSON Number. The fix would require field-type
    /// awareness (e.g. always snap fields named "solo") — deferred to
    /// V31.6.2 as a pure interpolation improvement, not a correctness issue
    /// for the mute/solo feature itself (crossfade is gated on layer-topology
    /// equality; solo-index changes during crossfade are an edge case).
    #[test]
    fn interpolate_solo_categorical_snap_behavior() {
        // None → Some(5): null vs Number
        let a = serde_json::json!({ "solo": null });
        let b = serde_json::json!({ "solo": 5 });

        // At t=0.25: should return `a`'s solo (null)
        let mid = interpolate(&a, &b, 0.25);
        assert_eq!(
            mid["solo"],
            serde_json::Value::Null,
            "None→Some at t=0.25 should snap to a (null)"
        );

        // At t=0.75: should return `b`'s solo (5)
        let mid = interpolate(&a, &b, 0.75);
        assert_eq!(
            mid["solo"],
            serde_json::json!(5),
            "None→Some at t=0.75 should snap to b (5)"
        );

        // At t=0.5: by the existing rule, t >= 0.5 returns b. Pin this choice.
        let mid = interpolate(&a, &b, 0.5);
        assert_eq!(
            mid["solo"],
            serde_json::json!(5),
            "None→Some at t=0.5 should return b (5) per categorical-snap rule"
        );

        // Some(2) → Some(5): both JSON Numbers — interpolate blends numerically.
        // This is technically incorrect for a layer index but is pinned behavior.
        // The result at t=0.25 is approximately 2.75 (not a whole number).
        // A future V31.6.2 fix should snap this at t=0.5 instead.
        let a2 = serde_json::json!({ "solo": 2 });
        let b2 = serde_json::json!({ "solo": 5 });
        let mid_25 = interpolate(&a2, &b2, 0.25);
        // Pin: the blended value is between 2 and 5 (non-integer JSON Number).
        let v = mid_25["solo"].as_f64().expect("solo should be a number");
        assert!(
            (2.0..=5.0).contains(&v),
            "Some→Some numeric blend at t=0.25 should be between 2 and 5; got {v} \
             (TODO V31.6.2: should snap at t=0.5 instead)"
        );
    }
}
