//! `rmap` library root — exposes crate modules for doctests and future
//! integration crates.
//!
//! The binary entry point lives in `src/main.rs`. This file exists so that
//! `cargo test --doc` can resolve crate items (e.g.
//! `rmap::project::command::ReverseStorage`) used in `compile_fail` doctests.

pub mod calibration;
pub mod clock;
/// Partial `controls` stub for the library crate: only the process-wide
/// MIDI-learn slot, because `project::command::Project::bind_param_mutation`
/// (009-T5.4b) takes its `LearnTarget`. The sources / keyboard / MIDI / OSC
/// listeners stay binary-only.
pub mod controls {
    pub mod midi_learn;
}
/// 011 — Pro DJ Link input (Pioneer CDJ / XDJ players).
#[cfg(feature = "djlink")]
pub mod djlink;
pub mod effects;
#[cfg(feature = "lighting")]
pub mod lighting;
#[cfg(target_os = "macos")]
pub mod macos;
pub mod modulators;
pub mod monitors;
/// 005-T1.2 — SVG path geometry extraction and arc-length parameterization.
pub mod path_geom;
pub mod project;
/// 007-T0.3 — Rig data model: LED strip/panel fixtures (pure data, no GPU).
pub mod rig;
pub mod scene_pack;
/// P6.12.1 — Timecode sync decoders (MTC; LTC planned).
pub mod sync;
/// P6.5.1 — Transport state machine (session-only; not serialised).
pub mod transport;
/// Partial render module stub for the library crate. Exposes the
/// CPU-only, GPU-free sub-modules (`sdf`, `fx_presets`, `treatments`)
/// so that `project::audit` can call registry lookups, and
/// `effects::Effect::Treatment` (PCleanup.1.3, unconditional) can name
/// `TreatmentPipeline` / `TreatmentInputs`, without depending on the
/// full `render/mod.rs` (which references `crate::windows` and
/// `crate::show_day`, both binary-only).
///
/// The binary crate (`main.rs`) declares `mod render;` normally,
/// loading the full `render/mod.rs`. Both module trees compile the
/// same underlying `.rs` files; the binary just gets more of them.
pub mod render {
    pub mod canvas_tap;
    pub mod fx_compute;
    pub mod fx_fluid;
    pub mod fx_presets;
    // 009-T3.0 — uncaptured-error handler, installed by the test harnesses too.
    pub mod gpu_errors;
    // 009-T2.1 — GPU pattern layers; public so headless tests and the perf
    // sibling drive the real pipelines without `app.rs` (spec F19).
    pub mod patterns;
    pub mod sdf;
    // PCleanup.2.4 — Treatment-owned particle compute infrastructure.
    // Added here so that treatments.rs (which references TreatmentParticlePipeline)
    // can compile in the library crate (lib.rs) as well as the binary (main.rs).
    pub mod treatment_particles;
    pub mod treatments;
}
