//! 011-T1.11 — the live receive path end to end on loopback: a real
//! `DjLink` (receive threads, bounded queue, frame-thread drain) bound to
//! ephemeral ports on 127.0.0.1. No LAN traffic, and the virtual player is
//! off (it would announce on the real network).
#![cfg(feature = "djlink")]

use std::net::{Ipv4Addr, UdpSocket};
use std::time::{Duration, Instant};

use rmap::djlink::{DjEvent, DjLink, DjLinkConfig, Ports};

fn keepalive(n: u8) -> Vec<u8> {
    rmap::djlink::packet::build_keepalive(
        "CDJ-2000nexus",
        n,
        [0, 1, 2, 3, 4, n],
        Ipv4Addr::new(169, 254, 0, n),
        2,
        false,
    )
}

/// A 0x60-byte beat packet per `beats.adoc`.
fn beat(n: u8, bpm_x100: u16, beat_in_bar: u8) -> Vec<u8> {
    let mut b = vec![0u8; 0x60];
    b[..10].copy_from_slice(&rmap::djlink::packet::MAGIC);
    b[0x0a] = 0x28;
    b[0x0b..0x18].copy_from_slice(b"CDJ-2000nexus");
    b[0x1f] = 1;
    b[0x21] = n;
    b[0x22..0x24].copy_from_slice(&0x3cu16.to_be_bytes());
    b[0x54..0x58].copy_from_slice(&rmap::djlink::packet::NEUTRAL_PITCH.to_be_bytes());
    b[0x5a..0x5c].copy_from_slice(&bpm_x100.to_be_bytes());
    b[0x5c] = beat_in_bar;
    b[0x5f] = n;
    b
}

#[test]
fn receives_keepalives_and_beats_over_udp() {
    let mut dj = DjLink::start(DjLinkConfig {
        announce: false,
        bind_ip: Ipv4Addr::LOCALHOST,
        ports: Ports {
            announce: 0,
            beat: 0,
            status: 0,
        },
        ..Default::default()
    })
    .expect("bind loopback");
    let ports = dj.ports();
    let tx = UdpSocket::bind("127.0.0.1:0").unwrap();
    tx.send_to(&keepalive(2), ("127.0.0.1", ports.announce))
        .unwrap();
    tx.send_to(&beat(2, 12_600, 3), ("127.0.0.1", ports.beat))
        .unwrap();
    tx.send_to(b"not dj link", ("127.0.0.1", ports.beat))
        .unwrap();

    let deadline = Instant::now() + Duration::from_secs(3);
    let mut seen = Vec::new();
    while Instant::now() < deadline && !(seen.contains(&"found") && seen.contains(&"beat")) {
        for e in dj.poll(Instant::now()) {
            match e {
                DjEvent::DeviceFound(2) => seen.push("found"),
                DjEvent::Beat {
                    player: 2,
                    beat_in_bar: 3,
                    bpm,
                    ..
                } if (*bpm - 126.0).abs() < 1e-6 => seen.push("beat"),
                _ => {}
            }
        }
        std::thread::sleep(Duration::from_millis(10));
    }
    assert!(seen.contains(&"found"), "{seen:?}");
    assert!(seen.contains(&"beat"), "{seen:?}");
    let st = dj.status();
    assert!(st.received >= 2);
    assert_eq!(st.parse_errors, 1, "garbage is counted, not fatal");
    // Dropping joins every thread promptly.
    let t = Instant::now();
    drop(dj);
    assert!(t.elapsed() < Duration::from_secs(2));
}
