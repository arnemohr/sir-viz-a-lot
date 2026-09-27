//! 007-T0.3 — Rig data model: LED strip/panel fixtures placed on the stage.
//!
//! This module is pure data + pure functions. No GPU, no wgpu types, no
//! `winit` event handling, no `egui` — it exists so `Project.rig: Rig` can
//! be serialised/deserialised and reasoned about without pulling in the
//! render or windowing stacks. The Rig UI (browser section, stage overlay,
//! inspector) lives under `src/ui/` (007-T0.5+) and the simulator / DMX
//! frame-building (`build_rig_frames`, per spec §5.1) lands in a later
//! Wave-1/2 task; both consume these types but do not live here.
//!
//! `FixtureKind::Group` bridges to the existing Phase-5 `FixtureGroup`
//! model (`src/lighting/fixture.rs`), but that module — and its
//! `FixtureGroupId` newtype — compiles only behind `#[cfg(feature =
//! "lighting")]`. `Rig` has no such gate (it's plain data on `Project`,
//! loaded regardless of which cargo features are enabled), so
//! `FixtureKind::Group` stores the bridged id as a bare `u64` rather than
//! `crate::lighting::fixture::FixtureGroupId` — see the doc comment on
//! that variant in `schema.rs`.
//!
//! Every type here derives `Serialize`/`Deserialize` with every field
//! `#[serde(default)]`-safe (each field's type has a sensible `Default`
//! impl, and non-zero "identity" values get an explicit `#[serde(default =
//! "...")]` function per the convention in `src/project/CLAUDE.md`), so a
//! future additive field needs no migration step.

// 007-T0.3 lands the data model only; the browser/inspector/stage UI and
// the simulator/DMX frame builder that call these helpers (`pixel_count`,
// `channel_span`, `next_fixture_id`, `channels_per_pixel`) are later Wave-1/2
// tasks. Suppress dead-code lint for the module in the meantime — mirrors
// `src/lighting/mod.rs`'s identical situation.
#![allow(dead_code)]

pub mod color;
pub mod effects;
pub mod mapper;
pub mod net;
pub mod runtime;
pub mod schema;
pub mod tap;

// These items are public library API (used by the lib crate and future
// rig-runtime/UI code, T2.4+). The binary crate declares this module but
// has not yet wired every item to a call site; suppress the false-positive
// lint (mirrors `src/calibration/mod.rs`'s identical situation).
#[allow(unused_imports)]
pub use effects::{
    AudioBands, DynStateful, EffectInput, EffectRef, Palette, ParamDesc, Params, StepEffect,
    StripEffect,
};
#[allow(unused_imports)]
pub use tap::{CANVAS_SAMPLE_PARAMS, CanvasTap, EdgeMode};
