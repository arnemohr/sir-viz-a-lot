//! 011 — Pro DJ Link input: a native, clean-room Rust implementation of the
//! parts of Pioneer's Pro DJ Link protocol rmap needs to follow a booth of
//! CDJ-2000NXS / NXS2 / XDJ-1000 / XDJ-700 players (`specs/011-pro-dj-link.md`).
//!
//! Layers, bottom up:
//!
//! - [`packet`] — total (never-panicking) UDP codecs from the dysentery
//!   byte tables, plus the virtual player's announcement builders.
//! - [`state`] — the device / deck state machine, run on the frame thread.
//! - [`clock_lock`] — phase/tempo lock of the show clock onto the followed
//!   deck, from receive-timestamped beat packets.
//!
//! rmap acts as a **virtual player**: it announces keep-alives so players
//! unicast their status to it, and it never sends commands (spec 011 Q3).
//! Everything here is behind the `djlink` cargo feature; at runtime it is
//! off until `[djlink] enabled = true` in `rmap.toml`.

pub mod analysis;
pub mod clock_lock;
pub mod dbserver;
pub mod library;
pub mod metadata;
pub mod net;
pub mod nfs;
pub mod packet;
/// Replay-test tooling; the library's integration tests use it, the
/// binary does not.
#[allow(dead_code)]
pub mod pcap;
pub mod runtime;
pub mod signature;
pub mod state;
pub mod vcdj;

// The binary uses a subset; the library exposes all of them.
#[allow(unused_imports)]
pub use runtime::{DeckSummary, DjLink, DjLinkConfig, DjLinkStatus, Ports, Summary};
#[allow(unused_imports)]
pub use state::{Deck, DjEvent, DjLinkState, TrackRef};
#[allow(unused_imports)]
pub use vcdj::NumberChoice;
