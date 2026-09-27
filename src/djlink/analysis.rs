//! 011-T5.4 / T5.5 — rekordbox track analysis: beat grid and song
//! structure (phrases).
//!
//! Clean-room from the crate-digger analysis format description
//! (`src/main/kaitai/rekordbox_anlz.ksy`, `doc/.../anlz.adoc`; the spec is
//! offered under MPL-2.0). Input is one *tagged section* — the four-cc,
//! `len_header`, `len_tag` header and its body — exactly what the dbserver
//! `2c04` analysis-tag request returns and what an ANLZ file holds in
//! sequence. All reads are checked: malformed input is `None`.

/// One phrase of a track's song structure.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Phrase {
    /// 1-based phrase number.
    pub index: u16,
    /// Beat number (1-based, as in CDJ status) at which the phrase starts.
    pub beat: u16,
    /// Lower-case display kind: `intro`, `verse`, `bridge`, `chorus`,
    /// `outro`, `up`, `down`.
    pub kind: String,
}

/// A track's song structure (the `PSSI` tag, rekordbox 6+ exports).
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct SongStructure {
    /// 1 high, 2 mid, 3 low.
    pub mood: u16,
    /// Beat at which the last phrase ends.
    pub end_beat: u16,
    pub phrases: Vec<Phrase>,
}

impl SongStructure {
    /// The phrase playing at absolute beat number `beat`.
    pub fn phrase_at(&self, beat: u32) -> Option<&Phrase> {
        if beat == 0 || (self.end_beat != 0 && beat >= self.end_beat as u32) {
            return None;
        }
        self.phrases.iter().rev().find(|p| p.beat as u32 <= beat)
    }
}

fn be16(b: &[u8], at: usize) -> Option<u16> {
    Some(u16::from_be_bytes([*b.get(at)?, *b.get(at + 1)?]))
}

fn be32(b: &[u8], at: usize) -> Option<u32> {
    Some(u32::from_be_bytes([
        *b.get(at)?,
        *b.get(at + 1)?,
        *b.get(at + 2)?,
        *b.get(at + 3)?,
    ]))
}

/// The 19-byte base of the PSSI mask; each byte is offset by the entry
/// count (rekordbox 6 masks the tag).
const PSSI_MASK: [u8; 19] = [
    0xCB, 0xE1, 0xEE, 0xFA, 0xE5, 0xEE, 0xAD, 0xEE, 0xE9, 0xD2, 0xE9, 0xEB, 0xE1, 0xE9, 0xF3, 0xE8,
    0xE9, 0xF4, 0xE1,
];

fn phrase_kind(mood: u16, id: u16) -> &'static str {
    match (mood, id) {
        (1, 1) => "intro",
        (1, 2) => "up",
        (1, 3) => "down",
        (1, 5) => "chorus",
        (1, 6) => "outro",
        (_, 1) => "intro",
        (_, 2..=7) => "verse",
        (_, 8) => "bridge",
        (_, 9) => "chorus",
        (_, 10) => "outro",
        _ => "unknown",
    }
}

/// Parse a `PSSI` tagged section.
pub fn parse_pssi(section: &[u8]) -> Option<SongStructure> {
    if section.get(0..4)? != b"PSSI" {
        return None;
    }
    let len_tag = be32(section, 8)? as usize;
    let tag = section.get(12..len_tag.min(section.len()))?;
    let len_entry = be32(tag, 0)? as usize;
    let n = be16(tag, 4)? as usize;
    if len_entry < 24 || n > 4096 {
        return None;
    }
    let mut body = tag.get(6..)?.to_vec();
    // Unmasked files have a mood of 1–3; masked ones read far larger.
    if be16(&body, 0)? > 20 {
        let c = n as u8;
        for (i, x) in body.iter_mut().enumerate() {
            *x ^= PSSI_MASK[i % PSSI_MASK.len()].wrapping_add(c);
        }
    }
    let mood = be16(&body, 0)?;
    let end_beat = be16(&body, 8)?;
    let entries = body.get(14..)?;
    let mut phrases = Vec::with_capacity(n);
    for i in 0..n {
        let e = entries.get(i * len_entry..(i + 1) * len_entry)?;
        phrases.push(Phrase {
            index: be16(e, 0)?,
            beat: be16(e, 2)?,
            kind: phrase_kind(mood, be16(e, 4)?).to_string(),
        });
    }
    Some(SongStructure {
        mood,
        end_beat,
        phrases,
    })
}

/// 011-T5.3 — the tagged sections of an ANLZ file (`.DAT` / `.EXT`):
/// `(four-cc, whole section bytes)` in file order. The file starts with a
/// `PMAI` header whose `len_header` says where the sections begin.
pub fn anlz_sections(file: &[u8]) -> Vec<([u8; 4], &[u8])> {
    let mut out = Vec::new();
    if file.get(0..4) != Some(b"PMAI") {
        return out;
    }
    let Some(mut at) = be32(file, 4).map(|v| v as usize) else {
        return out;
    };
    while at + 12 <= file.len() && out.len() < 256 {
        let Some(len_tag) = be32(file, at + 8).map(|v| v as usize) else {
            break;
        };
        if len_tag < 12 {
            break;
        }
        let Some(sec) = file.get(at..at + len_tag) else {
            break;
        };
        let mut cc = [0u8; 4];
        cc.copy_from_slice(&sec[..4]);
        out.push((cc, sec));
        at += len_tag;
    }
    out
}

/// 011-T5.4 — a `PQTZ` beat-grid section: per beat `(beat in bar, tempo ×
/// 100, time ms)`, big-endian (unlike the little-endian dbserver blob).
pub fn parse_pqtz(section: &[u8]) -> Option<Vec<super::dbserver::GridBeat>> {
    if section.get(0..4)? != b"PQTZ" {
        return None;
    }
    let len_header = be32(section, 4)? as usize;
    let n = be32(section, 20)? as usize;
    let entries = section.get(len_header.max(24)..)?;
    let mut beats = Vec::with_capacity(n.min(100_000));
    for e in entries.chunks_exact(8).take(n) {
        beats.push(super::dbserver::GridBeat {
            beat_in_bar: be16(e, 0)? as u8,
            tempo_x100: be16(e, 2)?,
            time_ms: be32(e, 4)?,
        });
    }
    Some(beats)
}

/// 011-T5.6 — the raw entries of a `PWV5` colour detail waveform (input to
/// the track signature).
pub fn pwv5_entries(section: &[u8]) -> Option<&[u8]> {
    if section.get(0..4)? != b"PWV5" {
        return None;
    }
    let len_header = be32(section, 4)? as usize;
    let entry = be32(section, 12)? as usize;
    let n = be32(section, 16)? as usize;
    section.get(len_header..len_header + entry.checked_mul(n)?)
}

#[cfg(test)]
pub(crate) fn build_pssi(
    mood: u16,
    end_beat: u16,
    phrases: &[(u16, u16)],
    masked: bool,
) -> Vec<u8> {
    let n = phrases.len();
    let mut body = Vec::new();
    body.extend_from_slice(&mood.to_be_bytes());
    body.extend_from_slice(&[0u8; 6]);
    body.extend_from_slice(&end_beat.to_be_bytes());
    body.extend_from_slice(&[0u8; 2]);
    body.push(0); // bank
    body.push(0);
    for (i, (beat, kind)) in phrases.iter().enumerate() {
        let mut e = vec![0u8; 24];
        e[0..2].copy_from_slice(&(i as u16 + 1).to_be_bytes());
        e[2..4].copy_from_slice(&beat.to_be_bytes());
        e[4..6].copy_from_slice(&kind.to_be_bytes());
        body.extend_from_slice(&e);
    }
    if masked {
        for (i, x) in body.iter_mut().enumerate() {
            *x ^= PSSI_MASK[i % PSSI_MASK.len()].wrapping_add(n as u8);
        }
    }
    let mut tag = Vec::new();
    tag.extend_from_slice(&24u32.to_be_bytes());
    tag.extend_from_slice(&(n as u16).to_be_bytes());
    tag.extend_from_slice(&body);
    let mut s = b"PSSI".to_vec();
    s.extend_from_slice(&0x20u32.to_be_bytes());
    s.extend_from_slice(&((12 + tag.len()) as u32).to_be_bytes());
    s.extend_from_slice(&tag);
    s
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_masked_and_unmasked_phrases() {
        for masked in [false, true] {
            // High mood: intro, up, chorus, down, outro.
            let s = build_pssi(
                1,
                257,
                &[(1, 1), (33, 2), (65, 5), (129, 3), (193, 6)],
                masked,
            );
            let st = parse_pssi(&s).expect("parses");
            assert_eq!(st.mood, 1);
            assert_eq!(st.end_beat, 257);
            let kinds: Vec<_> = st.phrases.iter().map(|p| p.kind.as_str()).collect();
            assert_eq!(
                kinds,
                ["intro", "up", "chorus", "down", "outro"],
                "masked {masked}"
            );
            assert_eq!(st.phrase_at(1).unwrap().kind, "intro");
            assert_eq!(st.phrase_at(64).unwrap().kind, "up");
            assert_eq!(st.phrase_at(65).unwrap().kind, "chorus");
            assert!(st.phrase_at(300).is_none());
        }
    }

    #[test]
    fn mid_and_low_moods_map_verse_variants() {
        let s = build_pssi(3, 100, &[(1, 1), (17, 3), (49, 8), (65, 9)], false);
        let st = parse_pssi(&s).unwrap();
        let kinds: Vec<_> = st.phrases.iter().map(|p| p.kind.as_str()).collect();
        assert_eq!(kinds, ["intro", "verse", "bridge", "chorus"]);
    }

    #[test]
    fn garbage_is_none() {
        assert!(parse_pssi(b"").is_none());
        assert!(parse_pssi(b"PSSI\0\0\0\x20\0\0\0\x0c").is_none());
        let mut s = build_pssi(1, 10, &[(1, 1)], true);
        s.truncate(s.len() - 3);
        assert!(parse_pssi(&s).is_none());
    }

    #[test]
    fn anlz_file_sections_and_pqtz() {
        let mut pqtz = b"PQTZ".to_vec();
        pqtz.extend_from_slice(&24u32.to_be_bytes());
        pqtz.extend_from_slice(&(24u32 + 16).to_be_bytes());
        pqtz.extend_from_slice(&0u32.to_be_bytes());
        pqtz.extend_from_slice(&0x0008_0000u32.to_be_bytes());
        pqtz.extend_from_slice(&2u32.to_be_bytes());
        for (bb, t) in [(1u16, 90u32), (2, 559)] {
            pqtz.extend_from_slice(&bb.to_be_bytes());
            pqtz.extend_from_slice(&12_800u16.to_be_bytes());
            pqtz.extend_from_slice(&t.to_be_bytes());
        }
        let pssi = build_pssi(2, 32, &[(1, 1)], false);
        let mut file = b"PMAI".to_vec();
        file.extend_from_slice(&0x1cu32.to_be_bytes());
        file.extend_from_slice(&0u32.to_be_bytes());
        file.resize(0x1c, 0);
        file.extend_from_slice(&pqtz);
        file.extend_from_slice(&pssi);
        let secs = anlz_sections(&file);
        assert_eq!(
            secs.iter().map(|(c, _)| *c).collect::<Vec<_>>(),
            vec![*b"PQTZ", *b"PSSI"]
        );
        let grid = parse_pqtz(secs[0].1).unwrap();
        assert_eq!(grid.len(), 2);
        assert_eq!((grid[1].beat_in_bar, grid[1].time_ms), (2, 559));
        assert!(parse_pssi(secs[1].1).is_some());
        assert!(anlz_sections(b"nope").is_empty());
    }

    proptest::proptest! {
        #[test]
        fn anlz_never_panics(mut bytes in proptest::collection::vec(proptest::num::u8::ANY, 0..400)) {
            if bytes.len() >= 4 { bytes[..4].copy_from_slice(b"PMAI"); }
            for (_, s) in anlz_sections(&bytes) {
                let _ = (parse_pqtz(s), parse_pssi(s), pwv5_entries(s));
            }
        }

        #[test]
        fn never_panics(mut bytes in proptest::collection::vec(proptest::num::u8::ANY, 0..300)) {
            if bytes.len() >= 4 { bytes[..4].copy_from_slice(b"PSSI"); }
            let _ = parse_pssi(&bytes);
        }
    }
}
