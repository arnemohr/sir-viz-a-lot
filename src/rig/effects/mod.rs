//! CPU strip-effect engine (007-T2.2, spec §5.2).
//!
//! Pure, deterministic, allocation-light rendering of LED-strip pixel
//! colours. No `egui`, no GPU, no `app.rs` — every [`StripEffect`] is a
//! pure function of `(t_secs, bpm phase, optional audio bands, seed)` plus
//! its own parameters and a [`Palette`], so it is trivially unit-testable
//! and safe to call from a headless test or a future render-thread without
//! touching wgpu.
//!
//! `FixtureContent::Effect { effect_id, params, palette }` (schema.rs,
//! 007-T0.3) stores `params` as a plain `HashMap<String, f32>` rather than
//! `Modulator`s. Spec §5.2 says "all parameters are `Modulator`s so
//! BPM/MIDI/OSC/audio bind uniformly" — that's the intended end state, but
//! T2.2 keeps params as bare `f32` per the schema as landed in T0.3.
//! **Follow-up**: a later task should either (a) change
//! `FixtureContent::Effect::params` to `HashMap<String, Modulator>` with a
//! schema migration + proptest, resolving each to `f32` via
//! `Modulator::value(clock)` before calling [`StripEffect::render`], or (b)
//! keep the raw-`f32` schema and layer `Modulator` binding only at the UI
//! layer (writing the resolved value into the map every frame). Either way
//! this module's `render`/`Params` signatures (`&HashMap<String, f32>` in,
//! already-resolved) do not need to change — only the caller that builds
//! the map does.

pub mod palettes;

mod breathe;
mod chase;
mod energy_gradient;
mod gradient;
mod rainbow;
mod solid;
mod sparkle;

use std::collections::HashMap;

pub use crate::rig::color::Rgb;
use crate::rig::schema::FixtureContent;

// ---------------------------------------------------------------------------
// Shared types
// ---------------------------------------------------------------------------

/// Describes one effect parameter for the picker UI: label, unit, and the
/// range `Params::get` clamps into.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct ParamDesc {
    pub key: &'static str,
    pub label: &'static str,
    pub min: f32,
    pub max: f32,
    pub default: f32,
    pub unit: &'static str,
}

/// Already-AGC'd audio band magnitudes in `0..1`, one snapshot per frame.
/// Mirrors `crate::modulators::audio::NUM_BANDS`'s three-band-plus-overall
/// shape rather than the modulator system's 8 raw FFT bands — effects want
/// "low/mid/high/level", not spectrum bins.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct AudioBands {
    pub low: f32,
    pub mid: f32,
    pub high: f32,
    pub level: f32,
}

/// Everything a [`StripEffect`] needs to render one frame, besides its own
/// parameters and palette. `beat_phase`/`bar_phase` are carried for future
/// consumers (the mapper/render-graph call site) that compute them
/// precisely per-frame; the built-in effects in this module derive
/// continuous phase from `t_secs` + `bpm` directly instead of accumulating
/// `beat_phase`, since a fractional-within-beat phase alone can't recover
/// how many whole beats/bars have elapsed without extra state, and these
/// effects are required to stay allocation-light and state-free.
#[derive(Debug, Clone, Copy)]
pub struct EffectInput<'a> {
    pub t_secs: f32,
    /// 0..1 within the current beat.
    pub beat_phase: f32,
    /// 0..1 within the current bar.
    pub bar_phase: f32,
    pub bpm: f32,
    pub audio: Option<&'a AudioBands>,
    pub seed: u64,
}

/// A palette: an id/name plus colour stops at normalised positions in
/// `0..1`, sampled with wraparound linear interpolation.
#[derive(Debug, Clone, PartialEq)]
pub struct Palette {
    pub id: String,
    pub name: String,
    /// Sorted ascending by position on construction (`Palette::new` /
    /// `Palette::custom`) so `sample` never has to sort on the hot path.
    pub stops: Vec<(f32, Rgb)>,
}

impl Palette {
    /// Build a palette, sorting `stops` by position ascending once up
    /// front so `sample` stays allocation-free.
    pub fn new(id: impl Into<String>, name: impl Into<String>, mut stops: Vec<(f32, Rgb)>) -> Self {
        stops.sort_by(|a, b| a.0.partial_cmp(&b.0).unwrap_or(std::cmp::Ordering::Equal));
        Self {
            id: id.into(),
            name: name.into(),
            stops,
        }
    }

    /// A user-authored palette with no stable id (id `"custom"`).
    pub fn custom(stops: Vec<(f32, Rgb)>) -> Self {
        Self::new("custom", "Custom", stops)
    }

    /// Sample the palette at normalised position `t`, wrapping `0..1`.
    /// Linear interpolation between the bracketing stops; the segment
    /// between the last and first stop wraps across the `1.0`/`0.0` seam.
    pub fn sample(&self, t: f32) -> Rgb {
        let stops = &self.stops;
        if stops.is_empty() {
            return Rgb::default();
        }
        if stops.len() == 1 {
            return stops[0].1;
        }
        let t = t.rem_euclid(1.0);
        let n = stops.len();
        for i in 0..n {
            let (p0, c0) = stops[i];
            let (p1, c1) = if i + 1 < n {
                stops[i + 1]
            } else {
                (stops[0].0 + 1.0, stops[0].1)
            };
            if t >= p0 && t <= p1 {
                let f = ((t - p0) / (p1 - p0).max(1e-6)).clamp(0.0, 1.0);
                return lerp_rgb(c0, c1, f);
            }
        }
        // t sits before stops[0].0 — wrap in from the last stop.
        let (p_last, c_last) = stops[n - 1];
        let (p_first, c_first) = stops[0];
        let f = ((t + 1.0 - p_last) / (p_first + 1.0 - p_last).max(1e-6)).clamp(0.0, 1.0);
        lerp_rgb(c_last, c_first, f)
    }
}

/// Resolved effect parameters for one `render` call: looks up a value by
/// its `ParamDesc.key`, falling back to `ParamDesc.default` when absent,
/// and always clamps to `[min, max]` so an out-of-range value saved by an
/// older/foreign project can't produce nonsensical output.
pub struct Params<'a>(&'a HashMap<String, f32>);

impl<'a> Params<'a> {
    /// Public constructor — 008-T1.5's `RigRuntime::tick` builds a `Params`
    /// from a `CanvasSample` fixture's param map outside this module, so
    /// the tuple field itself stays private.
    pub fn new(map: &'a HashMap<String, f32>) -> Self {
        Self(map)
    }

    pub fn get(&self, desc: &ParamDesc) -> f32 {
        let v = self.0.get(desc.key).copied().unwrap_or(desc.default);
        v.clamp(desc.min, desc.max)
    }
}

/// A CPU strip effect: a pure function of `(EffectInput, Params, Palette)`
/// to a slice of pixel colours. Implementors are unit structs (zero state)
/// registered once in [`registry`].
pub trait StripEffect: Send + Sync {
    /// Stable id, stored in `FixtureContent::Effect::effect_id`.
    fn id(&self) -> &'static str;
    /// Display name for the picker.
    fn name(&self) -> &'static str;
    /// One line, used by the picker.
    fn description(&self) -> &'static str;
    /// Parameter descriptors, in picker display order.
    fn params(&self) -> &'static [ParamDesc];
    /// Render `out.len()` pixels. Must not panic for any `out.len()`
    /// (including 0) and must be deterministic: the same `input`/`params`/
    /// `palette` always produce the same output.
    fn render(&self, input: &EffectInput, params: &Params, palette: &Palette, out: &mut [Rgb]);
}

// 007-T4.5: a slice, not `[…; 7]`. Spec §11.4 promises a new strip effect
// touches two files; a fixed-size array makes the second of those a
// two-line edit where one of the lines is a count that exists only to be
// wrong later.
static REGISTRY: &[&dyn StripEffect] = &[
    &solid::Solid,
    &gradient::Gradient,
    &rainbow::Rainbow,
    &chase::Chase,
    &breathe::Breathe,
    &energy_gradient::EnergyGradient,
    &sparkle::Sparkle,
];

/// All registered effects, in picker order.
pub fn registry() -> &'static [&'static dyn StripEffect] {
    REGISTRY
}

/// Look up a registered effect by id.
pub fn find(id: &str) -> Option<&'static dyn StripEffect> {
    registry().iter().copied().find(|e| e.id() == id)
}

/// Render a fixture's `n`-pixel content into `out` (resized to `n`).
///
/// - `Solid` fills every pixel with its stored colour.
/// - `Effect` resolves `effect_id`/`palette` from the registries (an
///   unknown `effect_id` falls back to `"rainbow"`, matching
///   `FixtureContent::default()`'s choice; an unknown palette id falls
///   back to `"spectrum"` via `palettes::find`) and calls its `render`.
/// - `CanvasSample` — no tap yet — grey pulse fallback: renders mid grey
///   (`0x40`) with a slow 0.5 Hz pulse so it reads as "pending" rather
///   than a dead/black fixture. `rig::tap` (008-T1.1) is the real sampler;
///   `RigRuntime::tick` (008-T1.5) wires the branch that calls it once a
///   `CanvasTap` is available, falling back to this pulse otherwise.
pub fn render_content(content: &FixtureContent, n: usize, input: &EffectInput, out: &mut Vec<Rgb>) {
    out.clear();
    out.resize(n, Rgb::default());
    match content {
        FixtureContent::Solid { rgb } => {
            out.fill(Rgb(rgb[0], rgb[1], rgb[2]));
        }
        FixtureContent::Effect {
            effect_id,
            params,
            palette,
        } => {
            let effect = find(effect_id)
                .or_else(|| find("rainbow"))
                .expect("\"rainbow\" is always registered");
            let pal = palettes::find(palette)
                .expect("palettes::find always falls back to a builtin palette");
            let p = Params(params);
            effect.render(input, &p, pal, out);
        }
        FixtureContent::CanvasSample { .. } => {
            let pulse = (input.t_secs * 0.5 * std::f32::consts::TAU).sin();
            // 0x40 (mid grey) +/- 0x10 (pulse amplitude).
            let v = (64.0_f32 + 16.0_f32 * pulse).round().clamp(0.0, 255.0) as u8;
            out.fill(Rgb(v, v, v));
        }
    }
}

// ---------------------------------------------------------------------------
// Shared math helpers
// ---------------------------------------------------------------------------

/// Convert HSV (`h` in degrees, any range; `s`/`v` clamped to `0..1`) to
/// linear 0..255 `Rgb`.
pub fn hsv_to_rgb(h: f32, s: f32, v: f32) -> Rgb {
    let h = h.rem_euclid(360.0);
    let s = s.clamp(0.0, 1.0);
    let v = v.clamp(0.0, 1.0);
    let c = v * s;
    let hp = h / 60.0;
    let x = c * (1.0 - (hp.rem_euclid(2.0) - 1.0).abs());
    let (r1, g1, b1) = match hp as u32 {
        0 => (c, x, 0.0),
        1 => (x, c, 0.0),
        2 => (0.0, c, x),
        3 => (0.0, x, c),
        4 => (x, 0.0, c),
        _ => (c, 0.0, x),
    };
    let m = v - c;
    Rgb(
        (((r1 + m) * 255.0).round().clamp(0.0, 255.0)) as u8,
        (((g1 + m) * 255.0).round().clamp(0.0, 255.0)) as u8,
        (((b1 + m) * 255.0).round().clamp(0.0, 255.0)) as u8,
    )
}

/// Linear interpolation between two colours, `t` clamped to `0..1`.
pub fn lerp_rgb(a: Rgb, b: Rgb, t: f32) -> Rgb {
    let t = t.clamp(0.0, 1.0);
    Rgb(
        (a.0 as f32 + (b.0 as f32 - a.0 as f32) * t).round() as u8,
        (a.1 as f32 + (b.1 as f32 - a.1 as f32) * t).round() as u8,
        (a.2 as f32 + (b.2 as f32 - a.2 as f32) * t).round() as u8,
    )
}

/// Deterministic hash of a `u64` to a float in `[0, 1)`. Used by `sparkle`
/// to derive per-pixel-per-frame randomness without any RNG state
/// (Murmur3-finalizer-style bit mixing).
pub fn hash01(mut x: u64) -> f32 {
    x ^= x >> 33;
    x = x.wrapping_mul(0xff51_afd7_ed55_8ccd);
    x ^= x >> 33;
    x = x.wrapping_mul(0xc4ce_b9fe_1a85_ec53);
    x ^= x >> 33;
    ((x >> 11) as f32) / ((1u64 << 53) as f32)
}

/// Classic smoothstep, `0..1` for `x` in `[edge0, edge1]`.
pub fn smoothstep(edge0: f32, edge1: f32, x: f32) -> f32 {
    let t = ((x - edge0) / (edge1 - edge0).max(1e-6)).clamp(0.0, 1.0);
    t * t * (3.0 - 2.0 * t)
}

/// Scale a colour's brightness by `k` (clamped to `0..1`). Shared by
/// effects that composite a base colour against an envelope/intensity.
fn scale_rgb(c: Rgb, k: f32) -> Rgb {
    let k = k.clamp(0.0, 1.0);
    Rgb(
        (c.0 as f32 * k).round() as u8,
        (c.1 as f32 * k).round() as u8,
        (c.2 as f32 * k).round() as u8,
    )
}

/// Normalised pixel position along a strip: `0.0` at pixel 0, `1.0` at the
/// last pixel. `n <= 1` returns `0.0` for every pixel rather than dividing
/// by zero.
fn pixel_pos(i: usize, n: usize) -> f32 {
    if n <= 1 {
        0.0
    } else {
        i as f32 / (n - 1) as f32
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashSet;

    fn desc(key: &'static str, min: f32, max: f32, default: f32) -> ParamDesc {
        ParamDesc {
            key,
            label: key,
            min,
            max,
            default,
            unit: "",
        }
    }

    #[test]
    fn params_get_falls_back_to_default() {
        let map = HashMap::new();
        let p = Params(&map);
        assert_eq!(p.get(&desc("x", 0.0, 10.0, 5.0)), 5.0);
    }

    #[test]
    fn params_get_clamps_to_range() {
        let mut map = HashMap::new();
        map.insert("x".to_string(), 999.0);
        let p = Params(&map);
        assert_eq!(p.get(&desc("x", 0.0, 10.0, 5.0)), 10.0);

        map.insert("x".to_string(), -999.0);
        let p = Params(&map);
        assert_eq!(p.get(&desc("x", 0.0, 10.0, 5.0)), 0.0);
    }

    #[test]
    fn palette_sample_endpoints_and_midpoint() {
        let pal = Palette::new(
            "test",
            "Test",
            vec![(0.0, Rgb(0, 0, 0)), (0.5, Rgb(255, 255, 255))],
        );
        assert_eq!(pal.sample(0.0), Rgb(0, 0, 0));
        assert_eq!(pal.sample(0.25), Rgb(128, 128, 128));
        assert_eq!(pal.sample(0.5), Rgb(255, 255, 255));
        // Wraps back down from 0.5 -> 1.0(=0.0).
        let wrapped = pal.sample(0.75);
        assert_eq!(wrapped, Rgb(128, 128, 128));
    }

    #[test]
    fn palette_sample_single_stop_is_constant() {
        let pal = Palette::new("one", "One", vec![(0.3, Rgb(10, 20, 30))]);
        assert_eq!(pal.sample(0.0), Rgb(10, 20, 30));
        assert_eq!(pal.sample(0.9), Rgb(10, 20, 30));
    }

    #[test]
    fn registry_ids_are_unique() {
        let ids: Vec<&str> = registry().iter().map(|e| e.id()).collect();
        let set: HashSet<&str> = ids.iter().copied().collect();
        assert_eq!(ids.len(), set.len(), "duplicate effect id in registry");
    }

    #[test]
    fn every_effect_param_keys_unique_and_ranges_sane() {
        for effect in registry() {
            let mut seen = HashSet::new();
            for p in effect.params() {
                assert!(
                    seen.insert(p.key),
                    "duplicate param key {:?} on effect {:?}",
                    p.key,
                    effect.id()
                );
                assert!(
                    p.min <= p.default && p.default <= p.max,
                    "effect {:?} param {:?}: min {} <= default {} <= max {} violated",
                    effect.id(),
                    p.key,
                    p.min,
                    p.default,
                    p.max
                );
            }
        }
    }

    #[test]
    fn find_returns_registered_effect_and_none_for_unknown() {
        assert!(find("rainbow").is_some());
        assert!(find("does-not-exist").is_none());
    }

    fn default_input(t_secs: f32) -> EffectInput<'static> {
        EffectInput {
            t_secs,
            beat_phase: 0.0,
            bar_phase: 0.0,
            bpm: 120.0,
            audio: None,
            seed: 42,
        }
    }

    #[test]
    fn render_content_solid() {
        let content = FixtureContent::Solid { rgb: [1, 2, 3] };
        let input = default_input(1.0);
        let mut out = Vec::new();
        render_content(&content, 5, &input, &mut out);
        assert_eq!(out.len(), 5);
        assert!(out.iter().all(|&c| c == Rgb(1, 2, 3)));
    }

    #[test]
    fn render_content_effect() {
        let content = FixtureContent::Effect {
            effect_id: "rainbow".to_string(),
            params: HashMap::new(),
            palette: "spectrum".to_string(),
        };
        let input = default_input(1.0);
        let mut out = Vec::new();
        render_content(&content, 10, &input, &mut out);
        assert_eq!(out.len(), 10);
        assert!(out.iter().any(|&c| c != Rgb(0, 0, 0)));
    }

    #[test]
    fn render_content_effect_unknown_id_falls_back_to_rainbow() {
        let content = FixtureContent::Effect {
            effect_id: "not-a-real-effect".to_string(),
            params: HashMap::new(),
            palette: "not-a-real-palette".to_string(),
        };
        let input = default_input(1.0);
        let mut out = Vec::new();
        render_content(&content, 10, &input, &mut out);
        assert_eq!(out.len(), 10);
        assert!(out.iter().any(|&c| c != Rgb(0, 0, 0)));
    }

    #[test]
    fn render_content_canvas_sample_is_pending_grey() {
        let content = FixtureContent::CanvasSample {
            params: HashMap::new(),
        };
        let input = default_input(0.0);
        let mut out = Vec::new();
        render_content(&content, 4, &input, &mut out);
        assert_eq!(out.len(), 4);
        for c in &out {
            // Roughly mid-grey (0x40 +/- pulse amplitude 0x10), and not black.
            assert!(c.0 > 0 && c.0 < 100);
            assert_eq!(c.0, c.1);
            assert_eq!(c.1, c.2);
        }
    }

    #[test]
    fn hsv_to_rgb_primaries() {
        assert_eq!(hsv_to_rgb(0.0, 1.0, 1.0), Rgb(255, 0, 0));
        let green = hsv_to_rgb(120.0, 1.0, 1.0);
        assert_eq!(green, Rgb(0, 255, 0));
        let blue = hsv_to_rgb(240.0, 1.0, 1.0);
        assert_eq!(blue, Rgb(0, 0, 255));
    }

    #[test]
    fn hash01_is_deterministic_and_in_range() {
        let a = hash01(123);
        let b = hash01(123);
        assert_eq!(a, b);
        assert!((0.0..1.0).contains(&a));
        assert_ne!(hash01(123), hash01(124));
    }

    #[test]
    fn smoothstep_endpoints() {
        assert_eq!(smoothstep(0.0, 1.0, 0.0), 0.0);
        assert_eq!(smoothstep(0.0, 1.0, 1.0), 1.0);
        assert!(smoothstep(0.0, 1.0, -1.0) == 0.0);
        assert!(smoothstep(0.0, 1.0, 2.0) == 1.0);
    }

    /// Every registered effect renders 1000 px without panicking. Not a
    /// timing assertion — just a smoke/benchmark-shaped run.
    #[test]
    fn all_effects_render_1000_px() {
        let input = default_input(1.0);
        let map = HashMap::new();
        let params = Params(&map);
        let pal = palettes::find("spectrum").unwrap();
        for effect in registry() {
            let mut out = vec![Rgb::default(); 1000];
            effect.render(&input, &params, pal, &mut out);
            assert_eq!(out.len(), 1000);
        }
    }
}
