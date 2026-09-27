//! P7.10.1 — `ScenePackManifest`, `ScenePackTemplate`, export, and import.
//!
//! These items are public library API; the binary crate includes this module
//! but has not yet wired every item to a call site.  The allow is module-
//! scoped so the binary's dead-code lint does not reject legit public API.
#![allow(dead_code)]

use std::io::{Read, Write};
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};
use thiserror::Error;

use crate::calibration::schema::new_calibration_id;
use crate::project::schema::LayerConfig;

// ---------------------------------------------------------------------------
// Schema
// ---------------------------------------------------------------------------

/// A single scene template inside a scene pack.
///
/// Wraps a `LayerConfig` (the full layer including warp, effects, kind)
/// and records the normalised zip paths to any referenced assets.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ScenePackTemplate {
    /// Human-readable label for this template in the Preset Browser.
    pub name: String,
    /// The layer configuration (warp, effects, mask, etc.).
    pub layer: LayerConfig,
    /// Zip-relative paths to referenced assets (images, SVGs, .rmap-preset.json).
    /// Paths use forward-slash separators; assets live under `assets/<template_idx>/`.
    #[serde(default)]
    pub asset_paths: Vec<String>,
}

/// Manifest stored as `manifest.json` at the root of the zip.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ScenePackManifest {
    /// Manifest schema version (currently 1; independent of project schema).
    pub schema_version: u32,
    /// Stable UUID identifying this pack across re-exports.
    pub pack_id: String,
    /// Human-readable pack name.
    pub name: String,
    /// Author name (optional).
    #[serde(default)]
    pub author: String,
    /// ISO 8601 creation timestamp.
    pub created_at: String,
    /// List of scene templates included in this pack.
    pub templates: Vec<ScenePackTemplate>,
    /// 009-T3.5 — the **user** patterns (`LayerKind::Pattern` ids that are
    /// not built-ins) the templates reference, embedded as source so the
    /// pack renders on a machine without them. Built-ins ship with rmap and
    /// are never bundled. Absent in older packs.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub patterns: Vec<BundledPattern>,
}

/// 009-T3.5 — one user pattern file carried inside a scene pack.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct BundledPattern {
    /// The `@pattern` id (informational; import re-reads it from `source`).
    pub id: String,
    /// The whole `.wgsl` file.
    pub source: String,
}

/// What [`ScenePackManifest::install_patterns`] did with one bundled file.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PatternInstall {
    /// Written to `<patterns dir>/<id>.wgsl`.
    Installed(String),
    /// The same source is already installed.
    Unchanged(String),
    /// A different file with this id is already installed; the local one
    /// is kept (the operator decides — the layer's hash check will flag
    /// the difference).
    KeptLocal(String),
    /// The bundled source does not validate, or its id is a built-in's;
    /// not installed.
    Rejected { id: String, reason: String },
}

impl ScenePackManifest {
    /// Current manifest schema version.
    pub const CURRENT_VERSION: u32 = 1;

    /// Create a new manifest with a freshly-generated `pack_id`.
    pub fn new(name: impl Into<String>, author: impl Into<String>) -> Self {
        ScenePackManifest {
            schema_version: Self::CURRENT_VERSION,
            pack_id: new_calibration_id(),
            name: name.into(),
            author: author.into(),
            created_at: iso8601_now(),
            templates: Vec::new(),
            patterns: Vec::new(),
        }
    }

    /// 009-T3.5 — embed every user pattern the templates reference, from
    /// `registry` (built-ins are skipped: they ship with rmap). Returns the
    /// ids that are referenced but not installed here (their layers would
    /// render transparent on the other machine too).
    pub fn bundle_user_patterns(
        &mut self,
        registry: &crate::render::patterns::PatternRegistry,
    ) -> Vec<String> {
        use crate::project::schema::LayerKind;
        use crate::render::patterns::PatternOrigin;
        let mut missing = Vec::new();
        for tmpl in &self.templates {
            let LayerKind::Pattern { pattern_id, .. } = &tmpl.layer.kind else {
                continue;
            };
            if self.patterns.iter().any(|p| &p.id == pattern_id) {
                continue;
            }
            match registry.find(pattern_id) {
                Some(e) if e.origin == PatternOrigin::User => self.patterns.push(BundledPattern {
                    id: pattern_id.clone(),
                    source: e.def.source.clone(),
                }),
                Some(_) => {}
                None => {
                    if !missing.contains(pattern_id) {
                        missing.push(pattern_id.clone());
                    }
                }
            }
        }
        missing
    }

    /// 009-T3.5 — install the bundled patterns into `patterns_dir`
    /// (created if missing). Each source is validated first; an id that is
    /// a built-in's or already installed with a different source is not
    /// written. The folder watcher (or the next start) picks the new files
    /// up. Never panics; I/O failures are `Rejected`.
    pub fn install_patterns(&self, patterns_dir: &Path) -> Vec<PatternInstall> {
        use crate::render::patterns::{registry, validate_pattern};
        let mut out = Vec::new();
        if !self.patterns.is_empty() {
            if let Err(e) = std::fs::create_dir_all(patterns_dir) {
                return self
                    .patterns
                    .iter()
                    .map(|p| PatternInstall::Rejected {
                        id: p.id.clone(),
                        reason: format!("cannot create {}: {e}", patterns_dir.display()),
                    })
                    .collect();
            }
        }
        for b in &self.patterns {
            let def = match validate_pattern(&b.source) {
                Ok(v) => v.def,
                Err(e) => {
                    out.push(PatternInstall::Rejected {
                        id: b.id.clone(),
                        reason: e.to_string(),
                    });
                    continue;
                }
            };
            // The id comes from the source (manifest charset: no path
            // separators), never from the manifest field.
            let id = def.id;
            if registry::read_global().is_builtin(&id) {
                out.push(PatternInstall::Rejected {
                    reason: format!("'{id}' is a built-in pattern id"),
                    id,
                });
                continue;
            }
            let path = patterns_dir.join(format!("{id}.wgsl"));
            match std::fs::read_to_string(&path) {
                Ok(existing) if existing == b.source => out.push(PatternInstall::Unchanged(id)),
                Ok(_) => out.push(PatternInstall::KeptLocal(id)),
                Err(_) => match std::fs::write(&path, &b.source) {
                    Ok(()) => out.push(PatternInstall::Installed(id)),
                    Err(e) => out.push(PatternInstall::Rejected {
                        id,
                        reason: format!("write {}: {e}", path.display()),
                    }),
                },
            }
        }
        out
    }

    /// Export this manifest + the referenced assets from `asset_root` to
    /// `path` as a `.rmap-scene-pack.zip`.
    ///
    /// `asset_root` is the directory from which asset paths are resolved.
    /// Assets are stored under `assets/<template_idx>/<filename>` in the zip.
    ///
    /// Writes atomically: a temp file is created first, then renamed.
    pub fn export(&self, path: &Path, asset_root: &Path) -> Result<(), ScenePackError> {
        let parent = path
            .parent()
            .ok_or_else(|| ScenePackError::Io(format!("path has no parent: {}", path.display())))?;
        let tmp_path = parent.join(format!(".scene-pack-{}.tmp", std::process::id()));

        let tmp_file =
            std::fs::File::create(&tmp_path).map_err(|e| ScenePackError::Io(e.to_string()))?;
        let mut zip = zip::ZipWriter::new(tmp_file);

        let options = zip::write::SimpleFileOptions::default()
            .compression_method(zip::CompressionMethod::Deflated);

        // Write manifest.json.
        let manifest_json =
            serde_json::to_string_pretty(self).map_err(|e| ScenePackError::Parse(e.to_string()))?;
        zip.start_file("manifest.json", options)
            .map_err(|e| ScenePackError::Zip(e.to_string()))?;
        zip.write_all(manifest_json.as_bytes())
            .map_err(|e| ScenePackError::Io(e.to_string()))?;

        // Write assets.
        for (tmpl_idx, tmpl) in self.templates.iter().enumerate() {
            for zip_path in &tmpl.asset_paths {
                // Resolve to a filesystem path.
                let local_path = zip_path
                    .split('/')
                    .fold(asset_root.to_path_buf(), |acc, part| acc.join(part));
                if !local_path.exists() {
                    // Skip missing assets — don't fail the export.
                    tracing::warn!(
                        template = tmpl.name,
                        asset = zip_path,
                        "scene pack export: asset not found, skipping"
                    );
                    continue;
                }
                let data =
                    std::fs::read(&local_path).map_err(|e| ScenePackError::Io(e.to_string()))?;
                let asset_entry = format!("assets/{tmpl_idx}/{zip_path}");
                zip.start_file(&asset_entry, options)
                    .map_err(|e| ScenePackError::Zip(e.to_string()))?;
                zip.write_all(&data)
                    .map_err(|e| ScenePackError::Io(e.to_string()))?;
            }
        }

        zip.finish()
            .map_err(|e| ScenePackError::Zip(e.to_string()))?;

        std::fs::rename(&tmp_path, path).map_err(|e| ScenePackError::Io(e.to_string()))?;
        Ok(())
    }

    /// Import a `.rmap-scene-pack.zip` from `path`.
    ///
    /// Extracts to `dest_dir/<pack_id>/`.  Returns the loaded manifest.
    /// If `dest_dir/<pack_id>/` already exists, it is replaced.
    ///
    /// **Zip-slip guard (009-T4 security fix).** The archive is untrusted
    /// (packs are shared between machines, and since 009-T3.5 they carry
    /// user pattern files). `pack_id` must be one plain path component —
    /// it names a directory this function deletes — and every entry name
    /// must resolve inside the pack directory: absolute paths, drive
    /// prefixes, `..` components, backslashes and NUL are refused with
    /// [`ScenePackError::UnsafePath`]. Every name is checked **before**
    /// anything is removed or written, so a rejected archive touches
    /// nothing on disk.
    pub fn import(
        path: &Path,
        dest_dir: &Path,
    ) -> Result<(ScenePackManifest, PathBuf), ScenePackError> {
        let file = std::fs::File::open(path).map_err(|e| ScenePackError::Io(e.to_string()))?;
        let mut zip = zip::ZipArchive::new(file).map_err(|e| ScenePackError::Zip(e.to_string()))?;

        // Load manifest first.
        let manifest: ScenePackManifest = {
            let mut mf = zip
                .by_name("manifest.json")
                .map_err(|_| ScenePackError::MissingManifest)?;
            let mut buf = String::new();
            mf.read_to_string(&mut buf)
                .map_err(|e| ScenePackError::Io(e.to_string()))?;
            serde_json::from_str(&buf).map_err(|e| ScenePackError::Parse(e.to_string()))?
        };

        if !is_plain_component(&manifest.pack_id) {
            return Err(ScenePackError::UnsafePath(format!(
                "pack_id {:?} is not a plain directory name",
                manifest.pack_id
            )));
        }
        let pack_dir = dest_dir.join(&manifest.pack_id);

        // Resolve (and so validate) every entry before touching the disk.
        let mut targets: Vec<(usize, PathBuf, bool)> = Vec::with_capacity(zip.len());
        for i in 0..zip.len() {
            let entry = zip
                .by_index(i)
                .map_err(|e| ScenePackError::Zip(e.to_string()))?;
            let rel = safe_entry_path(entry.name())?;
            // Belt and braces: the zip crate's own check must agree.
            if entry.enclosed_name().is_none() {
                return Err(ScenePackError::UnsafePath(entry.name().to_string()));
            }
            let dest_path = pack_dir.join(&rel);
            if !dest_path.starts_with(&pack_dir) {
                return Err(ScenePackError::UnsafePath(entry.name().to_string()));
            }
            targets.push((i, dest_path, entry.is_dir()));
        }

        // Remove existing pack dir if present (same-ID re-import = replace).
        if pack_dir.exists() {
            std::fs::remove_dir_all(&pack_dir).map_err(|e| ScenePackError::Io(e.to_string()))?;
        }
        std::fs::create_dir_all(&pack_dir).map_err(|e| ScenePackError::Io(e.to_string()))?;

        // Extract all entries (names already validated above).
        for (i, dest_path, is_dir) in targets {
            let mut entry = zip
                .by_index(i)
                .map_err(|e| ScenePackError::Zip(e.to_string()))?;

            if is_dir {
                std::fs::create_dir_all(&dest_path)
                    .map_err(|e| ScenePackError::Io(e.to_string()))?;
            } else {
                if let Some(parent) = dest_path.parent() {
                    std::fs::create_dir_all(parent)
                        .map_err(|e| ScenePackError::Io(e.to_string()))?;
                }
                let mut data = Vec::new();
                entry
                    .read_to_end(&mut data)
                    .map_err(|e| ScenePackError::Io(e.to_string()))?;
                std::fs::write(&dest_path, &data).map_err(|e| ScenePackError::Io(e.to_string()))?;
            }
        }

        Ok((manifest, pack_dir))
    }
}

// ---------------------------------------------------------------------------
// Error type
// ---------------------------------------------------------------------------

/// Errors returned by scene pack export / import.
#[derive(Debug, Error)]
pub enum ScenePackError {
    /// I/O error (file read, write, create, or rename failure).
    #[error("scene pack I/O error: {0}")]
    Io(String),
    /// JSON parse or serialization error.
    #[error("scene pack parse error: {0}")]
    Parse(String),
    /// Zip archive error (corrupt archive, missing entry, etc.).
    #[error("scene pack zip error: {0}")]
    Zip(String),
    /// The zip does not contain `manifest.json` at its root.
    #[error("scene pack is missing manifest.json")]
    MissingManifest,
    /// An entry name (or the manifest's `pack_id`) would resolve outside
    /// the pack directory — absolute, `..`, drive prefix, backslash or NUL
    /// (zip-slip). Nothing was extracted.
    #[error("scene pack entry escapes the pack directory: {0}")]
    UnsafePath(String),
}

/// `true` when `s` is a single, ordinary path component: non-empty, not
/// `.` / `..`, and free of `/`, `\`, `:` and NUL.
fn is_plain_component(s: &str) -> bool {
    !s.is_empty() && s != "." && s != ".." && !s.contains(['/', '\\', ':', '\0'])
}

/// Turn a zip entry name (always `/`-separated) into a relative path that
/// cannot leave its parent: every component must pass
/// [`is_plain_component`] (a trailing `/` for directory entries and `.`
/// segments are tolerated), and the name must not be absolute.
fn safe_entry_path(name: &str) -> Result<PathBuf, ScenePackError> {
    let unsafe_path = || ScenePackError::UnsafePath(name.to_string());
    if name.starts_with('/') || name.contains(['\\', '\0']) {
        return Err(unsafe_path());
    }
    let mut rel = PathBuf::new();
    for part in name.split('/') {
        match part {
            "" | "." => continue,
            p if is_plain_component(p) => rel.push(p),
            _ => return Err(unsafe_path()),
        }
    }
    if rel.as_os_str().is_empty() {
        return Err(unsafe_path());
    }
    Ok(rel)
}

// ---------------------------------------------------------------------------
// Helpers
// ---------------------------------------------------------------------------

fn iso8601_now() -> String {
    use std::time::{SystemTime, UNIX_EPOCH};
    let secs = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0);
    let s = secs % 60;
    let m = (secs / 60) % 60;
    let h = (secs / 3600) % 24;
    let days = secs / 86400;
    let z = days + 719468;
    let era = z / 146097;
    let doe = z - era * 146097;
    let yoe = (doe - doe / 1460 + doe / 36524 - doe / 146096) / 365;
    let y = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let mo = if mp < 10 { mp + 3 } else { mp - 9 };
    let y = if mo <= 2 { y + 1 } else { y };
    format!("{y:04}-{mo:02}-{d:02}T{h:02}:{m:02}:{s:02}Z")
}

// ---------------------------------------------------------------------------
// Tests
// ---------------------------------------------------------------------------

#[cfg(test)]
mod tests {
    use super::*;

    // --- zip-slip guard (009-T4 security fix) ---

    #[test]
    fn safe_entry_path_accepts_ordinary_names() {
        assert_eq!(
            safe_entry_path("manifest.json").unwrap(),
            PathBuf::from("manifest.json")
        );
        assert_eq!(
            safe_entry_path("assets/0/a b.svg").unwrap(),
            PathBuf::from("assets").join("0").join("a b.svg")
        );
        assert_eq!(
            safe_entry_path("assets/./0/").unwrap(),
            PathBuf::from("assets").join("0")
        );
        assert_eq!(
            safe_entry_path("dots..in..name.txt").unwrap(),
            PathBuf::from("dots..in..name.txt")
        );
    }

    #[test]
    fn safe_entry_path_rejects_escapes() {
        for bad in [
            "../evil.wgsl",
            "assets/../../evil",
            "assets/0/..",
            "..",
            "/etc/passwd",
            "/Users/x/Library/Application Support/rmap/patterns/p.wgsl",
            "C:/Windows/evil",
            "assets\\..\\..\\evil",
            "nul\0byte",
            "",
            "./",
        ] {
            assert!(
                matches!(safe_entry_path(bad), Err(ScenePackError::UnsafePath(_))),
                "{bad:?} must be refused"
            );
        }
    }

    /// Write a zip whose manifest has `pack_id` and which carries one extra
    /// entry named `entry`.
    fn malicious_zip(path: &Path, pack_id: &str, entry: &str) {
        use std::io::Write;
        let mut m = ScenePackManifest::new("Evil", "CI");
        m.pack_id = pack_id.to_string();
        let f = std::fs::File::create(path).unwrap();
        let mut zip = zip::ZipWriter::new(f);
        let opts = zip::write::SimpleFileOptions::default();
        zip.start_file("manifest.json", opts).unwrap();
        zip.write_all(serde_json::to_string(&m).unwrap().as_bytes())
            .unwrap();
        zip.start_file(entry, opts).unwrap();
        zip.write_all(b"pwned").unwrap();
        zip.finish().unwrap();
    }

    #[test]
    fn import_refuses_zip_slip_entries_and_writes_nothing() {
        let base = std::env::temp_dir().join(format!("rmap-zipslip-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&base);
        let dest = base.join("packs");
        std::fs::create_dir_all(&dest).unwrap();
        for (i, entry) in [
            "../escaped.txt",
            "assets/../../escaped.txt",
            "/tmp/rmap-zipslip-absolute.txt",
            "assets\\..\\..\\escaped.txt",
        ]
        .iter()
        .enumerate()
        {
            let zip_path = base.join(format!("evil{i}.zip"));
            malicious_zip(&zip_path, "pack_ok", entry);
            let r = ScenePackManifest::import(&zip_path, &dest);
            assert!(
                matches!(r, Err(ScenePackError::UnsafePath(_))),
                "{entry:?}: expected UnsafePath, got {r:?}"
            );
            assert!(!base.join("escaped.txt").exists(), "{entry:?} escaped");
            assert!(!dest.join("escaped.txt").exists(), "{entry:?} escaped");
            assert!(
                !dest.join("pack_ok").exists(),
                "{entry:?}: nothing is extracted from a rejected pack"
            );
        }
        assert!(!Path::new("/tmp/rmap-zipslip-absolute.txt").exists());
        let _ = std::fs::remove_dir_all(&base);
    }

    /// The manifest's `pack_id` names a directory `import` deletes, so it
    /// must not be able to point anywhere else.
    #[test]
    fn import_refuses_a_traversing_pack_id_without_deleting_anything() {
        let base = std::env::temp_dir().join(format!("rmap-zipslip-id-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&base);
        let dest = base.join("packs");
        std::fs::create_dir_all(&dest).unwrap();
        let victim = base.join("victim");
        std::fs::create_dir_all(&victim).unwrap();
        std::fs::write(victim.join("keep.txt"), b"keep").unwrap();
        for (i, id) in ["../victim", "..", "/tmp", "a/b", "", "."]
            .iter()
            .enumerate()
        {
            let zip_path = base.join(format!("evil-id{i}.zip"));
            malicious_zip(&zip_path, id, "assets/0/x.svg");
            let r = ScenePackManifest::import(&zip_path, &dest);
            assert!(
                matches!(r, Err(ScenePackError::UnsafePath(_))),
                "pack_id {id:?}: expected UnsafePath, got {r:?}"
            );
            assert!(
                victim.join("keep.txt").exists(),
                "pack_id {id:?} deleted the victim"
            );
        }
        let _ = std::fs::remove_dir_all(&base);
    }

    /// P7.10.1 — `ScenePackManifest` round-trips through JSON.
    #[test]
    fn manifest_json_round_trip() {
        let m = ScenePackManifest::new("Test Pack", "Test Author");
        let original_id = m.pack_id.clone();
        let json = serde_json::to_string_pretty(&m).expect("serialize");
        let restored: ScenePackManifest = serde_json::from_str(&json).expect("deserialize");
        assert_eq!(
            restored.pack_id, original_id,
            "pack_id must survive round-trip"
        );
        assert_eq!(restored.name, "Test Pack");
        assert_eq!(restored.schema_version, ScenePackManifest::CURRENT_VERSION);
    }

    /// P7.10.1 — Export + Import round-trip: manifest survives zip.
    #[test]
    fn export_import_round_trip_manifest() {
        let tmp = std::env::temp_dir().join(format!(
            "rmap-test-scene-pack-{}.rmap-scene-pack.zip",
            std::process::id()
        ));
        let dest =
            std::env::temp_dir().join(format!("rmap-test-scene-pack-dest-{}", std::process::id()));
        std::fs::create_dir_all(&dest).expect("create dest");

        let m = ScenePackManifest::new("Round-trip Pack", "CI");
        let pack_id = m.pack_id.clone();

        // Export (no assets).
        m.export(&tmp, std::env::temp_dir().as_path())
            .expect("export");
        assert!(tmp.exists(), "zip must exist after export");

        // Import.
        let (restored, pack_dir) = ScenePackManifest::import(&tmp, &dest).expect("import");
        assert_eq!(
            restored.pack_id, pack_id,
            "pack_id must survive export+import"
        );
        assert_eq!(restored.name, "Round-trip Pack");
        assert!(pack_dir.exists(), "pack directory must exist after import");
        assert!(
            pack_dir.join("manifest.json").exists(),
            "manifest.json must be extracted"
        );

        // Re-import of same pack_id replaces the directory (no duplicate).
        let (restored2, _) = ScenePackManifest::import(&tmp, &dest).expect("re-import");
        assert_eq!(
            restored2.pack_id, pack_id,
            "re-import must produce same pack_id"
        );

        // Cleanup.
        let _ = std::fs::remove_file(&tmp);
        let _ = std::fs::remove_dir_all(&pack_dir);
    }

    /// P7.10.1 — Import from a missing file returns Io error.
    #[test]
    fn import_missing_file_returns_io_error() {
        let result = ScenePackManifest::import(
            Path::new("/nonexistent/scene.rmap-scene-pack.zip"),
            std::env::temp_dir().as_path(),
        );
        assert!(
            matches!(result, Err(ScenePackError::Io(_))),
            "missing file must return Io error"
        );
    }

    /// 009-T3.5 — export bundles the referenced user pattern (and not a
    /// built-in), the bundle survives the zip, and import installs it into
    /// the patterns folder: once as `Installed`, again as `Unchanged`, and
    /// a different local file with that id is kept.
    #[test]
    fn user_patterns_travel_with_the_pack() {
        use crate::project::schema::layer_from_pattern;
        use crate::render::patterns::PatternRegistry;
        let src = "// @pattern pack_mine \"Mine\"\nfn pattern(p: PatternIn) -> vec4<f32> {\n    return vec4<f32>(palette(p.pos.x).rgb, 1.0);\n}\n";
        let mut reg = PatternRegistry::with_builtins();
        reg.insert_user(src).unwrap();

        let mut m = ScenePackManifest::new("Patterns", "CI");
        for (name, id) in [
            ("user", "pack_mine"),
            ("builtin", "amber_swirl"),
            ("gone", "pack_gone"),
        ] {
            m.templates.push(ScenePackTemplate {
                name: name.into(),
                layer: layer_from_pattern(name, id, Default::default(), 0, ""),
                asset_paths: vec![],
            });
        }
        let missing = m.bundle_user_patterns(&reg);
        assert_eq!(missing, vec!["pack_gone".to_string()]);
        assert_eq!(m.patterns.len(), 1, "built-ins are never bundled");
        assert_eq!(m.patterns[0].source, src);

        let base = std::env::temp_dir().join(format!("rmap-t35-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&base);
        std::fs::create_dir_all(&base).unwrap();
        let zip = base.join("p.rmap-scene-pack.zip");
        m.export(&zip, &base).unwrap();
        let (back, _) = ScenePackManifest::import(&zip, &base.join("packs")).unwrap();
        assert_eq!(back.patterns, m.patterns);

        let dir = base.join("patterns");
        assert_eq!(
            back.install_patterns(&dir),
            vec![PatternInstall::Installed("pack_mine".into())]
        );
        assert_eq!(
            std::fs::read_to_string(dir.join("pack_mine.wgsl")).unwrap(),
            src
        );
        assert_eq!(
            back.install_patterns(&dir),
            vec![PatternInstall::Unchanged("pack_mine".into())]
        );
        std::fs::write(
            dir.join("pack_mine.wgsl"),
            src.replace("p.pos.x", "p.pos.y"),
        )
        .unwrap();
        assert_eq!(
            back.install_patterns(&dir),
            vec![PatternInstall::KeptLocal("pack_mine".into())]
        );

        // A bundled built-in id or a broken source is rejected, not written.
        let mut evil = back.clone();
        evil.patterns = vec![
            BundledPattern {
                id: "x".into(),
                source: src.replace("pack_mine", "amber_swirl"),
            },
            BundledPattern {
                id: "broken".into(),
                source: "// @pattern broken \"B\"\nfn nope() {}\n".into(),
            },
        ];
        let r = evil.install_patterns(&dir);
        assert!(
            r.iter()
                .all(|i| matches!(i, PatternInstall::Rejected { .. })),
            "{r:?}"
        );
        assert!(!dir.join("amber_swirl.wgsl").exists());
        let _ = std::fs::remove_dir_all(&base);
    }

    /// Packs written before 009-T3.5 have no `patterns` field.
    #[test]
    fn old_manifest_without_patterns_loads() {
        let m = ScenePackManifest::new("Old", "CI");
        let mut v = serde_json::to_value(&m).unwrap();
        assert!(v.get("patterns").is_none(), "empty list not written");
        v.as_object_mut().unwrap().remove("patterns");
        let back: ScenePackManifest = serde_json::from_value(v).unwrap();
        assert!(back.patterns.is_empty());
    }
}
