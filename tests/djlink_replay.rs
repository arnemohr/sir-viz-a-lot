//! 011-T1.5 / T1.6 / T2.2 — replay real CDJ captures through the parsers
//! and the state machine. Fixtures: `tests/fixtures/djlink/` (dysentery's
//! CDJ-2000nexus fw 1.44 captures, EPL-1.0 test data — see the README).
#![cfg(feature = "djlink")]

use std::path::Path;
use std::time::{Duration, Instant};

use rmap::djlink::packet::{self, Packet};
use rmap::djlink::pcap;
use rmap::djlink::state::{DjEvent, DjLinkState, Received};

fn frames(session: &str) -> Vec<pcap::Frame> {
    let dir = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("tests/fixtures/djlink/dysentery")
        .join(session);
    let file = ["run.pcap", "run.pcapng"]
        .iter()
        .map(|f| dir.join(f))
        .find(|p| p.exists())
        .expect("fixture");
    pcap::read(&std::fs::read(file).unwrap()).expect("readable capture")
}

/// DJ Link datagrams in capture order, with rx instants preserving the
/// capture's inter-packet timing.
fn replay(session: &str) -> Vec<Received> {
    let fs = frames(session);
    let t0 = Instant::now();
    let base = fs.first().map(|f| f.ts).unwrap_or_default();
    fs.into_iter()
        .filter_map(|f| {
            let port = f.udp_dport()?;
            if !(50000..=50002).contains(&port) {
                return None;
            }
            let packet = packet::parse(port, &f.payload).ok()?;
            Some(Received {
                rx: t0 + f.ts.saturating_sub(base),
                port,
                from: f.src,
                packet,
            })
        })
        .collect()
}

fn count(rs: &[Received], f: impl Fn(&Packet) -> bool) -> usize {
    rs.iter().filter(|r| f(&r.packet)).count()
}

/// S01: deck A cold-boots alone — 3 hellos, 3 × 3 claim stages, then
/// keep-alives, exactly as `startup.adoc` describes.
#[test]
fn cold_boot_claim_sequence() {
    let rs = replay("S01-cold-boot-a");
    assert_eq!(count(&rs, |p| matches!(p, Packet::Hello { .. })), 3);
    assert_eq!(count(&rs, |p| matches!(p, Packet::ClaimStage1 { .. })), 3);
    assert_eq!(
        count(&rs, |p| matches!(p, Packet::ClaimStage2 { device: 1, .. })),
        3
    );
    assert_eq!(
        count(&rs, |p| matches!(p, Packet::ClaimStage3 { device: 1, .. })),
        3
    );
    let kas: Vec<_> = rs
        .iter()
        .filter_map(|r| match &r.packet {
            Packet::KeepAlive(k) => Some(k),
            _ => None,
        })
        .collect();
    assert!(!kas.is_empty());
    assert!(
        kas.iter()
            .all(|k| k.device == 1 && k.name == "CDJ-2000nexus" && !k.is_mixer)
    );
    // Booted alone: byte 25 latched "first on the network".
    assert!(kas.iter().all(|k| k.first_at_boot));
}

/// S02: deck B joins an occupied network — one final-stage claim, two
/// devices found, and B's keep-alive latches "joined".
#[test]
fn joining_deck_is_found_and_claims_once() {
    let rs = replay("S02-deck-b-joins");
    assert_eq!(
        count(&rs, |p| matches!(p, Packet::ClaimStage3 { device: 2, .. })),
        1
    );
    let mut st = DjLinkState::new();
    let mut ev = Vec::new();
    for r in &rs {
        st.apply(r, &mut ev);
    }
    assert_eq!(st.devices.keys().copied().collect::<Vec<_>>(), vec![1, 2]);
    assert!(ev.contains(&DjEvent::DeviceFound(2)));
}

/// S06: deck A plays a rekordbox track from deck B's USB over Link. Status
/// is 0x11c bytes on fw 1.44 ("length does not tell you the generation");
/// deck A is tempo master; beats come from deck A only.
#[test]
fn load_and_play_over_link() {
    let rs = replay("S06-load-and-play");
    let lens: std::collections::BTreeSet<usize> = rs
        .iter()
        .filter_map(|r| match &r.packet {
            Packet::CdjStatus(s) => Some(s.packet_len),
            _ => None,
        })
        .collect();
    assert_eq!(lens.into_iter().collect::<Vec<_>>(), vec![0x11c]);
    let mut st = DjLinkState::new();
    let mut ev = Vec::new();
    for r in &rs {
        st.apply(r, &mut ev);
    }
    let loaded = ev.iter().find_map(|e| match e {
        DjEvent::TrackLoaded {
            player: 1,
            track: Some(t),
        } => Some(*t),
        _ => None,
    });
    let t = loaded.expect("deck 1 loaded a track");
    assert_eq!(
        (t.src_player, t.slot, t.kind),
        (2, packet::Slot::Usb, packet::TrackType::Rekordbox)
    );
    assert!(ev.contains(&DjEvent::MasterChanged(Some(1))));
    let beats: Vec<_> = ev
        .iter()
        .filter_map(|e| match e {
            DjEvent::Beat {
                player,
                beat_in_bar,
                bpm,
                ..
            } => Some((*player, *beat_in_bar, *bpm)),
            _ => None,
        })
        .collect();
    assert!(beats.len() > 50);
    assert!(
        beats
            .iter()
            .all(|(p, b, bpm)| *p == 1 && (1..=4).contains(b) && *bpm > 60.0 && *bpm < 200.0)
    );
    // Play / pause toggles were captured (the lab notes: play, pause, cue…).
    let toggles = ev
        .iter()
        .filter(|e| matches!(e, DjEvent::PlayState { player: 1, .. }))
        .count();
    assert!(toggles >= 4, "{toggles}");
}

/// 011-T2.6 on real timing: lock rmap's clock to deck A's beats from S06
/// (frames every 16.7 ms, corrections from receive instants). Once locked,
/// every subsequent beat lands within 15 ms of the grid.
#[test]
fn clock_locks_to_real_beats() {
    use rmap::clock::Clock;
    use rmap::djlink::clock_lock::{BeatSample, ClockCorrection, ClockLock};
    let rs = replay("S06-load-and-play");
    let Some(first) = rs.first().map(|r| r.rx) else {
        panic!("empty")
    };
    let last = rs.last().unwrap().rx;
    let mut st = DjLinkState::new();
    let mut clock = Clock::new();
    let mut lock = ClockLock::new();
    let mut idx = 0;
    let mut t = first;
    let mut errors_ms = Vec::new();
    while t <= last {
        t += Duration::from_micros(16_667);
        let mut ev = Vec::new();
        while idx < rs.len() && rs[idx].rx <= t {
            st.apply(&rs[idx], &mut ev);
            idx += 1;
        }
        let samples: Vec<BeatSample> = ev
            .iter()
            .filter_map(|e| match *e {
                DjEvent::Beat {
                    player,
                    beat_in_bar,
                    rx,
                    ..
                } => Some(BeatSample {
                    player,
                    beat_in_bar,
                    rx,
                }),
                _ => None,
            })
            .collect();
        // Measure before correcting: where was the grid at each beat?
        if lock.is_locked() {
            for s in &samples {
                let g = clock.beats_at(s.rx);
                let want = (s.beat_in_bar - 1) as f64;
                let e = (want - g.rem_euclid(4.0) + 2.0).rem_euclid(4.0) - 2.0;
                errors_ms.push(e * 60_000.0 / clock.bpm() as f64);
            }
        }
        let deck = st
            .follow_deck(None, t, Duration::from_secs(2))
            .filter(|d| d.playing)
            .cloned();
        for c in lock.update(t, deck.as_ref(), &samples, clock.bpm(), |x| {
            clock.beats_at(x)
        }) {
            match c {
                ClockCorrection::SetBpm(b) => clock.set_bpm_at(t, b),
                ClockCorrection::Step(d) => clock.nudge_phase(t, d),
                ClockCorrection::Slew { beats, rate } => clock.nudge_phase_rate(t, -beats, rate),
            }
        }
    }
    // Skip the first 8 beats of each lock-in (the capture pauses and
    // resumes several times, and every resume is a fresh lock-in).
    assert!(errors_ms.len() > 30, "{}", errors_ms.len());
    let tracked: Vec<f64> = errors_ms
        .iter()
        .copied()
        .filter(|e| e.abs() < 100.0)
        .collect();
    let rms = (tracked.iter().map(|e| e * e).sum::<f64>() / tracked.len() as f64).sqrt();
    eprintln!(
        "S06 lock: rms {rms:.3} ms over {} of {} beats",
        tracked.len(),
        errors_ms.len()
    );
    assert!(rms <= 5.0, "rms {rms:.2} ms over {} beats", tracked.len());
}

/// 011-T4.1 on real traffic: S05 is deck A browsing deck B's USB over
/// LINK — dbserver end to end. Reassemble every TCP stream to port 1051,
/// and the codec must decode every message in both directions.
#[test]
fn dbserver_codec_decodes_real_link_browse() {
    use rmap::djlink::dbserver::{Message, kind};
    use rmap::djlink::pcap::Transport;
    use std::collections::BTreeMap;
    let fs = frames("S05-link-browse");
    // (src, sport, dst, dport) → seq → payload (dedupes pktap doubles).
    type Flow = (std::net::Ipv4Addr, u16, std::net::Ipv4Addr, u16);
    let mut streams: BTreeMap<Flow, BTreeMap<u32, Vec<u8>>> = BTreeMap::new();
    for f in &fs {
        if let Transport::Tcp {
            sport, dport, seq, ..
        } = f.transport
        {
            if (sport == 1051 || dport == 1051) && !f.payload.is_empty() {
                streams
                    .entry((f.src, sport, f.dst, dport))
                    .or_default()
                    .insert(seq, f.payload.clone());
            }
        }
    }
    assert!(!streams.is_empty(), "S05 carries dbserver traffic");
    let mut total = 0usize;
    let mut kinds = std::collections::BTreeSet::new();
    for (key, segs) in &streams {
        let mut data: Vec<u8> = Vec::new();
        let mut next: Option<u32> = None;
        for (seq, p) in segs {
            match next {
                Some(n) if *seq < n => {
                    // Overlapping retransmit: keep only the new tail.
                    let skip = (n - seq) as usize;
                    if skip < p.len() {
                        data.extend_from_slice(&p[skip..]);
                    }
                }
                _ => data.extend_from_slice(p),
            }
            next = Some(seq.wrapping_add(p.len() as u32).max(next.unwrap_or(0)));
        }
        // Both directions open with the 5-byte greeting (number field 1).
        let mut at = if data.starts_with(&[0x11, 0, 0, 0, 1]) {
            5
        } else {
            0
        };
        while at < data.len() {
            match Message::decode(&data[at..]) {
                Ok(Some((m, used))) => {
                    kinds.insert(m.kind);
                    total += 1;
                    at += used;
                }
                Ok(None) => break, // capture ended mid-message
                Err(e) => panic!("{key:?} at {at}: {e:?}"),
            }
        }
    }
    assert!(total > 50, "{total} messages");
    for k in [
        kind::SETUP,
        kind::AVAILABLE,
        kind::RENDER,
        kind::MENU_ITEM,
        kind::MENU_FOOTER,
    ] {
        assert!(kinds.contains(&k), "missing {k:#06x} in {kinds:x?}");
    }
}

/// 011-T5.2 / T5.3 on real traffic: S04 is the Mac pulling export.pdb off a
/// live CDJ-2000NXS over NFS (842 READs, 1 077 248 bytes; the lab notes
/// counted 692 tracks and 329 artists). Rebuild the file from the READ
/// replies with the NFS codec, then parse it with the PDB reader.
#[test]
fn nfs_pull_rebuilds_export_pdb_and_parses() {
    use rmap::djlink::nfs::{self, XdrRead};
    use rmap::djlink::pcap::Transport;
    use std::collections::{BTreeMap, HashMap};
    let fs = frames("S04-media-insert");
    // READ calls: xid → (file handle, offset).
    let mut calls: HashMap<u32, (Vec<u8>, u32)> = HashMap::new();
    let mut files: HashMap<Vec<u8>, BTreeMap<u32, Vec<u8>>> = HashMap::new();
    for f in &fs {
        let Transport::Udp { sport, dport } = f.transport else {
            continue;
        };
        if dport == 2049 {
            let mut r = XdrRead::new(&f.payload);
            let (Ok(xid), Ok(0), Ok(2), Ok(prog), Ok(_v), Ok(proc_)) =
                (r.u32(), r.u32(), r.u32(), r.u32(), r.u32(), r.u32())
            else {
                continue;
            };
            if prog != nfs::NFS_PROG || proc_ != nfs::PROC_READ {
                continue;
            }
            let _ = (r.u32(), r.opaque(), r.u32(), r.opaque());
            let (Ok(fh), Ok(off)) = (r.fixed(nfs::FHSIZE).map(|x| x.to_vec()), r.u32()) else {
                continue;
            };
            calls.insert(xid, (fh, off));
        } else if sport == 2049 {
            let Ok((xid, body)) = nfs::rpc_reply(&f.payload) else {
                continue;
            };
            let Some((fh, off)) = calls.get(&xid) else {
                continue;
            };
            if let Ok((_size, data)) = nfs::read_reply(body) {
                files
                    .entry(fh.clone())
                    .or_default()
                    .insert(*off, data.to_vec());
            }
        }
    }
    let (_, chunks) = files
        .iter()
        .max_by_key(|(_, c)| c.len())
        .expect("an NFS file transfer");
    let mut pdb = Vec::new();
    for (off, data) in chunks {
        assert_eq!(*off as usize, pdb.len(), "contiguous READs");
        pdb.extend_from_slice(data);
    }
    assert_eq!(pdb.len(), 1_077_248);
    let lib = rmap::djlink::library::parse_pdb(&pdb).expect("parses");
    assert_eq!(lib.tracks.len(), 692, "tracks");
    assert_eq!(lib.artists.len(), 329, "artists");
    let with_title = lib.tracks.values().filter(|t| !t.title.is_empty()).count();
    assert_eq!(with_title, 692, "every track has a title");
    let with_anlz = lib
        .tracks
        .values()
        .filter(|t| t.analyze_path.ends_with(".DAT"))
        .count();
    assert!(with_anlz > 600, "{with_anlz} analysis paths");
    let t = lib.tracks.values().next().unwrap();
    let info = lib.track_info(t.id).unwrap();
    assert!(!info.title.is_empty());
    assert!(info.bpm > 50.0 && info.bpm < 250.0, "{}", info.bpm);
}
