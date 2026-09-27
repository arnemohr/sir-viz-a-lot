//! 009-T4.3 (spec D9 / F10) — LED-only layers on the stage.
//!
//! The stage image is the projector composite (`register_scene_preview`
//! binds `warp_rt_view`), so a layer with `outputs = { projector: false,
//! leds: true }` is simply absent from it. Without a mark the operator would
//! see a layer in the browser that "does nothing". This overlay draws each
//! such layer's mesh boundary dashed and hatched, labelled "LEDs only" — the
//! shape is there, the pixels are on the LEDs.
//!
//! Paint-only: selecting and dragging still go through `SceneInput`.
//! Selected layers take the accent (selection is what accent means);
//! everything else is neutral. Layers on neither output are not marked here
//! — the browser dims them like muted layers.

use egui::{Painter, Pos2, Rect, Response, Stroke};

use super::overlay::{StageCx, StageOverlay};
use crate::project::schema::{LayerConfig, LayerOutputs, Project};
use crate::ui::{SectionCx, Selection};
use crate::windows::scene_editor::{BEZIER_OUTLINE_STEPS, EditMode};
use crate::windows::theme;

/// Screen-space spacing between hatch lines, in points.
const HATCH_SPACING: f32 = 10.0;
/// Upper bound on hatch lines per layer (a huge zoomed-in mesh stays cheap).
const MAX_HATCH_LINES: usize = 400;

pub struct LedOnlyOutlines;

impl StageOverlay for LedOnlyOutlines {
    fn id(&self) -> &'static str {
        "led_only_outlines"
    }
    fn active(&self, _mode: EditMode, _sel: &Selection) -> bool {
        true
    }
    fn paint(&self, painter: &Painter, frame: Rect, cx: &StageCx) {
        let to_screen = |n: [f32; 2]| {
            Pos2::new(
                frame.left() + n[0] * frame.width(),
                frame.top() + n[1] * frame.height(),
            )
        };
        for idx in led_only_layers(cx.project) {
            let layer = &cx.project.layers[idx];
            let poly: Vec<Pos2> = boundary(layer).into_iter().map(to_screen).collect();
            if poly.len() < 3 {
                continue;
            }
            let selected = cx.selection.layer_index() == Some(idx);
            let color = if selected {
                theme::ACCENT
            } else {
                theme::TEXT_SECONDARY.linear_multiply(0.6)
            };
            let hatch = Stroke::new(1.0, color.linear_multiply(0.45));
            for seg in hatch_segments(&poly, HATCH_SPACING) {
                painter.line_segment(seg, hatch);
            }
            let mut closed = poly.clone();
            closed.push(poly[0]);
            painter.extend(egui::Shape::dashed_line(
                &closed,
                Stroke::new(if selected { 2.0 } else { 1.25 }, color),
                6.0,
                4.0,
            ));
            let bottom_left = poly
                .iter()
                .copied()
                .max_by(|a, b| (a.y - a.x).total_cmp(&(b.y - b.x)))
                .unwrap_or(poly[0]);
            painter.text(
                bottom_left + egui::vec2(4.0, -4.0),
                egui::Align2::LEFT_BOTTOM,
                "LEDs only",
                egui::FontId::proportional(10.0),
                color,
            );
        }
    }
    fn input(&mut self, _resp: &Response, _frame: Rect, _cx: &mut SectionCx) -> bool {
        false
    }
}

/// Indices of the layers this overlay marks: enabled, visible (mute / solo)
/// and LED-only.
pub(crate) fn led_only_layers(project: &Project) -> Vec<usize> {
    (0..project.layers.len())
        .filter(|&i| {
            let l = &project.layers[i];
            l.enabled && l.outputs == LayerOutputs::LEDS_ONLY && project.layer_is_visible(i)
        })
        .collect()
}

/// The layer's rendered outline in normalised stage space: the Bezier
/// boundary when the layer has a mesh (always, post-v10), else the
/// corner-pin grid's perimeter.
fn boundary(layer: &LayerConfig) -> Vec<[f32; 2]> {
    if let Some(bm) = layer.bezier_mesh.as_ref() {
        let pts = bm.boundary_polyline(BEZIER_OUTLINE_STEPS);
        if pts.len() >= 3 {
            return pts;
        }
    }
    grid_perimeter(&layer.warp.grid)
}

/// Clockwise perimeter of a `rows × cols` point grid.
fn grid_perimeter(grid: &[Vec<[f32; 2]>]) -> Vec<[f32; 2]> {
    let rows = grid.len();
    if rows < 2 || grid.iter().any(|r| r.len() < 2) {
        return Vec::new();
    }
    let cols = grid[0].len();
    let mut out = Vec::with_capacity(2 * (rows + cols));
    out.extend(grid[0].iter().copied());
    out.extend((1..rows).map(|r| grid[r][cols - 1]));
    out.extend(grid[rows - 1].iter().rev().skip(1).copied());
    out.extend((1..rows - 1).rev().map(|r| grid[r][0]));
    out
}

/// 45° hatch lines (`x − y = c`, every `spacing` points) clipped to the
/// polygon `poly` (implicitly closed; any simple or self-touching outline).
/// Even-odd pairing of each line's edge crossings, so concave outlines
/// hatch only their inside.
pub(crate) fn hatch_segments(poly: &[Pos2], spacing: f32) -> Vec<[Pos2; 2]> {
    if poly.len() < 3 || spacing <= 0.0 {
        return Vec::new();
    }
    let f = |p: Pos2| p.x - p.y;
    let (lo, hi) = poly
        .iter()
        .fold((f32::INFINITY, f32::NEG_INFINITY), |(lo, hi), p| {
            (lo.min(f(*p)), hi.max(f(*p)))
        });
    if !lo.is_finite() || !hi.is_finite() {
        return Vec::new();
    }
    let mut out = Vec::new();
    let mut c = (lo / spacing).floor() * spacing + spacing * 0.5;
    let mut lines = 0;
    let mut hits: Vec<Pos2> = Vec::new();
    while c < hi && lines < MAX_HATCH_LINES {
        hits.clear();
        for i in 0..poly.len() {
            let (p, q) = (poly[i], poly[(i + 1) % poly.len()]);
            let (fp, fq) = (f(p) - c, f(q) - c);
            // Half-open test so a vertex exactly on the line counts once.
            if (fp <= 0.0) != (fq <= 0.0) {
                let t = fp / (fp - fq);
                hits.push(p + (q - p) * t);
            }
        }
        hits.sort_by(|a, b| a.x.total_cmp(&b.x));
        for pair in hits.chunks_exact(2) {
            out.push([pair[0], pair[1]]);
        }
        c += spacing;
        lines += 1;
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::project::schema::layer_from_svg_path;

    fn square(size: f32) -> Vec<Pos2> {
        vec![
            Pos2::new(0.0, 0.0),
            Pos2::new(size, 0.0),
            Pos2::new(size, size),
            Pos2::new(0.0, size),
        ]
    }

    #[test]
    fn hatch_stays_inside_a_square() {
        let segs = hatch_segments(&square(100.0), 10.0);
        // x − y spans −100..100 → 20 lines at spacing 10.
        assert_eq!(segs.len(), 20);
        for [a, b] in segs {
            for p in [a, b] {
                assert!((-1e-3..=100.001).contains(&p.x) && (-1e-3..=100.001).contains(&p.y));
            }
            // Every segment lies on a 45° line.
            assert!(((a.x - a.y) - (b.x - b.y)).abs() < 1e-3);
        }
    }

    #[test]
    fn hatch_skips_a_concave_notch() {
        // A "U": the notch between x 30..70 above y 50 is outside.
        let u = vec![
            Pos2::new(0.0, 0.0),
            Pos2::new(30.0, 0.0),
            Pos2::new(30.0, 50.0),
            Pos2::new(70.0, 50.0),
            Pos2::new(70.0, 0.0),
            Pos2::new(100.0, 0.0),
            Pos2::new(100.0, 100.0),
            Pos2::new(0.0, 100.0),
        ];
        for [a, b] in hatch_segments(&u, 7.0) {
            let mid = a + (b - a) * 0.5;
            assert!(
                !(mid.x > 30.5 && mid.x < 69.5 && mid.y < 49.5),
                "segment midpoint {mid:?} is in the notch"
            );
        }
    }

    #[test]
    fn hatch_of_degenerate_input_is_empty() {
        assert!(hatch_segments(&[], 10.0).is_empty());
        assert!(hatch_segments(&square(10.0)[..2], 10.0).is_empty());
        assert!(hatch_segments(&square(10.0), 0.0).is_empty());
    }

    #[test]
    fn only_enabled_visible_led_only_layers_are_marked() {
        let mut p = Project::default();
        p.layers.clear();
        for i in 0..4 {
            p.layers
                .push(layer_from_svg_path(format!("l{i}"), "a.svg".into()));
        }
        p.layers[1].outputs = LayerOutputs::LEDS_ONLY;
        p.layers[2].outputs = LayerOutputs::LEDS_ONLY;
        p.layers[2].muted = true;
        p.layers[3].outputs = LayerOutputs::PROJECTOR_ONLY;
        assert_eq!(led_only_layers(&p), vec![1]);
        p.layers[1].enabled = false;
        assert!(led_only_layers(&p).is_empty());
        // Solo overrides mute, as in the renderer.
        p.solo = Some(2);
        assert_eq!(led_only_layers(&p), vec![2]);
    }

    #[test]
    fn boundary_follows_the_mesh() {
        let layer = layer_from_svg_path("a", "a.svg".into());
        let b = boundary(&layer);
        assert!(b.len() >= 4);
        for p in &b {
            assert!((-1e-4..=1.0001).contains(&p[0]) && (-1e-4..=1.0001).contains(&p[1]));
        }
        let grid = vec![
            vec![[0.0, 0.0], [0.5, 0.0], [1.0, 0.0]],
            vec![[0.0, 0.5], [0.5, 0.5], [1.0, 0.5]],
            vec![[0.0, 1.0], [0.5, 1.0], [1.0, 1.0]],
        ];
        let per = grid_perimeter(&grid);
        assert_eq!(per.len(), 8, "3×3 grid has 8 perimeter points");
        assert!(!per.contains(&[0.5, 0.5]), "interior point excluded");
    }
}
