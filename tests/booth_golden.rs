//! 010-T2.3a — time × pixel goldens for the six booth ring children.
//!
//! Ungated (no `gpu-tests`), so every `make test` pins what the booth family
//! actually draws. Each child runs on **one 272-px `FixtureKind::Rows`
//! fixture** (`booth_rows()`: 150 centre / 88 bottom / 34 top, wire order)
//! through the *real* [`RigRuntime::tick`] — placement → `pixel_positions` →
//! `RowView`s → state slot → `step` — for **16 beats at 124 BPM at 60 Hz**
//! (465 frames, `ceil(16 · 60/124 · 60)`).
//!
//! The image is **time × pixel**: width 272 = pixel index in *wire* order,
//! height 465 = one row per frame, row `f` = frame `f`'s colours, alpha 255.
//! A vertical stripe is therefore a pixel that stays lit; a diagonal is
//! something travelling along the strip; the three rows of the booth appear
//! as the bands `0..150`, `150..238`, `238..272`.
//!
//! ## The scripted audio track (`audio_at`)
//!
//! One pure function of the frame index — no detector, no FFT, nothing
//! wall-clocked, so the picture is reproducible on any machine:
//!
//! | frames | what |
//! |---|---|
//! | `0..120` (0.0–2.0 s) | **silence**: `audio: None` |
//! | `120..300` (2.0–5.0 s) | **groove**: `level`/`level_slow` 0.35, low-weighted band table, `flux_norm` 1.0, `kick` true for the first 3 frames of every beat, `kick_seq` +1 per beat |
//! | `300..320` (5.0–5.33 s) | **drop**: `level` 0.9, `level_slow` still 0.35, `flux_norm` 3.0, `bass_env` 0.8, one `onset_seq` increment at frame 300 |
//! | `320..465` | **groove** again |
//!
//! `level_slow` is held flat rather than smoothed: it is the "last few bars"
//! reference the drop gates gate against, and holding it makes the drop a
//! clean `level > 1.5 · level_slow` crossing at a known frame. The effects
//! run their own envelopes over `level` anyway (Embers 400 ms / 4 s, Strokes
//! 250 ms / 4 s, Riser 500 ms / 3 s), so the shapes in the image are theirs.
//!
//! Rewrite the baselines with:
//!
//! ```text
//! UPDATE_GOLDEN=1 cargo nextest run --test booth_golden
//! ```
//!
//! ## The Riser climb (`booth_riser_build`, 010-T2.3b)
//!
//! One extra run, because the 16-beat track above cannot show what Riser is
//! *for*: its default phrase is 8 bars = 32 beats, so `booth_riser.png`
//! catches the first half of one climb and never a boundary. The build
//! golden sets `phrase_bars` to "4 bars" (16 beats) and runs **20 beats**
//! (581 frames) on the same scripted audio — so the whole climb, the
//! warm-white bloom on the "1" at beat 16 and the release tail that covers
//! the collapse are all inside the image, with a bar of the next rest field
//! after it.
//!
//! Directors (`010-T2.1` / `T2.2b`) deliberately have **no** pixel golden
//! yet — their mode machine hangs on thresholds that still need the 8-band
//! bench retune (plan §B), so a golden would churn on every tuning commit.
//! They are covered by structural tests instead.

use std::path::Path;

use image::{ImageBuffer, Rgba};
use rmap::modulators::{ModParams, Modulator};
use rmap::rig::color::Rgb;
use rmap::rig::effects::{AudioBands, EffectInput};
use rmap::rig::runtime::RigRuntime;
use rmap::rig::schema::{
    FixtureContent, FixtureKind, Patch, Placement, Rig, RigFixture, RigFixtureId, Transfer,
};

/// The booth wire: 150 + 88 + 34.
const PX: usize = 272;
const BPM: f32 = 124.0;
const FPS: u32 = 60;
/// `ceil(16 beats · 60/124 s · 60 fps)` in integer arithmetic.
const FRAMES: usize = (16usize * 60 * 60).div_ceil(124);
/// 010-T2.3b: the Riser build golden runs 20 beats, so a 4-bar phrase
/// boundary (beat 16) and the bar of release after it both fit. 581 frames.
const BUILD_FRAMES: usize = (20usize * 60 * 60).div_ceil(124);

const SILENCE_END: usize = 120;
const DROP_START: usize = 300;
const DROP_END: usize = 320;

/// Low-weighted table whose mean (= `AudioBands::level`) is exactly 0.35.
const GROOVE_BANDS: [f32; 8] = [0.60, 0.50, 0.42, 0.36, 0.30, 0.25, 0.20, 0.17];
/// Same shape lifted to a mean of 0.9 for the drop.
const DROP_BANDS: [f32; 8] = [1.00, 0.98, 0.95, 0.92, 0.90, 0.85, 0.80, 0.80];

/// The six ring children. The golden file is `tests/golden/<id>.png`, so
/// `booth_core` lands as `booth_core.png`.
const CHILDREN: [&str; 6] = [
    "booth_aurora",
    "booth_comet",
    "booth_embers",
    "booth_strokes",
    "booth_riser",
    "booth_core",
];

/// Whole beats elapsed at `frame`, floored — the script's beat counter.
/// Integer math (`frame · bpm / (60 · fps)`) so it cannot drift.
fn beat_index(frame: usize) -> u32 {
    (frame as u32 * 124) / (60 * FPS)
}

/// The scripted track. See the module docs for the table.
fn audio_at(frame: usize) -> Option<AudioBands> {
    if frame < SILENCE_END {
        return None;
    }
    let drop = (DROP_START..DROP_END).contains(&frame);
    let table = if drop { DROP_BANDS } else { GROOVE_BANDS };
    // `from_fft_bands` derives low/mid/high/level from the table, so the
    // fold the effects read can never disagree with the bands themselves.
    let mut a = AudioBands::from_fft_bands(&table);
    a.level_slow = 0.35;
    a.flux_norm = if drop { 3.0 } else { 1.0 };
    a.bass_flux_norm = a.flux_norm;
    a.bass_env = if drop { 0.8 } else { 0.30 };
    a.bass_base = 0.20;
    // The first 3 frames of every beat, exactly (units of 1/3600 beat).
    a.kick = (frame as u32 * 124) % (60 * FPS) < 3 * 124;
    a.kick_seq = beat_index(frame);
    a.onset_seq = u32::from(frame >= DROP_START);
    Some(a)
}

/// One booth fixture running `effect_id` with `params`, over the effect's
/// own default palette. Everything but `params` is the same for every run,
/// so two runs of one effect differ exactly where their params do.
fn booth_rig_with(effect_id: &str, params: ModParams) -> Rig {
    let palette = rmap::rig::effects::find(effect_id)
        .unwrap_or_else(|| panic!("{effect_id} is not registered"))
        .default_palette()
        .unwrap_or_else(|| panic!("{effect_id} has no default palette"));
    Rig {
        universes: vec![],
        fixtures: vec![RigFixture {
            id: RigFixtureId(1),
            name: "booth".into(),
            kind: FixtureKind::booth_rows(),
            // Identity gamma: the golden reads `FixturePixels.colors`, but
            // pinning the transfer keeps the fixture honest if a future
            // variant of this test ever looks at packed bytes
            // (`src/rig/CLAUDE.md`: mid-range bytes must pin `LEGACY`).
            patch: Patch {
                transfer: Transfer::LEGACY,
                ..Default::default()
            },
            placement: Placement {
                pos: [0.5, 0.5],
                size: [0.9, 0.3],
                rotation_deg: 0.0,
            },
            content: FixtureContent::Effect {
                effect_id: effect_id.into(),
                params,
                palette: palette.into(),
            },
            enabled: true,
        }],
    }
}

/// One booth fixture running `effect_id` at its default params and palette.
fn booth_rig(effect_id: &str) -> Rig {
    booth_rig_with(effect_id, ModParams::default())
}

/// Run `frames` frames of the scripted track against `rig` and return the
/// colours frame by frame. `label` only names the fixture in assertions.
fn run_rig(rig: &Rig, frames: usize, label: &str) -> Vec<Vec<Rgb>> {
    let mut rt = RigRuntime::new();
    let mut out = Vec::with_capacity(frames);
    for f in 0..frames {
        let t = f as f32 / FPS as f32;
        let beats = t * BPM / 60.0;
        let audio = audio_at(f);
        let input = EffectInput {
            t_secs: t,
            beat_phase: beats.fract(),
            // 4/4, matching `clock::bar_index` and `tick_rig`.
            bar_phase: (beats / 4.0).fract(),
            bpm: BPM,
            audio: audio.as_ref(),
            // The runtime re-seeds per fixture and overrides
            // `dt_secs`/`prev_t_secs` from the state slot; these are what a
            // 60 Hz host hands it.
            seed: 0,
            dt_secs: if f == 0 { 0.0 } else { 1.0 / FPS as f32 },
            prev_t_secs: if f == 0 {
                t
            } else {
                (f - 1) as f32 / FPS as f32
            },
            ..EffectInput::STILL
        };
        let frame = rt.tick(rig, &input, None);
        let colors = &frame.fixtures[0].colors;
        assert_eq!(colors.len(), PX, "{label}: booth fixture is 272 px");
        out.push(colors.clone());
    }
    out
}

/// Run the whole 465-frame track at `effect_id`'s defaults.
fn run(effect_id: &str) -> Vec<Vec<Rgb>> {
    run_rig(&booth_rig(effect_id), FRAMES, effect_id)
}

/// Flatten the run into a time × pixel RGBA8 image.
fn to_image(frames: &[Vec<Rgb>]) -> Vec<u8> {
    let mut img = vec![0u8; PX * frames.len() * 4];
    for (f, row) in frames.iter().enumerate() {
        for (i, c) in row.iter().enumerate() {
            let o = (f * PX + i) * 4;
            img[o..o + 4].copy_from_slice(&[c.0, c.1, c.2, 255]);
        }
    }
    img
}

/// Compare (or rewrite) one child's baseline. Same conventions as
/// `tests/pattern_golden.rs`: tolerance 2, `.actual.png` on failure.
fn check_golden(effect_id: &str) {
    check_image(effect_id, &run(effect_id));
}

/// Compare (or rewrite) `tests/golden/<name>.png` against an already-run
/// track. Split from [`check_golden`] so a run with non-default params can
/// land in its own baseline without a second copy of the compare.
fn check_image(name: &str, frames: &[Vec<Rgb>]) {
    let got = to_image(frames);
    let path = format!("tests/golden/{name}.png");
    let (w, h) = (PX as u32, frames.len() as u32);
    if std::env::var("UPDATE_GOLDEN").as_deref() == Ok("1") {
        let img: ImageBuffer<Rgba<u8>, Vec<u8>> = ImageBuffer::from_raw(w, h, got).unwrap();
        img.save(&path).expect("write golden");
        eprintln!("UPDATE_GOLDEN=1: wrote {path}");
        return;
    }
    let golden = image::open(&path)
        .unwrap_or_else(|e| panic!("open {path}: {e} — run once with UPDATE_GOLDEN=1"))
        .to_rgba8();
    assert_eq!((golden.width(), golden.height()), (w, h), "{path}: size");
    let max = golden
        .as_raw()
        .iter()
        .zip(&got)
        .map(|(a, b)| a.abs_diff(*b))
        .max()
        .unwrap_or(0);
    if max > 2 {
        let actual = format!("{path}.actual.png");
        let img: ImageBuffer<Rgba<u8>, Vec<u8>> = ImageBuffer::from_raw(w, h, got).unwrap();
        img.save(Path::new(&actual)).ok();
        panic!("{path}: max channel diff {max} > 2; wrote {actual}");
    }
}

fn any_lit(frames: &[Vec<Rgb>]) -> bool {
    frames
        .iter()
        .flatten()
        .any(|c| c.0 > 0 || c.1 > 0 || c.2 > 0)
}

/// Is the silent lead-in (`audio: None`, frames 0..120) fully black?
fn silence_is_black(frames: &[Vec<Rgb>]) -> bool {
    frames[..SILENCE_END]
        .iter()
        .flatten()
        .all(|c| *c == Rgb(0, 0, 0))
}

// ---------------------------------------------------------------------------
// Goldens — one test per child, so a failure names the effect.
// ---------------------------------------------------------------------------

#[test]
fn booth_aurora_golden() {
    check_golden("booth_aurora");
}

#[test]
fn booth_comet_golden() {
    check_golden("booth_comet");
}

#[test]
fn booth_embers_golden() {
    check_golden("booth_embers");
}

#[test]
fn booth_strokes_golden() {
    check_golden("booth_strokes");
}

#[test]
fn booth_riser_golden() {
    check_golden("booth_riser");
}

#[test]
fn booth_core_golden() {
    check_golden("booth_core");
}

// ---------------------------------------------------------------------------
// 010-T2.3b — the Riser climb, which the 16-beat track cannot show.
// ---------------------------------------------------------------------------

/// The first frame at or after `beat` on the 124 BPM / 60 Hz grid.
fn frame_at_beat(beat: usize) -> usize {
    (beat * 60 * 60).div_ceil(124)
}

/// The pixel just right of row 0's exact centre (149/2 = 74.5), which is
/// where Riser's centre-out fill is brightest and where the boundary bloom
/// lands hardest.
const ROW0_CENTRE: usize = 75;

/// Riser over a **4-bar** phrase for 20 beats.
///
/// `phrase_bars` is a choice param (`["4 bars", "8 bars", "16 bars"]`), so
/// its value is the index: `0.0` = 4 bars. The default is `1.0` = 8 bars =
/// 32 beats, which is why the 16-beat track never reaches a boundary.
fn riser_build_run() -> Vec<Vec<Rgb>> {
    // `modulators::statics` is `#[cfg(test)]`, i.e. crate-internal — an
    // integration test builds the one `Static` modulator by hand.
    let params: ModParams = [("phrase_bars".to_string(), Modulator::Static(0.0))]
        .into_iter()
        .collect();
    let rig = booth_rig_with("booth_riser", params);
    run_rig(&rig, BUILD_FRAMES, "booth_riser_build")
}

#[test]
fn booth_riser_build_golden() {
    check_image("booth_riser_build", &riser_build_run());
}

/// The two things the build golden exists to prove, asserted without
/// reading the PNG: the climb gets brighter on its way to the "1", and the
/// "1" itself fires a warm-*white* bloom.
#[test]
fn riser_build_climbs_and_blooms() {
    let frames = riser_build_run();
    let boundary = frame_at_beat(16);
    let px = |f: usize| frames[f][ROW0_CENTRE];
    let sum = |c: Rgb| c.0 as u32 + c.1 as u32 + c.2 as u32;
    let white = |c: Rgb| c.0.min(c.1).min(c.2);

    // The climb: the last frame before the boundary against the same pixel
    // eight beats (two bars) earlier, halfway up the build.
    let (early, late) = (frame_at_beat(8), boundary - 1);
    assert!(
        sum(px(late)) > sum(px(early)),
        "row 0 centre must climb into the boundary: frame {early} {:?} -> frame {late} {:?}",
        px(early),
        px(late)
    );

    // The bloom: warm *white* is the tell. The rest of the frame is palette
    // amber, whose blue channel is low, so `min(r,g,b)` rising is the bloom
    // and nothing else.
    let before = frame_at_beat(14);
    assert!(
        white(px(boundary)) > white(px(before)),
        "the '1' must bloom warm-white: frame {before} {:?} -> frame {boundary} {:?}",
        px(before),
        px(boundary)
    );
}

// ---------------------------------------------------------------------------
// Sanity — independent of the stored PNGs, so a stale baseline can never
// make these pass and a rewrite can never launder a regression into them.
// ---------------------------------------------------------------------------

/// Every child draws *something* over the 16 beats. Cheap, but it is the one
/// assertion a silently-broken port would fail first.
#[test]
fn every_child_lights_up() {
    for id in CHILDREN {
        assert!(any_lit(&run(id)), "{id}: the whole run is black");
    }
}

/// Aurora is generative — it has no audio gate at all, so it glows through
/// the silent lead-in.
#[test]
fn aurora_glows_in_silence() {
    assert!(!silence_is_black(&run("booth_aurora")));
}

/// Comet reads no audio whatsoever (the mic beat it used to follow is gone);
/// it sweeps on the show clock's grid alone.
#[test]
fn comet_runs_on_the_grid_in_silence() {
    assert!(!silence_is_black(&run("booth_comet")));
}

/// Core pulses on every beat crossing; without audio the amplitude falls back
/// to the `0.45` floor of `0.45 + 0.55 · bass`, which is not black.
#[test]
fn core_pumps_on_the_grid_in_silence() {
    assert!(!silence_is_black(&run("booth_core")));
}

/// Riser's rest field breathes at its default `rest_level`, silence or not.
#[test]
fn riser_breathes_in_silence() {
    assert!(!silence_is_black(&run("booth_riser")));
}

/// Embers only spawns from audio: no music, no sparks. (The state starts
/// empty, so there is nothing left over to decay either.)
#[test]
fn embers_is_black_in_silence() {
    assert!(silence_is_black(&run("booth_embers")));
}

/// Strokes is gated on loudness the same way — a silent room stays dark.
#[test]
fn strokes_is_black_in_silence() {
    assert!(silence_is_black(&run("booth_strokes")));
}
