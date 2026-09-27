//! `booth_strokes` — 010-T1.4, the port of WLED's `mode_booth_strokes`
//! (`$W/wled00/FX.cpp:8172-8364`, header comment 8172-8190).
//!
//! The booth is *painted* in stripes, and this is the light layer that
//! paints back: on every Nth beat a broad block of one warm palette colour
//! appears **fully lit** somewhere on one row and then dries out over a
//! musically defined number of beats. Loudness at birth sets both the
//! block's length and its brightness, so a quiet passage paints short dim
//! dabs and a loud one slams wall-wide slabs. On a downbeat two or three
//! land at once on *different* rows — a chord: one XL "root" plus quieter
//! companions.
//!
//! It is non-strobe by construction and not by restraint: the attack is a
//! 50 ms ease rather than a cut, the fade is long and tempo-locked, and
//! overlapping strokes composite with a per-channel **max**
//! ([`max_channel`], the C++'s `CRGB::operator|=`) so wet paint layers
//! instead of summing to a white hotspot. Spawning stops *instantly* in
//! silence while living strokes finish their own fade — the asymmetric
//! gate below — so the wall never pumps in unison and always ends in
//! black.
//!
//! ## What was dropped (spec 010 decision 3, plan §B intro)
//!
//! - **The whole mic beat engine** — `ibi[16]` / median / octave fold,
//!   `period`, `phase`, `beatCount`, `prevPeak`, the `gridOffset` easing
//!   onto DJ-Link, the `L = 4.0` grid lock and the `djValid` branches. The
//!   show clock *is* the grid: `curBeat` is `floor(phase::beats)` and the
//!   spawn edge is [`crossed`] at one beat, both always valid. WLED's
//!   `if (tBeats < 0) tBeats = 0` guard existed only because `gridOffset`
//!   could drag `tBeats` negative while it settled; it is moot here (and
//!   `crossed` is silent on a backwards clock anyway), so it is gone too.
//! - **`prevFft[16]` / `fluxBase` / "Flux assist"** — verified in the C++:
//!   `fluxN` has exactly one reader in this effect,
//!   `bool fluxBeat = fluxAssist && (fluxN > 1.8f)`, which feeds only
//!   `beat` in the mic tracker. Strokes uses spectral flux for nothing
//!   else, so the entire flux block leaves with the beat engine.
//! - **The "WLED palette" checkbox.** In rmap the fixture's palette *is*
//!   the palette; `bf_color(useWled, u)` becomes `palette.sample(u)`.
//!
//! Kept exactly: the 50 ms **cubic** attack (the C++ writes
//! `t*t*(3-2t)` here, not `bf_smooth` — the one place in the family that
//! uses the cubic, and it is deliberate: a faster-leaving attack on a
//! 50 ms ramp), the quintic fade `1 − bf_smooth(f)`, the steal-guard, the
//! `usedRows` chord spread, the truncating length cast, per-row
//! [`blur1d`] at 10 and the `<= 20` [`black_floor_max`] snap.
//!
//! ## Rows and coordinates
//!
//! A stroke stores `pos`/`len` in **row-local visual units** — `pos = 0`
//! is the row's visually leftmost pixel whichever way it was wired — and
//! maps to the buffer with [`RowView::buf_from_visual`] at draw time,
//! exactly where the C++ wrote `R.reversed ? R.start + (R.len-1-local) :
//! R.start + local`. `pos + len <= row.len` holds **by construction** at
//! birth, which is the whole reason a stroke can never cross a row seam.
//!
//! ## Silence
//!
//! `audio: None` (no input device, a preview, a test without a band
//! snapshot) means `level` stays 0, so `spawn_gate` stays 0 and **no
//! stroke is ever born**. That is by design, not a degraded mode: this
//! child goes dark in silence (spec 010 D2 supersedes 004-phase-5's
//! "never blackout" for the booth family). The never-dark idle is a
//! director's job (QUIET → Aurora), or `Breathe`.

use super::shared::{
    Rng32, RowView, black_floor_max, blur1d, ema, max_channel, nscale8, rows_or_single,
    smootherstep, weighted_row,
};
use crate::rig::effects::shared::phase::{beats, crossed, is_downbeat};
use crate::rig::effects::{EffectInput, Palette, ParamDesc, Params, Rgb, StepEffect, smoothstep};

/// Live stroke pool size (`NB = 14`): headroom for a downbeat chord of
/// three on top of the long fades still running from previous beats.
const NB: usize = 14;

/// Eased attack, seconds (`constexpr float ATK = 50.0f` ms). Shared by the
/// render envelope and the steal-guard's fade fraction, as in the C++.
const ATTACK_S: f32 = 0.050;

/// `BST_GRP[3]` — beats between stroke events.
const GRP: [f32; 3] = [1.0, 2.0, 4.0];

/// Per-row `blur1d` amount (a FastLED `fract8` amount, not a radius).
/// WLED's comment: "light soften; a ~6px dab survives (14 would smear it
/// away); per-row so seams can't bleed".
const BLUR_AMOUNT: u8 = 10;

/// Gentle snap: brightest channel `<= 20` goes to true black, so an
/// isolated drying stroke does not step to zero with a visible pop.
const BLACK_FLOOR: u8 = 20;

/// Level below which the spawn gate is considered shut
/// (`spawnGate > 0.05f`).
const SPAWN_GATE_MIN: f32 = 0.05;

/// Level at which the gate is fully open: `tgt = clamp01(level / 0.06)`.
const GATE_FULL_LEVEL: f32 = 0.06;

/// Fade fraction a stroke must be past before the pool may recycle it.
const STEAL_FADE_MIN: f32 = 0.75;

/// Beats per stroke event for the `beats_per_stroke` choice index.
#[inline]
fn group_beats(v: f32) -> f32 {
    let i = if v.is_finite() { v.round() } else { 0.0 };
    GRP[i.clamp(0.0, (GRP.len() - 1) as f32) as usize]
}

/// Params, in picker order. Ranges and defaults are WLED's `@` string
/// (`sx=90,ix=170,c1=110,c2=180,c3=10,o1=1,o2=1,o3=0`) pushed through the
/// C++'s own `mapf` calls:
///
/// | key | WLED slot | C++ | range | default |
/// |---|---|---|---|---|
/// | `beats_per_stroke` | `speed` 90 | `BST_GRP[(90·3)/256 = 1]` | choice {1,2,4} | 2 beats (index 1) |
/// | `length` | `intensity` 170 | `mapf(ix,0,255,0.04,0.40)` | 0.04–0.40 | 0.28 |
/// | `fade_beats` | `custom1` 110 | `mapf(c1,0,255,0.5,4.0)` | 0.5–4.0 | 2.01 |
/// | `loudness` | `custom2` 180 | `c2/255` | 0–1 | 0.71 |
/// | `variance` | `custom3` 10 | `mapf(c3,0,31,0.0,0.5)` | 0–0.5 | 0.16 |
/// | `downbeat_xl` | `check2` 1 | bool | off/on | on |
///
/// `custom3` is a 5-bit `0..31` field in WLED, which is why `variance`'s
/// `mapf` divides by 31 and not 255. `fade_beats` is `2.0098` exactly; the
/// plan's table rounds it to 2.0, this rounds to the two decimals the rest
/// of the family uses.
///
/// Dropped from the `@` string: `check1` "Flux assist" (fed only the mic
/// beat) and `check3` "WLED palette" (the fixture's palette is the
/// palette in rmap). There is deliberately **no brightness param** — WLED
/// has none here either; a stroke's brightness *is* the loudness at its
/// birth, which is the effect's whole idea.
const PARAMS: [ParamDesc; 6] = [
    ParamDesc {
        key: "beats_per_stroke",
        label: "Beats/stroke",
        min: 0.0,
        max: 2.0,
        default: 1.0,
        unit: "",
        choices: &["1 beat", "2 beats", "4 beats"],
    },
    ParamDesc {
        key: "length",
        label: "Length",
        min: 0.04,
        max: 0.40,
        default: 0.28,
        unit: "",
        ..ParamDesc::BASE
    },
    ParamDesc {
        key: "fade_beats",
        label: "Fade",
        min: 0.5,
        max: 4.0,
        default: 2.01,
        unit: "beats",
        ..ParamDesc::BASE
    },
    ParamDesc {
        key: "loudness",
        label: "Loudness",
        min: 0.0,
        max: 1.0,
        default: 0.71,
        unit: "",
        ..ParamDesc::BASE
    },
    ParamDesc {
        key: "variance",
        label: "Variance",
        min: 0.0,
        max: 0.5,
        default: 0.16,
        unit: "",
        ..ParamDesc::BASE
    },
    ParamDesc {
        key: "downbeat_xl",
        label: "Downbeat XL",
        min: 0.0,
        max: 1.0,
        default: 1.0,
        unit: "",
        choices: &["off", "on"],
    },
];

/// One brush stroke: a block of `len` pixels at row-local **visual**
/// position `pos` on row `row`, born at show time `born_t`, holding one
/// palette colour for its whole life.
#[derive(Debug, Clone, Copy, Default)]
struct Stroke {
    /// `EffectInput::t_secs` at birth. Age is read off the *unclamped*
    /// show clock, exactly as the C++ read `now - b.born` while clamping
    /// only the `dt` its smoothers used.
    born_t: f32,
    /// Fade duration in seconds, `fade_beats · 60/bpm` frozen at birth —
    /// a tempo change mid-fade does not stretch a stroke already drying.
    fade_s: f32,
    /// Row-local visual index of the stroke's first pixel.
    pos: u16,
    /// Length in pixels. `pos + len <= row.len` by construction.
    len: u16,
    /// Index into this frame's `rows_or_single` list.
    row: u8,
    /// Peak brightness, from the loudness at birth (× 0.85 for a
    /// companion, × 1.0 for the XL root).
    amp: f32,
    /// Palette colour, sampled once at birth and held for life.
    col: Rgb,
    active: bool,
}

/// Strokes' per-fixture state, owned by `RigRuntime` (010-T0.2).
#[derive(Default)]
pub struct StrokesState {
    /// The live pool. A spawn takes a free slot, or recycles one that is
    /// already more than [`STEAL_FADE_MIN`] through its fade, or is
    /// skipped — never popping a stroke the room can still see.
    strokes: [Stroke; NB],
    /// Level envelope, τ 250 ms: the per-stroke loudness snapshot.
    level: f32,
    /// Level baseline, τ 4 s: the "louder than the last few bars" test.
    level_slow: f32,
    /// Asymmetric render gate, τ 150 ms up / 1800 ms down. Fast attack so
    /// the wall arrives with the music, ~2 s release so living strokes
    /// finish their fade instead of being cut off in unison.
    gate_env: f32,
    /// `floor(beats)` at the previous step.
    prev_beat: i64,
    /// `false` only on the very first step: seeds [`Self::rng`] and
    /// suppresses the beat edge (WLED's `haveBeat`).
    have_edge: bool,
    /// Deterministic spawn randomness, seeded from `EffectInput::seed`
    /// once, on the first step.
    rng: Rng32,
}

pub struct Strokes;

impl StepEffect for Strokes {
    type State = StrokesState;

    fn id(&self) -> &'static str {
        "booth_strokes"
    }

    fn name(&self) -> &'static str {
        "Booth Strokes"
    }

    fn description(&self) -> &'static str {
        "Broad warm brush strokes born on the beat, drying like paint."
    }

    fn params(&self) -> &'static [ParamDesc] {
        &PARAMS
    }

    fn default_palette(&self) -> Option<&'static str> {
        Some("booth_festival")
    }

    fn step(
        &self,
        st: &mut Self::State,
        input: &EffectInput,
        params: &Params,
        palette: &Palette,
        out: &mut [Rgb],
    ) {
        let n = out.len();
        // `out` is a fresh buffer every step (`src/rig/CLAUDE.md`), and the
        // C++ drew into a `memset` scratch buffer it owned entirely.
        out.fill(Rgb(0, 0, 0));

        if !st.have_edge {
            // Seed once, never per frame, or consecutive frames draw the
            // same numbers.
            st.rng = Rng32::new(input.seed);
        }

        let group = group_beats(params.get(&PARAMS[0]));
        let len_base = params.get(&PARAMS[1]);
        let fade_beats = params.get(&PARAMS[2]);
        let loud_cpl = params.get(&PARAMS[3]);
        let len_var = params.get(&PARAMS[4]);
        let down_xl = params.get(&PARAMS[5]) >= 0.5;
        let dt = if input.dt_secs.is_finite() {
            input.dt_secs.max(0.0)
        } else {
            0.0
        };

        // ---- level envelope + asymmetric gate ---------------------------
        // `volumeSmth / 255` in WLED; rmap's `AudioBands::level` is already
        // the 0..1 fold. No audio at all reads as silence, which is the
        // documented behaviour: no strokes are ever born.
        let vol = match input.audio.map(|a| a.level) {
            Some(v) if v.is_finite() => v.clamp(0.0, 1.0),
            _ => 0.0,
        };
        st.level = ema(st.level, vol, 0.250, dt);
        st.level_slow = ema(st.level_slow, vol, 4.0, dt);
        let tgt = (st.level / GATE_FULL_LEVEL).clamp(0.0, 1.0);
        let gate_tau = if tgt > st.gate_env { 0.150 } else { 1.8 };
        st.gate_env = ema(st.gate_env, tgt, gate_tau, dt);
        // Render gate: only true silence takes the wall down.
        let egate = smootherstep(st.gate_env);
        // Spawn gate: stops INSTANTLY on silence (it reads `tgt`, not the
        // released envelope).
        let spawn_gate = smootherstep(tgt);

        let rows = rows_or_single(input, n);

        // ---- spawn ------------------------------------------------------
        // The show clock is the grid: one spawn tick per frame at most,
        // however many beats a stalled frame swallowed (`crossed` reports
        // the newest line; `crossings` would be for accounting only).
        let cur_beat = {
            let b = beats(input);
            if b.is_finite() { b.floor() as i64 } else { 0 }
        };
        // `crossed` alone already implies both of the other two terms (it
        // is silent on a fixture's first frame and cannot fire twice
        // inside one beat); they are the C++'s own edge test
        // (`st.haveBeat && curBeat != st.prevBeatInt`), kept because they
        // say what the condition means without knowing `crossed`'s
        // contract.
        let edge = st.have_edge && cur_beat != st.prev_beat && crossed(input, 1.0).is_some();
        if edge && spawn_gate > SPAWN_GATE_MIN && cur_beat.rem_euclid(group as i64) == 0 {
            let is_down = is_downbeat(cur_beat);
            let count = if is_down && down_xl {
                // Downbeat chord: 2-3 strokes across rows
                // (`2 + (hw_random8() & 1)`).
                2 + st.rng.below(2) as usize
            } else if st.level > st.level_slow * 1.3 && st.level_slow > 0.03 {
                // Energetic moment: a pair. The `level_slow` floor guards
                // near-silence, where the ratio test is meaningless.
                2
            } else {
                1
            };
            let mut used_rows: u32 = 0;
            for k in 0..count {
                spawn(
                    st,
                    &rows,
                    palette,
                    SpawnCtx {
                        t: input.t_secs,
                        bpm: input.bpm,
                        is_down,
                        lead: k == 0,
                        down_xl,
                        len_base,
                        len_var,
                        loud_cpl,
                        fade_beats,
                    },
                    &mut used_rows,
                );
            }
        }
        st.prev_beat = cur_beat;
        st.have_edge = true;

        // ---- render -----------------------------------------------------
        for s in st.strokes.iter_mut() {
            if !s.active {
                continue;
            }
            let age = (input.t_secs - s.born_t).max(0.0);
            let env = if age < ATTACK_S {
                // Eased attack, never a cut. The C++ spells the **cubic**
                // smoothstep out here rather than calling `bf_smooth`.
                smoothstep(0.0, 1.0, age / ATTACK_S)
            } else {
                let f = (age - ATTACK_S) / s.fade_s;
                if f >= 1.0 || f.is_nan() {
                    s.active = false;
                    continue;
                }
                1.0 - smootherstep(f)
            };
            // Truncated to a byte before the colour scale, as the C++ does.
            let sc = ((env * s.amp * egate).clamp(0.0, 1.0) * 255.0) as u8;
            if sc == 0 {
                continue;
            }
            let Some(row) = rows.get(s.row as usize) else {
                // Geometry changed under a living stroke (the runtime only
                // resets the slot on a pixel-count change). Retire it
                // rather than draw it somewhere it was never born.
                s.active = false;
                continue;
            };
            let c = nscale8(s.col, sc);
            let end = (s.pos as usize + s.len as usize).min(row.len);
            for local in s.pos as usize..end {
                let idx = row.buf_from_visual(local);
                // Per-channel max: strokes layer like wet paint, never
                // blow out to white.
                out[idx] = max_channel(out[idx], c);
            }
        }

        // Light soften, per row so a seam cannot bleed.
        for row in rows.iter() {
            blur1d(&mut out[row.start..row.start + row.len], BLUR_AMOUNT);
        }
        for px in out.iter_mut() {
            *px = black_floor_max(*px, BLACK_FLOOR);
        }
    }
}

/// Everything a spawn needs that is not state — grouped so the spawn
/// helper keeps a readable signature.
struct SpawnCtx {
    t: f32,
    bpm: f32,
    is_down: bool,
    /// This is the lead (`k == 0`) stroke of the chord.
    lead: bool,
    down_xl: bool,
    len_base: f32,
    len_var: f32,
    loud_cpl: f32,
    fade_beats: f32,
}

/// WLED's `spawnStroke` lambda (`FX.cpp:8291-8322`), verbatim in order of
/// its random draws — row tries, length jitter, position, colour — so a
/// seeded run replays the exact paint.
fn spawn(
    st: &mut StrokesState,
    rows: &[RowView],
    palette: &Palette,
    cx: SpawnCtx,
    used_rows: &mut u32,
) {
    // Steal-guard: recycle ONLY a near-dead stroke, else skip. Popping a
    // live one is the single most visible failure this effect has.
    let mut slot: Option<usize> = None;
    let mut best = -1.0f32;
    for (i, s) in st.strokes.iter().enumerate() {
        if !s.active {
            slot = Some(i);
            break;
        }
        let f = ((cx.t - s.born_t).max(0.0) - ATTACK_S) / s.fade_s;
        if f > STEAL_FADE_MIN && f > best {
            best = f;
            slot = Some(i);
        }
    }
    // Pool saturated -> skip this spawn, no visible pop.
    let Some(slot) = slot else { return };

    // Prefer a row not used yet this beat, so a chord spreads across rows
    // instead of stacking on one. Row choice is weighted by pixel count
    // (WLED: `rr = hw_random16(272); row = rr < 150 ? 0 : rr < 238 ? 1 : 2`).
    let mut row_idx = 0usize;
    for _ in 0..4 {
        row_idx = weighted_row(&mut st.rng, rows);
        if row_idx >= 32 || (*used_rows & (1 << row_idx)) == 0 {
            break;
        }
    }
    if row_idx < 32 {
        *used_rows |= 1 << row_idx;
    }
    let Some(row) = rows.get(row_idx) else { return };
    if row.len == 0 || row.len > u16::MAX as usize || row_idx > u8::MAX as usize {
        return;
    }

    let loud = 1.0 - cx.loud_cpl + cx.loud_cpl * (0.35 + 0.65 * (st.level * 2.5).clamp(0.0, 1.0));
    // XL applies to the LEAD stroke (the root) only; companions stay
    // normal, which is what makes the downbeat read as a chord and not as
    // three equal blocks.
    let xl = cx.is_down && cx.down_xl && cx.lead;
    let jitter = 1.0 - cx.len_var + 2.0 * cx.len_var * st.rng.unit();
    let mut lf = cx.len_base * loud * jitter;
    if xl {
        // XL stays a statement, not a wall.
        lf *= 1.35;
    }
    // Truncated, not rounded — `(uint16_t)(lf * R.len)`. The two bounds
    // are applied in the C++'s order (`if (len<3) len=3; if (len>R.len)
    // len=R.len;`) and NOT as a `clamp`: on a row shorter than 3 px the
    // floor would be above the ceiling, which `clamp` panics on and the
    // C++ resolves to `len = R.len`.
    let mut len = (lf * row.len as f32) as u16;
    if len < 3 {
        len = 3;
    }
    if len as usize > row.len {
        len = row.len as u16;
    }
    // ALWAYS fits inside its row (min 3 -> true dabs survive on the
    // 34-px row), so a stroke can never cross a seam.
    let span = row.len as u32 - len as u32 + 1;
    let pos = st.rng.below(span) as u16;

    let s = &mut st.strokes[slot];
    s.active = true;
    s.born_t = cx.t;
    s.row = row_idx as u8;
    s.len = len;
    s.pos = pos;
    s.fade_s = (cx.fade_beats * 60.0 / cx.bpm.max(1.0)).max(1e-3);
    s.amp = loud.clamp(0.0, 1.0) * if xl { 1.0 } else { 0.85 };
    // Random phase of the warm palette, held for life (LINEARBLEND, so
    // the in-between hues appear too).
    s.col = palette.sample(st.rng.unit());
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::rig::effects::booth::shared::mapf;
    use crate::rig::effects::{AudioBands, EffectRef, palettes};
    use std::collections::HashMap;

    /// The booth canvas: 272 px wired as 150 centre / 88 bottom / 34 top.
    const ROWS: [RowView; 3] = [
        RowView {
            start: 0,
            len: 150,
            reversed: false,
        },
        RowView {
            start: 150,
            len: 88,
            reversed: false,
        },
        RowView {
            start: 238,
            len: 34,
            reversed: false,
        },
    ];
    const N: usize = 272;
    const DT: f32 = 1.0 / 60.0;
    /// 120 BPM: one beat is 0.5 s, i.e. 30 frames.
    const BEAT_FRAMES: usize = 30;

    fn pal() -> &'static Palette {
        palettes::find("booth_festival").expect("builtin")
    }

    fn params(p: &[(&str, f32)]) -> HashMap<String, f32> {
        p.iter().map(|(k, v)| (k.to_string(), *v)).collect()
    }

    fn loud(level: f32) -> AudioBands {
        AudioBands {
            level,
            ..AudioBands::default()
        }
    }

    fn frame<'a>(
        t: f32,
        prev_t: f32,
        dt: f32,
        rows: &'a [RowView],
        audio: Option<&'a AudioBands>,
        seed: u64,
    ) -> EffectInput<'a> {
        EffectInput {
            t_secs: t,
            prev_t_secs: prev_t,
            dt_secs: dt,
            bpm: 120.0,
            rows,
            audio,
            seed,
            ..EffectInput::STILL
        }
    }

    /// Everything that stays fixed across a run: geometry, params, the
    /// scripted audio and the seed. One struct so the driver below keeps a
    /// signature a reader can hold in their head.
    struct Scene<'a> {
        rows: &'a [RowView],
        p: &'a HashMap<String, f32>,
        audio: Option<&'a AudioBands>,
        seed: u64,
    }

    fn scene<'a>(
        rows: &'a [RowView],
        p: &'a HashMap<String, f32>,
        audio: Option<&'a AudioBands>,
        seed: u64,
    ) -> Scene<'a> {
        Scene {
            rows,
            p,
            audio,
            seed,
        }
    }

    /// A 60 Hz driver: frame 0 has the runtime's first-frame semantics
    /// (`dt = 0`, `prev_t == t`). `each` sees the state and the output
    /// after every frame.
    fn run(
        st: &mut StrokesState,
        out: &mut [Rgb],
        frames: usize,
        sc: &Scene,
        mut each: impl FnMut(usize, f32, &StrokesState, &[Rgb]),
    ) {
        for k in 0..=frames {
            let t = k as f32 * DT;
            let (prev, dt) = if k == 0 { (t, 0.0) } else { (t - DT, DT) };
            Strokes.step(
                st,
                &frame(t, prev, dt, sc.rows, sc.audio, sc.seed),
                &Params::new(sc.p),
                pal(),
                out,
            );
            each(k, t, st, out);
        }
    }

    /// Drive the effect and hand back the final buffer, ignoring the
    /// per-frame hook.
    fn run_plain(frames: usize, sc: &Scene) -> (StrokesState, Vec<Rgb>) {
        let mut st = StrokesState::default();
        let mut out = vec![Rgb::default(); sc.rows.iter().map(|r| r.len).sum::<usize>().max(1)];
        run(&mut st, &mut out, frames, sc, |_, _, _, _| {});
        (st, out)
    }

    fn is_black(c: Rgb) -> bool {
        c == Rgb(0, 0, 0)
    }

    /// The step contract: no panic at any length, `out.len()` untouched,
    /// and rows that do not match the pixel count degrade instead of
    /// indexing past the end.
    #[test]
    fn any_length_and_no_geometry() {
        let p = params(&[]);
        let a = loud(0.5);
        for n in [0usize, 1, 60, 1000] {
            let mut st = StrokesState::default();
            let mut out = vec![Rgb(9, 9, 9); n];
            for k in 0..3 {
                let t = k as f32 * DT;
                let (prev, dt) = if k == 0 { (t, 0.0) } else { (t - DT, DT) };
                Strokes.step(
                    &mut st,
                    &frame(t, prev, dt, &[], Some(&a), 7),
                    &Params::new(&p),
                    pal(),
                    &mut out,
                );
                assert_eq!(out.len(), n, "n = {n}, step {k}");
            }
        }
        // Booth rows against a 60-px buffer: the degrade rule must kick in.
        let mut st = StrokesState::default();
        let mut out = vec![Rgb::default(); 60];
        run(
            &mut st,
            &mut out,
            3,
            &scene(&ROWS, &p, Some(&a), 7),
            |_, _, _, _| {},
        );
        assert_eq!(out.len(), 60);
    }

    /// Same seed, same paint; a different seed paints differently. (Pool
    /// churn over four beats is more than enough to separate two seeds.)
    #[test]
    fn deterministic_per_seed() {
        let p = params(&[]);
        let a = loud(0.5);
        let frames = 4 * BEAT_FRAMES + 5;
        let (_, one) = run_plain(frames, &scene(&ROWS, &p, Some(&a), 1));
        let (_, again) = run_plain(frames, &scene(&ROWS, &p, Some(&a), 1));
        assert_eq!(one, again, "same seed must replay exactly");
        let (_, other) = run_plain(frames, &scene(&ROWS, &p, Some(&a), 2));
        assert_ne!(one, other, "a different seed must paint differently");
    }

    /// **The** structural invariant: a stroke lives wholly inside one row.
    /// Checked twice — on the state (`pos + len <= row.len`, and every
    /// buffer index it writes inside that row), and on the picture (every
    /// maximal run of lit pixels contained in a single row), because
    /// `blur1d` runs per row and so cannot carry light across a seam
    /// either.
    #[test]
    fn a_stroke_never_crosses_a_row_seam() {
        let p = params(&[]);
        let a = loud(0.5);
        let mut st = StrokesState::default();
        let mut out = vec![Rgb::default(); N];
        let mut lit_runs = 0usize;
        run(
            &mut st,
            &mut out,
            8 * BEAT_FRAMES,
            &scene(&ROWS, &p, Some(&a), 11),
            |k, _, st, out| {
                for s in st.strokes.iter().filter(|s| s.active) {
                    let row = &ROWS[s.row as usize];
                    assert!(
                        s.pos as usize + s.len as usize <= row.len,
                        "frame {k}: stroke {s:?} runs past row {row:?}"
                    );
                    for local in s.pos as usize..s.pos as usize + s.len as usize {
                        let idx = row.buf_from_visual(local);
                        assert!(
                            idx >= row.start && idx < row.start + row.len,
                            "frame {k}: stroke {s:?} writes {idx}, outside row {row:?}"
                        );
                    }
                }
                // Picture-level: no lit run straddles a seam.
                let mut i = 0;
                while i < out.len() {
                    if is_black(out[i]) {
                        i += 1;
                        continue;
                    }
                    let start = i;
                    while i < out.len() && !is_black(out[i]) {
                        i += 1;
                    }
                    let row = ROWS
                        .iter()
                        .find(|r| start >= r.start && start < r.start + r.len)
                        .expect("every pixel is in a row");
                    assert!(
                        i <= row.start + row.len,
                        "frame {k}: lit run {start}..{i} crosses the seam at {}",
                        row.start + row.len
                    );
                    lit_runs += 1;
                }
            },
        );
        assert!(lit_runs > 0, "the test never actually painted anything");
    }

    /// Strokes are born only on a frame that crossed a beat line whose
    /// index is a multiple of the group, and never more than three at a
    /// time.
    #[test]
    fn spawns_only_on_group_beat_crossings() {
        let a = loud(0.5);
        for (choice, group) in [(0.0f32, 1i64), (1.0, 2), (2.0, 4)] {
            let p = params(&[("beats_per_stroke", choice)]);
            let mut st = StrokesState::default();
            let mut out = vec![Rgb::default(); N];
            let mut spawn_frames = 0usize;
            run(
                &mut st,
                &mut out,
                8 * BEAT_FRAMES,
                &scene(&ROWS, &p, Some(&a), 3),
                |k, t, st, _| {
                    let born = st
                        .strokes
                        .iter()
                        .filter(|s| s.active && s.born_t == t)
                        .count();
                    if born == 0 {
                        return;
                    }
                    spawn_frames += 1;
                    assert!(born <= 3, "frame {k}: {born} strokes at once");
                    // The frame must have crossed a beat line...
                    let (prev, now) = ((k - 1) as f32 * DT * 2.0, k as f32 * DT * 2.0);
                    let line = now.floor();
                    assert!(
                        k > 0 && line > prev,
                        "frame {k}: spawned without crossing a beat"
                    );
                    // ...and that line must sit on the group grid.
                    assert_eq!(
                        (line as i64).rem_euclid(group),
                        0,
                        "frame {k}: beat {line} is not a multiple of {group}"
                    );
                },
            );
            assert!(spawn_frames > 0, "group {group}: nothing ever spawned");
        }
    }

    /// With `downbeat_xl` on, a downbeat lands a chord of 2-3 across
    /// *different* rows; off, a downbeat is a single stroke like any other
    /// beat (the loudness pair rule needs a rising level, which a constant
    /// one does not provide once `level_slow` has caught up).
    #[test]
    fn downbeat_chords_spread_across_rows() {
        let a = loud(0.5);
        let run_and_collect = |xl: f32| {
            let p = params(&[("downbeat_xl", xl), ("beats_per_stroke", 0.0)]);
            let mut st = StrokesState::default();
            let mut out = vec![Rgb::default(); N];
            // (beat index, strokes born, distinct rows)
            let mut events: Vec<(i64, usize, usize)> = Vec::new();
            run(
                &mut st,
                &mut out,
                16 * BEAT_FRAMES,
                &scene(&ROWS, &p, Some(&a), 5),
                |_, t, st, _| {
                    let born: Vec<&Stroke> = st
                        .strokes
                        .iter()
                        .filter(|s| s.active && s.born_t == t)
                        .collect();
                    if born.is_empty() {
                        return;
                    }
                    let mut rows: Vec<u8> = born.iter().map(|s| s.row).collect();
                    rows.sort_unstable();
                    rows.dedup();
                    events.push(((t * 2.0).floor() as i64, born.len(), rows.len()));
                },
            );
            events
        };

        let on = run_and_collect(1.0);
        let downs: Vec<_> = on.iter().filter(|e| is_downbeat(e.0)).collect();
        let others: Vec<_> = on.iter().filter(|e| !is_downbeat(e.0)).collect();
        assert!(!downs.is_empty() && !others.is_empty());
        assert!(
            downs.iter().all(|e| (2..=3).contains(&e.1)),
            "a downbeat chord is 2-3 strokes: {downs:?}"
        );
        assert!(
            downs.iter().any(|e| e.2 >= 2),
            "a chord should reach more than one row: {downs:?}"
        );
        assert!(
            others.iter().all(|e| e.1 <= 2),
            "a non-downbeat is one stroke, two under the loudness rule: {others:?}"
        );
        // Steady loudness: `level` sits on `level_slow`, so the pair rule
        // never fires and every non-downbeat is a single stroke.
        // `level` starts at 0 and overshoots `level_slow` for the first
        // few seconds, so the pair rule does fire early; once the 4 s
        // baseline has caught up a steady level settles to single strokes.
        assert!(
            others.iter().rev().take(3).all(|e| e.1 == 1),
            "steady level should settle to single strokes: {others:?}"
        );

        let off = run_and_collect(0.0);
        assert!(
            off.iter().all(|e| e.1 <= 2),
            "without XL a downbeat is not a chord: {off:?}"
        );
    }

    /// The steal-guard: a spawn may recycle a slot only when the stroke in
    /// it is more than 75 % through its fade, otherwise the spawn is
    /// skipped. Checked live (nothing young ever vanishes over 12 beats of
    /// a saturated pool) and directly (a hand-filled pool of young strokes
    /// refuses a spawn, the same pool aged past the threshold accepts one).
    #[test]
    fn steal_guard_never_recycles_a_young_stroke() {
        // Beats/stroke 1 and a long fade, so all 14 slots fill before any
        // of them is anywhere near dead.
        let p = params(&[("beats_per_stroke", 0.0), ("fade_beats", 4.0)]);
        let a = loud(0.5);
        let mut st = StrokesState::default();
        let mut out = vec![Rgb::default(); N];
        let mut prev: [Stroke; NB] = [Stroke::default(); NB];
        let mut replaced = 0usize;
        let mut peak_alive = 0usize;
        run(
            &mut st,
            &mut out,
            12 * BEAT_FRAMES,
            &scene(&ROWS, &p, Some(&a), 13),
            |k, t, st, _| {
                for (i, (was, now)) in prev.iter().zip(st.strokes.iter()).enumerate() {
                    // A slot the spawner wrote this frame.
                    if !(now.active && now.born_t == t && was.active && was.born_t != t) {
                        continue;
                    }
                    replaced += 1;
                    let f = ((t - was.born_t).max(0.0) - ATTACK_S) / was.fade_s;
                    assert!(
                        f > STEAL_FADE_MIN,
                        "frame {k}: slot {i} recycled at fade fraction {f}"
                    );
                }
                prev = st.strokes;
                peak_alive = peak_alive.max(st.strokes.iter().filter(|s| s.active).count());
            },
        );
        // Finding, not an accident: at the **widest** settings the pool is
        // never saturated. A stroke lives `fade_beats + 0.05 s` and the
        // spawner adds at most ~1.5 per beat, so the steady population is
        // `4 · 1.5 ≈ 6` of the 14 slots — the headroom the C++'s `NB = 14`
        // comment claims. Recycling therefore happens from the *free* list
        // in normal use and the guard is exercised directly below.
        assert!(
            peak_alive < NB,
            "the widest settings should still leave pool headroom: {peak_alive}/{NB}"
        );
        assert_eq!(
            replaced, 0,
            "with headroom left, a spawn takes a free slot, never a live one"
        );

        // Direct: a pool of young strokes refuses the spawn outright.
        let ctx = || SpawnCtx {
            t: 10.0,
            bpm: 120.0,
            is_down: true,
            lead: true,
            down_xl: true,
            len_base: 0.28,
            len_var: 0.16,
            loud_cpl: 0.71,
            fade_beats: 2.0,
        };
        let young = Stroke {
            born_t: 10.0 - 0.2,
            fade_s: 2.0,
            pos: 0,
            len: 5,
            row: 0,
            amp: 1.0,
            col: Rgb(200, 150, 60),
            active: true,
        };
        let mut st = StrokesState {
            rng: Rng32::new(99),
            level: 0.5,
            gate_env: 1.0,
            strokes: [young; NB],
            ..StrokesState::default()
        };
        let before = st.strokes;
        let mut used = 0u32;
        spawn(&mut st, &ROWS, pal(), ctx(), &mut used);
        for (i, (a, b)) in before.iter().zip(st.strokes.iter()).enumerate() {
            assert_eq!(a.born_t, b.born_t, "slot {i} was recycled while young");
        }
        assert_eq!(used, 0, "a skipped spawn must not claim a row either");

        // ...and lets a properly dead one go: age past ATK + 0.75 * fade.
        for s in st.strokes.iter_mut() {
            s.born_t = 10.0 - (ATTACK_S + 0.9 * 2.0);
        }
        spawn(&mut st, &ROWS, pal(), ctx(), &mut used);
        assert!(
            st.strokes.iter().any(|s| s.born_t == 10.0),
            "a stroke past 75 % of its fade should be recyclable"
        );
        assert_ne!(used, 0, "an accepted spawn claims its row");
    }

    /// 50 ms attack at 60 Hz: the frame a stroke is born it is below full,
    /// and it climbs over the next three frames. Measured on the stroke's
    /// own peak pixel so `blur1d` and neighbouring strokes cannot muddy it.
    #[test]
    fn attack_is_an_ease_not_a_cut() {
        let p = params(&[("beats_per_stroke", 0.0)]);
        let a = loud(0.5);
        let mut st = StrokesState::default();
        let mut out = vec![Rgb::default(); N];
        let mut series: Option<(usize, Vec<u8>)> = None;
        run(
            &mut st,
            &mut out,
            6 * BEAT_FRAMES,
            &scene(&ROWS, &p, Some(&a), 21),
            |_, t, st, out| {
                match series {
                    None => {
                        let born = st.strokes.iter().find(|s| s.active && s.born_t == t);
                        if let Some(s) = born {
                            // Centre pixel of a freshly born stroke.
                            let row = &ROWS[s.row as usize];
                            let idx = row.buf_from_visual(s.pos as usize + s.len as usize / 2);
                            series = Some((idx, vec![out[idx].0]));
                        }
                    }
                    Some((idx, ref mut v)) => {
                        if v.len() < 4 {
                            v.push(out[idx].0);
                        }
                    }
                }
            },
        );
        let (_, v) = series.expect("a stroke should have been born");
        assert_eq!(v.len(), 4);
        // Frame 0 of a 50 ms attack at 60 Hz is age 0 -> exactly black.
        assert_eq!(v[0], 0, "the attack starts from zero, never a cut: {v:?}");
        assert!(
            v[1] > v[0] && v[2] > v[1],
            "the attack must climb over the next frames: {v:?}"
        );
        // 50 ms is three 16.7 ms frames, so it is at full by frame 3 and
        // the fade has barely started.
        assert!(v[3] > 100, "and reach a real brightness: {v:?}");
    }

    /// Silence: no new strokes, the living ones finish their fades, the
    /// ~1.8 s gate release runs out, and the wall reaches **exact** black.
    #[test]
    fn silence_ends_in_exact_black() {
        let p = params(&[("beats_per_stroke", 0.0), ("fade_beats", 2.0)]);
        let a = loud(0.5);
        let mut st = StrokesState::default();
        let mut out = vec![Rgb::default(); N];
        run(
            &mut st,
            &mut out,
            8 * BEAT_FRAMES,
            &scene(&ROWS, &p, Some(&a), 17),
            |_, _, _, _| {},
        );
        assert!(out.iter().any(|c| !is_black(*c)), "nothing was painted");

        // Mute. fade (2 beats = 1 s) + 1.8 s release, generously covered.
        let t0 = 8.0 * BEAT_FRAMES as f32 * DT;
        let quiet = loud(0.0);
        for k in 1..=(60 * 5) {
            let t = t0 + k as f32 * DT;
            Strokes.step(
                &mut st,
                &frame(t, t - DT, DT, &ROWS, Some(&quiet), 17),
                &Params::new(&p),
                pal(),
                &mut out,
            );
        }
        assert!(
            out.iter().copied().all(is_black),
            "silence must end in exact black: {:?}",
            out.iter().find(|c| !is_black(**c))
        );
        assert!(
            st.strokes.iter().all(|s| !s.active),
            "and the pool must have drained"
        );
    }

    /// No audio at all is silence by design — this child goes dark rather
    /// than idling, and the director owns the never-dark case.
    #[test]
    fn no_audio_means_no_strokes() {
        let p = params(&[("beats_per_stroke", 0.0)]);
        let (st, out) = run_plain(8 * BEAT_FRAMES, &scene(&ROWS, &p, None, 4));
        assert!(st.strokes.iter().all(|s| !s.active));
        assert!(out.iter().copied().all(is_black));
    }

    /// The booth stays warm: on `booth_festival` blue never runs away from
    /// red. Same shape as Aurora's pin — the palette's purple whisper
    /// (entry 14, 150/55/175) is the only cool stop and must stay a
    /// whisper.
    #[test]
    fn warm_only_on_booth_festival() {
        let p = params(&[("beats_per_stroke", 0.0)]);
        let a = loud(0.6);
        let mut st = StrokesState::default();
        let mut out = vec![Rgb::default(); N];
        run(
            &mut st,
            &mut out,
            32 * BEAT_FRAMES,
            &scene(&ROWS, &p, Some(&a), 23),
            |k, _, _, out| {
                for c in out {
                    assert!(
                        c.2 as f32 <= 1.25 * c.0 as f32 + 1.0,
                        "frame {k}: blue ran away from red at {c:?}"
                    );
                }
            },
        );
        assert!(out.iter().any(|c| c.0 > 100), "and it must actually light");
    }

    #[test]
    fn group_choices_are_one_two_four() {
        assert_eq!(group_beats(0.0), 1.0);
        assert_eq!(group_beats(1.0), 2.0);
        assert_eq!(group_beats(2.0), 4.0);
        assert_eq!(group_beats(-3.0), 1.0);
        assert_eq!(group_beats(99.0), 4.0);
        assert_eq!(group_beats(f32::NAN), 1.0);
        assert_eq!(PARAMS[0].choices.len(), GRP.len());
        // WLED's default slider `sx = 90` picks index 1 -> 2 beats.
        assert_eq!((90u16 * 3 / 256) as usize, 1);
        assert_eq!(PARAMS[0].default, 1.0);
        // And the rest of the `@` string's defaults, recomputed here so a
        // typo in the table above cannot survive.
        assert!((PARAMS[1].default - mapf(170.0, 0.0, 255.0, 0.04, 0.40)).abs() < 5e-3);
        assert!((PARAMS[2].default - mapf(110.0, 0.0, 255.0, 0.5, 4.0)).abs() < 5e-3);
        assert!((PARAMS[3].default - 180.0 / 255.0).abs() < 5e-3);
        assert!((PARAMS[4].default - mapf(10.0, 0.0, 31.0, 0.0, 0.5)).abs() < 5e-3);
    }

    #[test]
    fn registered_as_a_stateful_effect() {
        let e = crate::rig::effects::find("booth_strokes").expect("registered");
        assert!(matches!(e, EffectRef::Stateful(_)));
        assert!(e.is_stateful());
        assert_eq!(e.default_palette(), Some("booth_festival"));
        assert_eq!(e.params().len(), PARAMS.len());
        for d in e.params() {
            assert!(d.min <= d.default && d.default <= d.max, "{}", d.key);
        }
    }
}
