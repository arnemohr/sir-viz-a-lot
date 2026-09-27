//! The curated palettes (spec §5.2) plus `Palette::custom` for
//! user-authored ones. Built once behind a `LazyLock` since `Palette` owns
//! a `Vec` and can't be a `const`/`static` value directly.
//!
//! The last three (`booth_*`, 010-T0.6) are ports of the WLED booth
//! firmware's `CRGBPalette16`s rather than designed-here ramps — see the
//! comment on each.

use std::sync::LazyLock;

use super::Palette;
use crate::rig::color::Rgb;

static BUILTIN: LazyLock<Vec<Palette>> = LazyLock::new(|| {
    vec![
        // Full-hue sweep — the default palette (`FixtureContent`'s
        // `default_palette()`), also `find`'s fallback target.
        Palette::new(
            "spectrum",
            "Spectrum",
            vec![
                (0.0 / 6.0, Rgb(255, 0, 0)),
                (1.0 / 6.0, Rgb(255, 255, 0)),
                (2.0 / 6.0, Rgb(0, 255, 0)),
                (3.0 / 6.0, Rgb(0, 255, 255)),
                (4.0 / 6.0, Rgb(0, 0, 255)),
                (5.0 / 6.0, Rgb(255, 0, 255)),
            ],
        ),
        // Warm fire: black -> deep red -> orange -> yellow.
        Palette::new(
            "ember",
            "Ember",
            vec![
                (0.0, Rgb(10, 0, 0)),
                (0.35, Rgb(160, 20, 0)),
                (0.65, Rgb(255, 100, 0)),
                (1.0, Rgb(255, 220, 80)),
            ],
        ),
        // Cool: deep blue -> cyan -> near-white.
        Palette::new(
            "ice",
            "Ice",
            vec![
                (0.0, Rgb(0, 10, 40)),
                (0.5, Rgb(30, 140, 220)),
                (1.0, Rgb(220, 250, 255)),
            ],
        ),
        // Dark green -> lime -> yellow-green.
        Palette::new(
            "forest",
            "Forest",
            vec![
                (0.0, Rgb(5, 30, 10)),
                (0.5, Rgb(40, 140, 40)),
                (1.0, Rgb(170, 220, 60)),
            ],
        ),
        // Magenta -> pink -> gold.
        Palette::new(
            "magenta_gold",
            "Magenta Gold",
            vec![
                (0.0, Rgb(160, 0, 120)),
                (0.5, Rgb(230, 60, 160)),
                (1.0, Rgb(255, 200, 60)),
            ],
        ),
        // Navy -> teal -> aqua -> foam white.
        Palette::new(
            "ocean",
            "Ocean",
            vec![
                (0.0, Rgb(0, 20, 60)),
                (0.4, Rgb(0, 90, 120)),
                (0.75, Rgb(0, 200, 190)),
                (1.0, Rgb(210, 255, 245)),
            ],
        ),
        // Deep purple -> orange -> pink -> pale yellow.
        Palette::new(
            "sunset",
            "Sunset",
            vec![
                (0.0, Rgb(40, 10, 60)),
                (0.35, Rgb(200, 40, 60)),
                (0.7, Rgb(255, 130, 40)),
                (1.0, Rgb(255, 220, 150)),
            ],
        ),
        // Monochrome warm brightness ramp (dark amber -> warm white).
        Palette::new(
            "mono_warm",
            "Mono Warm",
            vec![(0.0, Rgb(30, 15, 0)), (1.0, Rgb(255, 210, 150))],
        ),
        // 009-T1.3 — true black → amber (#FFB000). An *intensity ramp*:
        // sample it with `Palette::sample_clamped`, not `sample`, or the
        // wrap at 1.0 flashes black at the brightest point.
        Palette::new(
            "amber",
            "Amber",
            vec![(0.0, Rgb(0, 0, 0)), (1.0, Rgb(0xFF, 0xB0, 0x00))],
        ),
        // -------------------------------------------------------------
        // 010-T0.6 — the booth family's three palettes, ported verbatim
        // from the WLED fork (`wled00/FX.cpp`). A `CRGBPalette16` is 16
        // entries that `ColorFromPalette(pal, idx, 255, LINEARBLEND)`
        // walks with `idx >> 4` plus a linear blend into the next entry,
        // wrapping entry 15 back into entry 0. Stops at `i/16` reproduce
        // that exactly under `Palette::sample` (which wraps the same way),
        // so `sample(idx/255.0)` is `ColorFromPalette(idx)`.
        // -------------------------------------------------------------

        // `BF_FESTIVAL` (FX.cpp:5878-5882) — the booth's home palette,
        // sampled from the hand-painted 70s stripes. Amber-dominant and
        // deliberately green-detoxed (a G208 gold reads lime on WS2812 at
        // low PWM). Exactly ONE cold colour, the purple "UV whisper" at
        // entry 14, confined there on purpose: 16 entries is what keeps it
        // an accent instead of a band.
        Palette::new(
            "booth_festival",
            "Booth Festival",
            vec![
                (0.0 / 16.0, Rgb(255, 118, 20)),  //  0 amber
                (1.0 / 16.0, Rgb(255, 118, 20)),  //  1 amber
                (2.0 / 16.0, Rgb(250, 150, 40)),  //  2 ochre-gold
                (3.0 / 16.0, Rgb(248, 140, 45)),  //  3
                (4.0 / 16.0, Rgb(240, 105, 55)),  //  4 coral
                (5.0 / 16.0, Rgb(238, 100, 58)),  //  5
                (6.0 / 16.0, Rgb(224, 78, 74)),   //  6 warm rose-red
                (7.0 / 16.0, Rgb(216, 70, 86)),   //  7
                (8.0 / 16.0, Rgb(210, 66, 96)),   //  8 deep rose
                (9.0 / 16.0, Rgb(222, 84, 92)),   //  9
                (10.0 / 16.0, Rgb(238, 104, 64)), // 10 back through coral
                (11.0 / 16.0, Rgb(250, 148, 44)), // 11 gold
                (12.0 / 16.0, Rgb(255, 120, 24)), // 12 amber
                (13.0 / 16.0, Rgb(255, 118, 20)), // 13 amber
                (14.0 / 16.0, Rgb(150, 55, 175)), // 14 PURPLE whisper
                (15.0 / 16.0, Rgb(210, 80, 70)),  // 15 warm bridge, wraps to amber
            ],
        ),
        // `BF_NIGHTCOOL` (FX.cpp:5886-5890) — pink -> purple -> cyan, the
        // cool gradient Night Arc crossfades in across the Weissglut
        // window and nowhere else. It is the one palette in this family
        // that breaks the warm rule, and it is meant to: it lands once, at
        // the peak of the night, and then leaves.
        Palette::new(
            "booth_nightcool",
            "Booth Night Cool",
            vec![
                (0.0 / 16.0, Rgb(240, 30, 150)),  //  0 hot pink
                (1.0 / 16.0, Rgb(210, 35, 175)),  //  1
                (2.0 / 16.0, Rgb(180, 45, 200)),  //  2 magenta-violet
                (3.0 / 16.0, Rgb(150, 55, 215)),  //  3
                (4.0 / 16.0, Rgb(120, 60, 225)),  //  4 violet
                (5.0 / 16.0, Rgb(95, 70, 230)),   //  5
                (6.0 / 16.0, Rgb(75, 95, 228)),   //  6 blue-violet
                (7.0 / 16.0, Rgb(55, 120, 222)),  //  7
                (8.0 / 16.0, Rgb(35, 150, 215)),  //  8 blue
                (9.0 / 16.0, Rgb(20, 180, 205)),  //  9
                (10.0 / 16.0, Rgb(10, 205, 198)), // 10 cyan
                (11.0 / 16.0, Rgb(0, 220, 192)),  // 11
                (12.0 / 16.0, Rgb(0, 228, 188)),  // 12 teal
                (13.0 / 16.0, Rgb(20, 190, 205)), // 13
                (14.0 / 16.0, Rgb(90, 110, 215)), // 14
                (15.0 / 16.0, Rgb(200, 40, 180)), // 15 wraps toward violet/pink
            ],
        ),
        // `BE_HEAT` (FX.cpp:7965) — Embers' own ramp,
        // `CRGBPalette16(0xFFAA37, 0xFFA030, 0xE0501A, 0x701005)`. FastLED's
        // four-colour constructor is `fill_gradient_RGB(entries, 16, c1..c4)`
        // (colorutils.cpp:203), which places c1 at index 0, c2 at
        // `16/3 = 5`, c3 at `32/3 = 10` and c4 at `15` — verified in the
        // header, hence the stop positions below.
        //
        // **Sample this one with `Palette::sample_clamped`, not `sample`.**
        // It is an age ramp, not a hue cycle: Embers reads it with the
        // spark's life progress ("age IS the temperature — young gold, old
        // near-black ember-red", FX.cpp:8143), so `t = 1` is a dying spark
        // that must arrive at near-black and stay there. `sample` wraps
        // index 255 back toward the hot gold end — as FastLED's
        // `ColorFromPalette` itself does — and would flash every dying
        // ember bright at the last instant. Clamping is a deliberate
        // deviation from the firmware.
        Palette::new(
            "booth_heat",
            "Booth Heat",
            vec![
                (0.0, Rgb(0xFF, 0xAA, 0x37)),         // c1, entry  0 — hot gold tip
                (5.0 / 15.0, Rgb(0xFF, 0xA0, 0x30)),  // c2, entry  5 — orange
                (10.0 / 15.0, Rgb(0xE0, 0x50, 0x1A)), // c3, entry 10 — ember orange
                (1.0, Rgb(0x70, 0x10, 0x05)),         // c4, entry 15 — near-black ember red
            ],
        ),
    ]
});

/// All curated palettes, in picker order.
pub fn builtin() -> &'static [Palette] {
    &BUILTIN
}

/// Look up a builtin palette by id, falling back to `"spectrum"` when `id`
/// is unknown (a custom palette, a stale id from an older build, or a
/// typo in a hand-edited project file should never make a fixture render
/// nothing). Only returns `None` if `"spectrum"` itself were ever removed
/// from `BUILTIN`, which never happens.
pub fn find(id: &str) -> Option<&'static Palette> {
    builtin()
        .iter()
        .find(|p| p.id == id)
        .or_else(|| builtin().iter().find(|p| p.id == "spectrum"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn builtin_has_twelve_palettes_with_unique_ids() {
        let ids: std::collections::HashSet<&str> =
            builtin().iter().map(|p| p.id.as_str()).collect();
        assert_eq!(builtin().len(), 12);
        assert_eq!(ids.len(), 12);
    }

    #[test]
    fn find_known_id() {
        let p = find("ember").expect("ember is builtin");
        assert_eq!(p.id, "ember");
    }

    #[test]
    fn find_unknown_id_falls_back_to_spectrum() {
        let p = find("this-does-not-exist").expect("fallback always present");
        assert_eq!(p.id, "spectrum");
    }

    #[test]
    fn every_builtin_palette_has_sorted_stops() {
        for p in builtin() {
            let positions: Vec<f32> = p.stops.iter().map(|(pos, _)| *pos).collect();
            let mut sorted = positions.clone();
            sorted.sort_by(|a, b| a.partial_cmp(b).unwrap());
            assert_eq!(positions, sorted, "palette {:?} stops not sorted", p.id);
        }
    }

    #[test]
    fn custom_palette_sorts_stops() {
        let pal = Palette::custom(vec![(0.8, Rgb(1, 1, 1)), (0.1, Rgb(2, 2, 2))]);
        assert_eq!(pal.id, "custom");
        assert_eq!(pal.stops[0].0, 0.1);
        assert_eq!(pal.stops[1].0, 0.8);
    }
}

#[cfg(test)]
mod amber_tests {
    use super::*;

    #[test]
    fn amber_is_registered_and_ramps_black_to_amber() {
        let p = find("amber").unwrap();
        assert_eq!(p.id, "amber");
        assert_eq!(p.sample_clamped(0.0), Rgb(0, 0, 0));
        assert_eq!(p.sample_clamped(1.0), Rgb(0xFF, 0xB0, 0x00));
        assert_eq!(
            p.sample_clamped(2.0),
            Rgb(0xFF, 0xB0, 0x00),
            "clamped, not wrapped"
        );
        assert_eq!(p.sample_clamped(-1.0), Rgb(0, 0, 0));
        assert_eq!(p.sample_clamped(0.5), Rgb(128, 88, 0));
    }

    /// The trap `sample_clamped` exists for: the wrapping sampler treats a
    /// ramp as a loop, so its brightest point comes back as black.
    #[test]
    fn wrapping_sample_flashes_black_at_the_end_of_a_ramp() {
        let p = find("amber").unwrap();
        assert_eq!(p.sample(1.0), Rgb(0, 0, 0));
    }

    #[test]
    fn palette_ids_stay_unique() {
        let ids: std::collections::HashSet<_> = builtin().iter().map(|p| p.id.as_str()).collect();
        assert_eq!(ids.len(), builtin().len());
    }
}

/// 010-T0.6 — the booth palettes are *ported data*, not design choices, so
/// the tests pin the port rather than the look: that a 16-entry
/// `CRGBPalette16` laid out at `i/16` reproduces
/// `ColorFromPalette(pal, idx, 255, LINEARBLEND)`, and that `booth_heat`'s
/// deliberate deviation (clamped, not wrapped) holds.
#[cfg(test)]
mod booth_tests {
    use super::*;

    /// The 16 `BF_FESTIVAL` entries, in `CRGBPalette16` order.
    const FESTIVAL: [Rgb; 16] = [
        Rgb(255, 118, 20),
        Rgb(255, 118, 20),
        Rgb(250, 150, 40),
        Rgb(248, 140, 45),
        Rgb(240, 105, 55),
        Rgb(238, 100, 58),
        Rgb(224, 78, 74),
        Rgb(216, 70, 86),
        Rgb(210, 66, 96),
        Rgb(222, 84, 92),
        Rgb(238, 104, 64),
        Rgb(250, 148, 44),
        Rgb(255, 120, 24),
        Rgb(255, 118, 20),
        Rgb(150, 55, 175),
        Rgb(210, 80, 70),
    ];

    /// The 16 `BF_NIGHTCOOL` entries.
    const NIGHTCOOL: [Rgb; 16] = [
        Rgb(240, 30, 150),
        Rgb(210, 35, 175),
        Rgb(180, 45, 200),
        Rgb(150, 55, 215),
        Rgb(120, 60, 225),
        Rgb(95, 70, 230),
        Rgb(75, 95, 228),
        Rgb(55, 120, 222),
        Rgb(35, 150, 215),
        Rgb(20, 180, 205),
        Rgb(10, 205, 198),
        Rgb(0, 220, 192),
        Rgb(0, 228, 188),
        Rgb(20, 190, 205),
        Rgb(90, 110, 215),
        Rgb(200, 40, 180),
    ];

    #[test]
    fn booth_palettes_are_registered() {
        for id in ["booth_festival", "booth_nightcool", "booth_heat"] {
            let p = find(id).expect("builtin");
            assert_eq!(p.id, id, "{id} fell back to the spectrum default");
        }
    }

    /// The `i/16` layout is the whole trick: `Palette::sample` wraps, so
    /// sampling at `i/16` hits entry `i` on the nose and the segment after
    /// entry 15 blends back into entry 0, exactly like
    /// `ColorFromPalette(.., LINEARBLEND)` does with `idx >> 4`.
    #[test]
    fn sixteen_entry_palettes_sample_entry_i_at_i_over_16() {
        for (id, entries) in [
            ("booth_festival", &FESTIVAL),
            ("booth_nightcool", &NIGHTCOOL),
        ] {
            let p = find(id).unwrap();
            assert_eq!(p.stops.len(), 16, "{id}");
            for (i, want) in entries.iter().enumerate() {
                assert_eq!(p.sample(i as f32 / 16.0), *want, "{id} entry {i}");
            }
        }
    }

    #[test]
    fn the_last_segment_wraps_back_into_entry_zero() {
        for (id, entries) in [
            ("booth_festival", &FESTIVAL),
            ("booth_nightcool", &NIGHTCOOL),
        ] {
            let p = find(id).unwrap();
            let (a, b) = (entries[15], entries[0]);
            let want = super::super::lerp_rgb(a, b, 0.5);
            assert_eq!(p.sample(15.5 / 16.0), want, "{id} mid of 15 -> 0");
            assert_eq!(p.sample(1.0), b, "{id}: 1.0 is entry 0 again");
            assert_eq!(p.sample(-1.0 / 16.0), entries[15], "{id}: wraps below 0");
        }
    }

    /// The purple "UV whisper" must stay confined to entry 14 — it is the
    /// one cold colour in a warm family, and the 16-entry layout is what
    /// keeps it an accent instead of a band.
    #[test]
    fn festival_purple_is_confined_to_entry_14() {
        let p = find("booth_festival").unwrap();
        let mut bluest = 0usize;
        let mut cold = 0;
        for i in 0..256 {
            let c = p.sample(i as f32 / 256.0);
            if c.2 > c.0 {
                cold += 1;
                bluest = i;
            }
        }
        assert!(cold > 0, "the whisper exists");
        assert!(
            cold < 40,
            "purple leaked across {cold}/256 of the palette (bluest at {bluest})"
        );
        // Everything a quarter-turn away from entry 14 is warm again.
        assert!(p.sample(0.5).2 < p.sample(0.5).0, "the far side stays warm");
        assert!(p.sample(0.0).2 < p.sample(0.0).0, "amber home stays warm");
    }

    /// `BE_HEAT` is `CRGBPalette16(c1..c4)`, whose FastLED constructor
    /// (`fill_gradient_RGB(entries, 16, ..)`) places c2 at index 5 and c3
    /// at index 10.
    #[test]
    fn heat_stops_match_fastleds_four_colour_constructor() {
        let p = find("booth_heat").unwrap();
        assert_eq!(
            p.stops.iter().map(|(t, _)| *t).collect::<Vec<_>>(),
            vec![0.0, 5.0 / 15.0, 10.0 / 15.0, 1.0]
        );
        assert_eq!(p.sample_clamped(0.0), Rgb(0xFF, 0xAA, 0x37));
        assert_eq!(p.sample_clamped(5.0 / 15.0), Rgb(0xFF, 0xA0, 0x30));
        assert_eq!(p.sample_clamped(10.0 / 15.0), Rgb(0xE0, 0x50, 0x1A));
        assert_eq!(p.sample_clamped(1.0), Rgb(0x70, 0x10, 0x05));
    }

    /// The deliberate deviation: clamped, a dying ember stays dark;
    /// wrapped, it would flash gold on its last frame.
    #[test]
    fn heat_must_be_sampled_clamped() {
        let p = find("booth_heat").unwrap();
        assert_eq!(p.sample_clamped(1.5), Rgb(0x70, 0x10, 0x05));
        assert_eq!(p.sample_clamped(-0.5), Rgb(0xFF, 0xAA, 0x37));
        // Monotonically cooling across the whole ramp.
        let mut prev = 255i32;
        for i in 0..=100 {
            let g = p.sample_clamped(i as f32 / 100.0).1 as i32;
            assert!(g <= prev, "heat brightened at t = {}", i as f32 / 100.0);
            prev = g;
        }
        // What `sample` does instead, and why it is wrong here: a heat
        // value that overshoots 1 (a spark past its life, a rounding edge)
        // wraps back into the ramp and re-lights the dying end.
        assert!(
            p.sample(1.5).1 > p.sample_clamped(1.5).1,
            "the wrapping sampler re-lights the dying end"
        );
        assert!(p.sample(1.5).1 > 100, "…to a visibly hot colour");
    }
}
