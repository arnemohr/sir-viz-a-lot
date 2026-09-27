//! 011-T4.4 — track metadata as rmap uses it, whichever route delivered it
//! (dbserver in Tier 2, the rekordbox export over NFS in Tier 3).

/// One track's metadata. Strings are empty when unknown.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct TrackInfo {
    pub rekordbox_id: u32,
    pub title: String,
    pub artist: String,
    pub album: String,
    pub genre: String,
    /// Musical key as rekordbox labels it (e.g. `8A`, `Am`).
    pub key: String,
    /// Track BPM (not pitch-adjusted), 0 when unknown.
    pub bpm: f32,
    pub duration_s: u32,
    pub comment: String,
    /// rekordbox track signature (lower-case hex SHA-1), Tier 3.
    pub signature: Option<String>,
    /// Hot / memory cues, in ms from the track start.
    pub cues_ms: Vec<u32>,
}
