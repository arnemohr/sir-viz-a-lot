//! Shared `Rgb` pixel-colour newtype (007-T2.3).
//!
//! Defined here — rather than in `src/rig/effects/mod.rs`, where spec §5.2's
//! `StripEffect` trait naturally wants one too — to avoid a dependency race
//! between the two concurrent Wave-2 agents building `src/rig/mapper.rs`
//! (this task) and `src/rig/effects/` (007-T2.2). The effects module
//! re-exports this type (`pub use crate::rig::color::Rgb;`) instead of
//! defining its own, so both modules always agree on one `Rgb`.

use serde::{Deserialize, Serialize};

/// A single RGB pixel colour, 8 bits per channel.
///
/// Plain tuple fields (`.0`/`.1`/`.2`) rather than named `r`/`g`/`b` — this
/// mirrors how `StripEffect::render` and `mapper::build_rig_frames` pass it
/// around positionally (palette lookups, lerp, byte-order remapping).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct Rgb(pub u8, pub u8, pub u8);
