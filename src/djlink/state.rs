//! 011-T1.6 / T2.5 — the DJ Link state machine.
//!
//! Pure: `DjLinkState::apply(received)` folds one timestamped datagram into
//! the device table and deck states and emits [`DjEvent`]s; `expire(now)`
//! drops devices that went quiet. It runs on the **frame thread** (drained
//! by `DjLink::poll`), so it needs no locks, and a pcap replay drives it
//! deterministically in tests.
//!
//! Timing facts (dysentery `startup.adoc`): a CDJ keep-alive arrives every
//! ~2.0 s and a mixer's every ~1.5 s, so expiry must not assume 1.5 s; a
//! device is dropped after [`DEVICE_EXPIRY`] without one.

use std::collections::BTreeMap;
use std::net::Ipv4Addr;
use std::time::{Duration, Instant};

use super::packet::{self, Beat, CdjStatus, KeepAlive, MixerStatus, Packet, Slot, TrackType};

/// Drop a device after this long without a keep-alive (CDJs send one every
/// ~2 s; ten seconds rides out a few lost packets).
pub const DEVICE_EXPIRY: Duration = Duration::from_secs(10);

/// A datagram as the receive threads hand it over.
#[derive(Debug, Clone)]
pub struct Received {
    /// `Instant::now()` taken right after `recv_from` returned.
    pub rx: Instant,
    pub port: u16,
    pub from: Ipv4Addr,
    pub packet: Packet,
}

/// One device on the network (from its keep-alives).
#[derive(Debug, Clone, PartialEq)]
pub struct Device {
    pub number: u8,
    pub name: String,
    pub ip: Ipv4Addr,
    pub mac: [u8; 6],
    pub is_mixer: bool,
    pub last_seen: Instant,
}

impl Device {
    /// Pre-CDJ-3000 players serve metadata to at most three other devices
    /// and only accept an asking player number 1–4; the CDJ-3000 and XDJ-AZ
    /// are "metadata flexible" (spec 011 §10). Decided by model **name**.
    pub fn is_metadata_limited(&self) -> bool {
        !(self.name.starts_with("CDJ-3000") || self.name.starts_with("XDJ-AZ"))
    }
}

/// What a deck has loaded (from its status packet).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct TrackRef {
    /// The player whose media holds the track (may differ from the deck
    /// playing it, over Link).
    pub src_player: u8,
    pub slot: Slot,
    pub kind: TrackType,
    pub rekordbox_id: u32,
}

/// One player's state.
#[derive(Debug, Clone, PartialEq)]
pub struct Deck {
    pub number: u8,
    /// Effective tempo (track BPM × pitch), `None` without a track / grid.
    pub bpm: Option<f64>,
    /// Pitch as a multiplier (1.0 = 0 %).
    pub pitch: f64,
    pub playing: bool,
    pub master: bool,
    pub synced: bool,
    /// From the status flag, or from a DJM's on-air packet when one exists.
    pub on_air: bool,
    /// 1–4 from the newest beat or status; `0` unknown.
    pub beat_in_bar: u8,
    pub beat_number: Option<u32>,
    pub track: Option<TrackRef>,
    /// Wrapping counter bumped on every track change (spec 011 §9).
    pub track_seq: u32,
    /// Wrapping counter bumped on every beat packet from this deck.
    pub beat_seq: u32,
    pub last_status: Option<Instant>,
    pub last_beat: Option<Instant>,
    pub firmware: String,
    /// Status datagram length (tells the model generation apart).
    pub status_len: usize,
    /// 011-T4.4 — metadata of the loaded track, once fetched.
    pub info: Option<std::sync::Arc<super::metadata::TrackInfo>>,
    /// 011-T5.4 — the loaded track's beat grid (dbserver `2204`).
    pub grid: Option<std::sync::Arc<Vec<super::dbserver::GridBeat>>>,
    /// 011-T5.5 — song structure (PSSI), when the export has it.
    pub structure: Option<std::sync::Arc<super::analysis::SongStructure>>,
    /// The phrase kind the deck is in now.
    pub phrase: Option<String>,
    /// 011-T5.4 — position in the track (ms at 0 % pitch) at the last
    /// status: the beat grid's time of the current absolute beat.
    pub position_ms: Option<u32>,
}

impl Deck {
    fn new(number: u8) -> Self {
        Self {
            number,
            bpm: None,
            pitch: 1.0,
            playing: false,
            master: false,
            synced: false,
            on_air: false,
            beat_in_bar: 0,
            beat_number: None,
            track: None,
            track_seq: 0,
            beat_seq: 0,
            last_status: None,
            last_beat: None,
            firmware: String::new(),
            status_len: 0,
            info: None,
            grid: None,
            structure: None,
            phrase: None,
            position_ms: None,
        }
    }
}

/// Things that happened, in arrival order, for this frame's consumers.
#[derive(Debug, Clone, PartialEq)]
pub enum DjEvent {
    DeviceFound(u8),
    DeviceLost(u8),
    /// A beat packet from a player (never the mixer's backup metronome).
    Beat {
        player: u8,
        beat_in_bar: u8,
        bpm: f64,
        rx: Instant,
    },
    MasterChanged(Option<u8>),
    PlayState {
        player: u8,
        playing: bool,
    },
    OnAir {
        player: u8,
        on: bool,
    },
    TrackLoaded {
        player: u8,
        track: Option<TrackRef>,
    },
    /// Another device claimed or holds the number rmap wants (collision).
    NumberConflict {
        number: u8,
        ip: Ipv4Addr,
    },
    /// 011-T4.4 — metadata for `player`'s loaded track arrived.
    Metadata {
        player: u8,
        info: std::sync::Arc<super::metadata::TrackInfo>,
    },
    /// 011-T5.5 — `player` entered a phrase of this kind (song structure).
    Phrase {
        player: u8,
        kind: String,
    },
}

/// The whole picture.
#[derive(Debug, Default, Clone)]
pub struct DjLinkState {
    pub devices: BTreeMap<u8, Device>,
    pub decks: BTreeMap<u8, Deck>,
    pub mixer: Option<MixerStatus>,
    pub master: Option<u8>,
    /// Our own announced number and address, so our packets are ignored.
    pub own: Option<(u8, Ipv4Addr)>,
    /// DJM on-air packets were seen (then status flags are not trusted
    /// for on-air, the mixer is).
    pub mixer_on_air_seen: bool,
    /// 011-T1.7 — keep-alives that arrived twice within [`DUPLICATE_WINDOW`]:
    /// the Mac is on the DJ network through two interfaces (Wi-Fi *and*
    /// Ethernet), so every packet counts double. Surfaced in Diagnostics.
    pub duplicates: u64,
}

/// Two keep-alives from one device closer than this are a duplicate (a CDJ
/// sends one every ~2 s, a mixer every ~1.5 s).
pub const DUPLICATE_WINDOW: Duration = Duration::from_millis(200);

impl DjLinkState {
    pub fn new() -> Self {
        Self::default()
    }

    /// Fold one datagram in; append what changed to `events`.
    pub fn apply(&mut self, r: &Received, events: &mut Vec<DjEvent>) {
        if let Some((_, ip)) = self.own {
            if r.from == ip {
                return; // our own broadcast looping back
            }
        }
        match &r.packet {
            Packet::KeepAlive(k) => self.on_keepalive(k, r, events),
            Packet::Beat(b) => self.on_beat(b, r, events),
            Packet::CdjStatus(s) => self.on_status(s, r, events),
            Packet::MixerStatus(m) => self.on_mixer(m, events),
            Packet::OnAir(o) => {
                self.mixer_on_air_seen = true;
                for (i, on) in o.on_air.iter().enumerate() {
                    let n = i as u8 + 1;
                    let deck = self.decks.entry(n).or_insert_with(|| Deck::new(n));
                    if deck.on_air != *on {
                        deck.on_air = *on;
                        events.push(DjEvent::OnAir { player: n, on: *on });
                    }
                }
            }
            Packet::ClaimStage2 { device, ip, .. }
                if self.own.is_some_and(|(n, _)| n == *device) =>
            {
                events.push(DjEvent::NumberConflict {
                    number: *device,
                    ip: *ip,
                });
            }
            Packet::ClaimStage3 { device, .. } if self.own.is_some_and(|(n, _)| n == *device) => {
                events.push(DjEvent::NumberConflict {
                    number: *device,
                    ip: r.from,
                });
            }
            _ => {}
        }
    }

    fn on_keepalive(&mut self, k: &KeepAlive, r: &Received, events: &mut Vec<DjEvent>) {
        if self.own.is_some_and(|(n, ip)| n == k.device && ip != k.ip) {
            events.push(DjEvent::NumberConflict {
                number: k.device,
                ip: k.ip,
            });
        }
        if let Some(prev) = self.devices.get(&k.device) {
            if prev.ip == k.ip && r.rx.saturating_duration_since(prev.last_seen) < DUPLICATE_WINDOW
            {
                self.duplicates += 1;
            }
        }
        let fresh = !self.devices.contains_key(&k.device);
        self.devices.insert(
            k.device,
            Device {
                number: k.device,
                name: k.name.clone(),
                ip: k.ip,
                mac: k.mac,
                is_mixer: k.is_mixer,
                last_seen: r.rx,
            },
        );
        if fresh {
            events.push(DjEvent::DeviceFound(k.device));
        }
    }

    fn on_beat(&mut self, b: &Beat, r: &Received, events: &mut Vec<DjEvent>) {
        if b.device == packet::MIXER_DEVICE || b.device > 0x20 {
            // The mixer's backup metronome: bar count not aligned with any
            // player (`beats.adoc`), so it never drives phase.
            return;
        }
        let deck = self
            .decks
            .entry(b.device)
            .or_insert_with(|| Deck::new(b.device));
        let bpm = b.effective_bpm();
        deck.bpm = Some(bpm);
        deck.pitch = b.pitch as f64 / packet::NEUTRAL_PITCH as f64;
        deck.beat_in_bar = b.beat_in_bar;
        deck.beat_seq = deck.beat_seq.wrapping_add(1);
        deck.last_beat = Some(r.rx);
        // A deck sending beats is playing an analysed track, even if no
        // status packet has told us so yet (passive listening, M1).
        if !deck.playing && deck.last_status.is_none() {
            deck.playing = true;
            events.push(DjEvent::PlayState {
                player: b.device,
                playing: true,
            });
        }
        events.push(DjEvent::Beat {
            player: b.device,
            beat_in_bar: b.beat_in_bar,
            bpm,
            rx: r.rx,
        });
    }

    fn on_status(&mut self, s: &CdjStatus, r: &Received, events: &mut Vec<DjEvent>) {
        let n = s.device;
        let mixer_on_air = self.mixer_on_air_seen;
        let deck = self.decks.entry(n).or_insert_with(|| Deck::new(n));
        deck.last_status = Some(r.rx);
        deck.firmware = s.firmware.clone();
        deck.status_len = s.packet_len;
        deck.pitch = s.pitch as f64 / packet::NEUTRAL_PITCH as f64;
        deck.bpm = s.effective_bpm();
        deck.beat_number = s.beat_number();
        if (1..=4).contains(&s.beat_in_bar) {
            deck.beat_in_bar = s.beat_in_bar;
        }
        deck.synced = s.is_synced();
        let playing = s.is_playing();
        if deck.playing != playing {
            deck.playing = playing;
            events.push(DjEvent::PlayState { player: n, playing });
        }
        if !mixer_on_air && s.flags_valid() {
            let on = s.is_on_air();
            if deck.on_air != on {
                deck.on_air = on;
                events.push(DjEvent::OnAir { player: n, on });
            }
        }
        let track =
            (s.track_type != TrackType::None && s.track_source_player != 0).then_some(TrackRef {
                src_player: s.track_source_player,
                slot: s.track_slot,
                kind: s.track_type,
                rekordbox_id: s.rekordbox_id,
            });
        if deck.track != track {
            deck.track = track;
            deck.track_seq = deck.track_seq.wrapping_add(1);
            deck.info = None;
            deck.grid = None;
            deck.structure = None;
            deck.phrase = None;
            events.push(DjEvent::TrackLoaded { player: n, track });
        }
        // 011-T5.4 — track position from the beat grid.
        deck.position_ms = match (deck.grid.as_ref(), deck.beat_number) {
            (Some(g), Some(b)) if b >= 1 => g.get(b as usize - 1).map(|x| x.time_ms),
            _ => None,
        };
        // 011-T5.5 — phrase tracking from the absolute beat number.
        if let (Some(st), Some(beat)) = (deck.structure.as_ref(), deck.beat_number) {
            let kind = st.phrase_at(beat).map(|p| p.kind.clone());
            if kind != deck.phrase {
                deck.phrase = kind.clone();
                if let Some(kind) = kind {
                    events.push(DjEvent::Phrase { player: n, kind });
                }
            }
        }
        let was_master = deck.master;
        deck.master = s.is_master();
        if deck.master && self.master != Some(n) {
            self.set_master(Some(n), events);
        } else if was_master && !deck.master && self.master == Some(n) {
            self.set_master(None, events);
        }
    }

    fn on_mixer(&mut self, m: &MixerStatus, events: &mut Vec<DjEvent>) {
        self.mixer = Some(*m);
        if m.is_master() && self.master != Some(m.device) {
            // Clear any stale CDJ master flag first.
            for d in self.decks.values_mut() {
                d.master = false;
            }
            self.set_master(Some(m.device), events);
        } else if !m.is_master() && self.master == Some(m.device) {
            self.set_master(None, events);
        }
    }

    fn set_master(&mut self, master: Option<u8>, events: &mut Vec<DjEvent>) {
        if let Some(new) = master {
            for (n, d) in self.decks.iter_mut() {
                if *n != new {
                    d.master = false;
                }
            }
        }
        self.master = master;
        events.push(DjEvent::MasterChanged(master));
    }

    /// 011-T4.4 — fold in fetched metadata / analysis for `player`, if the
    /// deck still has `track` loaded (a late reply for an old track is
    /// dropped).
    pub fn apply_meta(
        &mut self,
        player: u8,
        track: TrackRef,
        info: Option<std::sync::Arc<super::metadata::TrackInfo>>,
        grid: Option<std::sync::Arc<Vec<super::dbserver::GridBeat>>>,
        structure: Option<std::sync::Arc<super::analysis::SongStructure>>,
        events: &mut Vec<DjEvent>,
    ) {
        let Some(deck) = self.decks.get_mut(&player) else {
            return;
        };
        if deck.track != Some(track) {
            return;
        }
        if grid.is_some() {
            deck.grid = grid;
        }
        if structure.is_some() {
            deck.structure = structure;
        }
        if let Some(info) = info {
            deck.info = Some(info.clone());
            events.push(DjEvent::Metadata { player, info });
        }
    }

    /// Drop devices whose last keep-alive is older than [`DEVICE_EXPIRY`].
    pub fn expire(&mut self, now: Instant, events: &mut Vec<DjEvent>) {
        let gone: Vec<u8> = self
            .devices
            .values()
            .filter(|d| now.saturating_duration_since(d.last_seen) > DEVICE_EXPIRY)
            .map(|d| d.number)
            .collect();
        for n in gone {
            self.devices.remove(&n);
            events.push(DjEvent::DeviceLost(n));
            if let Some(deck) = self.decks.remove(&n) {
                if deck.track.is_some() {
                    events.push(DjEvent::TrackLoaded {
                        player: n,
                        track: None,
                    });
                }
            }
            if self.master == Some(n) {
                self.set_master(None, events);
            }
        }
    }

    /// The deck the clock should follow: the tempo master (Q6), or a fixed
    /// deck. Without status (passive listening) fall back to the only deck
    /// that sent a beat within `window` — ambiguous with two, so `None`.
    pub fn follow_deck(&self, follow: Option<u8>, now: Instant, window: Duration) -> Option<&Deck> {
        if let Some(n) = follow {
            return self.decks.get(&n);
        }
        if let Some(m) = self.master {
            return self.decks.get(&m);
        }
        let mut recent = self.decks.values().filter(|d| {
            d.last_status.is_none()
                && d.last_beat
                    .is_some_and(|t| now.saturating_duration_since(t) <= window)
        });
        let first = recent.next()?;
        recent.next().is_none().then_some(first)
    }
}

#[cfg(test)]
mod tests {
    use super::super::packet::{
        self, NEUTRAL_PITCH, PORT_ANNOUNCE, PORT_BEAT, PORT_STATUS, testdata,
    };
    use super::*;

    fn rx(t0: Instant, ms: u64, port: u16, from: [u8; 4], bytes: &[u8]) -> Received {
        Received {
            rx: t0 + Duration::from_millis(ms),
            port,
            from: Ipv4Addr::from(from),
            packet: packet::parse(port, bytes).expect("parse"),
        }
    }

    fn keepalive(n: u8, ip: [u8; 4]) -> Vec<u8> {
        let mut b = packet::build_keepalive(
            "CDJ-2000nexus",
            n,
            [0, 1, 2, 3, 4, n],
            Ipv4Addr::from(ip),
            2,
            false,
        );
        b[0x35] = 0; // a real nexus player, not our 3000-compatible template
        b
    }

    #[test]
    fn devices_are_found_and_expire() {
        let t0 = Instant::now();
        let mut st = DjLinkState::new();
        let mut ev = Vec::new();
        st.apply(
            &rx(
                t0,
                0,
                PORT_ANNOUNCE,
                [169, 254, 0, 2],
                &keepalive(2, [169, 254, 0, 2]),
            ),
            &mut ev,
        );
        st.apply(
            &rx(
                t0,
                2000,
                PORT_ANNOUNCE,
                [169, 254, 0, 2],
                &keepalive(2, [169, 254, 0, 2]),
            ),
            &mut ev,
        );
        assert_eq!(ev, vec![DjEvent::DeviceFound(2)]);
        ev.clear();
        st.expire(t0 + Duration::from_secs(11), &mut ev);
        assert!(ev.is_empty(), "last keep-alive at 2 s is not stale at 11 s");
        st.expire(t0 + Duration::from_secs(13), &mut ev);
        assert_eq!(ev, vec![DjEvent::DeviceLost(2)]);
        assert!(st.devices.is_empty());
    }

    #[test]
    fn doubled_keepalives_are_counted_as_duplicates() {
        let t0 = Instant::now();
        let mut st = DjLinkState::new();
        let mut ev = Vec::new();
        let k = keepalive(2, [169, 254, 0, 2]);
        st.apply(&rx(t0, 0, PORT_ANNOUNCE, [169, 254, 0, 2], &k), &mut ev);
        st.apply(&rx(t0, 1, PORT_ANNOUNCE, [169, 254, 0, 2], &k), &mut ev);
        st.apply(&rx(t0, 2000, PORT_ANNOUNCE, [169, 254, 0, 2], &k), &mut ev);
        assert_eq!(st.duplicates, 1);
    }

    #[test]
    fn beats_come_from_players_not_the_mixer_metronome() {
        let t0 = Instant::now();
        let mut st = DjLinkState::new();
        let mut ev = Vec::new();
        let mut mixer_beat = testdata::beat(packet::MIXER_DEVICE, 12_800, NEUTRAL_PITCH, 2);
        mixer_beat[0x5f] = packet::MIXER_DEVICE;
        st.apply(
            &rx(t0, 0, PORT_BEAT, [169, 254, 0, 33], &mixer_beat),
            &mut ev,
        );
        assert!(ev.is_empty());
        st.apply(
            &rx(
                t0,
                10,
                PORT_BEAT,
                [169, 254, 0, 2],
                &testdata::beat(2, 12_800, NEUTRAL_PITCH, 3),
            ),
            &mut ev,
        );
        assert!(matches!(
            ev.last(),
            Some(DjEvent::Beat {
                player: 2,
                beat_in_bar: 3,
                ..
            })
        ));
        assert_eq!(st.decks[&2].beat_seq, 1);
    }

    #[test]
    fn master_handoff_emits_one_change_each_way() {
        let t0 = Instant::now();
        let mut st = DjLinkState::new();
        let mut ev = Vec::new();
        let status = |n, master| {
            let f = packet::flags::PLAYING | if master { packet::flags::MASTER } else { 0 };
            testdata::cdj_status(n, 0x11c, f, 12_800, NEUTRAL_PITCH, 10, 1, (n, 3, 1, 42))
        };
        st.apply(
            &rx(t0, 0, PORT_STATUS, [169, 254, 0, 1], &status(1, true)),
            &mut ev,
        );
        st.apply(
            &rx(t0, 1, PORT_STATUS, [169, 254, 0, 2], &status(2, false)),
            &mut ev,
        );
        st.apply(
            &rx(t0, 200, PORT_STATUS, [169, 254, 0, 1], &status(1, true)),
            &mut ev,
        );
        let masters: Vec<_> = ev
            .iter()
            .filter(|e| matches!(e, DjEvent::MasterChanged(_)))
            .collect();
        assert_eq!(masters, vec![&DjEvent::MasterChanged(Some(1))]);
        ev.clear();
        // Handoff: 2 takes over, then 1 drops its flag.
        st.apply(
            &rx(t0, 400, PORT_STATUS, [169, 254, 0, 2], &status(2, true)),
            &mut ev,
        );
        st.apply(
            &rx(t0, 401, PORT_STATUS, [169, 254, 0, 1], &status(1, false)),
            &mut ev,
        );
        let masters: Vec<_> = ev
            .iter()
            .filter(|e| matches!(e, DjEvent::MasterChanged(_)))
            .collect();
        assert_eq!(masters, vec![&DjEvent::MasterChanged(Some(2))]);
        assert_eq!(st.master, Some(2));
        assert!(!st.decks[&1].master);
    }

    #[test]
    fn track_change_bumps_seq_once() {
        let t0 = Instant::now();
        let mut st = DjLinkState::new();
        let mut ev = Vec::new();
        let s = |id| {
            testdata::cdj_status(
                3,
                0xd4,
                packet::flags::PLAYING,
                12_000,
                NEUTRAL_PITCH,
                1,
                1,
                (3, 3, 1, id),
            )
        };
        st.apply(&rx(t0, 0, PORT_STATUS, [169, 254, 0, 3], &s(7)), &mut ev);
        st.apply(&rx(t0, 200, PORT_STATUS, [169, 254, 0, 3], &s(7)), &mut ev);
        st.apply(&rx(t0, 400, PORT_STATUS, [169, 254, 0, 3], &s(8)), &mut ev);
        let loads = ev
            .iter()
            .filter(|e| matches!(e, DjEvent::TrackLoaded { .. }))
            .count();
        assert_eq!(loads, 2);
        assert_eq!(st.decks[&3].track_seq, 2);
        assert_eq!(st.decks[&3].track.unwrap().rekordbox_id, 8);
    }

    #[test]
    fn djm_on_air_overrides_status_flags() {
        let t0 = Instant::now();
        let mut st = DjLinkState::new();
        let mut ev = Vec::new();
        st.apply(
            &rx(
                t0,
                0,
                PORT_BEAT,
                [169, 254, 0, 33],
                &testdata::on_air([false, true, false, false]),
            ),
            &mut ev,
        );
        // A status claiming on-air for deck 1 must not override the DJM.
        let s = testdata::cdj_status(
            1,
            0x11c,
            packet::flags::ON_AIR,
            12_000,
            NEUTRAL_PITCH,
            1,
            1,
            (1, 3, 1, 1),
        );
        st.apply(&rx(t0, 10, PORT_STATUS, [169, 254, 0, 1], &s), &mut ev);
        assert!(!st.decks[&1].on_air);
        assert!(st.decks[&2].on_air);
    }

    #[test]
    fn own_packets_are_ignored_and_collisions_reported() {
        let t0 = Instant::now();
        let mut st = DjLinkState::new();
        st.own = Some((4, Ipv4Addr::new(169, 254, 9, 9)));
        let mut ev = Vec::new();
        st.apply(
            &rx(
                t0,
                0,
                PORT_ANNOUNCE,
                [169, 254, 9, 9],
                &keepalive(4, [169, 254, 9, 9]),
            ),
            &mut ev,
        );
        assert!(ev.is_empty() && st.devices.is_empty(), "our own keep-alive");
        st.apply(
            &rx(
                t0,
                5,
                PORT_ANNOUNCE,
                [169, 254, 0, 4],
                &keepalive(4, [169, 254, 0, 4]),
            ),
            &mut ev,
        );
        assert!(ev.contains(&DjEvent::NumberConflict {
            number: 4,
            ip: Ipv4Addr::new(169, 254, 0, 4)
        }));
    }

    /// 011-T5.4 / T5.5 — once metadata + grid + PSSI arrive for the loaded
    /// track, status beat numbers drive the position and phrase events; a
    /// reply for a track no longer loaded is dropped.
    #[test]
    fn phrases_and_position_follow_the_beat_number() {
        use crate::djlink::{analysis, dbserver::GridBeat, metadata::TrackInfo};
        use std::sync::Arc;
        let t0 = Instant::now();
        let mut st = DjLinkState::new();
        let mut ev = Vec::new();
        let status = |beat| {
            testdata::cdj_status(
                1,
                0x11c,
                packet::flags::PLAYING | packet::flags::MASTER,
                12_800,
                NEUTRAL_PITCH,
                beat,
                1,
                (1, 3, 1, 42),
            )
        };
        st.apply(
            &rx(t0, 0, PORT_STATUS, [169, 254, 0, 1], &status(1)),
            &mut ev,
        );
        let track = st.decks[&1].track.unwrap();
        let grid: Vec<GridBeat> = (0..64)
            .map(|i| GridBeat {
                beat_in_bar: (i % 4) as u8 + 1,
                tempo_x100: 12_800,
                time_ms: 100 + i * 469,
            })
            .collect();
        let pssi = analysis::parse_pssi(&analysis::build_pssi(
            1,
            64,
            &[(1, 1), (17, 2), (33, 5)],
            true,
        ))
        .unwrap();
        let info = Arc::new(TrackInfo {
            title: "Strobe".into(),
            ..Default::default()
        });
        // Stale reply (other track) is ignored.
        let other = TrackRef {
            rekordbox_id: 7,
            ..track
        };
        st.apply_meta(1, other, Some(info.clone()), None, None, &mut ev);
        assert!(st.decks[&1].info.is_none());
        ev.clear();
        st.apply_meta(
            1,
            track,
            Some(info),
            Some(Arc::new(grid)),
            Some(Arc::new(pssi)),
            &mut ev,
        );
        assert!(matches!(
            ev.as_slice(),
            [DjEvent::Metadata { player: 1, .. }]
        ));
        ev.clear();
        st.apply(
            &rx(t0, 200, PORT_STATUS, [169, 254, 0, 1], &status(5)),
            &mut ev,
        );
        assert_eq!(st.decks[&1].position_ms, Some(100 + 4 * 469));
        assert!(ev.contains(&DjEvent::Phrase {
            player: 1,
            kind: "intro".into()
        }));
        ev.clear();
        st.apply(
            &rx(t0, 400, PORT_STATUS, [169, 254, 0, 1], &status(16)),
            &mut ev,
        );
        assert!(
            !ev.iter().any(|e| matches!(e, DjEvent::Phrase { .. })),
            "still intro"
        );
        st.apply(
            &rx(t0, 600, PORT_STATUS, [169, 254, 0, 1], &status(33)),
            &mut ev,
        );
        assert!(ev.contains(&DjEvent::Phrase {
            player: 1,
            kind: "chorus".into()
        }));
    }

    #[test]
    fn follow_deck_prefers_master_then_the_single_beating_deck() {
        let t0 = Instant::now();
        let mut st = DjLinkState::new();
        let mut ev = Vec::new();
        st.apply(
            &rx(
                t0,
                0,
                PORT_BEAT,
                [169, 254, 0, 2],
                &testdata::beat(2, 12_000, NEUTRAL_PITCH, 1),
            ),
            &mut ev,
        );
        let now = t0 + Duration::from_millis(100);
        assert_eq!(
            st.follow_deck(None, now, Duration::from_secs(2))
                .map(|d| d.number),
            Some(2)
        );
        st.apply(
            &rx(
                t0,
                50,
                PORT_BEAT,
                [169, 254, 0, 1],
                &testdata::beat(1, 12_000, NEUTRAL_PITCH, 1),
            ),
            &mut ev,
        );
        assert!(
            st.follow_deck(None, now, Duration::from_secs(2)).is_none(),
            "ambiguous"
        );
        assert_eq!(
            st.follow_deck(Some(1), now, Duration::from_secs(2))
                .map(|d| d.number),
            Some(1)
        );
    }
}
