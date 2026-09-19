//! 007-T2.7 — shared Art-Net destination parsing + activity classification.
//!
//! [`parse_artnet_dest`] is the single implementation behind both the
//! Universe inspector (`ui::inspector::universe::validate_artnet_dest`,
//! 007-T2.6) and the Show \u{203A} Art-Net table (`ui::inspector::show`,
//! 007-T2.7) — one place to fix a parsing bug instead of two drifting
//! copies. It is deliberately **not** gated behind the `lighting` feature:
//! `UniverseConfig.artnet_dest` is plain data on `Rig` (no feature gate), so
//! a project can be authored and validated without `lighting` compiled in —
//! only the actual UDP send (`crate::lighting::transport::ArtNetTransport`,
//! `crate::rig::runtime::RigArtNet`) needs that feature.
//!
//! [`activity_state`] and [`dmx_counts`] *are* gated behind `lighting`: they
//! classify `rig::runtime::RigArtNet`'s per-universe send timestamps, which
//! only exist when the feature is compiled in. They are the shared logic
//! behind the Show table's per-row activity dot, the perform-bar's
//! `DMX n/m` meter, and the top-bar Art-Net chips, so all three agree on
//! what "live" means.

use std::net::{IpAddr, SocketAddr};

/// Default Art-Net UDP port, applied when a destination string omits one.
/// Matches `crate::lighting::transport`'s well-known port and the historic
/// `rig::runtime::ARTNET_PORT`.
pub const ARTNET_PORT: u16 = 6454;

/// Parse an operator-entered Art-Net destination string into a `SocketAddr`.
///
/// Accepts:
/// - `host:port` or `[ipv6]:port` — parsed directly as a `SocketAddr`.
/// - a bare host (IPv4, or IPv6 without brackets) — defaults to
///   [`ARTNET_PORT`].
/// - a bracketed IPv6 host with no port (`[::1]`) — also defaults to
///   [`ARTNET_PORT`].
///
/// Hostnames (anything non-numeric, e.g. `art-net.local`) are rejected: a
/// `SocketAddr` cannot represent one without a DNS lookup, which this
/// pure, synchronous validator does not perform.
pub fn parse_artnet_dest(s: &str) -> Result<SocketAddr, String> {
    let trimmed = s.trim();
    if trimmed.is_empty() {
        return Err("empty Art-Net destination".to_string());
    }
    if let Ok(addr) = trimmed.parse::<SocketAddr>() {
        return Ok(addr);
    }
    if let Ok(ip) = trimmed.parse::<IpAddr>() {
        return Ok(SocketAddr::new(ip, ARTNET_PORT));
    }
    if let Some(inner) = trimmed.strip_prefix('[').and_then(|s| s.strip_suffix(']')) {
        if let Ok(ip) = inner.parse::<IpAddr>() {
            return Ok(SocketAddr::new(ip, ARTNET_PORT));
        }
    }
    Err(format!(
        "invalid Art-Net destination {trimmed:?} \u{2014} expected host, host:port, or [ipv6]:port"
    ))
}

// ---------------------------------------------------------------------------
// Activity classification (lighting feature only — operates on
// `RigArtNet::activity()`'s per-universe timestamps)
// ---------------------------------------------------------------------------

/// Liveness of one universe's Art-Net send, relative to `now`. Shared by the
/// Show \u{203A} Art-Net table's per-row dot, the perform-bar `DMX n/m`
/// meter, and the top-bar chip dot — one classification, three renderings.
#[cfg(feature = "lighting")]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Activity {
    /// A packet went out within `crate::rig::runtime::ACTIVITY_WINDOW`.
    Live,
    /// A packet went out, but longer ago than the activity window.
    Stale,
    /// No packet has ever been recorded for this universe.
    Never,
}

/// Classify `last` (a universe's last-recorded send timestamp, if any)
/// against `now`. `now` is threaded through rather than read internally so
/// this stays a pure, unit-testable function.
#[cfg(feature = "lighting")]
pub fn activity_state(last: Option<std::time::Instant>, now: std::time::Instant) -> Activity {
    match last {
        None => Activity::Never,
        Some(t) => {
            let elapsed = now
                .checked_duration_since(t)
                .unwrap_or(std::time::Duration::ZERO);
            if elapsed < crate::rig::runtime::ACTIVITY_WINDOW {
                Activity::Live
            } else {
                Activity::Stale
            }
        }
    }
}

/// `(active, configured)` universe counts for the perform-bar's `DMX n/m`
/// meter: `configured` is `universes.len()`; `active` is how many of those
/// ids are [`Activity::Live`] in `activity` as of `now`.
#[cfg(feature = "lighting")]
pub fn dmx_counts(
    activity: &std::collections::HashMap<u16, std::time::Instant>,
    universes: &[crate::rig::schema::UniverseConfig],
    now: std::time::Instant,
) -> (usize, usize) {
    let active = universes
        .iter()
        .filter(|u| activity_state(activity.get(&u.id).copied(), now) == Activity::Live)
        .count();
    (active, universes.len())
}

#[cfg(test)]
mod tests {
    use super::*;

    // ── parse_artnet_dest ────────────────────────────────────────────────

    #[test]
    fn parse_artnet_dest_host_only_defaults_port() {
        let addr = parse_artnet_dest("192.168.1.20").unwrap();
        assert_eq!(addr, "192.168.1.20:6454".parse().unwrap());
    }

    #[test]
    fn parse_artnet_dest_host_and_port() {
        let addr = parse_artnet_dest("192.168.1.20:5000").unwrap();
        assert_eq!(addr, "192.168.1.20:5000".parse().unwrap());
    }

    #[test]
    fn parse_artnet_dest_broadcast() {
        let addr = parse_artnet_dest("255.255.255.255:6454").unwrap();
        assert_eq!(addr, "255.255.255.255:6454".parse().unwrap());
    }

    #[test]
    fn parse_artnet_dest_loopback_host_only() {
        let addr = parse_artnet_dest("127.0.0.1").unwrap();
        assert_eq!(addr.port(), ARTNET_PORT);
        assert!(addr.ip().is_loopback());
    }

    #[test]
    fn parse_artnet_dest_ipv6_bracket_with_port() {
        let addr = parse_artnet_dest("[::1]:6454").unwrap();
        assert_eq!(addr, "[::1]:6454".parse().unwrap());
    }

    #[test]
    fn parse_artnet_dest_ipv6_bracket_without_port_defaults() {
        let addr = parse_artnet_dest("[::1]").unwrap();
        assert_eq!(addr.port(), ARTNET_PORT);
        assert!(addr.ip().is_loopback());
    }

    #[test]
    fn parse_artnet_dest_rejects_hostname() {
        assert!(parse_artnet_dest("art-net.local:6454").is_err());
        assert!(parse_artnet_dest("art-net.local").is_err());
    }

    #[test]
    fn parse_artnet_dest_rejects_garbage() {
        assert!(parse_artnet_dest("not an address").is_err());
    }

    #[test]
    fn parse_artnet_dest_rejects_empty() {
        assert!(parse_artnet_dest("").is_err());
        assert!(parse_artnet_dest("   ").is_err());
    }

    #[test]
    fn parse_artnet_dest_trims_whitespace() {
        let addr = parse_artnet_dest("  192.168.1.20:6454  ").unwrap();
        assert_eq!(addr, "192.168.1.20:6454".parse().unwrap());
    }

    // ── activity_state / dmx_counts ──────────────────────────────────────

    #[cfg(feature = "lighting")]
    #[test]
    fn activity_state_never_when_no_timestamp() {
        assert_eq!(
            activity_state(None, std::time::Instant::now()),
            Activity::Never
        );
    }

    #[cfg(feature = "lighting")]
    #[test]
    fn activity_state_live_within_window() {
        let now = std::time::Instant::now();
        assert_eq!(activity_state(Some(now), now), Activity::Live);
    }

    #[cfg(feature = "lighting")]
    #[test]
    fn activity_state_stale_past_window() {
        let now = std::time::Instant::now();
        let past = now
            .checked_sub(crate::rig::runtime::ACTIVITY_WINDOW + std::time::Duration::from_secs(1))
            .unwrap();
        assert_eq!(activity_state(Some(past), now), Activity::Stale);
    }

    #[cfg(feature = "lighting")]
    #[test]
    fn dmx_counts_counts_only_live_universes() {
        use crate::rig::schema::UniverseConfig;
        let now = std::time::Instant::now();
        let stale = now
            .checked_sub(crate::rig::runtime::ACTIVITY_WINDOW + std::time::Duration::from_secs(1))
            .unwrap();
        let mut activity = std::collections::HashMap::new();
        activity.insert(1u16, now); // live
        activity.insert(2u16, stale); // stale
        // universe 3 has no entry at all (never)
        let universes = vec![
            UniverseConfig {
                id: 1,
                ..Default::default()
            },
            UniverseConfig {
                id: 2,
                ..Default::default()
            },
            UniverseConfig {
                id: 3,
                ..Default::default()
            },
        ];
        assert_eq!(dmx_counts(&activity, &universes, now), (1, 3));
    }

    #[cfg(feature = "lighting")]
    #[test]
    fn dmx_counts_empty_rig_is_zero_of_zero() {
        let activity = std::collections::HashMap::new();
        assert_eq!(
            dmx_counts(&activity, &[], std::time::Instant::now()),
            (0, 0)
        );
    }
}
