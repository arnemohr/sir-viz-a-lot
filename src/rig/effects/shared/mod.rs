//! 009-T1.1 — the shared pattern library (spec `009-generative-patterns.md`
//! §Shared library): coordinates, loopable/endless noise and loop-safe time,
//! plus (010-T0.1) row geometry and the beat-grid edge helpers stateful
//! effects detect boundaries with.
//!
//! Pure, allocation-free, `#[inline]` helpers only — no egui, no GPU, same
//! contract as the rest of `rig::effects`. The older math helpers
//! (`hsv_to_rgb`, `lerp_rgb`, `hash01`, `smoothstep`, `pixel_pos`) stay in
//! `effects/mod.rs` and are re-exported here so a pattern imports one module.

pub mod coords;
pub mod noise;
pub mod phase;
pub mod rows;

// The re-exports are the pattern-author surface: not every item has a
// caller in the binary crate yet (`main.rs` compiles the modules itself).
#[allow(unused_imports)]
pub use super::{hash_u32, hash01, hsv_to_rgb, lerp_rgb, seed32, smoothstep, unit_f32};
pub(crate) use super::{pixel_pos, scale_rgb};
#[allow(unused_imports)]
pub use coords::{Space, kaleido, local_box, local_uv, pattern_uv, polar, soft_edge, stage_uv};
#[allow(unused_imports)]
pub use noise::{circle_noise, circle_noise_s32, fbm3, fbm3_s32, noise3, noise3_s32};
#[allow(unused_imports)]
pub use phase::{Sync, bar_index, beats, crossed, crossings, is_downbeat, phase, prev_beats};
#[allow(unused_imports)]
pub use rows::{RowView, row_x, rows_or_single};
