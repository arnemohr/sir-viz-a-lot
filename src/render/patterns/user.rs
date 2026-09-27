//! 009-T3.2 / T3.3 / T3.4a / T3.6 — user pattern files and hot reload
//! (spec D8).
//!
//! ```text
//! patterns folder ─► notify debouncer (250 ms) ─► worker thread
//!                      (read · manifest · prelude · naga · contract check)
//!   ─► channel ─► UserPatternHost::poll (render thread, between frames;
//!                 queued while GoLive / Perform freezes reloads)
//!   ─► UserPatternHost::apply: error-scoped pipeline build → registry
//!      insert + pipeline install, or last good kept + one Notice
//! ```
//!
//! - The folder is `~/Library/Application Support/rmap/patterns/`
//!   ([`default_dir`]; `RMAP_PATTERNS_DIR` overrides it, and every function
//!   here takes the directory as a parameter so tests use a temp dir). It
//!   is created on first use ([`ensure_dir`]).
//! - Nothing on this path panics: a file that cannot be read, parsed,
//!   validated or built becomes a [`Notice`] plus a registry error, and the
//!   last good version (if any) keeps rendering.
//! - A user id equal to a built-in's is refused (the built-in wins) and
//!   recorded as shadowed for the audit.

use std::collections::HashMap;
use std::io;
use std::path::{Path, PathBuf};
use std::time::Duration;

use crossbeam_channel::{Receiver, Sender};

use super::gpu::PatternPipelines;
use super::manifest::{self, PatternDef};
use super::registry::{PatternOrigin, PatternRegistry, SharedPatternRegistry};
use super::validate::{PatternError, validate_pattern};

/// Environment override for the patterns folder (tests, a second show
/// machine, the smoke test).
pub const DIR_ENV: &str = "RMAP_PATTERNS_DIR";

/// Pattern file extension.
pub const EXT: &str = "wgsl";

/// `$RMAP_PATTERNS_DIR`, else `~/Library/Application Support/rmap/patterns`.
/// `None` only when neither is available (no `HOME`).
pub fn default_dir() -> Option<PathBuf> {
    if let Some(d) = std::env::var_os(DIR_ENV).filter(|d| !d.is_empty()) {
        return Some(PathBuf::from(d));
    }
    std::env::var_os("HOME")
        .map(PathBuf::from)
        .map(|h| h.join("Library/Application Support/rmap/patterns"))
}

/// Create the folder if it does not exist yet.
pub fn ensure_dir(dir: &Path) -> io::Result<()> {
    std::fs::create_dir_all(dir)
}

/// Stable content hash of a pattern source (FNV-1a 64, hex) — stored on a
/// layer so the inspector can warn when the file on disk no longer matches
/// what the show was saved with (T3.5).
pub fn source_hash(source: &str) -> String {
    let mut h: u64 = 0xcbf2_9ce4_8422_2325;
    for b in source.as_bytes() {
        h ^= u64::from(*b);
        h = h.wrapping_mul(0x0000_0100_0000_01b3);
    }
    format!("{h:016x}")
}

/// Whether `path` names a pattern file (`*.wgsl`, not hidden).
pub fn is_pattern_file(path: &Path) -> bool {
    path.extension().and_then(|e| e.to_str()) == Some(EXT)
        && !path
            .file_name()
            .and_then(|n| n.to_str())
            .is_some_and(|n| n.starts_with('.'))
}

/// What the worker concluded about one file.
#[derive(Debug, Clone)]
pub enum UserPatternEvent {
    /// Passed every CPU check.
    Loaded { path: PathBuf, def: PatternDef },
    /// Failed; `key` is the manifest id when the manifest parsed, else the
    /// file stem (errors are keyed by it).
    Failed {
        path: PathBuf,
        key: String,
        error: PatternError,
    },
    /// The file is gone.
    Removed { path: PathBuf },
}

impl UserPatternEvent {
    pub fn path(&self) -> &Path {
        match self {
            Self::Loaded { path, .. } | Self::Failed { path, .. } | Self::Removed { path } => path,
        }
    }

    /// The pattern id this event is about, as far as it is known.
    pub fn key(&self) -> String {
        match self {
            Self::Loaded { def, .. } => def.id.clone(),
            Self::Failed { key, .. } => key.clone(),
            Self::Removed { path } => file_stem(path),
        }
    }
}

fn file_stem(path: &Path) -> String {
    path.file_stem()
        .and_then(|s| s.to_str())
        .unwrap_or("pattern")
        .to_string()
}

fn file_name(path: &Path) -> String {
    path.file_name()
        .and_then(|s| s.to_str())
        .unwrap_or("pattern file")
        .to_string()
}

/// Read and validate one file. `None` for paths that are not pattern files.
pub fn load_file(path: &Path) -> Option<UserPatternEvent> {
    if !is_pattern_file(path) {
        return None;
    }
    let path_buf = path.to_path_buf();
    if !path.exists() {
        return Some(UserPatternEvent::Removed { path: path_buf });
    }
    let source = match std::fs::read_to_string(path) {
        Ok(s) => s,
        Err(e) => {
            return Some(UserPatternEvent::Failed {
                key: file_stem(path),
                path: path_buf,
                error: PatternError {
                    line: 0,
                    col: 0,
                    msg: format!("cannot read the file: {e}"),
                },
            });
        }
    };
    Some(match validate_pattern(&source) {
        Ok(v) => UserPatternEvent::Loaded {
            path: path_buf,
            def: v.def,
        },
        Err(error) => UserPatternEvent::Failed {
            key: manifest::parse(&source)
                .map(|d| d.id)
                .unwrap_or_else(|_| file_stem(path)),
            path: path_buf,
            error,
        },
    })
}

/// Every pattern file in `dir`, validated, sorted by file name. A missing
/// folder is empty, not an error.
pub fn scan_dir(dir: &Path) -> Vec<UserPatternEvent> {
    let Ok(rd) = std::fs::read_dir(dir) else {
        return Vec::new();
    };
    let mut paths: Vec<PathBuf> = rd
        .filter_map(|e| e.ok().map(|e| e.path()))
        .filter(|p| p.is_file() && is_pattern_file(p))
        .collect();
    paths.sort();
    paths.iter().filter_map(|p| load_file(p)).collect()
}

/// Debounced watcher on the folder plus the validating worker thread —
/// the `svg_layer/watcher.rs` shape (250 ms debounce, non-recursive), with
/// validation moved off the render thread. Drop it to stop both.
pub struct PatternWatcher {
    _debouncer: notify_debouncer_full::Debouncer<
        notify_debouncer_full::notify::RecommendedWatcher,
        notify_debouncer_full::RecommendedCache,
    >,
    rx: Receiver<UserPatternEvent>,
}

impl PatternWatcher {
    /// Watch `dir` (which must exist).
    pub fn start(dir: &Path) -> Result<Self, String> {
        let (path_tx, path_rx) = crossbeam_channel::unbounded::<PathBuf>();
        let (ev_tx, ev_rx) = crossbeam_channel::unbounded::<UserPatternEvent>();
        std::thread::Builder::new()
            .name("rmap-pattern-validate".into())
            .spawn(move || worker(path_rx, ev_tx))
            .map_err(|e| format!("spawn pattern worker: {e}"))?;
        let mut debouncer = notify_debouncer_full::new_debouncer(
            Duration::from_millis(250),
            None,
            move |result: notify_debouncer_full::DebounceEventResult| match result {
                Ok(events) => {
                    for ev in events {
                        for p in &ev.paths {
                            if is_pattern_file(p) {
                                let _ = path_tx.send(p.clone());
                            }
                        }
                    }
                }
                Err(errs) => {
                    for e in errs {
                        tracing::warn!(error = %e, "pattern folder watcher error");
                    }
                }
            },
        )
        .map_err(|e| format!("pattern watcher init: {e}"))?;
        debouncer
            .watch(
                dir,
                notify_debouncer_full::notify::RecursiveMode::NonRecursive,
            )
            .map_err(|e| format!("watch {}: {e}", dir.display()))?;
        Ok(Self {
            _debouncer: debouncer,
            rx: ev_rx,
        })
    }

    /// Everything the worker has validated since the last call.
    pub fn drain(&self) -> Vec<UserPatternEvent> {
        self.rx.try_iter().collect()
    }
}

/// Validate each dirty path; coalesce a burst so one save = one event.
fn worker(paths: Receiver<PathBuf>, out: Sender<UserPatternEvent>) {
    while let Ok(first) = paths.recv() {
        let mut batch = vec![first];
        batch.extend(paths.try_iter());
        batch.sort();
        batch.dedup();
        for p in batch {
            if let Some(ev) = load_file(&p) {
                if out.send(ev).is_err() {
                    return;
                }
            }
        }
    }
}

/// How loud a [`Notice`] is (the app maps it onto a toast kind).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NoticeLevel {
    Info,
    Warn,
    Error,
}

/// One operator-facing message — one per applied event, so one toast per
/// failing save.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Notice {
    pub level: NoticeLevel,
    pub msg: String,
}

impl Notice {
    fn new(level: NoticeLevel, msg: impl Into<String>) -> Self {
        Self {
            level,
            msg: msg.into(),
        }
    }
}

/// Render-thread side: owns the watcher, queues events while reloads are
/// frozen, applies them between frames.
pub struct UserPatternHost {
    dir: PathBuf,
    watcher: Option<PatternWatcher>,
    /// Events waiting to be applied (coalesced by path: the latest wins).
    queued: Vec<UserPatternEvent>,
    /// Which error key each path last reported, so a good save or a delete
    /// clears the right one.
    error_keys: HashMap<PathBuf, String>,
}

impl UserPatternHost {
    pub fn new(dir: PathBuf) -> Self {
        Self {
            dir,
            watcher: None,
            queued: Vec::new(),
            error_keys: HashMap::new(),
        }
    }

    pub fn dir(&self) -> &Path {
        &self.dir
    }

    pub fn is_watching(&self) -> bool {
        self.watcher.is_some()
    }

    /// Create the folder (first use) and start watching it.
    pub fn watch(&mut self) -> Result<(), String> {
        ensure_dir(&self.dir).map_err(|e| format!("create {}: {e}", self.dir.display()))?;
        self.watcher = Some(PatternWatcher::start(&self.dir)?);
        Ok(())
    }

    /// Startup: validate every file in the folder and register the good
    /// ones **without the GPU** (so the project audit, which runs before
    /// the first frame, already knows them). Pipelines are built later by
    /// [`Self::prebuild`], inside error scopes.
    pub fn load_all(&mut self, registry: &SharedPatternRegistry) -> Vec<Notice> {
        let events = scan_dir(&self.dir);
        self.apply(events, registry, None)
    }

    /// Queue an event as if the worker had produced it (tests; the "New
    /// pattern…" action, which knows the file it just wrote).
    pub fn feed(&mut self, ev: UserPatternEvent) {
        self.queued.retain(|q| q.path() != ev.path());
        self.queued.push(ev);
    }

    /// Drain the worker. While `frozen` (GoLive or the Perform workspace,
    /// spec F12) events stay queued — the registry lists their ids so the
    /// inspector can say so — and nothing is returned; otherwise every
    /// queued event is returned for [`Self::apply`].
    pub fn poll(
        &mut self,
        frozen: bool,
        registry: &SharedPatternRegistry,
    ) -> Vec<UserPatternEvent> {
        if let Some(w) = &self.watcher {
            for ev in w.drain() {
                self.feed(ev);
            }
        }
        let ids: Vec<String> = if frozen {
            self.queued.iter().map(UserPatternEvent::key).collect()
        } else {
            Vec::new()
        };
        {
            let mut reg = registry.write().unwrap_or_else(|p| p.into_inner());
            if reg.queued_reloads() != ids.as_slice() {
                reg.set_queued_reloads(ids);
            }
        }
        if frozen {
            Vec::new()
        } else {
            std::mem::take(&mut self.queued)
        }
    }

    /// Events waiting behind the freeze.
    pub fn queued_len(&self) -> usize {
        self.queued.len()
    }

    /// Apply events in order. With `gpu = Some(..)` each good file's
    /// pipeline is built **first** (error-scoped) and registered only when
    /// it builds, so the registry and the pipeline cache both keep the last
    /// good version on failure. With `None` (startup, before a device
    /// exists) good files are registered directly.
    pub fn apply(
        &mut self,
        events: Vec<UserPatternEvent>,
        registry: &SharedPatternRegistry,
        mut gpu: Option<(&wgpu::Device, &mut PatternPipelines)>,
    ) -> Vec<Notice> {
        let mut notices = Vec::new();
        for ev in events {
            let gpu = gpu.as_mut().map(|(d, p)| (*d, &mut **p));
            if let Some(n) = self.apply_one(ev, registry, gpu) {
                notices.push(n);
            }
        }
        notices
    }

    fn apply_one(
        &mut self,
        ev: UserPatternEvent,
        registry: &SharedPatternRegistry,
        gpu: Option<(&wgpu::Device, &mut PatternPipelines)>,
    ) -> Option<Notice> {
        let write = || registry.write().unwrap_or_else(|p| p.into_inner());
        match ev {
            UserPatternEvent::Loaded { path, def } => {
                let file = file_name(&path);
                let id = def.id.clone();
                let old_id = {
                    let mut reg = write();
                    reg.clear_shadowed_path(&path);
                    if let Some(k) = self.error_keys.remove(&path) {
                        reg.clear_error(&k);
                    }
                    if reg.is_builtin(&id) {
                        reg.set_shadowed(&id, &path);
                        tracing::warn!(%id, file, "user pattern shadows a built-in; built-in wins");
                        return Some(Notice::new(
                            NoticeLevel::Warn,
                            format!(
                                "{file}: \"{id}\" is a built-in pattern id \u{2014} the built-in wins. Rename its @pattern id."
                            ),
                        ));
                    }
                    reg.user_at(&path)
                        .map(|e| e.def.id.clone())
                        .filter(|o| o != &id)
                };
                let built = match gpu {
                    Some((device, pipelines)) => {
                        match pipelines.build_pipeline(
                            device,
                            &format!("pattern {id}"),
                            &def.source,
                        ) {
                            Ok(p) => Some((p, pipelines)),
                            Err(msg) => {
                                let mut reg = write();
                                let has_last_good = reg.contains(&id);
                                reg.set_error(
                                    &id,
                                    PatternError {
                                        line: 0,
                                        col: 0,
                                        msg: format!("GPU rejected the pattern: {msg}"),
                                    },
                                );
                                self.error_keys.insert(path.clone(), id.clone());
                                tracing::warn!(%id, file, error = %msg, "user pattern pipeline failed; keeping last good");
                                return Some(Notice::new(
                                    NoticeLevel::Error,
                                    format!(
                                        "{file}: GPU rejected the pattern \u{2014} {msg}. {}",
                                        keep_text(has_last_good)
                                    ),
                                ));
                            }
                        }
                    }
                    None => None,
                };
                let mut reg = write();
                let (d, revision) = match reg.insert_user_def(def, Some(path.clone())) {
                    Ok(v) => v,
                    // Unreachable (built-in checked above); never panic.
                    Err(e) => return Some(Notice::new(NoticeLevel::Warn, format!("{file}: {e}"))),
                };
                reg.clear_error(&id);
                if let Some(old) = &old_id {
                    reg.remove_user(old);
                }
                drop(reg);
                let had = built.is_some();
                if let Some((p, pipelines)) = built {
                    pipelines.install(&id, revision, p);
                    if let Some(old) = &old_id {
                        pipelines.remove(old);
                    }
                }
                tracing::info!(%id, file, revision, gpu = had, "user pattern loaded");
                Some(Notice::new(
                    NoticeLevel::Info,
                    format!("Pattern \u{201c}{}\u{201d} loaded from {file}", d.name),
                ))
            }
            UserPatternEvent::Failed { path, key, error } => {
                let file = file_name(&path);
                let mut reg = write();
                if let Some(k) = self.error_keys.insert(path.clone(), key.clone()) {
                    if k != key {
                        reg.clear_error(&k);
                    }
                }
                let has_last_good = reg
                    .find(&key)
                    .is_some_and(|e| e.origin == PatternOrigin::User);
                tracing::warn!(key, file, error = %error, "user pattern invalid; keeping last good");
                reg.set_error(&key, error.clone());
                Some(Notice::new(
                    NoticeLevel::Error,
                    format!("{file}: {error}. {}", keep_text(has_last_good)),
                ))
            }
            UserPatternEvent::Removed { path } => {
                let file = file_name(&path);
                let mut reg = write();
                reg.clear_shadowed_path(&path);
                if let Some(k) = self.error_keys.remove(&path) {
                    reg.clear_error(&k);
                }
                let id = reg.user_at(&path).map(|e| e.def.id.clone())?;
                reg.remove_user(&id);
                drop(reg);
                if let Some((_, pipelines)) = gpu {
                    pipelines.remove(&id);
                }
                tracing::info!(%id, file, "user pattern removed");
                Some(Notice::new(
                    NoticeLevel::Warn,
                    format!(
                        "Pattern \u{201c}{id}\u{201d} removed ({file} deleted); its layers render transparent"
                    ),
                ))
            }
        }
    }

    /// Build (error-scoped) every user pattern whose pipeline is missing or
    /// stale — the startup load registers without the GPU. A failure is
    /// recorded once as a registry error + notice; the pattern renders
    /// transparent until a good save.
    pub fn prebuild(
        &mut self,
        registry: &SharedPatternRegistry,
        device: &wgpu::Device,
        pipelines: &mut PatternPipelines,
    ) -> Vec<Notice> {
        let stale: Vec<_> = {
            let reg = registry.read().unwrap_or_else(|p| p.into_inner());
            reg.entries()
                .iter()
                .filter(|e| e.origin == PatternOrigin::User)
                .filter(|e| pipelines.revision(&e.def.id) != Some(e.revision))
                .cloned()
                .collect()
        };
        let mut notices = Vec::new();
        for entry in stale {
            if let Err(e) = pipelines.ensure(device, &entry) {
                if !e.fresh_failure {
                    continue;
                }
                let id = entry.def.id.clone();
                let file = entry
                    .path
                    .as_deref()
                    .map(file_name)
                    .unwrap_or_else(|| id.clone());
                let mut reg = registry.write().unwrap_or_else(|p| p.into_inner());
                reg.set_error(
                    &id,
                    PatternError {
                        line: 0,
                        col: 0,
                        msg: format!("GPU rejected the pattern: {}", e.msg),
                    },
                );
                if let Some(p) = &entry.path {
                    self.error_keys.insert(p.clone(), id.clone());
                }
                tracing::warn!(%id, error = %e.msg, "user pattern pipeline failed at first build");
                notices.push(Notice::new(
                    NoticeLevel::Error,
                    format!("{file}: GPU rejected the pattern \u{2014} {}", e.msg),
                ));
            }
        }
        notices
    }
}

fn keep_text(has_last_good: bool) -> &'static str {
    if has_last_good {
        "Keeping the last good version."
    } else {
        "Not loaded; its layers render transparent."
    }
}

// ---- T3.6: "New pattern…" --------------------------------------------------

/// The commented template "New pattern…" writes. `{ID}` / `{NAME}` are
/// replaced. Must pass [`validate_pattern`] (tested).
pub const TEMPLATE: &str = r#"// @pattern {ID} "{NAME}"
// @description A starting point: soft rings drifting outward. Edit and save — rmap reloads it.
// @param speed "Speed" 0 2 0.25 cyc/s
// @param rings "Rings" 1 12 4
// @param softness "Softness" 0.02 1 0.4
// @param brightness "Brightness" 0 1 1
// @palette amber
//
// A pattern is ONE function: `fn pattern(p: PatternIn) -> vec4<f32>`.
// rmap adds the uniform, the palette texture and the entry points around
// it — never declare `@group` / `@binding` / `@fragment` here.
//
// Inputs (see docs/patterns.md for the whole library):
//   p.uv   centred, aspect-correct stage coordinate (−0.5..0.5 on the long axis, y down)
//   p.pos  0..1 canvas position, y down        p.px / p.res  pixel coordinate / size
//   rmap.time, rmap.bpm, rmap.beat_phase, rmap.bar_phase, rmap.audio (low, mid, high, level)
//   param(0u) … param(15u)   the @param lines above, in order
//   palette(t)  clamped ramp 0..1      palette_wrap(t)  wrapping cycle
//   phase(speed, sync)  loopable 0..1 phase (sync 0 = free, 1..4 = 1/2/4/8 bars)
//   noise3 / fbm3 / circle_noise, polar, kaleido, soft_edge
//
// Return premultiplied RGBA in linear light; alpha 1 for an opaque layer.
// Never apply gamma here — the output (and each LED fixture) does that.

fn pattern(p: PatternIn) -> vec4<f32> {
    let speed = param(0u);
    let rings = param(1u);
    let softness = param(2u);
    let brightness = param(3u);

    let r = length(p.uv);
    // 0..1 ramp per ring, moving outward over time.
    let v = fract(r * rings - rmap.time * speed);
    let band = soft_edge(0.5 + 0.5 * cos(v * TAU), softness);
    return vec4<f32>(palette(band).rgb * brightness, 1.0);
}
"#;

/// Write a new template file into `dir` (created if missing) under the
/// first free `my_pattern_<n>.wgsl`; returns its path. Never overwrites.
pub fn write_new_pattern(dir: &Path, registry: &PatternRegistry) -> io::Result<PathBuf> {
    ensure_dir(dir)?;
    for n in 1u32..10_000 {
        let id = format!("my_pattern_{n}");
        let path = dir.join(format!("{id}.{EXT}"));
        if path.exists() || registry.contains(&id) {
            continue;
        }
        let src = TEMPLATE
            .replace("{ID}", &id)
            .replace("{NAME}", &format!("My pattern {n}"));
        // `create_new`: never clobber a file that appeared meanwhile.
        use std::io::Write;
        let mut f = std::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&path)?;
        f.write_all(src.as_bytes())?;
        return Ok(path);
    }
    Err(io::Error::other("no free my_pattern_<n>.wgsl name"))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tmp_dir(tag: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!(
            "rmap-user-patterns-{tag}-{}-{:?}",
            std::process::id(),
            std::thread::current().id()
        ));
        let _ = std::fs::remove_dir_all(&d);
        d
    }

    const GOOD: &str = "// @pattern mine \"Mine\"\n// @param k \"K\" 0 1 0.5\nfn pattern(p: PatternIn) -> vec4<f32> {\n    return vec4<f32>(palette(p.pos.x).rgb * param(0u), 1.0);\n}\n";
    const BAD: &str = "// @pattern mine \"Mine\"\nfn pattern(p: PatternIn) -> vec4<f32> {\n    return vec4<f32>(oops);\n}\n";

    #[test]
    fn template_validates_and_names_are_unique() {
        let d = tmp_dir("template");
        let reg = PatternRegistry::with_builtins();
        let a = write_new_pattern(&d, &reg).unwrap();
        let b = write_new_pattern(&d, &reg).unwrap();
        assert_ne!(a, b);
        for p in [&a, &b] {
            let src = std::fs::read_to_string(p).unwrap();
            let v = validate_pattern(&src).unwrap_or_else(|e| panic!("template: {e}"));
            assert_eq!(format!("{}.wgsl", v.def.id), file_name(p));
        }
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn hash_is_stable_and_content_sensitive() {
        assert_eq!(source_hash(""), "cbf29ce484222325");
        assert_eq!(source_hash(GOOD), source_hash(GOOD));
        assert_ne!(source_hash(GOOD), source_hash(BAD));
        assert_eq!(source_hash("a").len(), 16);
    }

    #[test]
    fn default_dir_honours_the_override_shape() {
        // Only the shape: the env var is process-global, so the override
        // itself is exercised in the integration tests.
        if std::env::var_os(DIR_ENV).is_none() {
            if let Some(d) = default_dir() {
                assert!(d.ends_with("Library/Application Support/rmap/patterns"));
            }
        }
    }

    #[test]
    fn scan_and_cpu_apply_register_last_good_and_errors() {
        let d = tmp_dir("scan");
        ensure_dir(&d).unwrap();
        std::fs::write(d.join("mine.wgsl"), GOOD).unwrap();
        std::fs::write(
            d.join("amber_swirl.wgsl"),
            GOOD.replace("mine", "amber_swirl"),
        )
        .unwrap();
        std::fs::write(d.join("notes.txt"), "ignored").unwrap();
        let reg = PatternRegistry::with_builtins().shared();
        let mut host = UserPatternHost::new(d.clone());
        let notices = host.load_all(&reg);
        assert_eq!(notices.len(), 2, "{notices:?}");
        {
            let r = reg.read().unwrap();
            assert_eq!(r.find("mine").unwrap().origin, PatternOrigin::User);
            assert_eq!(r.shadowed().len(), 1, "shadowing recorded for the audit");
            assert_eq!(
                r.find("amber_swirl").unwrap().origin,
                PatternOrigin::Builtin
            );
        }
        // A broken save: one error notice, last good kept, error recorded.
        std::fs::write(d.join("mine.wgsl"), BAD).unwrap();
        let ev = load_file(&d.join("mine.wgsl")).unwrap();
        let n = host.apply(vec![ev], &reg, None);
        assert_eq!(n.len(), 1);
        assert_eq!(n[0].level, NoticeLevel::Error);
        assert!(n[0].msg.contains("line 3"), "{}", n[0].msg);
        {
            let r = reg.read().unwrap();
            assert!(
                r.def("mine").unwrap().source.contains("palette(p.pos.x)"),
                "last good"
            );
            assert_eq!(r.error("mine").unwrap().line, 3);
        }
        // Fixed again: error cleared.
        std::fs::write(d.join("mine.wgsl"), GOOD.replace("0.5", "0.7")).unwrap();
        let ev = load_file(&d.join("mine.wgsl")).unwrap();
        host.apply(vec![ev], &reg, None);
        assert!(reg.read().unwrap().error("mine").is_none());
        // Deleted: removed.
        std::fs::remove_file(d.join("mine.wgsl")).unwrap();
        let ev = load_file(&d.join("mine.wgsl")).unwrap();
        assert!(matches!(ev, UserPatternEvent::Removed { .. }));
        host.apply(vec![ev], &reg, None);
        assert!(!reg.read().unwrap().contains("mine"));
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn frozen_poll_queues_until_stop_and_coalesces() {
        let d = tmp_dir("freeze");
        let reg = PatternRegistry::with_builtins().shared();
        let mut host = UserPatternHost::new(d.clone());
        let p = d.join("mine.wgsl");
        let def = manifest::parse(GOOD).unwrap();
        host.feed(UserPatternEvent::Loaded {
            path: p.clone(),
            def: def.clone(),
        });
        host.feed(UserPatternEvent::Loaded {
            path: p.clone(),
            def,
        });
        assert!(host.poll(true, &reg).is_empty(), "frozen: nothing applied");
        assert_eq!(reg.read().unwrap().queued_reloads(), ["mine".to_string()]);
        assert_eq!(host.queued_len(), 1, "two saves of one file coalesce");
        let evs = host.poll(false, &reg);
        assert_eq!(evs.len(), 1, "Stop applies the queue");
        assert!(reg.read().unwrap().queued_reloads().is_empty());
    }

    #[test]
    fn watcher_delivers_validated_events() {
        let d = tmp_dir("watch");
        let mut host = UserPatternHost::new(d.clone());
        host.watch().expect("watch creates the folder on first use");
        assert!(d.is_dir());
        let reg = PatternRegistry::with_builtins().shared();
        std::fs::write(d.join("mine.wgsl"), GOOD).unwrap();
        let deadline = std::time::Instant::now() + Duration::from_secs(10);
        let mut got = Vec::new();
        while got.is_empty() && std::time::Instant::now() < deadline {
            std::thread::sleep(Duration::from_millis(50));
            got = host.poll(false, &reg);
        }
        assert!(
            got.iter()
                .any(|e| matches!(e, UserPatternEvent::Loaded { def, .. } if def.id == "mine")),
            "{got:?}"
        );
        let _ = std::fs::remove_dir_all(&d);
    }
}
