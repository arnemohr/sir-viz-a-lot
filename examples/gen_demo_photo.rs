//! 007-T4.2 — generate the bundled demo media procedurally.
//!
//! Run with `cargo run --example gen_demo_photo`. Regenerates every JPEG
//! under `assets/demos/` (overwrites unconditionally — these are
//! generated artifacts, not hand-authored assets) plus the launcher's
//! 96×54 thumbnails under `assets/demos/thumbs/`.
//!
//! # History
//!
//! 003-T2.8 shipped a 64×96 solid-colour placeholder for `window-glow`.
//! 006 §B0 ("the demo renders black") flagged the *symptom* it caused —
//! the demo looked like nothing was there — but the placeholder itself
//! decoded fine; the actual black-screen bug was `svg_layer::worker`
//! resolving relative asset paths against the process CWD instead of the
//! project's directory (fixed in `project::resolve_asset_path`, 007-T4.2).
//! This rewrite replaces the placeholder with real-looking 1280×800
//! procedural media so first launch has something worth looking at even
//! with the path bug fixed.
//!
//! # Determinism
//!
//! All pixel generation runs through [`SplitMix64`], a fixed, dependency-free
//! PRNG seeded from a `const`. Same seed in, same bytes out — see the
//! `same_seed_same_pixels` test at the bottom of this file. JPEG encoding
//! uses a fixed quality (80), so re-running this example produces
//! byte-identical files (encoder version pinned via `Cargo.lock`).

use std::path::{Path, PathBuf};

use image::{ImageBuffer, Rgb, RgbImage};

const WIDTH: u32 = 1280;
const HEIGHT: u32 = 800;
const THUMB_W: u32 = 96;
const THUMB_H: u32 = 54;
const JPEG_QUALITY: u8 = 80;

// ---------------------------------------------------------------------------
// Deterministic PRNG — no `rand` dependency needed for build-time asset gen.
// ---------------------------------------------------------------------------

/// SplitMix64: minimal, fast, well-distributed PRNG. Same seed always
/// produces the same stream, which is all this generator needs.
struct SplitMix64(u64);

impl SplitMix64 {
    fn new(seed: u64) -> Self {
        Self(seed)
    }

    fn next_u64(&mut self) -> u64 {
        self.0 = self.0.wrapping_add(0x9E3779B97F4A7C15);
        let mut z = self.0;
        z = (z ^ (z >> 30)).wrapping_mul(0xBF58476D1CE4E5B9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94D049BB133111EB);
        z ^ (z >> 31)
    }

    /// Uniform float in `[0, 1)`.
    fn next_f32(&mut self) -> f32 {
        (self.next_u64() >> 40) as f32 / (1u64 << 24) as f32
    }

    /// Uniform float in `[lo, hi)`.
    fn range(&mut self, lo: f32, hi: f32) -> f32 {
        lo + self.next_f32() * (hi - lo)
    }
}

fn lerp(a: f32, b: f32, t: f32) -> f32 {
    a + (b - a) * t
}

fn lerp_rgb(a: [f32; 3], b: [f32; 3], t: f32) -> [f32; 3] {
    [
        lerp(a[0], b[0], t),
        lerp(a[1], b[1], t),
        lerp(a[2], b[2], t),
    ]
}

fn to_rgb(c: [f32; 3]) -> Rgb<u8> {
    Rgb([
        (c[0].clamp(0.0, 1.0) * 255.0) as u8,
        (c[1].clamp(0.0, 1.0) * 255.0) as u8,
        (c[2].clamp(0.0, 1.0) * 255.0) as u8,
    ])
}

/// Cheap hash-based grain: deterministic per-pixel noise in `[-amount, amount]`,
/// seeded by pixel coordinates + a per-image seed so grain differs between
/// images but never between runs of the same image.
fn grain(x: u32, y: u32, seed: u64, amount: f32) -> f32 {
    let mut h = SplitMix64::new(
        seed ^ (u64::from(x).wrapping_mul(0x1F1F_1F1F_1F1F_1F1F))
            ^ (u64::from(y).wrapping_mul(0xABCD_EF01_2345_6789)),
    );
    (h.next_f32() - 0.5) * 2.0 * amount
}

// ---------------------------------------------------------------------------
// window-glow: a warm architectural facade at dusk.
// ---------------------------------------------------------------------------

const FACADE_SEED: u64 = 0x0007_0042_0001; // 007-T4.2, image #1

/// A single window on the facade, in stage-normalised (0..1) coordinates.
struct Window {
    x0: f32,
    y0: f32,
    x1: f32,
    y1: f32,
    lit: bool,
    warmth: f32, // 0 = pale daylight glass, 1 = deep amber
}

fn facade_windows(rng: &mut SplitMix64) -> Vec<Window> {
    let cols = 9;
    let rows = 5;
    let margin_x = 0.07;
    let margin_y = 0.10;
    let gap = 0.012;
    let cell_w = (1.0 - 2.0 * margin_x) / cols as f32;
    let cell_h = (0.62 - margin_y) / rows as f32;
    let mut windows = Vec::with_capacity(cols * rows);
    for row in 0..rows {
        for col in 0..cols {
            let cx0 = margin_x + col as f32 * cell_w + gap;
            let cy0 = margin_y + row as f32 * cell_h + gap;
            let cx1 = margin_x + (col + 1) as f32 * cell_w - gap;
            let cy1 = margin_y + (row + 1) as f32 * cell_h - gap;
            let lit = rng.next_f32() < 0.55;
            windows.push(Window {
                x0: cx0,
                y0: cy0,
                x1: cx1,
                y1: cy1,
                lit,
                warmth: rng.range(0.35, 1.0),
            });
        }
    }
    windows
}

/// Warm architectural facade: dusk-sky gradient behind a grid of windows,
/// some lit with a soft amber glow, plus film grain. 1280×800.
fn gen_facade_photo() -> RgbImage {
    let mut rng = SplitMix64::new(FACADE_SEED);
    let windows = facade_windows(&mut rng);

    // Facade material gradient: warm dusk sky above, dark brick below.
    let sky_top = [0.14, 0.10, 0.16];
    let sky_horizon = [0.55, 0.30, 0.20];
    let brick_top = [0.16, 0.10, 0.09];
    let brick_bottom = [0.05, 0.035, 0.04];
    let horizon_v = 0.62_f32;

    ImageBuffer::from_fn(WIDTH, HEIGHT, |x, y| {
        let u = x as f32 / WIDTH as f32;
        let v = y as f32 / HEIGHT as f32;

        let mut base = if v < horizon_v {
            lerp_rgb(sky_top, sky_horizon, (v / horizon_v).powf(1.4))
        } else {
            let t = (v - horizon_v) / (1.0 - horizon_v);
            lerp_rgb(brick_top, brick_bottom, t)
        };

        // Subtle horizontal banding on the brick courses below the
        // windows, so the lower third doesn't read as a flat gradient.
        if v >= horizon_v {
            let band = ((y as f32 * 0.35).sin() * 0.5 + 0.5) * 0.03;
            base = [base[0] + band, base[1] + band * 0.8, base[2] + band * 0.6];
        }

        // Window fills + glow bloom. A pixel can be lit by more than one
        // window's bloom (rare, only near shared mullions); accumulate.
        let mut glow = [0.0f32; 3];
        let mut inside_lit: Option<[f32; 3]> = None;
        let mut inside_dark = false;
        for win in &windows {
            let inside = u >= win.x0 && u <= win.x1 && v >= win.y0 && v <= win.y1;
            if inside {
                if win.lit {
                    let warm = lerp_rgb([1.0, 0.85, 0.55], [1.0, 0.55, 0.15], win.warmth);
                    inside_lit = Some(warm);
                } else {
                    inside_dark = true;
                }
                continue;
            }
            if !win.lit {
                continue;
            }
            // Distance (in normalised units, aspect-corrected) from the
            // window's edge — used for a soft glow falloff outside it.
            let dx = (win.x0 - u).max(u - win.x1).max(0.0);
            let dy = ((win.y0 - v).max(v - win.y1).max(0.0)) * (HEIGHT as f32 / WIDTH as f32);
            let d = (dx * dx + dy * dy).sqrt();
            let sigma = 0.018;
            let intensity = (-(d * d) / (2.0 * sigma * sigma)).exp() * 0.35;
            if intensity > 0.002 {
                let warm = lerp_rgb([1.0, 0.75, 0.45], [1.0, 0.45, 0.12], win.warmth);
                glow[0] += warm[0] * intensity;
                glow[1] += warm[1] * intensity;
                glow[2] += warm[2] * intensity;
            }
        }

        let mut px = if let Some(warm) = inside_lit {
            warm
        } else if inside_dark {
            [0.03, 0.05, 0.08]
        } else {
            [base[0] + glow[0], base[1] + glow[1], base[2] + glow[2]]
        };

        let g = grain(x, y, FACADE_SEED, 0.02);
        px = [px[0] + g, px[1] + g, px[2] + g];
        to_rgb(px)
    })
}

// ---------------------------------------------------------------------------
// film-strip: four distinct high-contrast frames.
// ---------------------------------------------------------------------------

const FILM_SEED_BASE: u64 = 0x0007_0042_0002;

/// One of four distinct, high-contrast geometric frames for the
/// `film-strip` demo. `variant` selects the pattern (0..=3); each has its
/// own accent hue so the four frames read as clearly different shots.
fn gen_film_frame(variant: u32) -> RgbImage {
    let seed = FILM_SEED_BASE + u64::from(variant);
    let mut rng = SplitMix64::new(seed);

    let (bg, fg): ([f32; 3], [f32; 3]) = match variant {
        0 => ([0.05, 0.02, 0.02], [0.95, 0.25, 0.12]), // ember red
        1 => ([0.02, 0.04, 0.07], [0.20, 0.60, 0.95]), // cyan-blue
        2 => ([0.02, 0.05, 0.03], [0.35, 0.90, 0.35]), // acid green
        _ => ([0.05, 0.02, 0.06], [0.75, 0.30, 0.90]), // violet
    };

    // A handful of random shard/stripe seeds per variant so the pattern
    // differs but stays deterministic.
    let shard_count = 7;
    let shards: Vec<(f32, f32, f32)> = (0..shard_count)
        .map(|_| {
            (
                rng.range(0.0, 1.0),
                rng.range(0.0, 1.0),
                rng.range(0.05, 0.22),
            )
        })
        .collect();

    ImageBuffer::from_fn(WIDTH, HEIGHT, |x, y| {
        let u = x as f32 / WIDTH as f32;
        let v = y as f32 / HEIGHT as f32;

        let mut mix = match variant {
            0 => {
                // Diagonal stripes.
                let d = (u * 6.0 + v * 6.0).rem_euclid(1.0);
                if d < 0.5 { 1.0 } else { 0.0 }
            }
            1 => {
                // Concentric rings from centre.
                let dx = u - 0.5;
                let dy = (v - 0.5) * (HEIGHT as f32 / WIDTH as f32);
                let r = (dx * dx + dy * dy).sqrt();
                let ring = (r * 14.0).rem_euclid(1.0);
                if ring < 0.5 { 1.0 } else { 0.0 }
            }
            2 => {
                // Triangular shards: sign of a per-shard linear function.
                let mut hit = 0.0;
                for &(sx, sy, size) in &shards {
                    let dx = u - sx;
                    let dy = v - sy;
                    if dx.abs() < size && dy.abs() < size && dx + dy > 0.0 {
                        hit = 1.0;
                    }
                }
                hit
            }
            _ => {
                // Checkerboard with a spiral twist.
                let dx = u - 0.5;
                let dy = (v - 0.5) * (HEIGHT as f32 / WIDTH as f32);
                let angle = dy.atan2(dx);
                let r = (dx * dx + dy * dy).sqrt();
                let swirl = angle + r * 8.0;
                let cell = ((swirl * 3.0).sin() * (r * 20.0).cos()).signum();
                if cell > 0.0 { 1.0 } else { 0.0 }
            }
        };

        // Soft vignette so frames don't feel like flat wallpaper.
        let dx = u - 0.5;
        let dy = v - 0.5;
        let vign = 1.0 - ((dx * dx + dy * dy) * 0.9).min(0.6);
        mix *= vign.max(0.0);

        let mut px = lerp_rgb(bg, fg, mix);
        let g = grain(x, y, seed, 0.025);
        px = [px[0] + g, px[1] + g, px[2] + g];
        to_rgb(px)
    })
}

// ---------------------------------------------------------------------------
// Thumbnails — 96×54, one per demo, derived from that demo's own media.
// ---------------------------------------------------------------------------

fn downscale_thumb(src: &RgbImage) -> RgbImage {
    image::imageops::resize(src, THUMB_W, THUMB_H, image::imageops::FilterType::Triangle)
}

/// `film-strip` thumbnail: a 2×2 collage of the four frames, matching the
/// demo project's own 2×2 layout (`film-strip.rmap.json`).
fn film_strip_thumb(frames: &[RgbImage; 4]) -> RgbImage {
    let half_w = THUMB_W / 2;
    let half_h = THUMB_H / 2;
    let mut out: RgbImage = ImageBuffer::new(THUMB_W, THUMB_H);
    for (i, frame) in frames.iter().enumerate() {
        let small =
            image::imageops::resize(frame, half_w, half_h, image::imageops::FilterType::Triangle);
        let ox = (i as u32 % 2) * half_w;
        let oy = (i as u32 / 2) * half_h;
        image::imageops::overlay(&mut out, &small, i64::from(ox), i64::from(oy));
    }
    out
}

/// `test-grid` thumbnail: a procedural registration-grid swatch (mirrors
/// `assets/demos/test-grid/test-grid.svg`'s crosshair-grid look) so the
/// launcher card doesn't need to rasterize the SVG at build time.
fn test_grid_thumb() -> RgbImage {
    ImageBuffer::from_fn(THUMB_W, THUMB_H, |x, y| {
        let on_grid = x % 12 == 0 || y % 9 == 0;
        let on_border = x < 2 || y < 2 || x >= THUMB_W - 2 || y >= THUMB_H - 2;
        if on_border {
            Rgb([235, 190, 110])
        } else if on_grid {
            Rgb([90, 95, 100])
        } else {
            Rgb([18, 18, 20])
        }
    })
}

/// `fx-ripple-wash` thumbnail: procedural concentric rings echoing the
/// preset's runtime look (a mask-edge ripple wash).
fn ripple_wash_thumb() -> RgbImage {
    ImageBuffer::from_fn(THUMB_W, THUMB_H, |x, y| {
        let u = x as f32 / THUMB_W as f32 - 0.5;
        let v = (y as f32 / THUMB_H as f32 - 0.5) * (THUMB_H as f32 / THUMB_W as f32);
        let r = (u * u + v * v).sqrt();
        let ring = ((r * 26.0).sin() * 0.5 + 0.5).powf(3.0);
        let base = [0.05, 0.08, 0.14];
        let accent = [0.35, 0.65, 0.95];
        to_rgb(lerp_rgb(base, accent, ring))
    })
}

/// `led-wall` thumbnail: the facade tinted darker with a row of colourful
/// "LED" dots along the bottom, echoing the demo's strip fixtures.
fn led_wall_thumb(facade: &RgbImage) -> RgbImage {
    let mut out = downscale_thumb(facade);
    for (px, out_px) in out.pixels_mut().enumerate() {
        let _ = px;
        let [r, g, b] = out_px.0;
        out_px.0 = [
            (r as f32 * 0.55) as u8,
            (g as f32 * 0.55) as u8,
            (b as f32 * 0.55) as u8,
        ];
    }
    let dot_count = 12;
    for i in 0..dot_count {
        let hue = i as f32 / dot_count as f32;
        let color = hsv_to_rgb(hue, 0.85, 1.0);
        let x = (i as f32 + 0.5) / dot_count as f32 * THUMB_W as f32;
        let y = THUMB_H as f32 - 3.0;
        for dx in -1i32..=1 {
            for dy in -1i32..=1 {
                let px = (x as i32 + dx).clamp(0, THUMB_W as i32 - 1) as u32;
                let py = (y as i32 + dy).clamp(0, THUMB_H as i32 - 1) as u32;
                out.put_pixel(px, py, to_rgb(color));
            }
        }
    }
    out
}

fn hsv_to_rgb(h: f32, s: f32, v: f32) -> [f32; 3] {
    let i = (h * 6.0).floor();
    let f = h * 6.0 - i;
    let p = v * (1.0 - s);
    let q = v * (1.0 - f * s);
    let t = v * (1.0 - (1.0 - f) * s);
    match (i as i32).rem_euclid(6) {
        0 => [v, t, p],
        1 => [q, v, p],
        2 => [p, v, t],
        3 => [p, q, v],
        4 => [t, p, v],
        _ => [v, p, q],
    }
}

// ---------------------------------------------------------------------------
// I/O
// ---------------------------------------------------------------------------

fn save_jpeg(img: &RgbImage, path: &Path) {
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent).expect("create asset dir");
    }
    let mut bytes: Vec<u8> = Vec::new();
    {
        let mut encoder =
            image::codecs::jpeg::JpegEncoder::new_with_quality(&mut bytes, JPEG_QUALITY);
        encoder
            .encode_image(img)
            .unwrap_or_else(|e| panic!("encode {}: {e}", path.display()));
    }
    std::fs::write(path, &bytes).unwrap_or_else(|e| panic!("write {}: {e}", path.display()));
    println!(
        "wrote {} ({} bytes, {}x{})",
        path.display(),
        bytes.len(),
        img.width(),
        img.height()
    );
}

fn main() {
    let root = PathBuf::from("assets/demos");

    let facade = gen_facade_photo();
    save_jpeg(&facade, &root.join("window-glow/photo.jpg"));

    let frames: [RgbImage; 4] = [
        gen_film_frame(0),
        gen_film_frame(1),
        gen_film_frame(2),
        gen_film_frame(3),
    ];
    for (i, frame) in frames.iter().enumerate() {
        save_jpeg(frame, &root.join(format!("film-strip/frame-{}.jpg", i + 1)));
    }

    let thumbs = root.join("thumbs");
    save_jpeg(&downscale_thumb(&facade), &thumbs.join("window-glow.jpg"));
    save_jpeg(&film_strip_thumb(&frames), &thumbs.join("film-strip.jpg"));
    save_jpeg(&test_grid_thumb(), &thumbs.join("test-grid.jpg"));
    save_jpeg(&ripple_wash_thumb(), &thumbs.join("fx-ripple-wash.jpg"));
    save_jpeg(&led_wall_thumb(&facade), &thumbs.join("led-wall.jpg"));

    println!("demo media generation complete");
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Same seed must produce identical pixel buffers across runs — the
    /// generator is used to produce committed assets, so a re-run before
    /// a release must not introduce spurious diffs from an unseeded RNG
    /// or wall-clock input sneaking in.
    #[test]
    fn same_seed_same_pixels() {
        let a = gen_facade_photo();
        let b = gen_facade_photo();
        assert_eq!(a.as_raw(), b.as_raw());

        let fa = gen_film_frame(2);
        let fb = gen_film_frame(2);
        assert_eq!(fa.as_raw(), fb.as_raw());
    }

    /// The four film-strip frames must actually differ from one another —
    /// otherwise the demo's "four distinct frames" property regresses to
    /// the old one-photo-four-times placeholder.
    #[test]
    fn film_frames_are_distinct() {
        let frames: Vec<RgbImage> = (0..4).map(gen_film_frame).collect();
        for i in 0..frames.len() {
            for j in (i + 1)..frames.len() {
                assert_ne!(
                    frames[i].as_raw(),
                    frames[j].as_raw(),
                    "frame {i} and frame {j} must differ"
                );
            }
        }
    }
}
