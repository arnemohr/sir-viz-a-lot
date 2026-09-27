//! 011-T4.1–T4.3 — the players' `dbserver` (remote database) protocol.
//!
//! Clean-room from dysentery `track_metadata.adoc` and
//! `examples/dbserver_shared.edn`. TCP: ask port 12523 for the database
//! port (`RemoteDBServer`, so far always 1051), send the greeting number
//! field, a context-setup message carrying the player number we pose as,
//! then requests. Every message is a list of typed fields; the header is
//! magic `872349ae`, a transaction id, a type, an argument count and a
//! 12-byte argument-tag blob.
//!
//! Two traps the document calls out, both handled by [`Message::decode`]:
//! a blob argument whose preceding length argument is `0` is **omitted
//! entirely**, and several messages may share one TCP read (or one may be
//! split across reads) — messages are framed by their own field lengths.
//!
//! The client blocks; it runs on the `rmap-djl-meta` worker thread with
//! socket timeouts, never on the frame thread.

use std::io::{self, Read, Write};
use std::net::{Ipv4Addr, SocketAddr, TcpStream};
use std::time::Duration;

use super::metadata::TrackInfo;
use super::packet::{Slot, TrackType};

pub const PORT_QUERY: u16 = 12523;
pub const MAGIC: u32 = 0x8723_49ae;
/// Transaction id of the context-setup and teardown messages.
pub const SETUP_TXID: u32 = 0xffff_fffe;

pub mod kind {
    pub const SETUP: u16 = 0x0000;
    pub const TEARDOWN: u16 = 0x0100;
    pub const METADATA: u16 = 0x2002;
    pub const BEAT_GRID: u16 = 0x2204;
    pub const ANLZ_TAG: u16 = 0x2c04;
    pub const RENDER: u16 = 0x3000;
    pub const AVAILABLE: u16 = 0x4000;
    pub const MENU_HEADER: u16 = 0x4001;
    pub const MENU_ITEM: u16 = 0x4101;
    pub const MENU_FOOTER: u16 = 0x4201;
    pub const BEAT_GRID_REPLY: u16 = 0x4602;
    pub const ANLZ_TAG_REPLY: u16 = 0x4f02;
}

/// Menu item types (`track_metadata.adoc` §Menu item arguments, arg 7).
pub mod item {
    pub const ALBUM: u32 = 0x02;
    pub const TITLE: u32 = 0x04;
    pub const GENRE: u32 = 0x06;
    pub const ARTIST: u32 = 0x07;
    pub const DURATION: u32 = 0x0b;
    pub const TEMPO: u32 = 0x0d;
    pub const KEY: u32 = 0x0f;
    pub const COMMENT: u32 = 0x23;
}

/// One typed field.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Field {
    Num(u32),
    Blob(Vec<u8>),
    Str(String),
}

impl Field {
    pub fn num(&self) -> Option<u32> {
        match self {
            Field::Num(n) => Some(*n),
            _ => None,
        }
    }
    pub fn str(&self) -> Option<&str> {
        match self {
            Field::Str(s) => Some(s),
            _ => None,
        }
    }
    pub fn blob(&self) -> Option<&[u8]> {
        match self {
            Field::Blob(b) => Some(b),
            _ => None,
        }
    }

    fn tag(&self) -> u8 {
        match self {
            Field::Num(_) => 0x06,
            Field::Blob(_) => 0x03,
            Field::Str(_) => 0x02,
        }
    }

    fn encode(&self, out: &mut Vec<u8>) {
        match self {
            Field::Num(n) => {
                out.push(0x11);
                out.extend_from_slice(&n.to_be_bytes());
            }
            Field::Blob(b) => {
                out.push(0x14);
                out.extend_from_slice(&(b.len() as u32).to_be_bytes());
                out.extend_from_slice(b);
            }
            Field::Str(s) => {
                let units: Vec<u16> = s.encode_utf16().chain(std::iter::once(0)).collect();
                out.push(0x26);
                out.extend_from_slice(&(units.len() as u32).to_be_bytes());
                for u in units {
                    out.extend_from_slice(&u.to_be_bytes());
                }
            }
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DbError {
    Io(String),
    /// The server answered with something else than expected.
    Protocol(String),
    /// The requested track / data is not there (`ffffffff` count, empty).
    NotFound,
    /// No usable asking player number (spec 011 §10).
    NoAskingNumber,
}

impl std::fmt::Display for DbError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            DbError::Io(e) => write!(f, "dbserver I/O: {e}"),
            DbError::Protocol(e) => write!(f, "dbserver protocol: {e}"),
            DbError::NotFound => write!(f, "not found"),
            DbError::NoAskingNumber => write!(f, "no free player number to ask with"),
        }
    }
}

impl From<io::Error> for DbError {
    fn from(e: io::Error) -> Self {
        DbError::Io(e.to_string())
    }
}

/// Outcome of decoding one field from a buffer.
enum Take<T> {
    Done(T, usize),
    NeedMore,
    Bad(String),
}

fn take_field(b: &[u8]) -> Take<Field> {
    let Some(&t) = b.first() else {
        return Take::NeedMore;
    };
    let fixed = |n: usize| -> Take<Field> {
        match b.get(1..1 + n) {
            None => Take::NeedMore,
            Some(v) => Take::Done(
                Field::Num(v.iter().fold(0u32, |a, &x| (a << 8) | x as u32)),
                1 + n,
            ),
        }
    };
    let len_prefixed = |unit: usize| -> Option<Result<(usize, usize), String>> {
        let l = b.get(1..5)?;
        let n = u32::from_be_bytes([l[0], l[1], l[2], l[3]]) as usize;
        let bytes = n.checked_mul(unit)?;
        if bytes > 16 * 1024 * 1024 {
            return Some(Err(format!("field of {bytes} bytes")));
        }
        Some(Ok((5, bytes)))
    };
    match t {
        0x0f => fixed(1),
        0x10 => fixed(2),
        0x11 => fixed(4),
        0x14 | 0x26 => {
            let unit = if t == 0x14 { 1 } else { 2 };
            match len_prefixed(unit) {
                None => Take::NeedMore,
                Some(Err(e)) => Take::Bad(e),
                Some(Ok((h, n))) => match b.get(h..h + n) {
                    None => Take::NeedMore,
                    Some(v) if t == 0x14 => Take::Done(Field::Blob(v.to_vec()), h + n),
                    Some(v) => {
                        let units: Vec<u16> = v
                            .chunks_exact(2)
                            .map(|c| u16::from_be_bytes([c[0], c[1]]))
                            .collect();
                        let end = units.iter().position(|&u| u == 0).unwrap_or(units.len());
                        Take::Done(Field::Str(String::from_utf16_lossy(&units[..end])), h + n)
                    }
                },
            }
        }
        other => Take::Bad(format!("unknown field type {other:#04x}")),
    }
}

/// One dbserver message.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Message {
    pub txid: u32,
    pub kind: u16,
    pub args: Vec<Field>,
}

impl Message {
    pub fn new(txid: u32, kind: u16, args: Vec<Field>) -> Self {
        Self { txid, kind, args }
    }

    pub fn arg_num(&self, i: usize) -> Option<u32> {
        self.args.get(i).and_then(Field::num)
    }

    pub fn encode(&self) -> Vec<u8> {
        let mut out = Vec::new();
        Field::Num(MAGIC).encode(&mut out);
        Field::Num(self.txid).encode(&mut out);
        out.push(0x10);
        out.extend_from_slice(&self.kind.to_be_bytes());
        out.push(0x0f);
        out.push(self.args.len().min(12) as u8);
        let mut tags = [0u8; 12];
        for (t, a) in tags.iter_mut().zip(&self.args) {
            *t = a.tag();
        }
        Field::Blob(tags.to_vec()).encode(&mut out);
        for a in self.args.iter().take(12) {
            a.encode(&mut out);
        }
        out
    }

    /// Decode one message from the front of `buf`: `Ok(Some((msg, used)))`,
    /// `Ok(None)` when `buf` holds only part of a message, `Err` on garbage.
    pub fn decode(buf: &[u8]) -> Result<Option<(Message, usize)>, DbError> {
        let mut at = 0usize;
        let mut next = |at: &mut usize| -> Result<Option<Field>, DbError> {
            match take_field(&buf[*at..]) {
                Take::Done(f, n) => {
                    *at += n;
                    Ok(Some(f))
                }
                Take::NeedMore => Ok(None),
                Take::Bad(e) => Err(DbError::Protocol(e)),
            }
        };
        macro_rules! field {
            () => {
                match next(&mut at)? {
                    Some(f) => f,
                    None => return Ok(None),
                }
            };
        }
        if field!().num() != Some(MAGIC) {
            return Err(DbError::Protocol("bad message magic".into()));
        }
        let txid = field!()
            .num()
            .ok_or_else(|| DbError::Protocol("txid".into()))?;
        let kind = field!()
            .num()
            .ok_or_else(|| DbError::Protocol("type".into()))? as u16;
        let n = field!()
            .num()
            .ok_or_else(|| DbError::Protocol("argc".into()))? as usize;
        let tags = match field!() {
            Field::Blob(b) => b,
            _ => return Err(DbError::Protocol("tag blob".into())),
        };
        let mut args = Vec::with_capacity(n.min(12));
        for i in 0..n.min(12) {
            let tag = tags.get(i).copied().unwrap_or(0);
            // A blob whose preceding length argument is 0 is not sent.
            if tag == 0x03 && matches!(args.last(), Some(Field::Num(0))) {
                args.push(Field::Blob(Vec::new()));
                continue;
            }
            args.push(field!());
        }
        Ok(Some((Message { txid, kind, args }, at)))
    }
}

/// The DMST argument: asking device, menu location, slot, track type.
pub fn dmst(asking: u8, menu: u8, slot: Slot, kind: TrackType) -> Field {
    Field::Num(u32::from_be_bytes([asking, menu, slot.byte(), kind.byte()]))
}

/// A four-character code as the dbserver wants it: the ASCII in reverse
/// byte order (`PSSI` → `49 53 53 50`, `EXT` → `00 54 58 45`).
pub fn fourcc(s: &str) -> u32 {
    let b = s.as_bytes();
    let mut v = [0u8; 4];
    for (i, c) in b.iter().take(4).enumerate() {
        v[i] = *c;
    }
    u32::from_le_bytes(v)
}

/// Build a `TrackInfo` from the items of a metadata menu render.
pub fn track_info_from_items(rekordbox_id: u32, items: &[Message]) -> TrackInfo {
    let mut t = TrackInfo {
        rekordbox_id,
        ..Default::default()
    };
    for m in items.iter().filter(|m| m.kind == kind::MENU_ITEM) {
        let label = m.args.get(3).and_then(Field::str).unwrap_or("").to_string();
        match m.arg_num(6) {
            Some(item::TITLE) => t.title = label,
            Some(item::ARTIST) => t.artist = label,
            Some(item::ALBUM) => t.album = label,
            Some(item::GENRE) => t.genre = label,
            Some(item::KEY) => t.key = label,
            Some(item::COMMENT) => t.comment = label,
            Some(item::DURATION) => t.duration_s = m.arg_num(1).unwrap_or(0),
            Some(item::TEMPO) => t.bpm = m.arg_num(1).unwrap_or(0) as f32 / 100.0,
            _ => {}
        }
    }
    t
}

/// One beat of a beat grid.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct GridBeat {
    /// 1–4.
    pub beat_in_bar: u8,
    /// BPM × 100 at this beat.
    pub tempo_x100: u16,
    /// ms from the track start at 0 % pitch.
    pub time_ms: u32,
}

/// Parse a dbserver beat-grid blob (`4602` argument 4): 16-byte
/// little-endian entries from byte `14`.
pub fn parse_beat_grid(blob: &[u8]) -> Vec<GridBeat> {
    blob.get(0x14..)
        .unwrap_or(&[])
        .chunks_exact(16)
        .map(|e| GridBeat {
            beat_in_bar: u16::from_le_bytes([e[0], e[1]]) as u8,
            tempo_x100: u16::from_le_bytes([e[2], e[3]]),
            time_ms: u32::from_le_bytes([e[4], e[5], e[6], e[7]]),
        })
        .collect()
}

/// Ask `ip:12523` for the database port.
pub fn query_port(ip: Ipv4Addr, timeout: Duration) -> Result<u16, DbError> {
    let mut s = TcpStream::connect_timeout(&SocketAddr::from((ip, PORT_QUERY)), timeout)?;
    s.set_read_timeout(Some(timeout))?;
    s.set_write_timeout(Some(timeout))?;
    let mut q = vec![0, 0, 0, 0x0f];
    q.extend_from_slice(b"RemoteDBServer");
    q.push(0);
    s.write_all(&q)?;
    let mut p = [0u8; 2];
    s.read_exact(&mut p)?;
    let port = u16::from_be_bytes(p);
    if port == 0 || port == 0xffff {
        return Err(DbError::Protocol(format!(
            "database not ready (port {port})"
        )));
    }
    Ok(port)
}

/// A connected, set-up dbserver session.
pub struct Client {
    stream: TcpStream,
    buf: Vec<u8>,
    txid: u32,
    pub asking: u8,
}

impl Client {
    /// Connect, greet, and set up the query context as player `asking`.
    pub fn connect(
        ip: Ipv4Addr,
        port: u16,
        asking: u8,
        timeout: Duration,
    ) -> Result<Self, DbError> {
        let stream = TcpStream::connect_timeout(&SocketAddr::from((ip, port)), timeout)?;
        stream.set_read_timeout(Some(timeout))?;
        stream.set_write_timeout(Some(timeout))?;
        let mut c = Client {
            stream,
            buf: Vec::new(),
            txid: 0,
            asking,
        };
        // Greeting: the number 1 as a 4-byte number field, echoed back.
        let mut g = Vec::new();
        Field::Num(1).encode(&mut g);
        c.stream.write_all(&g)?;
        let mut echo = [0u8; 5];
        c.stream.read_exact(&mut echo)?;
        if echo[..] != g[..] {
            return Err(DbError::Protocol("bad greeting echo".into()));
        }
        let setup = Message::new(SETUP_TXID, kind::SETUP, vec![Field::Num(asking as u32)]);
        c.stream.write_all(&setup.encode())?;
        let r = c.read_message()?;
        if r.kind != kind::AVAILABLE {
            return Err(DbError::Protocol(format!(
                "setup refused ({:#06x})",
                r.kind
            )));
        }
        Ok(c)
    }

    fn read_message(&mut self) -> Result<Message, DbError> {
        loop {
            if let Some((m, used)) = Message::decode(&self.buf)? {
                self.buf.drain(..used);
                return Ok(m);
            }
            let mut chunk = [0u8; 4096];
            let n = self.stream.read(&mut chunk)?;
            if n == 0 {
                return Err(DbError::Io("connection closed".into()));
            }
            self.buf.extend_from_slice(&chunk[..n]);
        }
    }

    fn request(&mut self, kind: u16, args: Vec<Field>) -> Result<Message, DbError> {
        self.txid = self.txid.wrapping_add(1);
        let m = Message::new(self.txid, kind, args);
        self.stream.write_all(&m.encode())?;
        self.read_message()
    }

    /// rekordbox track metadata (`2002`, then a render of every item).
    pub fn track_metadata(&mut self, slot: Slot, rekordbox_id: u32) -> Result<TrackInfo, DbError> {
        let d = |m| dmst(self.asking, m, slot, TrackType::Rekordbox);
        let avail = self.request(kind::METADATA, vec![d(1), Field::Num(rekordbox_id)])?;
        let count = avail.arg_num(1).unwrap_or(0);
        if avail.kind != kind::AVAILABLE || count == 0xffff_ffff || count == 0 {
            return Err(DbError::NotFound);
        }
        let d = dmst(self.asking, 1, slot, TrackType::Rekordbox);
        let mut items = Vec::new();
        let mut first = self.request(
            kind::RENDER,
            vec![
                d,
                Field::Num(0),
                Field::Num(count),
                Field::Num(0),
                Field::Num(count),
                Field::Num(0),
            ],
        )?;
        loop {
            match first.kind {
                kind::MENU_FOOTER => break,
                kind::MENU_HEADER => {}
                kind::MENU_ITEM => items.push(first),
                other => return Err(DbError::Protocol(format!("render reply {other:#06x}"))),
            }
            first = self.read_message()?;
        }
        Ok(track_info_from_items(rekordbox_id, &items))
    }

    /// The beat grid (`2204` → `4602`).
    pub fn beat_grid(&mut self, slot: Slot, rekordbox_id: u32) -> Result<Vec<GridBeat>, DbError> {
        let d = dmst(self.asking, 8, slot, TrackType::Rekordbox);
        let r = self.request(kind::BEAT_GRID, vec![d, Field::Num(rekordbox_id)])?;
        if r.kind != kind::BEAT_GRID_REPLY {
            return Err(DbError::NotFound);
        }
        let blob = r.args.get(3).and_then(Field::blob).unwrap_or(&[]);
        let grid = parse_beat_grid(blob);
        if grid.is_empty() {
            Err(DbError::NotFound)
        } else {
            Ok(grid)
        }
    }

    /// One analysis tag (`2c04` → `4f02`), e.g. `("PSSI", "EXT")`. The
    /// blob is a complete tagged section (four-cc header + body).
    pub fn anlz_tag(
        &mut self,
        slot: Slot,
        rekordbox_id: u32,
        tag: &str,
        ext: &str,
    ) -> Result<Vec<u8>, DbError> {
        let d = dmst(self.asking, 1, slot, TrackType::Rekordbox);
        let r = self.request(
            kind::ANLZ_TAG,
            vec![
                d,
                Field::Num(rekordbox_id),
                Field::Num(fourcc(tag)),
                Field::Num(fourcc(ext)),
            ],
        )?;
        if r.kind != kind::ANLZ_TAG_REPLY {
            return Err(DbError::NotFound);
        }
        match r.args.get(3).and_then(Field::blob) {
            Some(b) if !b.is_empty() => Ok(b.to_vec()),
            _ => Err(DbError::NotFound),
        }
    }
}

impl Drop for Client {
    fn drop(&mut self) {
        let bye = Message::new(SETUP_TXID, kind::TEARDOWN, Vec::new());
        let _ = self.stream.write_all(&bye.encode());
    }
}

/// 011-T4.3 — which player number to present to `target` (spec 011 §10):
///
/// 1. our own number when it is 1–4 (and not the target);
/// 2. a metadata-flexible target (CDJ-3000 / XDJ-AZ) accepts any, so our own
///    number (5+) works — pose as the target's own number, as those players
///    expect a peer they know;
/// 3. a rekordbox laptop (number > 15) accepts our own number;
/// 4. otherwise **borrow** a real player 1–4 that is present, is not the
///    target, and is not currently playing a track loaded *from* the target.
pub fn asking_number(
    own: Option<u8>,
    target: u8,
    target_limited: bool,
    players: &[(u8, Option<u8>)],
) -> Option<u8> {
    if let Some(n) = own {
        if (1..=4).contains(&n) && n != target {
            return Some(n);
        }
        if target > 15 {
            return Some(n);
        }
        if n > 4 && !target_limited {
            return Some(target);
        }
    }
    players
        .iter()
        .filter(|(n, src)| (1..=4).contains(n) && *n != target && *src != Some(target))
        .map(|(n, _)| *n)
        .min()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn message_round_trips_and_blob_after_zero_is_omitted() {
        let m = Message::new(
            7,
            kind::METADATA,
            vec![
                dmst(3, 1, Slot::Usb, TrackType::Rekordbox),
                Field::Num(4711),
            ],
        );
        let b = m.encode();
        let (back, used) = Message::decode(&b).unwrap().unwrap();
        assert_eq!(back, m);
        assert_eq!(used, b.len());
        // DMST packs D M S T into one 4-byte number.
        assert_eq!(back.arg_num(0), Some(0x0301_0301));

        // A reply "length 0" + omitted blob: the tag blob announces four
        // arguments, but the empty blob is not on the wire.
        let mut r = Message::new(
            2,
            kind::BEAT_GRID_REPLY,
            vec![
                Field::Num(0x2204),
                Field::Num(0),
                Field::Num(0),
                Field::Blob(Vec::new()),
            ],
        )
        .encode();
        assert_eq!(&r[r.len() - 5..], &[0x14, 0, 0, 0, 0]);
        r.truncate(r.len() - 5);
        let (d, used) = Message::decode(&r).unwrap().unwrap();
        assert_eq!(used, r.len());
        assert_eq!(d.args.len(), 4);
        assert_eq!(d.args[3], Field::Blob(Vec::new()));
    }

    #[test]
    fn decode_waits_for_more_and_splits_concatenated_messages() {
        let a = Message::new(1, kind::MENU_HEADER, vec![Field::Num(1), Field::Num(0)]).encode();
        let b = Message::new(1, kind::MENU_ITEM, vec![Field::Str("Strobe".into())]).encode();
        let both: Vec<u8> = a.iter().chain(&b).copied().collect();
        assert!(Message::decode(&both[..a.len() - 1]).unwrap().is_none());
        let (m1, u1) = Message::decode(&both).unwrap().unwrap();
        let (m2, _) = Message::decode(&both[u1..]).unwrap().unwrap();
        assert_eq!(m1.kind, kind::MENU_HEADER);
        assert_eq!(m2.args[0].str(), Some("Strobe"));
        assert!(Message::decode(&[0x42, 0, 0]).is_err());
    }

    #[test]
    fn fourcc_matches_the_documented_bytes() {
        assert_eq!(fourcc("PSSI").to_be_bytes(), [0x49, 0x53, 0x53, 0x50]);
        assert_eq!(fourcc("EXT").to_be_bytes(), [0x00, 0x54, 0x58, 0x45]);
        assert_eq!(fourcc("PWV4").to_be_bytes(), [0x34, 0x56, 0x57, 0x50]);
    }

    #[test]
    fn metadata_items_fill_track_info() {
        let item = |t: u32, n: u32, label: &str| {
            Message::new(
                3,
                kind::MENU_ITEM,
                vec![
                    Field::Num(0),
                    Field::Num(n),
                    Field::Num(0),
                    Field::Str(label.into()),
                    Field::Num(0),
                    Field::Str(String::new()),
                    Field::Num(t),
                ],
            )
        };
        let t = track_info_from_items(
            42,
            &[
                item(item::TITLE, 42, "Strobe"),
                item(item::ARTIST, 9, "deadmau5"),
                item(item::TEMPO, 12_800, ""),
                item(item::DURATION, 637, ""),
                item(item::KEY, 0, "8A"),
            ],
        );
        assert_eq!(
            (t.title.as_str(), t.artist.as_str(), t.key.as_str()),
            ("Strobe", "deadmau5", "8A")
        );
        assert_eq!((t.bpm, t.duration_s), (128.0, 637));
    }

    #[test]
    fn beat_grid_blob_is_little_endian_from_0x14() {
        let mut blob = vec![0u8; 0x14];
        for (bb, t) in [(1u16, 100u32), (2, 569)] {
            blob.extend_from_slice(&bb.to_le_bytes());
            blob.extend_from_slice(&12_800u16.to_le_bytes());
            blob.extend_from_slice(&t.to_le_bytes());
            blob.extend_from_slice(&[0u8; 8]);
        }
        let g = parse_beat_grid(&blob);
        assert_eq!(g.len(), 2);
        assert_eq!(
            g[1],
            GridBeat {
                beat_in_bar: 2,
                tempo_x100: 12_800,
                time_ms: 569
            }
        );
    }

    #[test]
    fn asking_number_rules() {
        // Our own 4 (the usual 2-player booth).
        assert_eq!(
            asking_number(Some(4), 1, true, &[(1, None), (2, None)]),
            Some(4)
        );
        // Auto 7: borrow an idle real player, never the target.
        assert_eq!(
            asking_number(Some(7), 1, true, &[(1, None), (2, None)]),
            Some(2)
        );
        // …but not one playing a track loaded from the target.
        assert_eq!(
            asking_number(Some(7), 1, true, &[(1, None), (2, Some(1))]),
            None
        );
        // CDJ-3000 target accepts us as-is (pose as the target's number).
        assert_eq!(asking_number(Some(7), 5, false, &[]), Some(5));
        // rekordbox laptop.
        assert_eq!(asking_number(Some(9), 17, true, &[]), Some(9));
        // Four real players, all busy with the target → nothing.
        assert_eq!(
            asking_number(
                Some(7),
                1,
                true,
                &[(2, Some(1)), (3, Some(1)), (4, Some(1))]
            ),
            None
        );
    }

    /// 011-T4.4 — the client end to end against a fake player on
    /// loopback: greeting, setup, metadata render, beat grid, PSSI tag.
    #[test]
    fn client_talks_to_a_fake_player() {
        use std::net::TcpListener;
        let l = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = l.local_addr().unwrap().port();
        let server = std::thread::spawn(move || {
            let (mut s, _) = l.accept().unwrap();
            let mut buf = Vec::new();
            let mut read_msg = |s: &mut TcpStream, buf: &mut Vec<u8>| -> Message {
                loop {
                    if let Some((m, n)) = Message::decode(buf).unwrap() {
                        buf.drain(..n);
                        return m;
                    }
                    let mut c = [0u8; 1024];
                    let n = s.read(&mut c).unwrap();
                    buf.extend_from_slice(&c[..n]);
                }
            };
            let mut g = [0u8; 5];
            s.read_exact(&mut g).unwrap();
            s.write_all(&g).unwrap();
            let setup = read_msg(&mut s, &mut buf);
            assert_eq!(
                (setup.kind, setup.txid, setup.arg_num(0)),
                (kind::SETUP, SETUP_TXID, Some(4))
            );
            s.write_all(
                &Message::new(
                    SETUP_TXID,
                    kind::AVAILABLE,
                    vec![Field::Num(0), Field::Num(2)],
                )
                .encode(),
            )
            .unwrap();
            let md = read_msg(&mut s, &mut buf);
            assert_eq!(
                (md.kind, md.arg_num(0), md.arg_num(1)),
                (kind::METADATA, Some(0x0401_0301), Some(77))
            );
            s.write_all(
                &Message::new(
                    md.txid,
                    kind::AVAILABLE,
                    vec![Field::Num(0x2002), Field::Num(2)],
                )
                .encode(),
            )
            .unwrap();
            let r = read_msg(&mut s, &mut buf);
            assert_eq!(r.kind, kind::RENDER);
            let item = |t: u32, label: &str| {
                Message::new(
                    r.txid,
                    kind::MENU_ITEM,
                    vec![
                        Field::Num(0),
                        Field::Num(77),
                        Field::Num(0),
                        Field::Str(label.into()),
                        Field::Num(0),
                        Field::Str(String::new()),
                        Field::Num(t),
                        Field::Num(0),
                        Field::Num(0),
                        Field::Num(0),
                        Field::Num(0),
                        Field::Num(0),
                    ],
                )
                .encode()
            };
            // Header + both items + footer in ONE write: the client must
            // split them by message framing.
            let mut all = Message::new(
                r.txid,
                kind::MENU_HEADER,
                vec![Field::Num(1), Field::Num(0)],
            )
            .encode();
            all.extend(item(item::TITLE, "Strobe"));
            all.extend(item(item::ARTIST, "deadmau5"));
            all.extend(Message::new(r.txid, kind::MENU_FOOTER, vec![]).encode());
            s.write_all(&all).unwrap();
            let bg = read_msg(&mut s, &mut buf);
            assert_eq!(bg.kind, kind::BEAT_GRID);
            let mut grid = vec![0u8; 0x14];
            grid.extend_from_slice(&[1, 0, 0, 50, 100, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0]);
            s.write_all(
                &Message::new(
                    bg.txid,
                    kind::BEAT_GRID_REPLY,
                    vec![
                        Field::Num(0x2204),
                        Field::Num(0),
                        Field::Num(grid.len() as u32),
                        Field::Blob(grid),
                    ],
                )
                .encode(),
            )
            .unwrap();
            let tag = read_msg(&mut s, &mut buf);
            assert_eq!(
                (tag.kind, tag.arg_num(2), tag.arg_num(3)),
                (kind::ANLZ_TAG, Some(fourcc("PSSI")), Some(fourcc("EXT")))
            );
            let pssi = crate::djlink::analysis::build_pssi(1, 64, &[(1, 1), (33, 5)], true);
            s.write_all(
                &Message::new(
                    tag.txid,
                    kind::ANLZ_TAG_REPLY,
                    vec![
                        Field::Num(0x2c04),
                        Field::Num(0),
                        Field::Num(pssi.len() as u32),
                        Field::Blob(pssi),
                        Field::Num(0),
                    ],
                )
                .encode(),
            )
            .unwrap();
            let bye = read_msg(&mut s, &mut buf);
            assert_eq!(bye.kind, kind::TEARDOWN);
        });
        {
            let mut c =
                Client::connect(Ipv4Addr::LOCALHOST, port, 4, Duration::from_secs(2)).unwrap();
            let t = c.track_metadata(Slot::Usb, 77).unwrap();
            assert_eq!(
                (t.title.as_str(), t.artist.as_str()),
                ("Strobe", "deadmau5")
            );
            let g = c.beat_grid(Slot::Usb, 77).unwrap();
            assert_eq!((g[0].beat_in_bar, g[0].time_ms), (1, 100));
            let blob = c.anlz_tag(Slot::Usb, 77, "PSSI", "EXT").unwrap();
            let st = crate::djlink::analysis::parse_pssi(&blob).unwrap();
            assert_eq!(st.phrase_at(40).unwrap().kind, "chorus");
        }
        server.join().unwrap();
    }

    proptest::proptest! {
        #![proptest_config(proptest::test_runner::Config::with_cases(2048))]
        /// Garbage never panics the decoder.
        #[test]
        fn decode_never_panics(bytes in proptest::collection::vec(proptest::num::u8::ANY, 0..512)) {
            let _ = Message::decode(&bytes);
        }
    }
}
