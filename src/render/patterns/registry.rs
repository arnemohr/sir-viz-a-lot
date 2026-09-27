//! 009-T2.2 — `PatternRegistry`: every known pattern, built-ins first.
//!
//! One list shared by the audit, the inspector and the render thread
//! (spec F16), so it lives behind an `Arc<RwLock<_>>` — [`global`] hands out
//! the process-wide instance. Built-ins come from the `build.rs`-generated
//! `include_str!` table (`BUILTIN_PATTERN_FILES`) and go through the same
//! [`manifest::parse`] a user file will (Phase 3).

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, OnceLock, RwLock};

use super::manifest::{self, ManifestError, PatternDef};
use super::validate::PatternError;

mod builtins {
    include!(concat!(env!("OUT_DIR"), "/pattern_builtins.rs"));
}

/// `(file name, source)` of every built-in pattern file, sorted by name.
pub fn builtin_files() -> &'static [(&'static str, &'static str)] {
    builtins::BUILTIN_PATTERN_FILES
}

/// Where a registered pattern came from.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PatternOrigin {
    Builtin,
    User,
}

#[derive(Debug, Clone)]
pub struct PatternEntry {
    pub def: Arc<PatternDef>,
    pub origin: PatternOrigin,
    /// `0` for built-ins; every user insert takes a fresh value from the
    /// registry-wide counter (never reused, even after a remove + re-add),
    /// so the pipeline cache knows to rebuild.
    pub revision: u64,
    /// The user file this entry was loaded from (`None` for built-ins).
    pub path: Option<PathBuf>,
}

impl PatternEntry {
    /// What a layer picking this pattern stores as its `source_hash`
    /// (009-T3.5): the user source's hash, `""` for a built-in.
    pub fn layer_hash(&self) -> String {
        match self.origin {
            PatternOrigin::Builtin => String::new(),
            PatternOrigin::User => super::user::source_hash(&self.def.source),
        }
    }

    /// `true` when `layer_hash` is set and no longer matches this entry's
    /// source — the file changed since the show was saved.
    pub fn drifted_from(&self, layer_hash: &str) -> bool {
        self.origin == PatternOrigin::User
            && !layer_hash.is_empty()
            && super::user::source_hash(&self.def.source) != layer_hash
    }
}

/// Status of the user-pattern side that the inspector, the audit and the
/// perform surface read (spec F16: one shared registry).
#[derive(Debug, Clone, Default)]
pub struct PatternRegistry {
    entries: Vec<PatternEntry>,
    /// Last revision handed out (user inserts only).
    last_revision: u64,
    /// Latest failing save per pattern id (or file stem when the manifest
    /// itself failed); cleared by the next good save. The entry for that
    /// id — if any — is the **last good** version and keeps rendering.
    errors: HashMap<String, PatternError>,
    /// User files whose id is a built-in's (the built-in wins; T3.2 audit).
    shadowed: Vec<(String, PathBuf)>,
    /// Pattern ids with a reload queued behind the GoLive / Perform freeze.
    queued: Vec<String>,
    /// Smoothed GPU time of one pattern pass, ms, per pattern id (T3.4b).
    gpu_ms: HashMap<String, f32>,
    /// `TIMESTAMP_QUERY` available on this device (else no timing chip).
    timing_available: bool,
}

pub type SharedPatternRegistry = Arc<RwLock<PatternRegistry>>;

impl PatternRegistry {
    /// The built-ins only. A built-in that fails its manifest parse is a
    /// build bug (the files ship in the binary), so it panics in debug and
    /// is skipped with an error log in release.
    pub fn with_builtins() -> Self {
        let mut r = Self::default();
        for (file, src) in builtin_files() {
            match manifest::parse(src) {
                Ok(def) => {
                    if r.find(&def.id).is_some() {
                        debug_assert!(false, "duplicate built-in pattern id {:?}", def.id);
                        tracing::error!(file, id = %def.id, "duplicate built-in pattern id");
                        continue;
                    }
                    r.entries.push(PatternEntry {
                        def: Arc::new(def),
                        origin: PatternOrigin::Builtin,
                        revision: 0,
                        path: None,
                    });
                }
                Err(e) => {
                    debug_assert!(false, "built-in pattern {file}: {e}");
                    tracing::error!(file, error = %e, "built-in pattern manifest invalid");
                }
            }
        }
        r
    }

    /// Parse and register (or replace) a user pattern. User ids may not
    /// shadow built-ins: the built-in wins and an error is returned.
    pub fn insert_user(&mut self, source: &str) -> Result<Arc<PatternDef>, ManifestError> {
        let def = manifest::parse(source)?;
        self.insert_user_def(def, None).map(|(d, _)| d)
    }

    /// Register (or replace) an already-validated user pattern loaded from
    /// `path`. Returns the stored def and its fresh revision. Refuses to
    /// shadow a built-in.
    pub fn insert_user_def(
        &mut self,
        def: PatternDef,
        path: Option<PathBuf>,
    ) -> Result<(Arc<PatternDef>, u64), ManifestError> {
        let def = Arc::new(def);
        if self.is_builtin(&def.id) {
            return Err(ManifestError {
                line: 0,
                msg: format!("pattern id {:?} is a built-in; rename it", def.id),
            });
        }
        self.last_revision += 1;
        let revision = self.last_revision;
        match self.entries.iter_mut().find(|e| e.def.id == def.id) {
            Some(e) => {
                e.def = def.clone();
                e.revision = revision;
                e.path = path;
            }
            None => self.entries.push(PatternEntry {
                def: def.clone(),
                origin: PatternOrigin::User,
                revision,
                path,
            }),
        }
        Ok((def, revision))
    }

    /// Drop a user pattern (its file was deleted). Built-ins are never
    /// removed. Returns whether anything was removed.
    pub fn remove_user(&mut self, id: &str) -> bool {
        let before = self.entries.len();
        self.entries
            .retain(|e| !(e.origin == PatternOrigin::User && e.def.id == id));
        self.gpu_ms.remove(id);
        before != self.entries.len()
    }

    pub fn is_builtin(&self, id: &str) -> bool {
        self.find(id)
            .is_some_and(|e| e.origin == PatternOrigin::Builtin)
    }

    /// The user entry loaded from `path`, if any.
    pub fn user_at(&self, path: &Path) -> Option<&PatternEntry> {
        self.entries
            .iter()
            .find(|e| e.origin == PatternOrigin::User && e.path.as_deref() == Some(path))
    }

    // ---- status (Phase 3) ------------------------------------------------

    /// The latest failing save for `id` (the entry, if any, is last-good).
    pub fn error(&self, id: &str) -> Option<&PatternError> {
        self.errors.get(id)
    }

    pub fn errors(&self) -> &HashMap<String, PatternError> {
        &self.errors
    }

    pub fn set_error(&mut self, id: &str, e: PatternError) {
        self.errors.insert(id.to_string(), e);
    }

    pub fn clear_error(&mut self, id: &str) {
        self.errors.remove(id);
    }

    /// User files whose id is a built-in's, `(id, path)`.
    pub fn shadowed(&self) -> &[(String, PathBuf)] {
        &self.shadowed
    }

    pub fn set_shadowed(&mut self, id: &str, path: &Path) {
        if !self.shadowed.iter().any(|(i, p)| i == id && p == path) {
            self.shadowed.push((id.to_string(), path.to_path_buf()));
        }
    }

    /// Forget any shadowing record for `path` (the file changed or went).
    pub fn clear_shadowed_path(&mut self, path: &Path) {
        self.shadowed.retain(|(_, p)| p != path);
    }

    /// Pattern ids whose reload waits for the GoLive / Perform freeze.
    pub fn queued_reloads(&self) -> &[String] {
        &self.queued
    }

    pub fn set_queued_reloads(&mut self, ids: Vec<String>) {
        self.queued = ids;
    }

    pub fn timing_available(&self) -> bool {
        self.timing_available
    }

    pub fn set_timing_available(&mut self, on: bool) {
        self.timing_available = on;
        if !on {
            self.gpu_ms.clear();
        }
    }

    /// Smoothed GPU ms of one pass of `id`; `None` when not measured.
    pub fn gpu_ms(&self, id: &str) -> Option<f32> {
        self.gpu_ms.get(id).copied()
    }

    pub fn set_gpu_ms(&mut self, id: &str, ms: f32) {
        if self.timing_available && ms.is_finite() {
            self.gpu_ms.insert(id.to_string(), ms);
        }
    }

    pub fn find(&self, id: &str) -> Option<&PatternEntry> {
        self.entries.iter().find(|e| e.def.id == id)
    }

    pub fn def(&self, id: &str) -> Option<Arc<PatternDef>> {
        self.find(id).map(|e| e.def.clone())
    }

    pub fn contains(&self, id: &str) -> bool {
        self.find(id).is_some()
    }

    /// All entries in picker order (built-ins by file name, then users).
    pub fn entries(&self) -> &[PatternEntry] {
        &self.entries
    }

    pub fn shared(self) -> SharedPatternRegistry {
        Arc::new(RwLock::new(self))
    }
}

/// The process-wide registry (built-ins loaded on first access).
pub fn global() -> &'static SharedPatternRegistry {
    static GLOBAL: OnceLock<SharedPatternRegistry> = OnceLock::new();
    GLOBAL.get_or_init(|| PatternRegistry::with_builtins().shared())
}

/// Read-lock the global registry, recovering from a poisoned lock (a
/// panicking writer must not take every later frame down with it).
pub fn read_global() -> std::sync::RwLockReadGuard<'static, PatternRegistry> {
    global().read().unwrap_or_else(|p| p.into_inner())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn builtins_parse_and_ids_are_unique() {
        assert!(!builtin_files().is_empty());
        let r = PatternRegistry::with_builtins();
        assert_eq!(r.entries().len(), builtin_files().len());
        let mut ids: Vec<&str> = r.entries().iter().map(|e| e.def.id.as_str()).collect();
        ids.sort();
        ids.dedup();
        assert_eq!(ids.len(), r.entries().len());
        for e in r.entries() {
            assert_eq!(e.origin, PatternOrigin::Builtin);
            for p in &e.def.params {
                assert!(
                    p.min <= p.default && p.default <= p.max,
                    "{}.{}",
                    e.def.id,
                    p.key
                );
            }
            if let Some(pal) = &e.def.palette {
                assert!(
                    crate::rig::effects::palettes::builtin()
                        .iter()
                        .any(|b| &b.id == pal),
                    "{}: unknown @palette {pal}",
                    e.def.id
                );
            }
        }
    }

    #[test]
    fn amber_swirl_is_builtin() {
        let r = PatternRegistry::with_builtins();
        let d = r.def("amber_swirl").expect("amber_swirl built-in");
        assert_eq!(d.palette.as_deref(), Some("amber"));
        assert!(d.param("speed").is_some() && d.param("sync").is_some());
    }

    #[test]
    fn user_patterns_cannot_shadow_builtins() {
        let mut r = PatternRegistry::with_builtins();
        assert!(r.insert_user("// @pattern amber_swirl \"Mine\"\n").is_err());
        assert_eq!(
            r.find("amber_swirl").unwrap().origin,
            PatternOrigin::Builtin
        );
        r.insert_user("// @pattern mine \"Mine\"\n").unwrap();
        let first = r.find("mine").unwrap().revision;
        r.insert_user("// @pattern mine \"Mine 2\"\n").unwrap();
        let e = r.find("mine").unwrap();
        assert_eq!(
            (e.origin, e.def.name.as_str()),
            (PatternOrigin::User, "Mine 2")
        );
        assert!(e.revision > first, "a replace bumps the revision");
        // Remove + re-add never reuses a revision (the pipeline cache keys
        // on it).
        let r2 = e.revision;
        assert!(r.remove_user("mine"));
        assert!(!r.remove_user("amber_swirl"), "built-ins are never removed");
        assert!(r.contains("amber_swirl"));
        r.insert_user("// @pattern mine \"Mine 3\"\n").unwrap();
        assert!(r.find("mine").unwrap().revision > r2);
    }

    /// 009-T3.5 — a layer stores a user pattern's source hash; the entry
    /// reports drift once the source changes. Built-ins never drift.
    #[test]
    fn layer_hash_and_drift() {
        let mut r = PatternRegistry::with_builtins();
        let b = r.find("amber_swirl").unwrap();
        assert_eq!(b.layer_hash(), "");
        assert!(!b.drifted_from("deadbeefdeadbeef"), "built-ins never drift");
        r.insert_user("// @pattern mine \"A\"\n").unwrap();
        let h = r.find("mine").unwrap().layer_hash();
        assert_eq!(h.len(), 16);
        assert!(!r.find("mine").unwrap().drifted_from(&h));
        assert!(
            !r.find("mine").unwrap().drifted_from(""),
            "no stored hash, no warning"
        );
        r.insert_user("// @pattern mine \"B\"\n").unwrap();
        assert!(r.find("mine").unwrap().drifted_from(&h));
    }

    #[test]
    fn global_is_shared() {
        assert!(read_global().contains("amber_swirl"));
        assert!(Arc::ptr_eq(global(), global()));
    }
}
