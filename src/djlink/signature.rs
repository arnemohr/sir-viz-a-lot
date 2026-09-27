//! 011-T5.6 — the rekordbox **track signature**: a SHA-1 over what makes a
//! recording itself (title, artist, duration, colour waveform, beat grid),
//! so a cue can match the same track across re-exports and USB sticks
//! (spec 011 Q7), where the rekordbox id changes.
//!
//! Composition (behaviour reference only — beat-link's `SignatureFinder`,
//! spec 011 §3): title UTF-8, `00`, artist UTF-8 (or `[no artist]`), `00`,
//! duration in seconds as a big-endian `u32`, the raw `PWV5` entries, then
//! for every beat its beat-in-bar and its time in ms, each a big-endian
//! `u32` (tempo deliberately excluded). Lower-case hex.
//!
//! SHA-1 is implemented here (FIPS 180-4) rather than pulled in as a crate:
//! it is ~40 lines, has fixed test vectors, and the signature is an
//! identity key, not a security boundary.

use super::dbserver::GridBeat;

/// SHA-1 of `data`.
pub fn sha1(data: &[u8]) -> [u8; 20] {
    let mut h: [u32; 5] = [
        0x6745_2301,
        0xEFCD_AB89,
        0x98BA_DCFE,
        0x1032_5476,
        0xC3D2_E1F0,
    ];
    let mut msg = data.to_vec();
    let bit_len = (data.len() as u64).wrapping_mul(8);
    msg.push(0x80);
    while msg.len() % 64 != 56 {
        msg.push(0);
    }
    msg.extend_from_slice(&bit_len.to_be_bytes());
    for block in msg.chunks_exact(64) {
        let mut w = [0u32; 80];
        for (i, c) in block.chunks_exact(4).enumerate() {
            w[i] = u32::from_be_bytes([c[0], c[1], c[2], c[3]]);
        }
        for i in 16..80 {
            w[i] = (w[i - 3] ^ w[i - 8] ^ w[i - 14] ^ w[i - 16]).rotate_left(1);
        }
        let [mut a, mut b, mut c, mut d, mut e] = h;
        for (i, wi) in w.iter().enumerate() {
            let (f, k) = match i {
                0..=19 => ((b & c) | (!b & d), 0x5A82_7999),
                20..=39 => (b ^ c ^ d, 0x6ED9_EBA1),
                40..=59 => ((b & c) | (b & d) | (c & d), 0x8F1B_BCDC),
                _ => (b ^ c ^ d, 0xCA62_C1D6),
            };
            let t = a
                .rotate_left(5)
                .wrapping_add(f)
                .wrapping_add(e)
                .wrapping_add(k)
                .wrapping_add(*wi);
            e = d;
            d = c;
            c = b.rotate_left(30);
            b = a;
            a = t;
        }
        for (x, v) in h.iter_mut().zip([a, b, c, d, e]) {
            *x = x.wrapping_add(v);
        }
    }
    let mut out = [0u8; 20];
    for (i, v) in h.iter().enumerate() {
        out[4 * i..4 * i + 4].copy_from_slice(&v.to_be_bytes());
    }
    out
}

/// The track signature, or `None` without a waveform or a beat grid (the
/// signature would not identify the recording).
pub fn track_signature(
    title: &str,
    artist: &str,
    duration_s: u32,
    pwv5: &[u8],
    grid: &[GridBeat],
) -> Option<String> {
    if pwv5.is_empty() || grid.is_empty() {
        return None;
    }
    let mut d = Vec::with_capacity(title.len() + artist.len() + pwv5.len() + grid.len() * 8 + 16);
    d.extend_from_slice(title.as_bytes());
    d.push(0);
    d.extend_from_slice(if artist.is_empty() {
        b"[no artist]"
    } else {
        artist.as_bytes()
    });
    d.push(0);
    d.extend_from_slice(&duration_s.to_be_bytes());
    d.extend_from_slice(pwv5);
    for b in grid {
        d.extend_from_slice(&(b.beat_in_bar as u32).to_be_bytes());
        d.extend_from_slice(&b.time_ms.to_be_bytes());
    }
    Some(sha1(&d).iter().map(|b| format!("{b:02x}")).collect())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn hex(b: [u8; 20]) -> String {
        b.iter().map(|x| format!("{x:02x}")).collect()
    }

    #[test]
    fn sha1_matches_fips_vectors() {
        assert_eq!(hex(sha1(b"")), "da39a3ee5e6b4b0d3255bfef95601890afd80709");
        assert_eq!(
            hex(sha1(b"abc")),
            "a9993e364706816aba3e25717850c26c9cd0d89d"
        );
        assert_eq!(
            hex(sha1(
                b"abcdbcdecdefdefgefghfghighijhijkijkljklmklmnlmnomnopnopq"
            )),
            "84983e441c3bd26ebaae4aa1f95129e5e54670f1"
        );
        let million = vec![b'a'; 1_000_000];
        assert_eq!(
            hex(sha1(&million)),
            "34aa973cd4c4daa4f61eeb2bdbad27316534016f"
        );
    }

    #[test]
    fn signature_is_stable_and_sensitive() {
        let grid = [
            GridBeat {
                beat_in_bar: 1,
                tempo_x100: 12_800,
                time_ms: 100,
            },
            GridBeat {
                beat_in_bar: 2,
                tempo_x100: 12_800,
                time_ms: 569,
            },
        ];
        let a = track_signature("Strobe", "deadmau5", 637, &[1, 2, 3, 4], &grid).unwrap();
        assert_eq!(a.len(), 40);
        assert_eq!(
            a,
            track_signature("Strobe", "deadmau5", 637, &[1, 2, 3, 4], &grid).unwrap()
        );
        // Tempo is excluded; the grid times are not.
        let mut g2 = grid;
        g2[0].tempo_x100 = 12_000;
        assert_eq!(
            a,
            track_signature("Strobe", "deadmau5", 637, &[1, 2, 3, 4], &g2).unwrap()
        );
        g2[1].time_ms = 570;
        assert_ne!(
            a,
            track_signature("Strobe", "deadmau5", 637, &[1, 2, 3, 4], &g2).unwrap()
        );
        assert!(track_signature("Strobe", "deadmau5", 637, &[], &grid).is_none());
    }
}
