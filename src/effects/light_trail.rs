//! Light-trail effect: animates a glowing stroke head along a path with a
//! fading colour trail. T2.2 — data structures + UBO layout only;
//! GPU pipeline and buffer upload land in T2.3+.

use serde::{Deserialize, Serialize};

// ---------------------------------------------------------------------------
// Palette
// ---------------------------------------------------------------------------

/// Colour palette for the light-trail gradient.
///
/// - `Fixed` — a fixed set of up to 8 RGBA stops (values 0–255). If more
///   than 8 stops are supplied only the first 8 are used; the excess is
///   silently truncated when building the UBO.
/// - `HueShift` — continuously cycles through hues at `speed` revolutions
///   per second.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub enum Palette {
    /// Up to 8 RGBA stops (u8 channels, 0–255).
    Fixed(Vec<[u8; 4]>),
    /// Automatic hue rotation. `speed` is hue-cycles per second (0.2 = gentle
    /// slow rotation; negative values reverse the direction).
    HueShift { speed: f32 },
}

impl Default for Palette {
    fn default() -> Self {
        Palette::HueShift { speed: 0.2 }
    }
}

// ---------------------------------------------------------------------------
// LightTrailParams — GPU uniform struct
// ---------------------------------------------------------------------------

/// Parameters packed into the `LightTrailParams` WGSL uniform struct.
///
/// Layout is designed for WGSL std140: 16-byte struct alignment, vec4
/// boundaries for array entries.  Each `f32` / `u32` field is 4 bytes.
/// The 15 scalar fields + 1 padding word = 64 bytes, followed by 8 × 16-byte
/// vec4 colour entries = 128 bytes, for a total of **192 bytes**.
///
/// `to_wire_bytes()` packs the struct manually (`.to_le_bytes()` per field)
/// matching the same pattern as `BlurParams`.  `bytemuck` is intentionally
/// absent from this crate — see `src/test_patterns.rs:193`.
#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct LightTrailParams {
    /// Normalised position of the trail head along the path (0.0–1.0).
    pub progress: f32,
    /// Fraction of the path covered by the fading tail (0.0–1.0).
    pub trail_length: f32,
    /// Pixel radius of the glowing head.
    pub head_size: f32,
    /// Width of the stroke in pixels.
    pub stroke_width: f32,
    /// Gaussian blur radius for the glow halo (pixels).
    pub glow_blur: f32,
    /// Opacity at the tail tip (0.0 = transparent, 1.0 = opaque).
    pub opacity_fade: f32,
    /// Fraction of the trail over which the gradient is spread (0.0–1.0).
    pub gradient_spread: f32,
    /// Start of the active sub-path (0.0–1.0).
    pub start: f32,
    /// End of the active sub-path (0.0–1.0).
    pub end: f32,
    /// 0 = normal; 1 = align stroke tangent to path direction.
    pub align: u32,
    /// Index of the path in the project's path list.
    pub path_index: u32,
    /// Number of linear segments used to approximate the path.
    pub sample_resolution: u32,
    /// 0 = `Palette::Fixed`, 1 = `Palette::HueShift`.
    pub palette_mode: u32,
    /// HueShift rotation speed (revolutions per second; ignored for Fixed).
    pub hue_shift_speed: f32,
    /// Number of valid colour stops in `palette_colors` (0–8).
    pub palette_len: u32,
    /// Explicit padding to reach the 16-byte boundary before the array.
    pub _pad0: u32,
    /// Up to 8 RGBA colour stops packed as `[f32; 4]` (channels 0.0–1.0).
    /// Unused slots are zeroed.
    pub palette_colors: [[f32; 4]; 8],
}

impl LightTrailParams {
    /// Pack the struct into LE bytes for GPU upload.
    ///
    /// Each scalar is written with `.to_le_bytes()`; array entries expand to
    /// four consecutive `f32` LE sequences.  Total is **192 bytes** matching
    /// the WGSL `LightTrailParams` struct size.
    pub fn to_wire_bytes(self) -> Vec<u8> {
        let mut bytes = Vec::with_capacity(192);

        bytes.extend_from_slice(&self.progress.to_le_bytes());
        bytes.extend_from_slice(&self.trail_length.to_le_bytes());
        bytes.extend_from_slice(&self.head_size.to_le_bytes());
        bytes.extend_from_slice(&self.stroke_width.to_le_bytes());
        bytes.extend_from_slice(&self.glow_blur.to_le_bytes());
        bytes.extend_from_slice(&self.opacity_fade.to_le_bytes());
        bytes.extend_from_slice(&self.gradient_spread.to_le_bytes());
        bytes.extend_from_slice(&self.start.to_le_bytes());
        bytes.extend_from_slice(&self.end.to_le_bytes());
        bytes.extend_from_slice(&self.align.to_le_bytes());
        bytes.extend_from_slice(&self.path_index.to_le_bytes());
        bytes.extend_from_slice(&self.sample_resolution.to_le_bytes());
        bytes.extend_from_slice(&self.palette_mode.to_le_bytes());
        bytes.extend_from_slice(&self.hue_shift_speed.to_le_bytes());
        bytes.extend_from_slice(&self.palette_len.to_le_bytes());
        bytes.extend_from_slice(&self._pad0.to_le_bytes());

        for color in &self.palette_colors {
            bytes.extend_from_slice(&color[0].to_le_bytes());
            bytes.extend_from_slice(&color[1].to_le_bytes());
            bytes.extend_from_slice(&color[2].to_le_bytes());
            bytes.extend_from_slice(&color[3].to_le_bytes());
        }

        bytes
    }

    /// Build a `LightTrailParams` from the `Effect::LightTrail` fields,
    /// applying clamping and palette conversion.
    ///
    /// - `progress` is the resolved modulator value (already `f32`).
    /// - Out-of-range scalars clamp silently to their documented ranges.
    /// - `Palette::Fixed` with > 8 stops silently truncates to 8.
    pub fn from_fields(
        progress: f32,
        trail_length: f32,
        head_size: f32,
        stroke_width: f32,
        glow_blur: f32,
        opacity_fade: f32,
        palette: &Palette,
        gradient_spread: f32,
        start: f32,
        end: f32,
        align: bool,
        path_index: u32,
        sample_resolution: u32,
    ) -> Self {
        let (palette_mode, hue_shift_speed, palette_len, palette_colors) = match palette {
            Palette::Fixed(stops) => {
                let n = stops.len().min(8) as u32;
                let mut colors = [[0.0_f32; 4]; 8];
                for (i, stop) in stops.iter().take(8).enumerate() {
                    colors[i] = [
                        stop[0] as f32 / 255.0,
                        stop[1] as f32 / 255.0,
                        stop[2] as f32 / 255.0,
                        stop[3] as f32 / 255.0,
                    ];
                }
                (0u32, 0.0_f32, n, colors)
            }
            Palette::HueShift { speed } => (1u32, *speed, 0u32, [[0.0_f32; 4]; 8]),
        };

        Self {
            progress,
            trail_length: trail_length.clamp(0.0, 1.0),
            head_size: head_size.clamp(1.0, 256.0),
            stroke_width: stroke_width.clamp(0.5, 32.0),
            glow_blur: glow_blur.clamp(0.0, 128.0),
            opacity_fade: opacity_fade.clamp(0.0, 1.0),
            gradient_spread: gradient_spread.clamp(0.0, 1.0),
            start: start.clamp(0.0, 1.0),
            end: end.clamp(0.0, 1.0),
            align: u32::from(align),
            path_index,
            sample_resolution: sample_resolution.clamp(64, 4096),
            palette_mode,
            hue_shift_speed,
            palette_len,
            _pad0: 0,
            palette_colors,
        }
    }
}

// ---------------------------------------------------------------------------
// Tests
// ---------------------------------------------------------------------------

#[cfg(test)]
mod tests {
    use super::*;
    use crate::effects::Effect;
    use crate::modulators::Modulator;

    // ------------------------------------------------------------------
    // 1. Serde round-trip — Effect::LightTrail at default params
    // ------------------------------------------------------------------
    #[test]
    fn light_trail_effect_serde_round_trip_defaults() {
        let e = Effect::LightTrail {
            progress: Modulator::Static(0.0),
            trail_length: 0.2,
            head_size: 12.0,
            stroke_width: 3.0,
            glow_blur: 8.0,
            opacity_fade: 0.7,
            palette: Palette::default(),
            gradient_spread: 1.0,
            start: 0.0,
            end: 1.0,
            align: false,
            path_index: 0,
            sample_resolution: 512,
        };
        let json = serde_json::to_string(&e).expect("serialize");
        let back: Effect = serde_json::from_str(&json).expect("deserialize");
        match back {
            Effect::LightTrail {
                trail_length,
                head_size,
                sample_resolution,
                ..
            } => {
                assert!((trail_length - 0.2).abs() < 1e-6);
                assert!((head_size - 12.0).abs() < 1e-6);
                assert_eq!(sample_resolution, 512);
            }
            other => panic!("expected LightTrail, got {other:?}"),
        }
    }

    // ------------------------------------------------------------------
    // 2. Serde round-trip — Palette::Fixed
    // ------------------------------------------------------------------
    #[test]
    fn palette_fixed_serde_round_trip() {
        let p = Palette::Fixed(vec![[255, 0, 0, 255], [0, 255, 0, 255], [0, 0, 255, 255]]);
        let json = serde_json::to_string(&p).expect("serialize");
        let back: Palette = serde_json::from_str(&json).expect("deserialize");
        match back {
            Palette::Fixed(stops) => {
                assert_eq!(stops.len(), 3);
                assert_eq!(stops[0], [255, 0, 0, 255]);
                assert_eq!(stops[1], [0, 255, 0, 255]);
                assert_eq!(stops[2], [0, 0, 255, 255]);
            }
            other => panic!("expected Palette::Fixed, got {other:?}"),
        }
    }

    // ------------------------------------------------------------------
    // 3. Serde round-trip — Palette::HueShift
    // ------------------------------------------------------------------
    #[test]
    fn palette_hue_shift_serde_round_trip() {
        let p = Palette::HueShift { speed: 0.5 };
        let json = serde_json::to_string(&p).expect("serialize");
        let back: Palette = serde_json::from_str(&json).expect("deserialize");
        match back {
            Palette::HueShift { speed } => {
                assert!((speed - 0.5).abs() < 1e-6, "speed {speed} ≠ 0.5");
            }
            other => panic!("expected HueShift, got {other:?}"),
        }
    }

    // ------------------------------------------------------------------
    // 4. Range clamping
    // ------------------------------------------------------------------
    #[test]
    fn light_trail_range_clamping() {
        // trail_length = 1.5 → 1.0
        let p = LightTrailParams::from_fields(
            0.0,  // progress
            1.5,  // trail_length (out of range high)
            12.0, // head_size
            3.0,  // stroke_width
            8.0,  // glow_blur
            0.7,  // opacity_fade
            &Palette::default(),
            1.0,   // gradient_spread
            0.0,   // start
            1.0,   // end
            false, // align
            0,     // path_index
            512,   // sample_resolution
        );
        assert!(
            (p.trail_length - 1.0).abs() < 1e-6,
            "trail_length 1.5 must clamp to 1.0, got {}",
            p.trail_length
        );

        // glow_blur = -5.0 → 0.0
        let p2 = LightTrailParams::from_fields(
            0.0,
            0.2,
            12.0,
            3.0,
            -5.0, // glow_blur (out of range low)
            0.7,
            &Palette::default(),
            1.0,
            0.0,
            1.0,
            false,
            0,
            512,
        );
        assert!(
            (p2.glow_blur - 0.0).abs() < 1e-6,
            "glow_blur -5.0 must clamp to 0.0, got {}",
            p2.glow_blur
        );

        // head_size = 0.0 → 1.0
        let p3 = LightTrailParams::from_fields(
            0.0,
            0.2,
            0.0, // head_size (out of range low)
            3.0,
            8.0,
            0.7,
            &Palette::default(),
            1.0,
            0.0,
            1.0,
            false,
            0,
            512,
        );
        assert!(
            (p3.head_size - 1.0).abs() < 1e-6,
            "head_size 0.0 must clamp to 1.0, got {}",
            p3.head_size
        );
    }

    // ------------------------------------------------------------------
    // 5. to_wire_bytes returns exactly 192 bytes
    // ------------------------------------------------------------------
    #[test]
    fn light_trail_wire_bytes_size() {
        let params = LightTrailParams::from_fields(
            0.5,
            0.2,
            12.0,
            3.0,
            8.0,
            0.7,
            &Palette::default(),
            1.0,
            0.0,
            1.0,
            false,
            0,
            512,
        );
        let bytes = params.to_wire_bytes();
        assert_eq!(
            bytes.len(),
            192,
            "to_wire_bytes must return 192 bytes, got {}",
            bytes.len()
        );
        // Also verify the Rust struct size (catches layout drift).
        assert_eq!(
            std::mem::size_of::<LightTrailParams>(),
            192,
            "size_of::<LightTrailParams>() must be 192"
        );
    }

    // ------------------------------------------------------------------
    // 6. Palette truncation: 12-color Fixed → palette_len == 8
    // ------------------------------------------------------------------
    #[test]
    fn palette_fixed_truncation_to_8_stops() {
        let stops: Vec<[u8; 4]> = (0u8..12).map(|i| [i * 20, 0, 0, 255]).collect();
        let palette = Palette::Fixed(stops);
        let params = LightTrailParams::from_fields(
            0.0, 0.2, 12.0, 3.0, 8.0, 0.7, &palette, 1.0, 0.0, 1.0, false, 0, 512,
        );
        assert_eq!(
            params.palette_len, 8,
            "12-color palette must be truncated to palette_len=8, got {}",
            params.palette_len
        );
        assert_eq!(
            params.palette_mode, 0,
            "Fixed palette must set palette_mode=0"
        );

        // Verify via wire bytes: palette array starts at byte offset 64
        // (16 scalar fields × 4 bytes each). Each stop occupies 16 bytes
        // (4 × f32). The struct holds exactly 8 slots so valid indices are
        // 0..=7; stops 8–11 from the input are silently dropped.
        let bytes = params.to_wire_bytes();
        assert_eq!(bytes.len(), 192, "wire bytes must be 192 bytes");

        // Stop 0: R = 0*20 = 0 → 0.0/255.0 as f32 LE
        let r0 = f32::from_le_bytes(bytes[64..68].try_into().unwrap());
        assert!((r0 - 0.0 / 255.0).abs() < 1e-4, "stop[0].r = {r0}");

        // Stop 1: R = 1*20 = 20 → 20.0/255.0 as f32 LE
        let r1 = f32::from_le_bytes(bytes[80..84].try_into().unwrap());
        assert!(
            (r1 - 20.0 / 255.0).abs() < 1e-4,
            "stop[1].r expected {}, got {r1}",
            20.0 / 255.0
        );

        // Stop 7 (last valid slot): R = 7*20 = 140 → 140.0/255.0 as f32 LE.
        // Stops 8–11 from the input are truncated; only the first 8 are written.
        let r7 = f32::from_le_bytes(bytes[64 + 7 * 16..64 + 7 * 16 + 4].try_into().unwrap());
        assert!(
            (r7 - 140.0 / 255.0).abs() < 1e-4,
            "stop[7].r expected {}, got {r7}",
            140.0 / 255.0
        );
    }
}
