//! Eight curated palettes (spec §5.2) plus `Palette::custom` for
//! user-authored ones. Built once behind a `LazyLock` since `Palette` owns
//! a `Vec` and can't be a `const`/`static` value directly.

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
    ]
});

/// All 8 curated palettes, in picker order.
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
    fn builtin_has_eight_palettes_with_unique_ids() {
        let ids: std::collections::HashSet<&str> =
            builtin().iter().map(|p| p.id.as_str()).collect();
        assert_eq!(builtin().len(), 8);
        assert_eq!(ids.len(), 8);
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
