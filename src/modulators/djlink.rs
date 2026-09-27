//! 011-T3.1 — DJ Link values for `Modulator::DjLink`.
//!
//! The variant and this module exist in **every** build (projects must stay
//! readable without the `djlink` feature, `src/modulators/mod.rs`); only the
//! publisher is feature-gated. The frame loop publishes one snapshot per
//! frame, before any consumer runs, and every read returns `0.0` when
//! nothing has been published — the same contract as the OSC / MIDI
//! providers.

use std::sync::RwLock;

use serde::{Deserialize, Serialize};

/// Which deck a DJ Link value is read from.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum DeckSel {
    /// The tempo master.
    Master,
    /// Player number 1–6.
    Player(u8),
    /// Any deck (for flags: true if any deck has it).
    Any,
}

/// A value a parameter can be bound to.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum DeckValue {
    /// Effective tempo of the master deck, in BPM.
    MasterBpm,
    /// Pitch of the master deck as a percentage (+6.0 = +6 %).
    MasterPitch,
    /// Beat within the bar of the master deck, 1–4 (0 unknown).
    BeatInBar,
    /// 1.0 while the deck plays, else 0.0.
    Playing(DeckSel),
    /// 1.0 while the deck is on air, else 0.0.
    OnAir(DeckSel),
}

impl DeckValue {
    pub fn label(&self) -> String {
        let sel = |s: &DeckSel| match s {
            DeckSel::Master => "master".to_string(),
            DeckSel::Player(n) => format!("CDJ {n}"),
            DeckSel::Any => "any deck".to_string(),
        };
        match self {
            DeckValue::MasterBpm => "master BPM".into(),
            DeckValue::MasterPitch => "master pitch %".into(),
            DeckValue::BeatInBar => "beat in bar".into(),
            DeckValue::Playing(s) => format!("playing ({})", sel(s)),
            DeckValue::OnAir(s) => format!("on air ({})", sel(s)),
        }
    }
}

/// Per-deck values in a snapshot.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct DeckVals {
    pub number: u8,
    pub playing: bool,
    pub on_air: bool,
}

/// One frame's DJ Link values.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct DjLinkValues {
    pub master: Option<u8>,
    pub master_bpm: f32,
    pub master_pitch_pct: f32,
    pub beat_in_bar: u8,
    pub decks: Vec<DeckVals>,
}

static VALUES: RwLock<Option<DjLinkValues>> = RwLock::new(None);

/// Publish this frame's snapshot (`None` when DJ Link is off).
pub fn publish(v: Option<DjLinkValues>) {
    if let Ok(mut g) = VALUES.write() {
        *g = v;
    }
}

/// Resolve `v` against the published snapshot; `0.0` when none.
pub fn current_value(v: DeckValue) -> f32 {
    let Ok(g) = VALUES.read() else { return 0.0 };
    let Some(s) = g.as_ref() else { return 0.0 };
    let deck = |sel: DeckSel| -> Vec<&DeckVals> {
        match sel {
            DeckSel::Master => s
                .decks
                .iter()
                .filter(|d| Some(d.number) == s.master)
                .collect(),
            DeckSel::Player(n) => s.decks.iter().filter(|d| d.number == n).collect(),
            DeckSel::Any => s.decks.iter().collect(),
        }
    };
    let flag = |b: bool| if b { 1.0 } else { 0.0 };
    match v {
        DeckValue::MasterBpm => s.master_bpm,
        DeckValue::MasterPitch => s.master_pitch_pct,
        DeckValue::BeatInBar => s.beat_in_bar as f32,
        DeckValue::Playing(sel) => flag(deck(sel).iter().any(|d| d.playing)),
        DeckValue::OnAir(sel) => flag(deck(sel).iter().any(|d| d.on_air)),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn unpublished_reads_zero_and_published_resolves() {
        // One test owns the global to avoid cross-test races.
        publish(None);
        assert_eq!(current_value(DeckValue::MasterBpm), 0.0);
        publish(Some(DjLinkValues {
            master: Some(2),
            master_bpm: 126.0,
            master_pitch_pct: 1.5,
            beat_in_bar: 3,
            decks: vec![
                DeckVals {
                    number: 1,
                    playing: false,
                    on_air: true,
                },
                DeckVals {
                    number: 2,
                    playing: true,
                    on_air: false,
                },
            ],
        }));
        assert_eq!(current_value(DeckValue::MasterBpm), 126.0);
        assert_eq!(current_value(DeckValue::BeatInBar), 3.0);
        assert_eq!(current_value(DeckValue::Playing(DeckSel::Master)), 1.0);
        assert_eq!(current_value(DeckValue::OnAir(DeckSel::Master)), 0.0);
        assert_eq!(current_value(DeckValue::OnAir(DeckSel::Any)), 1.0);
        assert_eq!(current_value(DeckValue::Playing(DeckSel::Player(1))), 0.0);
        publish(None);
    }

    #[test]
    fn deck_values_serde_round_trip() {
        for v in [
            DeckValue::MasterBpm,
            DeckValue::Playing(DeckSel::Player(3)),
            DeckValue::OnAir(DeckSel::Any),
        ] {
            let j = serde_json::to_string(&v).unwrap();
            assert_eq!(serde_json::from_str::<DeckValue>(&j).unwrap(), v);
        }
    }
}
