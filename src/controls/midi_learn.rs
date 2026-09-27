//! P0.2.5 — process-wide MIDI-learn state.
//!
//! Shared between the UI thread (which arms / cancels / times out)
//! and the MIDI input callback thread (which observes-and-clears
//! when a CC arrives). Uses a Mutex behind a OnceLock so all paths
//! reach the same instance.
//!
//! `LearnTarget` embeds `ModulatorField`, which lives in
//! `project::command`. The right-click context menu that arms
//! learn-mode lives in `primitives::modulator_row`.
//!
//! 009-T5.4b — `LearnTarget` is an enum: the closed `ModulatorField` still
//! addresses the effect-chain slots, and two open-keyed variants address
//! a Pattern layer's params and a strip effect's params (both
//! `HashMap<String, Modulator>` since schema v19). The key is a `String`,
//! so the target is `Clone`, not `Copy`.

use std::sync::{Mutex, OnceLock};
use std::time::Instant;

/// Identifier for the parameter being learned. Each variant mirrors the
/// address its mutation takes, so the capture glue in `apply_command` is
/// one constructor call per variant.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum LearnTarget {
    /// An effect-chain node's `Modulator` field (`SetModulator`).
    Effect {
        layer_idx: usize,
        effect_idx: usize,
        field: crate::project::command::ModulatorField,
    },
    /// 009-T5.4b — `LayerKind::Pattern.params[key]`
    /// (`SetPatternLayerParams`, whole-map Reverse).
    PatternParam { layer_idx: usize, key: String },
    /// 009-T5.4b — `FixtureContent::Effect.params[key]` on a rig fixture
    /// (`SetFixtureContent`, whole-enum Reverse).
    FixtureParam {
        fixture_id: crate::rig::schema::RigFixtureId,
        key: String,
    },
}

impl LearnTarget {
    /// Short operator-facing address for toasts / logs.
    pub fn describe(&self) -> String {
        match self {
            LearnTarget::Effect {
                layer_idx,
                effect_idx,
                field,
            } => format!("layer {layer_idx} effect {effect_idx} {field:?}"),
            LearnTarget::PatternParam { layer_idx, key } => {
                format!("layer {layer_idx} pattern param {key}")
            }
            LearnTarget::FixtureParam { fixture_id, key } => {
                format!("fixture {} param {key}", fixture_id.0)
            }
        }
    }
}

/// Inner state. `None` when not armed.
///
/// `scale` and `offset` are derived at arm-time from the parameter's range
/// (`scale = range.end() - range.start()`, `offset = *range.start()`) so a
/// captured binding maps the CC's full 0..1 sweep to the parameter's full
/// range — matching what the binding picker produces when manually
/// switched to `BindingSource::Midi`. They're stashed in `LearnInner`
/// rather than `LearnTarget` to keep `LearnTarget` pure identity
/// (PartialEq + Eq for `is_armed_for` comparisons).
#[derive(Debug, Clone)]
struct LearnInner {
    target: LearnTarget,
    scale: f32,
    offset: f32,
    armed_at: Instant,
}

static STATE: OnceLock<Mutex<Option<LearnInner>>> = OnceLock::new();
const LEARN_TIMEOUT_SECS: u64 = 30;

fn slot() -> &'static Mutex<Option<LearnInner>> {
    STATE.get_or_init(|| Mutex::new(None))
}

/// Arm learn-mode for `target`. Replaces any prior target (the
/// operator can re-aim mid-listen). `scale` and `offset` are computed
/// from the parameter's range (see [`LearnInner`]) so the captured
/// `MidiBound` sweeps the parameter's full range — same shape the
/// picker produces.
pub fn arm(target: LearnTarget, scale: f32, offset: f32) {
    let mut g = slot().lock().expect("midi_learn state poisoned");
    *g = Some(LearnInner {
        target,
        scale,
        offset,
        armed_at: Instant::now(),
    });
}

/// Cancel learn-mode without binding. Idempotent.
pub fn cancel() {
    if let Ok(mut g) = slot().lock() {
        *g = None;
    }
}

/// Is `target` the active learn target?
pub fn is_armed_for(target: &LearnTarget) -> bool {
    slot()
        .lock()
        .ok()
        .and_then(|g| g.as_ref().map(|i| i.target == *target))
        .unwrap_or(false)
}

/// Any target currently armed?
pub fn is_active() -> bool {
    slot()
        .lock()
        .ok()
        .and_then(|g| g.as_ref().map(|_| ()))
        .is_some()
}

/// UI tick: if armed and the 30 s deadline passed, clear and return
/// the timed-out target so the caller can toast.
pub fn poll_timeout() -> Option<LearnTarget> {
    let mut g = slot().lock().ok()?;
    let inner = g.as_ref()?;
    if inner.armed_at.elapsed().as_secs() >= LEARN_TIMEOUT_SECS {
        let t = inner.target.clone();
        *g = None;
        Some(t)
    } else {
        None
    }
}

/// MIDI callback: if armed, take the target (plus the stashed
/// `scale` / `offset` from arm-time) and clear in one critical
/// section. The caller (callback thread) then emits a
/// `Command::MidiLearnCapture` carrying everything needed to build
/// `Modulator::MidiBound { cc, channel, scale, offset }` without
/// further range lookup.
pub fn take_target_if_armed() -> Option<(LearnTarget, f32, f32)> {
    let mut g = slot().lock().ok()?;
    let inner = g.as_ref()?;
    let captured = (inner.target.clone(), inner.scale, inner.offset);
    *g = None;
    Some(captured)
}

/// Tests that arm the process-wide learn slot take this lock so the
/// in-process `cargo test` runner (threads, unlike nextest's processes)
/// cannot interleave them.
#[cfg(test)]
pub(crate) fn test_serial() -> std::sync::MutexGuard<'static, ()> {
    static SERIAL: Mutex<()> = Mutex::new(());
    SERIAL.lock().unwrap_or_else(|e| e.into_inner())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;

    /// Ensure the global slot is clean before each test run.
    fn clean_slate() {
        cancel();
    }

    fn make_target(layer: usize) -> LearnTarget {
        LearnTarget::Effect {
            layer_idx: layer,
            effect_idx: 0,
            field: crate::project::command::ModulatorField::ColorHue,
        }
    }

    /// P0.2.5-T1: arm, verify active, cancel, verify inactive.
    #[test]
    fn full_state_machine_roundtrip() {
        let _guard = test_serial();
        clean_slate();

        // --- T1: arm_and_cancel_roundtrip ---
        let ta = make_target(0);
        arm(ta.clone(), 1.0, 0.0);
        assert!(is_active(), "should be active after arm");
        cancel();
        assert!(!is_active(), "should be inactive after cancel");

        // --- T2: is_armed_for_matches_target ---
        let ta = make_target(1);
        let tb = make_target(2);
        arm(ta.clone(), 1.0, 0.0);
        assert!(is_armed_for(&ta), "armed for ta");
        assert!(!is_armed_for(&tb), "not armed for tb");
        cancel();

        // --- T3: take_target_if_armed_clears_state ---
        let ta = make_target(3);
        // Arm with the full-range mapping the UI computes (span=255, start=0
        // for a typical 8-bit-ish param). The take must return both.
        arm(ta.clone(), 255.0, 0.0);
        let taken = take_target_if_armed();
        assert_eq!(
            taken,
            Some((ta, 255.0, 0.0)),
            "taken target + scale/offset matches armed"
        );
        assert!(!is_active(), "no longer active after take");

        // --- T4: take_target_if_armed_when_unarmed_returns_none ---
        let result = take_target_if_armed();
        assert!(result.is_none(), "take when unarmed returns None");

        // --- T5: poll_timeout_fires_after_30s ---
        let ta = make_target(4);
        arm(ta.clone(), 1.0, 0.0);
        // Backdating armed_at to simulate 31 s elapsed.
        {
            let mut g = slot().lock().unwrap();
            if let Some(ref mut inner) = *g {
                inner.armed_at = Instant::now() - Duration::from_secs(31);
            }
        }
        let timed_out = poll_timeout();
        assert_eq!(timed_out, Some(ta), "poll_timeout returns Some after 30 s");
        // Second call: state already cleared.
        assert!(
            poll_timeout().is_none(),
            "poll_timeout returns None on second call"
        );

        // --- T6: poll_timeout_does_not_fire_before_30s ---
        let ta = make_target(5);
        arm(ta.clone(), 1.0, 0.0);
        // Do NOT backdating armed_at — it's fresh.
        let early = poll_timeout();
        assert!(early.is_none(), "poll_timeout returns None before 30 s");
        cancel();
    }

    /// 009-T5.4b — keyed targets compare by key: arming a pattern param
    /// does not arm its neighbour, and the key survives the take.
    #[test]
    fn keyed_targets_compare_by_key() {
        let _guard = test_serial();
        clean_slate();
        let speed = LearnTarget::PatternParam {
            layer_idx: 2,
            key: "speed".into(),
        };
        let arms = LearnTarget::PatternParam {
            layer_idx: 2,
            key: "arms".into(),
        };
        let strip = LearnTarget::FixtureParam {
            fixture_id: crate::rig::schema::RigFixtureId(7),
            key: "speed".into(),
        };
        arm(speed.clone(), 2.0, 0.0);
        assert!(is_armed_for(&speed));
        assert!(!is_armed_for(&arms));
        assert!(!is_armed_for(&strip), "same key, different address");
        assert_eq!(take_target_if_armed(), Some((speed, 2.0, 0.0)));
        arm(strip.clone(), 1.0, 0.5);
        assert!(strip.describe().contains("fixture 7"));
        assert_eq!(take_target_if_armed(), Some((strip, 1.0, 0.5)));
    }
}
