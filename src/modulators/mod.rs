//! Modulator system. Any numeric effect parameter can be `Static` or one of
//! the time-driven variants; all variants read from the central `Clock`.

pub mod audio;
pub mod djlink;
pub mod midi;
pub mod onset;
pub mod osc;
pub mod waveforms;

/// 010-T0.4 — onset / flux / kick features, re-exported so consumers say
/// `modulators::AudioFeatures` rather than reaching into the submodule.
/// `onset` is pure and ungated: it compiles without `feature = "audio"`.
pub use onset::AudioFeatures;
// `OnsetDetector` is constructed only by the FFT worker (`feature = "audio"`)
// and `SeqTracker` only by the booth effects (spec 010 §A6). Both belong to
// this module's public surface, so the re-export stands in every feature
// configuration, including the ones where the binary names neither.
#[allow(unused_imports)]
pub use onset::{OnsetDetector, SeqTracker};

use serde::{Deserialize, Serialize};

use crate::clock::Clock;

/// Serialize a finite `f32` to JSON, returning an error for `NaN` / `±∞`.
///
/// `serde_json` maps non-finite `f32` to JSON `null` silently.  For project
/// fields that must survive a save → load round-trip this is unacceptable:
/// `null` fails to deserialize back as `f32`, corrupting the project.  This
/// helper rejects non-finite values at serialization time with a clear error
/// so the bug surfaces at the *save* call site rather than on the next load.
mod finite_f32_serde {
    use serde::{Deserialize, Deserializer, Serializer};

    pub fn serialize<S: Serializer>(v: &f32, s: S) -> Result<S::Ok, S::Error> {
        if v.is_finite() {
            s.serialize_f32(*v)
        } else {
            Err(serde::ser::Error::custom(format!(
                "Modulator::Static value must be finite, got {v:?}"
            )))
        }
    }

    pub fn deserialize<'de, D: Deserializer<'de>>(d: D) -> Result<f32, D::Error> {
        let v = f32::deserialize(d)?;
        if v.is_finite() {
            Ok(v)
        } else {
            Err(serde::de::Error::custom(format!(
                "Modulator::Static value must be finite, got {v:?}"
            )))
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub enum Modulator {
    /// A constant value.  Serialized with [`finite_f32_serde`] so that
    /// `NaN` / `±∞` are rejected at save time rather than silently written
    /// as JSON `null`, which would corrupt the project on the next load
    /// (V31.1.1 fix).
    Static(#[serde(with = "finite_f32_serde")] f32),
    Sine {
        period_s: f32,
        amp: f32,
        phase: f32,
        offset: f32,
    },
    Triangle {
        period_s: f32,
        amp: f32,
        offset: f32,
    },
    Noise {
        period_s: f32,
        amp: f32,
        offset: f32,
    },
    Bpm {
        divisor: f32,
        amp: f32,
        offset: f32,
    },
    /// Reads from the live `AudioProvider` installed at startup
    /// (T-M7-03; gated on `feature = "audio"` for the actual cpal
    /// capture, but the variant exists unconditionally so projects
    /// remain readable across build flavors). Returns `0.0` when no
    /// provider is installed.
    Audio {
        band: u8,
        /// Reserved: per-modulator smoothing currently lives inside the
        /// provider's one-pole low-pass; this knob is a hook for an
        /// in-Modulator additional smoothing pass when needed.
        smoothing: f32,
        amp: f32,
        offset: f32,
    },
    /// P0.2.1 (W2.1) — reads the latest value seen for `addr` from the
    /// process-wide OSC value registry. Resolved as
    /// `osc::current_value(addr) * scale + offset`. Variant exists
    /// unconditionally; gated UDP listener (`controls::osc`,
    /// `feature = "osc"`) populates the registry. Returns `0.0` when
    /// no provider is installed or the address has never been seen.
    OscBound {
        addr: String,
        scale: f32,
        offset: f32,
    },
    /// P0.2.2 (W2.2) — reads the latest CC value for `(channel, cc)`
    /// from the process-wide MIDI value registry. Resolved as
    /// `midi::current_value(channel, cc) * scale + offset`. Variant
    /// exists unconditionally; gated MIDI decoder (`controls::midi`,
    /// `feature = "midi"`) populates the registry. Returns `0.0` when
    /// no provider is installed or the CC has never been received.
    MidiBound {
        cc: u8,
        channel: u8,
        scale: f32,
        offset: f32,
    },
    /// 011-T3.1 — a Pioneer DJ Link value (master BPM, beat in bar, a
    /// deck's playing / on-air flag), resolved as
    /// `djlink::current_value(source) * scale + offset`. Exists in every
    /// build; returns `offset` while DJ Link is off.
    DjLink {
        source: djlink::DeckValue,
        scale: f32,
        offset: f32,
    },
}

/// 011-T0.4 — one reading of the show clock, as a modulator needs it:
/// musical seconds `t` (Sine / Triangle / Noise), `bpm`, and the stored
/// beat count `beats` (`Bpm` — its phase must come from the accumulator,
/// never `t × bpm`, or it drifts after the first tempo change).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct TimeSample {
    pub t: f32,
    pub bpm: f32,
    pub beats: f64,
}

impl TimeSample {
    pub fn from_clock(clock: &Clock) -> Self {
        Self::from_clock_at(clock, std::time::Instant::now())
    }

    /// A sample at an explicit instant (011 Q9: the video path samples at
    /// `Clock::video_instant(now)`).
    pub fn from_clock_at(clock: &Clock, now: std::time::Instant) -> Self {
        Self {
            t: clock.elapsed_at(now).as_secs_f32(),
            bpm: clock.bpm(),
            beats: clock.beats_at(now),
        }
    }

    /// A sample at constant tempo since `t = 0` (`beats = t × bpm / 60`) —
    /// tests only; live paths come from the clock.
    #[cfg(test)]
    pub fn constant_tempo(t: f32, bpm: f32) -> Self {
        Self {
            t,
            bpm,
            beats: t as f64 * bpm.max(1e-3) as f64 / 60.0,
        }
    }
}

impl Modulator {
    pub fn value(&self, clock: &Clock) -> f32 {
        self.value_at(TimeSample::from_clock(clock))
    }

    /// [`Modulator::value`] from one clock reading. 009-T5.4a:
    /// `RigRuntime::tick` and the pattern uniform only carry the reading
    /// (`EffectInput::time_sample`, `PatternFrame`), not the `Clock`
    /// itself; this is the same function, so a strip param and an
    /// effect-node param bound to the same LFO stay in phase.
    pub fn value_at(&self, s: TimeSample) -> f32 {
        let TimeSample { t, bpm: _, beats } = s;
        match self {
            Self::Static(v) => *v,
            Self::Sine {
                period_s,
                amp,
                phase,
                offset,
            } => waveforms::sine(t, *period_s, *amp, *phase, *offset),
            Self::Triangle {
                period_s,
                amp,
                offset,
            } => waveforms::triangle(t, *period_s, *amp, *offset),
            Self::Noise {
                period_s,
                amp,
                offset,
            } => waveforms::noise(t, *period_s, *amp, *offset),
            Self::Bpm {
                divisor,
                amp,
                offset,
            } => {
                // One cycle per `divisor` beats, on the clock's beat grid.
                // The fraction is taken in f64 so a long show keeps full
                // precision before the f32 waveform sees it.
                let cycles = (beats / divisor.max(1e-3) as f64).rem_euclid(1.0) as f32;
                waveforms::sine(cycles, 1.0, *amp, 0.0, *offset)
            }
            Self::Audio {
                band,
                smoothing: _,
                amp,
                offset,
            } => {
                let v = audio::current_band(*band);
                v * amp + offset
            }
            Self::OscBound {
                addr,
                scale,
                offset,
            } => osc::current_value(addr) * scale + offset,
            Self::MidiBound {
                cc,
                channel,
                scale,
                offset,
            } => midi::current_value(*channel, *cc) * scale + offset,
            Self::DjLink {
                source,
                scale,
                offset,
            } => djlink::current_value(*source) * scale + offset,
        }
    }
}

impl Default for Modulator {
    fn default() -> Self {
        Self::Static(0.0)
    }
}

// ---------------------------------------------------------------------------
// 009-T5.4a — Modulator-capable param maps (Pattern layers, strip effects)
// ---------------------------------------------------------------------------

/// A param map whose values are [`Modulator`]s: `LayerKind::Pattern.params`
/// and `FixtureContent::Effect.params` (schema v19). Keys are the pattern
/// manifest's / `ParamDesc`'s keys; a missing key is the param's default.
pub type ModParams = std::collections::HashMap<String, Modulator>;

impl Modulator {
    /// The static value, `None` for a bound / time-driven modulator.
    pub fn as_static(&self) -> Option<f32> {
        match self {
            Modulator::Static(v) => Some(*v),
            _ => None,
        }
    }
}

/// Resolve every modulator in `params` at `sample` into `out`, reusing
/// `out`'s keys: when the key set is unchanged since the last call (the
/// steady state) no key `String` is allocated — values are overwritten in
/// place. Stale keys are dropped only when the sizes disagree. A
/// non-finite result (a bound modulator reading garbage) is written as-is;
/// consumers clamp (`Params::get`, `PatternDef::param_array`).
pub fn resolve_params_into(
    params: &ModParams,
    sample: TimeSample,
    out: &mut std::collections::HashMap<String, f32>,
) {
    if out.len() > params.len() || out.keys().any(|k| !params.contains_key(k)) {
        out.retain(|k, _| params.contains_key(k));
    }
    for (k, m) in params {
        let v = m.value_at(sample);
        match out.get_mut(k) {
            Some(slot) => *slot = v,
            None => {
                out.insert(k.clone(), v);
            }
        }
    }
}

/// Test helper: `{key: Static(value)}` from `(key, value)` pairs.
#[cfg(test)]
pub fn statics<K: Into<String>>(pairs: impl IntoIterator<Item = (K, f32)>) -> ModParams {
    pairs
        .into_iter()
        .map(|(k, v)| (k.into(), Modulator::Static(v)))
        .collect()
}

/// Serde for [`ModParams`] fields: serialises as `{key: <Modulator>}`
/// (`{"speed": {"Static": 0.1}}`), and **deserialises either shape** — a
/// v19 modulator or a bare v18 number. The v18 → v19 migration rewrites
/// project files and cue snapshots, but scene-pack templates and hand-
/// edited JSON reach the typed load without `migrate()`; accepting the
/// number keeps them loading (a bare number is `Static`).
pub mod mod_params_serde {
    use super::{ModParams, Modulator};
    use serde::{Deserialize, Deserializer, Serialize, Serializer};

    #[derive(Deserialize)]
    #[serde(untagged)]
    enum Either {
        Bare(f32),
        Mod(Modulator),
    }

    pub fn serialize<S: Serializer>(v: &ModParams, s: S) -> Result<S::Ok, S::Error> {
        v.serialize(s)
    }

    pub fn deserialize<'de, D: Deserializer<'de>>(d: D) -> Result<ModParams, D::Error> {
        let raw = std::collections::HashMap::<String, Either>::deserialize(d)?;
        Ok(raw
            .into_iter()
            .map(|(k, e)| {
                let m = match e {
                    Either::Bare(v) => Modulator::Static(v),
                    Either::Mod(m) => m,
                };
                (k, m)
            })
            .collect())
    }
}

impl Modulator {
    /// PCleanup.6.3 — true when this modulator reads from the audio FFT
    /// band registry. Used by `project_audio_modulator_count` to detect
    /// projects that need `--features audio` but were loaded on a binary
    /// built without it.
    pub fn is_audio_bound(&self) -> bool {
        matches!(self, Modulator::Audio { .. })
    }
}

/// PCleanup.6.3 — count the audio-bound modulators across every effect in
/// a project. Walks `project.layers[*].effects[*]` and inspects each
/// effect's modulator-typed fields. The count is exact at the time of
/// the call; it is NOT subscribed to mutations — call it after a project
/// load, not continuously.
///
/// Used at editing-state assembly to surface a one-shot operator toast
/// when a project carries audio modulators but the binary was built
/// without `--features audio` (in which case the audio provider is never
/// installed and `Modulator::Audio` resolves to `0.0` silently).
///
/// Walks `Effect` variants exhaustively at the type level via
/// `crate::effects::Effect::*`; if a new `Effect` variant adds a
/// `Modulator`-typed field, this helper still type-checks (the new
/// variant simply doesn't contribute) — the regression test
/// `count_audio_modulators_covers_every_modulator_field_test`
/// catches the new field if it's audio-relevant.
pub fn project_audio_modulator_count(project: &crate::project::schema::Project) -> usize {
    use crate::effects::Effect;
    let mut n = 0;
    for layer in &project.layers {
        for node in &layer.effects {
            let effect = &node.effect;
            match effect {
                Effect::Color {
                    hue,
                    saturation,
                    brightness,
                    contrast,
                } => {
                    if hue.is_audio_bound() {
                        n += 1;
                    }
                    if saturation.is_audio_bound() {
                        n += 1;
                    }
                    if brightness.is_audio_bound() {
                        n += 1;
                    }
                    if contrast.is_audio_bound() {
                        n += 1;
                    }
                }
                Effect::Tint { amount, .. } => {
                    if amount.is_audio_bound() {
                        n += 1;
                    }
                }
                Effect::Blur { radius_px } => {
                    if radius_px.is_audio_bound() {
                        n += 1;
                    }
                }
                Effect::Transform {
                    rotate_deg,
                    scale_x,
                    scale_y,
                    ..
                } => {
                    if rotate_deg.is_audio_bound() {
                        n += 1;
                    }
                    if scale_x.is_audio_bound() {
                        n += 1;
                    }
                    if scale_y.is_audio_bound() {
                        n += 1;
                    }
                }
                Effect::External { .. } => {
                    // External params are a serde_json::Value blob, not
                    // Modulators. If a future plugin wires audio
                    // modulators, this helper will not see them — that's
                    // the plugin's responsibility to surface in its own
                    // load-time audit.
                }
                Effect::Treatment { .. } => {
                    // Treatment params are static f32 scalars (HashMap),
                    // not Modulators. The treatment-picker UI
                    // (PCleanup.1.3.2) may later allow modulator-bound
                    // params; this helper grows with that surface.
                }
                Effect::Feedback { decay, .. } => {
                    // PCleanup.1.4 — Feedback's `decay` is Modulator-typed.
                    // `offset` is a static [f32; 2] (no Modulator path).
                    if decay.is_audio_bound() {
                        n += 1;
                    }
                }
                Effect::LightTrail { progress, .. } => {
                    // 005-T2.2 — LightTrail has one Modulator-typed field:
                    // `progress` (head position along the path). All other
                    // fields are static scalars.
                    if progress.is_audio_bound() {
                        n += 1;
                    }
                }
            }
        }
        // 009-T5.4a — Pattern layer params are Modulators since v19.
        if let crate::project::schema::LayerKind::Pattern { params, .. } = &layer.kind {
            n += params.values().filter(|m| m.is_audio_bound()).count();
        }
    }
    // …and so are strip-effect params.
    for fx in &project.rig.fixtures {
        if let crate::rig::schema::FixtureContent::Effect { params, .. } = &fx.content {
            n += params.values().filter(|m| m.is_audio_bound()).count();
        }
    }
    n
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use super::*;

    /// 011-T0.4 — the `Bpm` LFO follows the clock's beat grid, so a tempo
    /// change leaves its value unchanged at the change instant (the old
    /// `t × bpm` phase jumped by `t × Δbpm / 60` beats).
    #[test]
    fn bpm_modulator_is_continuous_across_a_tempo_change() {
        let m = Modulator::Bpm {
            divisor: 1.0,
            amp: 1.0,
            offset: 0.0,
        };
        let mut clock = Clock::for_test(std::time::Duration::from_secs(900), 120.0);
        let t0 = std::time::Instant::now();
        let sample = |c: &Clock| TimeSample {
            t: c.elapsed_at(t0).as_secs_f32(),
            bpm: c.bpm(),
            beats: c.beats_at(t0),
        };
        let before = m.value_at(sample(&clock));
        clock.set_bpm_at(t0, 133.0);
        let after = m.value_at(sample(&clock));
        assert!((before - after).abs() < 1e-5, "{before} -> {after}");
        // …and at constant tempo it matches the old seconds-based formula.
        let s = TimeSample::constant_tempo(1.3, 120.0);
        let old = waveforms::sine(1.3, 0.5, 1.0, 0.0, 0.0);
        assert!((m.value_at(s) - old).abs() < 1e-4);
    }
    use crate::clock::Clock;

    #[test]
    fn dispatch_static() {
        let clock = Clock::for_test(Duration::from_millis(0), 120.0);
        let m = Modulator::Static(0.5);
        let v = m.value(&clock);
        assert!((v - 0.5).abs() < 1e-6, "expected 0.5, got {v}");
    }

    // ----- PCleanup.6.3 — audio modulator detection ---------------------

    /// PCleanup.6.3 — `is_audio_bound` recognises Modulator::Audio and
    /// rejects every other variant.
    #[test]
    fn is_audio_bound_recognises_audio_only() {
        assert!(
            Modulator::Audio {
                band: 0,
                smoothing: 0.5,
                amp: 1.0,
                offset: 0.0,
            }
            .is_audio_bound()
        );
        assert!(!Modulator::Static(0.5).is_audio_bound());
        assert!(
            !Modulator::Sine {
                period_s: 1.0,
                amp: 1.0,
                phase: 0.0,
                offset: 0.0,
            }
            .is_audio_bound()
        );
        assert!(
            !Modulator::OscBound {
                addr: "/x".into(),
                scale: 1.0,
                offset: 0.0,
            }
            .is_audio_bound()
        );
        assert!(
            !Modulator::MidiBound {
                cc: 0,
                channel: 0,
                scale: 1.0,
                offset: 0.0,
            }
            .is_audio_bound()
        );
    }

    /// PCleanup.6.3 — `project_audio_modulator_count` returns 0 on a
    /// project with no audio-bound modulators (the common case for v1
    /// shows).
    #[test]
    fn project_audio_modulator_count_zero_when_none_bound() {
        let project = crate::project::schema::Project::default();
        assert_eq!(super::project_audio_modulator_count(&project), 0);
    }

    /// PCleanup.6.3 — `project_audio_modulator_count` walks effects on
    /// every layer and counts each audio-bound modulator field
    /// independently. A single Color effect with two audio-bound fields
    /// contributes 2 to the count.
    #[test]
    fn project_audio_modulator_count_walks_layers_and_effects() {
        use crate::effects::Effect;
        let mut project = crate::project::schema::Project::default();
        // Two layers; the second has one Color (2 audio fields out of 4)
        // and one Tint (audio-bound amount).
        // Avoid constructing LayerConfig from scratch — clone an existing
        // identity layer and rewrite its effects.
        let proto = project.layers.first().cloned();
        if let Some(mut layer) = proto {
            use crate::effects::EffectNode;
            layer.effects = vec![
                EffectNode {
                    enabled: true,
                    effect: Effect::Color {
                        hue: Modulator::Audio {
                            band: 0,
                            smoothing: 0.5,
                            amp: 1.0,
                            offset: 0.0,
                        },
                        saturation: Modulator::Static(1.0),
                        brightness: Modulator::Audio {
                            band: 1,
                            smoothing: 0.5,
                            amp: 1.0,
                            offset: 0.0,
                        },
                        contrast: Modulator::Static(1.0),
                    },
                },
                EffectNode {
                    enabled: true,
                    effect: Effect::Tint {
                        rgba: [1.0, 0.5, 0.25, 1.0],
                        amount: Modulator::Audio {
                            band: 2,
                            smoothing: 0.5,
                            amp: 1.0,
                            offset: 0.0,
                        },
                        mode: crate::effects::tint::TintMode::Multiply,
                    },
                },
            ];
            project.layers.push(layer);
            // hue, brightness, amount → 3 audio-bound modulators.
            assert_eq!(super::project_audio_modulator_count(&project), 3);
        } else {
            // Empty default project — that's fine; the zero-case test
            // above covers the no-layers path.
        }
    }

    /// 009-T5.4a — audio-bound Pattern and strip-effect params count too,
    /// so a project that drives a pattern from audio still gets the
    /// "built without audio" toast.
    #[test]
    fn project_audio_modulator_count_includes_pattern_and_strip_params() {
        let audio = Modulator::Audio {
            band: 0,
            smoothing: 0.0,
            amp: 1.0,
            offset: 0.0,
        };
        let mut project = crate::project::schema::Project::default();
        let mut params = statics([("speed", 0.1)]);
        params.insert("brightness".into(), audio.clone());
        project
            .layers
            .push(crate::project::schema::layer_from_pattern(
                "p",
                "amber_swirl",
                params,
                0,
                "",
            ));
        let mut fx_params = ModParams::new();
        fx_params.insert("speed".into(), audio);
        project.rig.fixtures.push(crate::rig::schema::RigFixture {
            content: crate::rig::schema::FixtureContent::Effect {
                effect_id: "chase".into(),
                params: fx_params,
                palette: "spectrum".into(),
            },
            ..serde_json::from_value(serde_json::json!({"id": 1, "kind": {"Strip": {"count": 4}}}))
                .unwrap()
        });
        assert_eq!(super::project_audio_modulator_count(&project), 2);
    }

    /// 009-T5.4a — `resolve_params_into` keeps its keys in the steady state
    /// and drops stale ones when the key set changes.
    #[test]
    fn resolve_params_into_reuses_keys_and_drops_stale_ones() {
        let mut out = std::collections::HashMap::new();
        let mut params = statics([("a", 1.0), ("b", 2.0)]);
        resolve_params_into(&params, TimeSample::constant_tempo(0.0, 120.0), &mut out);
        let ptr = out.keys().find(|k| *k == "a").unwrap().as_ptr();
        params.insert("a".into(), Modulator::Static(5.0));
        resolve_params_into(&params, TimeSample::constant_tempo(0.0, 120.0), &mut out);
        assert_eq!(out["a"], 5.0);
        assert_eq!(out.keys().find(|k| *k == "a").unwrap().as_ptr(), ptr);
        params.remove("b");
        params.insert("c".into(), Modulator::Static(3.0));
        resolve_params_into(&params, TimeSample::constant_tempo(0.0, 120.0), &mut out);
        let mut keys: Vec<_> = out.keys().cloned().collect();
        keys.sort();
        assert_eq!(keys, ["a", "c"]);
    }

    #[test]
    fn dispatch_sine_quarter_period() {
        // Sine with period 1s evaluated at t=0.25s -> peak (+amp).
        let clock = Clock::for_test(Duration::from_millis(250), 120.0);
        let m = Modulator::Sine {
            period_s: 1.0,
            amp: 1.0,
            phase: 0.0,
            offset: 0.0,
        };
        let v = m.value(&clock);
        // 1e-3 tolerance: the Clock::for_test -> m.value drift across
        // a few function calls is sub-microsecond, well within 1e-3.
        assert!((v - 1.0).abs() < 1e-3, "expected ~1.0, got {v}");
    }

    #[test]
    fn dispatch_bpm_at_120() {
        // Bpm modulator with divisor=1 at 120 BPM:
        //   beat_period_s = 60 / 120 * 1 = 0.5 s
        // The implementation routes Bpm through `waveforms::sine`
        // with period = beat_period_s. At t = 0.125s (quarter of the
        // 0.5s beat period) the Bpm sine peaks at 1.0.
        let clock = Clock::for_test(Duration::from_millis(125), 120.0);
        let m = Modulator::Bpm {
            divisor: 1.0,
            amp: 1.0,
            offset: 0.0,
        };
        let v = m.value(&clock);
        assert!((v - 1.0).abs() < 1e-3, "expected ~1.0, got {v}");
    }

    // ── V31.1.1 — static-modulator round-trip proptest ──────────────────────
    //
    // Bug: before the fix, `serde_json` silently serialized `NaN` / `±∞` as
    // JSON `null`, which then failed to deserialize back as `f32`, leaving
    // the project in a corrupt state.  The fix (`finite_f32_serde`) makes the
    // serializer *return an error* for non-finite values.
    //
    // Three checks live here:
    // 1. `proptest` over the full finite f32 range: every finite value
    //    must survive a `to_string` → `from_str` round-trip bit-exactly.
    // 2. Deterministic smoke tests for the subnormals and corner cases called
    //    out by the spec.
    // 3. Non-finite values must produce a *serialization error* (not `null`).

    /// V31.1.1 — every finite f32 round-trips through JSON string bit-exactly.
    ///
    /// The proptest uses `any::<f32>()` and skips non-finite values via
    /// `prop_assume!`.  The remaining values must survive
    /// `serde_json::to_string` → `serde_json::from_str` with bit-exact
    /// identity.  Subnormals are included (they ARE finite and must round-trip).
    mod proptest_round_trip {
        use proptest::prelude::*;

        use super::Modulator;

        proptest! {
            #![proptest_config(proptest::test_runner::Config::with_cases(4096))]

            #[test]
            fn static_modulator_round_trips(v in any::<f32>()) {
                // NaN and ±∞ cannot be represented in JSON — they are covered by
                // the deterministic `non_finite_serialize_errors` test below.
                prop_assume!(v.is_finite());

                let m = Modulator::Static(v);
                let json = serde_json::to_string(&m).unwrap();
                let back: Modulator = serde_json::from_str(&json).unwrap();
                match back {
                    Modulator::Static(b) => prop_assert!(
                        v.to_bits() == b.to_bits(),
                        "static modulator round-trip lost bit-identity: \
                         a={v:?} bits={:#010x} → json='{json}' → b={b:?} bits={:#010x}",
                        v.to_bits(),
                        b.to_bits(),
                    ),
                    other => prop_assert!(
                        false,
                        "round-trip changed variant: {other:?}"
                    ),
                }
            }
        }
    }

    /// V31.1.1 — non-finite values produce a serialization error, not `null`.
    ///
    /// Before the fix, `serde_json` wrote `null` for `NaN` / `±∞`, which
    /// would then fail to deserialize and corrupt the project silently.
    /// After the fix, the serializer returns an error immediately.
    #[test]
    fn non_finite_serialize_errors() {
        for (label, v) in [
            ("NaN", f32::NAN),
            ("+Inf", f32::INFINITY),
            ("-Inf", f32::NEG_INFINITY),
        ] {
            let result = serde_json::to_string(&Modulator::Static(v));
            assert!(
                result.is_err(),
                "serializing Static({label}) must return an error, got: {result:?}"
            );
        }
    }

    /// V31.1.1 — subnormals round-trip exactly (they ARE finite).
    #[test]
    fn subnormal_round_trips() {
        let subnormals = [
            f32::from_bits(0x00000001), // smallest positive subnormal
            f32::from_bits(0x007fffff), // largest positive subnormal
            f32::from_bits(0x00400000), // mid-range subnormal
            f32::MIN_POSITIVE / 2.0,    // one subnormal step below MIN_POSITIVE
        ];
        for v in subnormals {
            assert!(
                !v.is_normal() && v.is_finite(),
                "fixture should be subnormal: {v:?}"
            );
            let m = Modulator::Static(v);
            let json = serde_json::to_string(&m).expect("subnormal should serialize without error");
            let back: Modulator =
                serde_json::from_str(&json).expect("subnormal should deserialize");
            match back {
                Modulator::Static(b) => assert!(
                    v.to_bits() == b.to_bits(),
                    "subnormal round-trip lost bit-identity: {v:?} bits={:#010x} → back={b:?} bits={:#010x}",
                    v.to_bits(),
                    b.to_bits(),
                ),
                other => panic!("round-trip changed variant: {other:?}"),
            }
        }
    }
}
