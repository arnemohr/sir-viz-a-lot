//! 010-T0.6 — the **booth family**: the wedding-booth effect lineage ported
//! from the WLED fork (`wled00/FX.cpp`'s `mode_booth_*`), spec
//! `010-booth-effects.md`.
//!
//! What makes them a family rather than eight unrelated effects: they are
//! warm (amber/ochre/gold, never neon), **non-strobe** (energy comes from
//! swelling and contrast, not flashing), locked to the show clock's beat
//! grid rather than to a mic beat tracker, and drawn across a fixture's
//! *physical rows* (the booth is one wired 272-px run that the wood splits
//! into 150 centre / 88 bottom / 34 top). They share one helper layer
//! ([`shared`]) and three palettes (`booth_festival`, `booth_nightcool`,
//! `booth_heat` in `effects::palettes`).
//!
//! **Layout.** One effect per file in this directory, each registered with
//! exactly one line in `REGISTRY` in `effects/mod.rs` — the same "one file
//! plus one registry line" promise every other effect keeps. The ring
//! children (Aurora, Comet, Embers, Strokes, Core, Riser) are individually
//! pickable; the directors (VJ 2, Night Arc) are `StepEffect`s that own
//! their children's states and cross-fade between them, so a director is
//! also just another registry entry.
//!
//! This module is `pub` (not `pub(crate)`) because the golden and
//! behavioural tests in `tests/` drive the booth effects directly.

pub mod aurora;
pub mod comet;
pub mod director;
pub mod embers;
pub mod night_arc;
pub mod pump;
pub mod riser;
pub mod shared;
pub mod strokes;
