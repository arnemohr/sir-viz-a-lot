//! 011-T1.2 / T1.3 / T2.2 — Pro DJ Link UDP packet codecs.
//!
//! Clean-room (spec 011 §12, L1): every layout here is taken from the
//! dysentery protocol analysis (`doc/modules/ROOT/pages/{startup,beats,vcdj,
//! mixer_integration}.adoc` and `examples/{startup,status}_shared.edn`),
//! never from beat-link's code. Offsets are absolute from byte 0 of the UDP
//! payload, in hex, as in those documents. Sources are logged in
//! `specs/011-pro-dj-link-sources.md`.
//!
//! **Every parser is total.** Input is untrusted network data and the
//! `release-show` profile aborts on panic, so no read here indexes without a
//! bounds check: malformed input is an `Err`, never a panic (proptest in
//! `tests`). Packets are sized by the datagram, never by their own length
//! field — the XDJ-1000 reports that field wrong (`vcdj.adoc`: its status
//! packets are `11b` bytes).

use std::net::Ipv4Addr;

/// The 10-byte header every DJ Link packet starts with ("Qspt1WmJOL").
pub const MAGIC: [u8; 10] = [0x51, 0x73, 0x70, 0x74, 0x31, 0x57, 0x6d, 0x4a, 0x4f, 0x4c];

/// UDP port of keep-alive / claim ("announcement") traffic.
pub const PORT_ANNOUNCE: u16 = 50000;
/// UDP port of beat, on-air and other broadcast timing traffic.
pub const PORT_BEAT: u16 = 50001;
/// UDP port players unicast their status to (to announced peers only).
pub const PORT_STATUS: u16 = 50002;

/// `pitch` value meaning 0 % (`beats.adoc`: `0x00100000`).
pub const NEUTRAL_PITCH: u32 = 0x0010_0000;

/// Device number of a DJM mixer (`vcdj.adoc`: `21` hex).
pub const MIXER_DEVICE: u8 = 0x21;

/// Why a datagram was not decoded.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PacketError {
    /// Shorter than the fields this packet type needs.
    TooShort { kind: u8, len: usize, need: usize },
    /// Does not start with [`MAGIC`].
    BadMagic,
}

impl std::fmt::Display for PacketError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            PacketError::TooShort { kind, len, need } => {
                write!(f, "packet type {kind:#04x}: {len} bytes, need {need}")
            }
            PacketError::BadMagic => write!(f, "not a DJ Link packet"),
        }
    }
}

impl std::error::Error for PacketError {}

/// Checked big-endian reads over one datagram.
struct Reader<'a> {
    buf: &'a [u8],
    kind: u8,
}

impl<'a> Reader<'a> {
    fn need(&self, n: usize) -> Result<(), PacketError> {
        if self.buf.len() < n {
            Err(PacketError::TooShort {
                kind: self.kind,
                len: self.buf.len(),
                need: n,
            })
        } else {
            Ok(())
        }
    }
    fn u8(&self, at: usize) -> u8 {
        self.buf.get(at).copied().unwrap_or(0)
    }
    fn u16(&self, at: usize) -> u16 {
        match self.buf.get(at..at + 2) {
            Some(b) => u16::from_be_bytes([b[0], b[1]]),
            None => 0,
        }
    }
    fn u32(&self, at: usize) -> u32 {
        match self.buf.get(at..at + 4) {
            Some(b) => u32::from_be_bytes([b[0], b[1], b[2], b[3]]),
            None => 0,
        }
    }
    fn bytes<const N: usize>(&self, at: usize) -> [u8; N] {
        let mut out = [0u8; N];
        if let Some(b) = self.buf.get(at..at + N) {
            out.copy_from_slice(b);
        }
        out
    }
    fn name(&self, at: usize) -> String {
        let raw = self
            .buf
            .get(at..(at + 20).min(self.buf.len()))
            .unwrap_or(&[]);
        let end = raw.iter().position(|&b| b == 0).unwrap_or(raw.len());
        String::from_utf8_lossy(&raw[..end]).into_owned()
    }
}

/// A keep-alive (`startup.adoc` §CDJ keep-alive packets): type `06` on
/// port 50000, `36` bytes, broadcast about every 2 s by a CDJ (1.5 s by a
/// mixer).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct KeepAlive {
    pub name: String,
    /// Device (player) number, byte `24`.
    pub device: u8,
    /// Byte `25`: `02` if the device was first on the network at boot.
    pub first_at_boot: bool,
    pub mac: [u8; 6],
    pub ip: Ipv4Addr,
    /// Peers the device sees, including itself (byte `30`).
    pub peers: u8,
    /// Byte `34`: `01` for a player, `02` for a mixer.
    pub is_mixer: bool,
}

/// A beat packet (`beats.adoc`): type `28` on port 50001, `60` bytes, sent
/// on each beat by a player playing a rekordbox-analysed track (and always
/// by the mixer, as a backup metronome whose bar count is not aligned).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Beat {
    pub device: u8,
    /// ms until the next beat / 2nd beat / next bar / 4th beat / 2nd bar /
    /// 8th beat, *at 0 % pitch*; `0xffffffff` past the end of the track.
    pub next_beat_ms: u32,
    pub second_beat_ms: u32,
    pub next_bar_ms: u32,
    pub fourth_beat_ms: u32,
    pub second_bar_ms: u32,
    pub eighth_beat_ms: u32,
    /// Bytes `54`–`57`; [`NEUTRAL_PITCH`] = 0 %.
    pub pitch: u32,
    /// Track BPM × 100 (bytes `5a`–`5b`), before pitch.
    pub bpm_x100: u16,
    /// Beat within the bar, 1–4 (byte `5c`).
    pub beat_in_bar: u8,
}

impl Beat {
    /// The tempo actually playing: track BPM scaled by pitch.
    pub fn effective_bpm(&self) -> f64 {
        effective_bpm(self.bpm_x100, self.pitch)
    }
}

/// Channels-on-air flags from a DJM (`mixer_integration.adoc`): type `03`
/// on port 50001. Four channels, or six in the DJM-V10 variant.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OnAir {
    pub device: u8,
    /// `on_air[i]` is channel `i + 1`.
    pub on_air: Vec<bool>,
}

/// Where a loaded track came from (`vcdj.adoc` §Known S~r~ values).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Slot {
    None,
    Cd,
    Sd,
    Usb,
    Collection,
    Streaming(u8),
    Usb2,
    Other(u8),
}

impl Slot {
    pub fn from_byte(b: u8) -> Self {
        match b {
            0x00 => Slot::None,
            0x01 => Slot::Cd,
            0x02 => Slot::Sd,
            0x03 => Slot::Usb,
            0x04 => Slot::Collection,
            0x07 => Slot::Usb2,
            0x05 | 0x06 | 0x08 | 0x09 => Slot::Streaming(b),
            other => Slot::Other(other),
        }
    }

    pub fn byte(&self) -> u8 {
        match self {
            Slot::None => 0x00,
            Slot::Cd => 0x01,
            Slot::Sd => 0x02,
            Slot::Usb => 0x03,
            Slot::Collection => 0x04,
            Slot::Usb2 => 0x07,
            Slot::Streaming(b) | Slot::Other(b) => *b,
        }
    }
}

/// Track type (`vcdj.adoc` §Known T~r~ values).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum TrackType {
    None,
    Rekordbox,
    Unanalyzed,
    CdAudio,
    Streaming,
    Other(u8),
}

impl TrackType {
    pub fn from_byte(b: u8) -> Self {
        match b {
            0x00 => TrackType::None,
            0x01 => TrackType::Rekordbox,
            0x02 => TrackType::Unanalyzed,
            0x05 => TrackType::CdAudio,
            0x06 => TrackType::Streaming,
            other => TrackType::Other(other),
        }
    }

    pub fn byte(&self) -> u8 {
        match self {
            TrackType::None => 0x00,
            TrackType::Rekordbox => 0x01,
            TrackType::Unanalyzed => 0x02,
            TrackType::CdAudio => 0x05,
            TrackType::Streaming => 0x06,
            TrackType::Other(b) => *b,
        }
    }
}

/// Status flag bits at byte `89` (`vcdj.adoc` §CDJ status flag bits). Only
/// nexus-era and later players set them; older ones send `00`.
pub mod flags {
    pub const PLAYING: u8 = 0x40;
    pub const MASTER: u8 = 0x20;
    pub const SYNC: u8 = 0x10;
    pub const ON_AIR: u8 = 0x08;
}

/// A CDJ status packet (`vcdj.adoc` §CDJ Status Packets): type `0a` on
/// port 50002, **unicast to announced peers only**, about every 200 ms.
/// Length varies by model and firmware (`d0` pre-nexus, `d4` nexus,
/// `11c`/`124` newer/NXS2, `11b` XDJ-1000, `200` CDJ-3000).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CdjStatus {
    pub name: String,
    pub device: u8,
    /// Byte `27`: `01` while playing, searching or loading.
    pub activity: u8,
    /// Player the track was loaded from (`D~r~`, byte `28`); `0` = none.
    pub track_source_player: u8,
    pub track_slot: Slot,
    pub track_type: TrackType,
    /// rekordbox id of the loaded track (bytes `2c`–`2f`).
    pub rekordbox_id: u32,
    /// Track number in the list it was loaded from (bytes `32`–`33`).
    pub track_number: u16,
    /// Play mode `P~1~` (byte `7b`).
    pub play_state: u8,
    /// ASCII firmware version (bytes `7c`–`7f`).
    pub firmware: String,
    /// `Sync~n~` (bytes `84`–`87`), master-handoff bookkeeping.
    pub sync_n: u32,
    /// Status flags `F` (byte `89`), see [`flags`].
    pub flags: u8,
    /// `P~2~` (byte `8b`).
    pub play_state_2: u8,
    /// Effective pitch `Pitch~1~` (bytes `8c`–`8f`).
    pub pitch: u32,
    /// Track BPM × 100 (bytes `92`–`93`); `0xffff` = no track.
    pub bpm_x100: u16,
    /// `M~m~` (byte `9e`): `01` master with rekordbox track, `02` master
    /// with non-rekordbox track.
    pub master_meaningful: u8,
    /// `M~h~` (byte `9f`): handoff target, `ff` = none.
    pub master_handoff: u8,
    /// Absolute beat number (bytes `a0`–`a3`); `0xffffffff` = none.
    pub beat_number: u32,
    /// Beats to the next saved cue (bytes `a4`–`a5`); `01ff` = none.
    pub cue_countdown: u16,
    /// Beat within the bar (byte `a6`), 1–4; `0` without a grid.
    pub beat_in_bar: u8,
    /// Datagram length — tells nexus (≥ `d4`, flags valid) from older.
    pub packet_len: usize,
}

impl CdjStatus {
    /// Smallest status datagram accepted. The shortest documented one is
    /// `d0` (pre-nexus); a little slack below that keeps a truncated-by-one
    /// firmware variant readable, and everything we read ends at `a6`.
    pub const MIN_LEN: usize = 0xcc;

    /// Nexus and later set the flags byte; older players send `00`
    /// (`vcdj.adoc`). Below `d4` we fall back to the play state.
    pub fn flags_valid(&self) -> bool {
        self.packet_len >= 0xd4
    }

    pub fn is_playing(&self) -> bool {
        if self.flags_valid() {
            self.flags & flags::PLAYING != 0
        } else {
            // P1: 03 playing, 04 looping, 07 cue play, 09 searching.
            matches!(self.play_state, 0x03 | 0x04 | 0x07 | 0x09)
        }
    }

    pub fn is_master(&self) -> bool {
        self.flags_valid() && self.flags & flags::MASTER != 0
    }

    pub fn is_synced(&self) -> bool {
        self.flags_valid() && self.flags & flags::SYNC != 0
    }

    pub fn is_on_air(&self) -> bool {
        self.flags_valid() && self.flags & flags::ON_AIR != 0
    }

    /// `true` when a track is loaded and the BPM field is meaningful.
    pub fn has_bpm(&self) -> bool {
        self.bpm_x100 != 0xffff && self.bpm_x100 != 0
    }

    pub fn effective_bpm(&self) -> Option<f64> {
        self.has_bpm()
            .then(|| effective_bpm(self.bpm_x100, self.pitch))
    }

    pub fn beat_number(&self) -> Option<u32> {
        (self.beat_number != 0xffff_ffff).then_some(self.beat_number)
    }
}

/// A mixer status packet (`vcdj.adoc` §Mixer Status Packets): type `29`
/// on port 50002, `38` bytes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct MixerStatus {
    pub device: u8,
    /// Byte `27`: `f0` tempo master, `d0` not.
    pub flags: u8,
    pub pitch: u32,
    /// BPM × 100 (bytes `2e`–`2f`); only valid with an analysed source.
    pub bpm_x100: u16,
    pub master_handoff: u8,
    pub beat_in_bar: u8,
}

impl MixerStatus {
    pub fn is_master(&self) -> bool {
        self.flags & flags::MASTER != 0
    }
}

/// Every decoded datagram.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Packet {
    KeepAlive(KeepAlive),
    /// Initial announcement (type `0a` on 50000).
    Hello {
        name: String,
    },
    /// First-stage number claim (type `00`): counter `n` at `24`.
    ClaimStage1 {
        name: String,
        n: u8,
    },
    /// Second-stage claim (type `02`): the claimed number is at `2e`.
    ClaimStage2 {
        name: String,
        ip: Ipv4Addr,
        device: u8,
        n: u8,
        auto_assign: bool,
    },
    /// Final-stage claim (type `04`): number at `24`.
    ClaimStage3 {
        name: String,
        device: u8,
        n: u8,
    },
    /// Channel conflict / "number in use" (type `08`): a device defending
    /// `device` against us.
    NumberInUse {
        device: u8,
        ip: Ipv4Addr,
    },
    /// Assignment finished (type `05`): the claim series may stop.
    AssignmentFinished {
        device: u8,
    },
    Beat(Beat),
    OnAir(OnAir),
    CdjStatus(Box<CdjStatus>),
    MixerStatus(MixerStatus),
    /// Recognised framing, unhandled type (fader start, sync control,
    /// media, precise position, …).
    Other {
        port: u16,
        kind: u8,
        len: usize,
    },
}

/// Track BPM × 100 scaled by a pitch value (`beats.adoc`).
pub fn effective_bpm(bpm_x100: u16, pitch: u32) -> f64 {
    bpm_x100 as f64 / 100.0 * pitch as f64 / NEUTRAL_PITCH as f64
}

/// Decode one datagram received on `port`.
pub fn parse(port: u16, buf: &[u8]) -> Result<Packet, PacketError> {
    if buf.len() < 0x0b || buf[..10] != MAGIC {
        return Err(PacketError::BadMagic);
    }
    let kind = buf[0x0a];
    let r = Reader { buf, kind };
    match port {
        PORT_ANNOUNCE => parse_announce(&r),
        PORT_BEAT => parse_beat_port(&r),
        PORT_STATUS => parse_status_port(&r),
        _ => Ok(Packet::Other {
            port,
            kind,
            len: buf.len(),
        }),
    }
}

// Port 50000 (`startup_shared.edn`): 0a kind, 0b subtype, 0c–1f name,
// 20 = 01, 21 structure byte, 22–23 len~p~, payload from 24.
fn parse_announce(r: &Reader) -> Result<Packet, PacketError> {
    let name = || r.name(0x0c);
    let ip = |at| Ipv4Addr::from(r.bytes::<4>(at));
    match r.kind {
        0x06 => {
            r.need(0x36)?;
            Ok(Packet::KeepAlive(KeepAlive {
                name: name(),
                device: r.u8(0x24),
                first_at_boot: r.u8(0x25) == 0x02,
                mac: r.bytes::<6>(0x26),
                ip: ip(0x2c),
                peers: r.u8(0x30),
                is_mixer: r.u8(0x34) == 0x02,
            }))
        }
        0x0a => {
            r.need(0x25)?;
            Ok(Packet::Hello { name: name() })
        }
        0x00 => {
            r.need(0x25)?;
            Ok(Packet::ClaimStage1 {
                name: name(),
                n: r.u8(0x24),
            })
        }
        0x02 => {
            r.need(0x32)?;
            Ok(Packet::ClaimStage2 {
                name: name(),
                ip: ip(0x24),
                device: r.u8(0x2e),
                n: r.u8(0x2f),
                auto_assign: r.u8(0x31) == 0x01,
            })
        }
        0x04 => {
            r.need(0x26)?;
            Ok(Packet::ClaimStage3 {
                name: name(),
                device: r.u8(0x24),
                n: r.u8(0x25),
            })
        }
        0x08 => {
            r.need(0x29)?;
            Ok(Packet::NumberInUse {
                device: r.u8(0x24),
                ip: ip(0x25),
            })
        }
        0x05 => {
            r.need(0x25)?;
            Ok(Packet::AssignmentFinished { device: r.u8(0x24) })
        }
        kind => Ok(Packet::Other {
            port: PORT_ANNOUNCE,
            kind,
            len: r.buf.len(),
        }),
    }
}

// Ports 50001/50002 (`status_shared.edn`): 0a kind, 0b–1e name, 1f = 01,
// 20 subtype, 21 device D, 22–23 len~r~.
fn parse_beat_port(r: &Reader) -> Result<Packet, PacketError> {
    match r.kind {
        0x28 => {
            r.need(0x60)?;
            Ok(Packet::Beat(Beat {
                device: r.u8(0x21),
                next_beat_ms: r.u32(0x24),
                second_beat_ms: r.u32(0x28),
                next_bar_ms: r.u32(0x2c),
                fourth_beat_ms: r.u32(0x30),
                second_bar_ms: r.u32(0x34),
                eighth_beat_ms: r.u32(0x38),
                pitch: r.u32(0x54),
                bpm_x100: r.u16(0x5a),
                beat_in_bar: r.u8(0x5c),
            }))
        }
        0x03 => {
            r.need(0x28)?;
            let mut on_air: Vec<bool> = (0x24..0x28).map(|i| r.u8(i) != 0).collect();
            // Six-channel variant (subtype 03, DJM-V10): F~5~ / F~6~ follow
            // after a padding run `[unverified offsets: 2d, 2e]`.
            if r.u8(0x20) == 0x03 && r.buf.len() >= 0x2f {
                on_air.push(r.u8(0x2d) != 0);
                on_air.push(r.u8(0x2e) != 0);
            }
            Ok(Packet::OnAir(OnAir {
                device: r.u8(0x21),
                on_air,
            }))
        }
        kind => Ok(Packet::Other {
            port: PORT_BEAT,
            kind,
            len: r.buf.len(),
        }),
    }
}

fn parse_status_port(r: &Reader) -> Result<Packet, PacketError> {
    match r.kind {
        0x0a => {
            r.need(CdjStatus::MIN_LEN)?;
            let fw = r.bytes::<4>(0x7c);
            let fw_end = fw.iter().position(|&b| b == 0).unwrap_or(4);
            Ok(Packet::CdjStatus(Box::new(CdjStatus {
                name: r.name(0x0b),
                device: r.u8(0x21),
                activity: r.u8(0x27),
                track_source_player: r.u8(0x28),
                track_slot: Slot::from_byte(r.u8(0x29)),
                track_type: TrackType::from_byte(r.u8(0x2a)),
                rekordbox_id: r.u32(0x2c),
                track_number: r.u16(0x32),
                play_state: r.u8(0x7b),
                firmware: String::from_utf8_lossy(&fw[..fw_end]).into_owned(),
                sync_n: r.u32(0x84),
                flags: r.u8(0x89),
                play_state_2: r.u8(0x8b),
                pitch: r.u32(0x8c),
                bpm_x100: r.u16(0x92),
                master_meaningful: r.u8(0x9e),
                master_handoff: r.u8(0x9f),
                beat_number: r.u32(0xa0),
                cue_countdown: r.u16(0xa4),
                beat_in_bar: r.u8(0xa6),
                packet_len: r.buf.len(),
            })))
        }
        0x29 => {
            r.need(0x38)?;
            Ok(Packet::MixerStatus(MixerStatus {
                device: r.u8(0x21),
                flags: r.u8(0x27),
                pitch: r.u32(0x28),
                bpm_x100: r.u16(0x2e),
                master_handoff: r.u8(0x36),
                beat_in_bar: r.u8(0x37),
            }))
        }
        kind => Ok(Packet::Other {
            port: PORT_STATUS,
            kind,
            len: r.buf.len(),
        }),
    }
}

// ---------------------------------------------------------------------------
// Builders — the virtual player's announcement packets (011-T2.1).
//
// rmap sends the CDJ-3000-compatible templates (`startup.adoc` §Startup with
// CDJ-3000s): structure byte `21` = `04` for the hello, `03` for the three
// claim stages, and keep-alive byte `35` = `64`. Nothing else is ever built:
// no command, status or beat packets (spec 011 §1 non-goals).
// ---------------------------------------------------------------------------

/// Name rmap announces itself as.
pub const RMAP_DEVICE_NAME: &str = "rmap";

fn startup_header(kind: u8, subtype: u8, name: &str, structure: u8, len: usize) -> Vec<u8> {
    let mut b = vec![0u8; len];
    b[..10].copy_from_slice(&MAGIC);
    b[0x0a] = kind;
    b[0x0b] = subtype;
    let n = name.as_bytes();
    let n = &n[..n.len().min(20)];
    b[0x0c..0x0c + n.len()].copy_from_slice(n);
    b[0x20] = 0x01;
    b[0x21] = structure;
    b[0x22..0x24].copy_from_slice(&(len as u16).to_be_bytes());
    b
}

/// Keep-alive (`36` bytes, CDJ-3000 compatible). `first_at_boot` is byte
/// `25` (`02` first, `01` joined).
pub fn build_keepalive(
    name: &str,
    device: u8,
    mac: [u8; 6],
    ip: Ipv4Addr,
    peers: u8,
    first_at_boot: bool,
) -> Vec<u8> {
    let mut b = startup_header(0x06, 0x00, name, 0x02, 0x36);
    b[0x24] = device;
    b[0x25] = if first_at_boot { 0x02 } else { 0x01 };
    b[0x26..0x2c].copy_from_slice(&mac);
    b[0x2c..0x30].copy_from_slice(&ip.octets());
    b[0x30] = peers.max(1);
    b[0x34] = 0x01; // a player, not a mixer
    b[0x35] = 0x64;
    b
}

/// Initial announcement (`26` bytes, CDJ-3000 compatible).
pub fn build_hello(name: &str) -> Vec<u8> {
    let mut b = startup_header(0x0a, 0x00, name, 0x04, 0x26);
    b[0x24] = 0x01;
    b[0x25] = 0x64;
    b
}

/// First-stage claim (`2c` bytes); `n` counts 1..=3.
pub fn build_claim_stage1(name: &str, n: u8, mac: [u8; 6]) -> Vec<u8> {
    let mut b = startup_header(0x00, 0x00, name, 0x03, 0x2c);
    b[0x24] = n;
    b[0x25] = 0x01;
    b[0x26..0x2c].copy_from_slice(&mac);
    b
}

/// Second-stage claim (`32` bytes) for `device`; `auto_assign` = byte `31`.
pub fn build_claim_stage2(
    name: &str,
    ip: Ipv4Addr,
    mac: [u8; 6],
    device: u8,
    n: u8,
    auto_assign: bool,
) -> Vec<u8> {
    let mut b = startup_header(0x02, 0x00, name, 0x03, 0x32);
    b[0x24..0x28].copy_from_slice(&ip.octets());
    b[0x28..0x2e].copy_from_slice(&mac);
    b[0x2e] = device;
    b[0x2f] = n;
    b[0x30] = 0x01;
    b[0x31] = if auto_assign { 0x01 } else { 0x02 };
    b
}

/// Final-stage claim (`26` bytes per the byte diagram in `startup.adoc`).
pub fn build_claim_stage3(name: &str, device: u8, n: u8) -> Vec<u8> {
    let mut b = startup_header(0x04, 0x00, name, 0x03, 0x26);
    b[0x24] = device;
    b[0x25] = n;
    b
}

/// Channel-conflict defence (`29` bytes), unicast to a device claiming
/// `device`, which we hold.
pub fn build_number_in_use(name: &str, device: u8, ip: Ipv4Addr) -> Vec<u8> {
    let mut b = startup_header(0x08, 0x00, name, 0x02, 0x29);
    b[0x24] = device;
    b[0x25..0x29].copy_from_slice(&ip.octets());
    b
}

#[cfg(test)]
pub(crate) mod testdata {
    //! Synthetic datagrams built from the documented byte tables, so parser
    //! tests do not depend on a capture being present.
    use super::*;

    fn status_header(kind: u8, name: &str, subtype: u8, device: u8, len: usize) -> Vec<u8> {
        let mut b = vec![0u8; len];
        b[..10].copy_from_slice(&MAGIC);
        b[0x0a] = kind;
        let n = name.as_bytes();
        b[0x0b..0x0b + n.len().min(20)].copy_from_slice(&n[..n.len().min(20)]);
        b[0x1f] = 0x01;
        b[0x20] = subtype;
        b[0x21] = device;
        let lenr = (len - 0x24) as u16;
        b[0x22..0x24].copy_from_slice(&lenr.to_be_bytes());
        b
    }

    pub fn beat(device: u8, bpm_x100: u16, pitch: u32, beat_in_bar: u8) -> Vec<u8> {
        let mut b = status_header(0x28, "CDJ-2000nexus", 0x00, device, 0x60);
        let ms = 60_000u32 * 100 / bpm_x100.max(1) as u32;
        for (i, k) in [1u32, 2, 0, 4, 0, 8].iter().enumerate() {
            let v = if *k == 0 { ms * 4 } else { ms * k };
            b[0x24 + 4 * i..0x28 + 4 * i].copy_from_slice(&v.to_be_bytes());
        }
        for x in &mut b[0x3c..0x54] {
            *x = 0xff;
        }
        b[0x54..0x58].copy_from_slice(&pitch.to_be_bytes());
        b[0x5a..0x5c].copy_from_slice(&bpm_x100.to_be_bytes());
        b[0x5c] = beat_in_bar;
        b[0x5f] = device;
        b
    }

    #[allow(clippy::too_many_arguments)]
    pub fn cdj_status(
        device: u8,
        len: usize,
        flag_bits: u8,
        bpm_x100: u16,
        pitch: u32,
        beat_number: u32,
        beat_in_bar: u8,
        track: (u8, u8, u8, u32),
    ) -> Vec<u8> {
        let mut b = status_header(0x0a, "CDJ-2000nexus", 0x03, device, len);
        b[0x24] = device;
        b[0x26] = 0x01;
        b[0x27] = u8::from(flag_bits & flags::PLAYING != 0);
        b[0x28] = track.0;
        b[0x29] = track.1;
        b[0x2a] = track.2;
        b[0x2c..0x30].copy_from_slice(&track.3.to_be_bytes());
        b[0x7b] = if flag_bits & flags::PLAYING != 0 {
            0x03
        } else {
            0x05
        };
        b[0x7c..0x80].copy_from_slice(b"1.44");
        b[0x89] = 0x80 | flag_bits;
        b[0x8a] = 0xff;
        b[0x8b] = if flag_bits & flags::PLAYING != 0 {
            0x7a
        } else {
            0x7e
        };
        b[0x8c..0x90].copy_from_slice(&pitch.to_be_bytes());
        b[0x90] = 0x80;
        b[0x92..0x94].copy_from_slice(&bpm_x100.to_be_bytes());
        b[0x98..0x9c].copy_from_slice(&pitch.to_be_bytes());
        b[0x9e] = u8::from(flag_bits & flags::MASTER != 0);
        b[0x9f] = 0xff;
        b[0xa0..0xa4].copy_from_slice(&beat_number.to_be_bytes());
        b[0xa4..0xa6].copy_from_slice(&0x01ffu16.to_be_bytes());
        b[0xa6] = beat_in_bar;
        b
    }

    pub fn mixer_status(master: bool, bpm_x100: u16) -> Vec<u8> {
        let mut b = status_header(0x29, "DJM-900nexus", 0x00, MIXER_DEVICE, 0x38);
        b[0x24] = MIXER_DEVICE;
        b[0x27] = if master { 0xf0 } else { 0xd0 };
        b[0x28..0x2c].copy_from_slice(&NEUTRAL_PITCH.to_be_bytes());
        b[0x2c] = 0x80;
        b[0x2e..0x30].copy_from_slice(&bpm_x100.to_be_bytes());
        b[0x36] = 0xff;
        b[0x37] = 1;
        b
    }

    pub fn on_air(flags4: [bool; 4]) -> Vec<u8> {
        let mut b = status_header(0x03, "DJM-900nexus", 0x00, MIXER_DEVICE, 0x2d);
        for (i, f) in flags4.iter().enumerate() {
            b[0x24 + i] = u8::from(*f);
        }
        b
    }
}

#[cfg(test)]
mod tests {
    use super::testdata::*;
    use super::*;

    const MAC: [u8; 6] = [0x00, 0xe0, 0x36, 0x12, 0x34, 0x56];

    #[test]
    fn keepalive_round_trips() {
        let ip = Ipv4Addr::new(169, 254, 3, 7);
        let b = build_keepalive("rmap", 4, MAC, ip, 3, true);
        assert_eq!(b.len(), 0x36);
        assert_eq!(&b[..10], &MAGIC);
        assert_eq!(b[0x35], 0x64, "CDJ-3000 compatible keep-alive");
        match parse(PORT_ANNOUNCE, &b).unwrap() {
            Packet::KeepAlive(k) => {
                assert_eq!(k.name, "rmap");
                assert_eq!(k.device, 4);
                assert!(k.first_at_boot);
                assert_eq!(k.mac, MAC);
                assert_eq!(k.ip, ip);
                assert_eq!(k.peers, 3);
                assert!(!k.is_mixer);
            }
            other => panic!("{other:?}"),
        }
    }

    #[test]
    fn claim_packets_have_documented_shape() {
        let ip = Ipv4Addr::new(169, 254, 1, 2);
        let h = build_hello("rmap");
        assert_eq!(
            (h.len(), h[0x0a], h[0x21], h[0x24], h[0x25]),
            (0x26, 0x0a, 0x04, 0x01, 0x64)
        );
        let c1 = build_claim_stage1("rmap", 2, MAC);
        assert_eq!(
            (c1.len(), c1[0x0a], c1[0x21], c1[0x24]),
            (0x2c, 0x00, 0x03, 2)
        );
        let c2 = build_claim_stage2("rmap", ip, MAC, 4, 3, true);
        assert_eq!((c2.len(), c2[0x2e], c2[0x2f], c2[0x31]), (0x32, 4, 3, 0x01));
        match parse(PORT_ANNOUNCE, &c2).unwrap() {
            Packet::ClaimStage2 {
                device,
                n,
                auto_assign,
                ip: got,
                ..
            } => {
                assert_eq!((device, n, auto_assign, got), (4, 3, true, ip));
            }
            other => panic!("{other:?}"),
        }
        let c3 = build_claim_stage3("rmap", 4, 1);
        assert_eq!(
            parse(PORT_ANNOUNCE, &c3).unwrap(),
            Packet::ClaimStage3 {
                name: "rmap".into(),
                device: 4,
                n: 1
            }
        );
        let d = build_number_in_use("rmap", 4, ip);
        assert_eq!(
            parse(PORT_ANNOUNCE, &d).unwrap(),
            Packet::NumberInUse { device: 4, ip }
        );
        // Every built packet carries its own length in len~p~.
        for p in [&h, &c1, &c2, &c3, &d] {
            assert_eq!(u16::from_be_bytes([p[0x22], p[0x23]]) as usize, p.len());
        }
    }

    #[test]
    fn beat_decodes_and_scales_by_pitch() {
        // +6.25 % pitch: 0x100000 * 1.0625 = 0x110000.
        let b = beat(2, 12_800, 0x0011_0000, 3);
        match parse(PORT_BEAT, &b).unwrap() {
            Packet::Beat(beat) => {
                assert_eq!(beat.device, 2);
                assert_eq!(beat.beat_in_bar, 3);
                assert_eq!(beat.bpm_x100, 12_800);
                assert!((beat.effective_bpm() - 136.0).abs() < 1e-9);
                assert_eq!(beat.next_beat_ms, 468);
            }
            other => panic!("{other:?}"),
        }
    }

    #[test]
    fn cdj_status_decodes_flags_track_and_beat() {
        let b = cdj_status(
            3,
            0x11c,
            flags::PLAYING | flags::MASTER | flags::ON_AIR,
            12_400,
            NEUTRAL_PITCH,
            129,
            1,
            (3, 0x03, 0x01, 4711),
        );
        let Packet::CdjStatus(s) = parse(PORT_STATUS, &b).unwrap() else {
            panic!()
        };
        assert_eq!(s.device, 3);
        assert!(s.is_playing() && s.is_master() && s.is_on_air() && !s.is_synced());
        assert_eq!(s.track_slot, Slot::Usb);
        assert_eq!(s.track_type, TrackType::Rekordbox);
        assert_eq!(s.rekordbox_id, 4711);
        assert_eq!(s.beat_number(), Some(129));
        assert_eq!(s.beat_in_bar, 1);
        assert_eq!(s.firmware, "1.44");
        assert!((s.effective_bpm().unwrap() - 124.0).abs() < 1e-9);
    }

    #[test]
    fn xdj1000_status_is_sized_by_datagram() {
        // 0x11b bytes with a wrong len~r~ (the XDJ-1000 quirk).
        let mut b = cdj_status(
            2,
            0x11b,
            flags::PLAYING,
            12_000,
            NEUTRAL_PITCH,
            5,
            1,
            (2, 3, 1, 1),
        );
        b[0x22..0x24].copy_from_slice(&0x00d3u16.to_be_bytes());
        let Packet::CdjStatus(s) = parse(PORT_STATUS, &b).unwrap() else {
            panic!()
        };
        assert_eq!(s.packet_len, 0x11b);
        assert!(s.is_playing());
    }

    #[test]
    fn pre_nexus_status_falls_back_to_play_state() {
        let mut b = cdj_status(
            1,
            0xd0,
            0,
            12_000,
            NEUTRAL_PITCH,
            0xffff_ffff,
            0,
            (1, 3, 1, 1),
        );
        b[0x89] = 0x00;
        b[0x7b] = 0x03;
        let Packet::CdjStatus(s) = parse(PORT_STATUS, &b).unwrap() else {
            panic!()
        };
        assert!(!s.flags_valid());
        assert!(s.is_playing());
        assert!(!s.is_master());
        assert_eq!(s.beat_number(), None);
    }

    #[test]
    fn mixer_status_and_on_air_decode() {
        let Packet::MixerStatus(m) = parse(PORT_STATUS, &mixer_status(true, 12_600)).unwrap()
        else {
            panic!()
        };
        assert!(m.is_master());
        assert_eq!(m.device, MIXER_DEVICE);
        assert_eq!(m.bpm_x100, 12_600);
        let Packet::OnAir(o) = parse(PORT_BEAT, &on_air([true, false, true, false])).unwrap()
        else {
            panic!()
        };
        assert_eq!(o.on_air, vec![true, false, true, false]);
    }

    #[test]
    fn short_or_foreign_datagrams_are_errors_not_panics() {
        assert_eq!(parse(PORT_BEAT, b"hello"), Err(PacketError::BadMagic));
        let mut b = beat(2, 12_000, NEUTRAL_PITCH, 1);
        b.truncate(0x50);
        assert!(matches!(
            parse(PORT_BEAT, &b),
            Err(PacketError::TooShort { kind: 0x28, .. })
        ));
        assert!(matches!(
            parse(
                PORT_BEAT,
                &MAGIC
                    .iter()
                    .copied()
                    .chain([0x02, 0, 0])
                    .collect::<Vec<_>>()
            ),
            Ok(Packet::Other { kind: 0x02, .. })
        ));
    }

    proptest::proptest! {
        #![proptest_config(proptest::test_runner::Config::with_cases(4096))]
        /// 011-T1.4 — any bytes on any port decode or error; never panic.
        #[test]
        fn parse_never_panics(
            port in proptest::sample::select(vec![PORT_ANNOUNCE, PORT_BEAT, PORT_STATUS, 1234]),
            body in proptest::collection::vec(proptest::num::u8::ANY, 0..0x220),
            kind in proptest::num::u8::ANY,
            magic in proptest::bool::ANY,
        ) {
            let mut buf = body;
            if magic && buf.len() > 0x0a {
                buf[..10].copy_from_slice(&MAGIC);
                buf[0x0a] = kind;
            }
            let _ = parse(port, &buf);
        }
    }
}
