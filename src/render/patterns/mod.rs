//! Spec 009 Phase 2 — GPU pattern layers.
//!
//! A pattern is one WGSL function, `fn pattern(p: PatternIn) -> vec4<f32>`,
//! plus a line-annotation manifest (`// @pattern`, `// @param`, …). rmap
//! prepends the prelude (uniform, bindings, shared library) and appends the
//! entry points ([`assemble`]); authors never touch bindings.
//!
//! - [`assemble`] — prelude/entry assembly, shared verbatim with `build.rs`.
//! - [`manifest`] — `PatternDef` / `ParamSpec` parser (built-ins and user files).
//! - [`registry`] — `PatternRegistry` (`Arc<RwLock<_>>`, [`registry::global`]).
//! - [`gpu`] — `PatternUniform`, `PatternPipelines`, `PatternLayerGpu`.
//! - [`user`] — patterns folder, watcher + worker, hot-reload host, template.
//! - [`validate`] — runtime naga validation + contract check of user files (Phase 3).

pub mod assemble;
pub mod gpu;
pub mod manifest;
pub mod registry;
pub mod user;
pub mod validate;

pub use gpu::{
    EnsureError, PATTERN_GPU_BUDGET_MS, PatternFrame, PatternLayerGpu, PatternPipelines,
    PatternTimer, PatternUniform, PatternUniformValues, resolve_palette,
};
pub use manifest::{ManifestError, ParamSpec, PatternDef};
pub use registry::{PatternEntry, PatternOrigin, PatternRegistry, SharedPatternRegistry};
pub use validate::{PatternError, ValidatedPattern, validate_pattern};
