//! winit `ApplicationHandler`-driven window management. The output window
//! lives on the projector; the control window lives on the primary display.

// 004-P1.UX — renamed from `advanced` to `controls`; the panel now
// hosts both per-layer and project-level controls, so the
// "Advanced = expert-only" framing no longer fit.
pub mod anim;
pub mod controls;
// 004-V31.9.2: audio bands strip — gated on the `audio` feature so the
// module is entirely absent from the build graph when it is off.
#[cfg(feature = "audio")]
pub mod audio_bands_strip;
pub mod components;
pub mod control;
pub mod control_panel;
pub mod cue_strip;
pub mod file_dialogs;
pub mod glossary;
pub mod inspector;
pub mod launcher;
pub mod layer_strip;
// 004-T1.24 — Look chain section: unified per-layer effect chain UI.
pub mod look_chain;
// 004-T1.33 — once-per-machine onboarding toasts + UiFlags persistence.
pub mod onboarding;
pub mod output;
pub mod output_panel;
pub mod preset_browser;
pub mod preset_io;
pub mod preset_stars;
pub mod primitives;
pub mod scene_editor;
pub mod scene_io;
pub mod show_day_strip;
pub mod theme;
pub mod toast;
pub mod toolbar;
pub mod wizard;
