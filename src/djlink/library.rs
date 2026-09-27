//! 011-T5.3 — a small, total reader for rekordbox `export.pdb` files.
//!
//! Clean-room from the crate-digger export format description
//! (`doc/modules/ROOT/pages/exports.adoc`, `src/main/kaitai/rekordbox_pdb.ksy`,
//! offered under MPL-2.0). Only the tables rmap needs — tracks, artists,
//! albums, genres, keys — and only the fields it uses.
//!
//! **Why not `rekordcrate`** (spec 011 Q10 said "pinned rev"): its row
//! iterator `expect`s on unexpected row variants, and `release-show` builds
//! with `panic = "abort"`, so a surprising export on a DJ's stick could take
//! the whole show down from the metadata thread. This reader is total —
//! every offset is bounds-checked, loops are bounded, and a malformed page
//! is skipped, never a panic (proptest below). Recorded in the spec's
//! sources log.
//!
//! Layout recap (all little-endian): the file header gives the page size and
//! a table directory; each table is a linked list of pages; a data page has
//! a 0x28-byte header, a heap of rows, and a row index growing backwards
//! from the page end in groups of 16 offsets + a presence bitmask.

use std::collections::HashMap;

use super::metadata::TrackInfo;

mod table {
    pub const TRACKS: u32 = 0x00;
    pub const GENRES: u32 = 0x01;
    pub const ARTISTS: u32 = 0x02;
    pub const ALBUMS: u32 = 0x03;
    pub const KEYS: u32 = 0x05;
}

/// One track row, the fields rmap uses.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct TrackRow {
    pub id: u32,
    pub title: String,
    pub artist_id: u32,
    pub album_id: u32,
    pub genre_id: u32,
    pub key_id: u32,
    pub tempo_x100: u32,
    pub duration_s: u16,
    pub comment: String,
    /// Path of the track's analysis file (`…/ANLZ0000.DAT`).
    pub analyze_path: String,
    pub file_path: String,
}

/// The parsed library of one media slot.
#[derive(Debug, Clone, Default)]
pub struct Library {
    pub tracks: HashMap<u32, TrackRow>,
    pub artists: HashMap<u32, String>,
    pub albums: HashMap<u32, String>,
    pub genres: HashMap<u32, String>,
    pub keys: HashMap<u32, String>,
}

impl Library {
    /// The metadata for rekordbox id `id`, names resolved.
    pub fn track_info(&self, id: u32) -> Option<TrackInfo> {
        let t = self.tracks.get(&id)?;
        let name = |m: &HashMap<u32, String>, k: u32| m.get(&k).cloned().unwrap_or_default();
        Some(TrackInfo {
            rekordbox_id: id,
            title: t.title.clone(),
            artist: name(&self.artists, t.artist_id),
            album: name(&self.albums, t.album_id),
            genre: name(&self.genres, t.genre_id),
            key: name(&self.keys, t.key_id),
            bpm: t.tempo_x100 as f32 / 100.0,
            duration_s: t.duration_s as u32,
            comment: t.comment.clone(),
            signature: None,
            cues_ms: Vec::new(),
        })
    }
}

fn le16(b: &[u8], at: usize) -> Option<u16> {
    Some(u16::from_le_bytes([*b.get(at)?, *b.get(at + 1)?]))
}

fn le32(b: &[u8], at: usize) -> Option<u32> {
    Some(u32::from_le_bytes([
        *b.get(at)?,
        *b.get(at + 1)?,
        *b.get(at + 2)?,
        *b.get(at + 3)?,
    ]))
}

/// A DeviceSQL string at `at` (`exports.adoc` §DeviceSQL Strings).
fn devicesql_string(b: &[u8], at: usize) -> Option<String> {
    let kind = *b.get(at)?;
    if kind & 1 == 1 {
        // Short ASCII: length (including the kind byte) in the upper bits.
        let len = (kind >> 1) as usize;
        let data = b.get(at + 1..at + len.max(1))?;
        return Some(String::from_utf8_lossy(data).into_owned());
    }
    let len = le16(b, at + 1)? as usize;
    if len < 4 {
        return Some(String::new());
    }
    let data = b.get(at + 4..at + len)?;
    match kind {
        0x40 => Some(String::from_utf8_lossy(data).into_owned()),
        0x90 => {
            let units: Vec<u16> = data
                .chunks_exact(2)
                .map(|c| u16::from_le_bytes([c[0], c[1]]))
                .collect();
            Some(String::from_utf16_lossy(&units))
        }
        _ => None,
    }
}

/// Every present row's absolute offset in one data page.
fn page_rows(b: &[u8], page_off: usize, page_size: usize) -> Vec<usize> {
    let mut rows = Vec::new();
    let Some(page) = b.get(page_off..page_off + page_size) else {
        return rows;
    };
    let flags = page.get(0x1b).copied().unwrap_or(0x40);
    if flags & 0x40 != 0 {
        return rows; // index page
    }
    let counts = page
        .get(0x18..0x1b)
        .map(|c| c[0] as u32 | (c[1] as u32) << 8 | (c[2] as u32) << 16)
        .unwrap_or(0);
    let n_offsets = (counts & 0x1fff) as usize;
    let heap = page_off + 0x28;
    let end = page_off + page_size;
    for g in 0..n_offsets.div_ceil(16) {
        let Some(base) = end.checked_sub(g * 0x24) else {
            break;
        };
        let Some(presence) = base.checked_sub(4).and_then(|a| le16(b, a)) else {
            break;
        };
        for i in 0..16 {
            let idx = g * 16 + i;
            if idx >= n_offsets {
                break;
            }
            if presence & (1 << i) == 0 {
                continue;
            }
            let Some(ofs) = base.checked_sub(6 + 2 * i).and_then(|a| le16(b, a)) else {
                break;
            };
            let row = heap + ofs as usize;
            if row < end {
                rows.push(row);
            }
        }
    }
    rows
}

/// Parse an `export.pdb`. Errors only when the file header itself is
/// unusable; bad pages and rows are skipped.
pub fn parse_pdb(b: &[u8]) -> Result<Library, String> {
    let page_size = le32(b, 4).ok_or("short header")? as usize;
    let num_tables = le32(b, 8).ok_or("short header")? as usize;
    if !(512..=65536).contains(&page_size) || num_tables > 64 {
        return Err(format!(
            "implausible header (page {page_size}, {num_tables} tables)"
        ));
    }
    let n_pages = b.len() / page_size;
    let mut lib = Library::default();
    for t in 0..num_tables {
        let at = 0x1c + t * 16;
        let (Some(kind), Some(first), Some(last)) =
            (le32(b, at), le32(b, at + 8), le32(b, at + 12))
        else {
            break;
        };
        if !matches!(
            kind,
            table::TRACKS | table::GENRES | table::ARTISTS | table::ALBUMS | table::KEYS
        ) {
            continue;
        }
        let mut page = first as usize;
        let mut seen = 0usize;
        loop {
            if page == 0 || page >= n_pages || seen > n_pages {
                break;
            }
            seen += 1;
            let off = page * page_size;
            if le32(b, off + 8) == Some(kind) {
                for row in page_rows(b, off, page_size) {
                    parse_row(b, kind, row, &mut lib);
                }
            }
            if page == last as usize {
                break;
            }
            page = le32(b, off + 0x0c).unwrap_or(0) as usize;
        }
    }
    Ok(lib)
}

fn parse_row(b: &[u8], kind: u32, r: usize, lib: &mut Library) {
    match kind {
        table::TRACKS => {
            let str_at = |i: usize| -> String {
                le16(b, r + 0x5e + 2 * i)
                    .and_then(|o| devicesql_string(b, r + o as usize))
                    .unwrap_or_default()
            };
            let Some(id) = le32(b, r + 0x48) else { return };
            lib.tracks.insert(
                id,
                TrackRow {
                    id,
                    title: str_at(17),
                    artist_id: le32(b, r + 0x44).unwrap_or(0),
                    album_id: le32(b, r + 0x40).unwrap_or(0),
                    genre_id: le32(b, r + 0x3c).unwrap_or(0),
                    key_id: le32(b, r + 0x20).unwrap_or(0),
                    tempo_x100: le32(b, r + 0x38).unwrap_or(0),
                    duration_s: le16(b, r + 0x54).unwrap_or(0),
                    comment: str_at(16),
                    analyze_path: str_at(14),
                    file_path: str_at(20),
                },
            );
        }
        table::ARTISTS => {
            let (Some(sub), Some(id)) = (le16(b, r), le32(b, r + 4)) else {
                return;
            };
            let name_at = if sub & 0x04 != 0 {
                le16(b, r + 0x0a).map(|o| o as usize)
            } else {
                b.get(r + 9).map(|o| *o as usize)
            };
            if let Some(name) = name_at.and_then(|o| devicesql_string(b, r + o)) {
                lib.artists.insert(id, name);
            }
        }
        table::ALBUMS => {
            let (Some(sub), Some(id)) = (le16(b, r), le32(b, r + 0x0c)) else {
                return;
            };
            let name_at = if sub & 0x04 != 0 {
                le16(b, r + 0x16).map(|o| o as usize)
            } else {
                b.get(r + 0x15).map(|o| *o as usize)
            };
            if let Some(name) = name_at.and_then(|o| devicesql_string(b, r + o)) {
                lib.albums.insert(id, name);
            }
        }
        table::GENRES => {
            if let (Some(id), Some(name)) = (le32(b, r), devicesql_string(b, r + 4)) {
                lib.genres.insert(id, name);
            }
        }
        table::KEYS => {
            if let (Some(id), Some(name)) = (le32(b, r), devicesql_string(b, r + 8)) {
                lib.keys.insert(id, name);
            }
        }
        _ => {}
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn devicesql_strings_decode() {
        // Short ASCII "abc": kind = ((3 + 1) << 1) | 1.
        let short = [0x09, b'a', b'b', b'c'];
        assert_eq!(devicesql_string(&short, 0).as_deref(), Some("abc"));
        let mut long = vec![0x40, 8, 0, 0];
        long.extend_from_slice(b"wxyz");
        assert_eq!(devicesql_string(&long, 0).as_deref(), Some("wxyz"));
        let mut wide = vec![0x90, 8, 0, 0];
        wide.extend_from_slice(&[0xe9, 0x00, b'!', 0x00]);
        assert_eq!(devicesql_string(&wide, 0).as_deref(), Some("\u{e9}!"));
        assert_eq!(devicesql_string(&[0x40, 0xff, 0xff, 0], 0), None);
    }

    #[test]
    fn implausible_headers_are_errors() {
        assert!(parse_pdb(&[]).is_err());
        let mut h = vec![0u8; 64];
        h[4..8].copy_from_slice(&7u32.to_le_bytes());
        assert!(parse_pdb(&h).is_err());
    }

    proptest::proptest! {
        #![proptest_config(proptest::test_runner::Config::with_cases(256))]
        /// Random bytes behind a plausible header never panic.
        #[test]
        fn never_panics(body in proptest::collection::vec(proptest::num::u8::ANY, 0..8192), tables in 0u32..8) {
            let mut b = vec![0u8; 0x1c];
            b[4..8].copy_from_slice(&1024u32.to_le_bytes());
            b[8..12].copy_from_slice(&tables.to_le_bytes());
            b.extend(body);
            let _ = parse_pdb(&b);
        }
    }
}
