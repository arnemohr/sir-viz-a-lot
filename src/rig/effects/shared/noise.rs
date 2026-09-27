//! Deterministic gradient noise — no RNG state, no new crates. Lattice
//! gradients come from the 32-bit `effects::hash_u32`, so the same
//! `(p, seed)` always gives the same value on every machine *and* on the GPU:
//! `src/render/shaders/patterns/prelude.wgsl` ports these functions line for
//! line (009-T2.0, spec F1). Change one, change both.
//!
//! - [`noise3`] / [`fbm3`]: endless fields (sample with `t_secs` on an axis).
//! - [`circle_noise`]: `noise3` sampled on a circle, so `phase 0` and
//!   `phase 1` are the *same* sample — a loopable 1D signal.
//!
//! The public API takes the `u64` seed the CPU carries; the `*_s32` variants
//! take the already-folded 32-bit seed ([`super::seed32`]) the GPU uniform
//! carries — they are what the parity tests compare.

use super::{hash_u32, seed32};

/// The 12 cube-edge gradient directions of improved Perlin noise.
const GRADS: [[f32; 3]; 12] = [
    [1.0, 1.0, 0.0],
    [-1.0, 1.0, 0.0],
    [1.0, -1.0, 0.0],
    [-1.0, -1.0, 0.0],
    [1.0, 0.0, 1.0],
    [-1.0, 0.0, 1.0],
    [1.0, 0.0, -1.0],
    [-1.0, 0.0, -1.0],
    [0.0, 1.0, 1.0],
    [0.0, -1.0, 1.0],
    [0.0, 1.0, -1.0],
    [0.0, -1.0, -1.0],
];

/// Nested 32-bit hash of a lattice point; the index is integer (`% 12`), so
/// CPU and GPU pick the same gradient bit-for-bit.
#[inline]
fn lattice_grad(ix: i32, iy: i32, iz: i32, seed: u32) -> [f32; 3] {
    let h = hash_u32(ix as u32 ^ hash_u32(iy as u32 ^ hash_u32(iz as u32 ^ seed)));
    GRADS[(h % 12) as usize]
}

#[inline]
fn fade(t: f32) -> f32 {
    t * t * t * (t * (t * 6.0 - 15.0) + 10.0)
}

#[inline]
fn lerp(a: f32, b: f32, t: f32) -> f32 {
    a + (b - a) * t
}

/// 3D gradient noise in `−1..1`, continuous (quintic fade → C² smooth).
pub fn noise3(p: [f32; 3], seed: u64) -> f32 {
    noise3_s32(p, seed32(seed))
}

/// [`noise3`] with an already-folded 32-bit seed (the GPU's form).
pub fn noise3_s32(p: [f32; 3], seed: u32) -> f32 {
    let fl = [p[0].floor(), p[1].floor(), p[2].floor()];
    let i = [fl[0] as i32, fl[1] as i32, fl[2] as i32];
    let f = [p[0] - fl[0], p[1] - fl[1], p[2] - fl[2]];
    let dot = |dx: i32, dy: i32, dz: i32| {
        let g = lattice_grad(i[0] + dx, i[1] + dy, i[2] + dz, seed);
        g[0] * (f[0] - dx as f32) + g[1] * (f[1] - dy as f32) + g[2] * (f[2] - dz as f32)
    };
    let (u, v, w) = (fade(f[0]), fade(f[1]), fade(f[2]));
    let x00 = lerp(dot(0, 0, 0), dot(1, 0, 0), u);
    let x10 = lerp(dot(0, 1, 0), dot(1, 1, 0), u);
    let x01 = lerp(dot(0, 0, 1), dot(1, 0, 1), u);
    let x11 = lerp(dot(0, 1, 1), dot(1, 1, 1), u);
    let y0 = lerp(x00, x10, v);
    let y1 = lerp(x01, x11, v);
    lerp(y0, y1, w).clamp(-1.0, 1.0)
}

/// Fractal sum of `octaves` (clamped `1..=6`) [`noise3`] layers, each at
/// double frequency and half amplitude, normalised back into `−1..1`.
pub fn fbm3(p: [f32; 3], octaves: u32, seed: u64) -> f32 {
    fbm3_s32(p, octaves, seed32(seed))
}

/// [`fbm3`] with an already-folded 32-bit seed; octave `o` uses `seed + o`.
pub fn fbm3_s32(p: [f32; 3], octaves: u32, seed: u32) -> f32 {
    let (mut sum, mut amp, mut norm, mut freq) = (0.0, 1.0, 0.0, 1.0);
    for o in 0..octaves.clamp(1, 6) {
        sum += amp
            * noise3_s32(
                [p[0] * freq, p[1] * freq, p[2] * freq],
                seed.wrapping_add(o),
            );
        norm += amp;
        amp *= 0.5;
        freq *= 2.0;
    }
    sum / norm
}

/// Loopable noise: [`noise3`] on a circle of `radius` in the xy-plane.
/// `phase` is wrapped into `[0, 1)` *before* the trig, so `phase 1.0` is
/// bit-identical to `phase 0.0` (`sin(2π)` is not exactly `0` in `f32`).
/// Larger `radius` = more variation per loop.
pub fn circle_noise(phase: f32, radius: f32, seed: u64) -> f32 {
    circle_noise_s32(phase, radius, seed32(seed))
}

/// [`circle_noise`] with an already-folded 32-bit seed.
pub fn circle_noise_s32(phase: f32, radius: f32, seed: u32) -> f32 {
    let a = phase.rem_euclid(1.0) * std::f32::consts::TAU;
    let (s, c) = a.sin_cos();
    noise3_s32([radius * c, radius * s, 0.0], seed)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn range_and_determinism() {
        for i in 0..2000 {
            let p = [i as f32 * 0.137, i as f32 * -0.071, i as f32 * 0.019];
            let n = noise3(p, 7);
            assert!((-1.0..=1.0).contains(&n));
            assert_eq!(n, noise3(p, 7));
            let f = fbm3(p, 4, 7);
            assert!((-1.0..=1.0).contains(&f));
        }
    }

    #[test]
    fn seeds_differ() {
        let p = [1.3, 2.7, 0.4];
        assert_ne!(noise3(p, 1), noise3(p, 2));
    }

    #[test]
    fn circle_noise_seam_is_exact() {
        for seed in 0..8 {
            assert_eq!(circle_noise(0.0, 1.5, seed), circle_noise(1.0, 1.5, seed));
            assert_eq!(circle_noise(0.25, 1.5, seed), circle_noise(1.25, 1.5, seed));
        }
    }

    #[test]
    fn continuity_bound() {
        let eps = 1e-3;
        for i in 0..500 {
            let p = [i as f32 * 0.31, i as f32 * 0.17, 0.5];
            let d = (noise3(p, 3) - noise3([p[0] + eps, p[1], p[2]], 3)).abs();
            assert!(d < 10.0 * eps, "jump {d} at {p:?}");
        }
    }

    #[test]
    fn not_constant() {
        let vals: Vec<f32> = (0..64)
            .map(|i| noise3([i as f32 * 0.37, 0.2, 0.9], 5))
            .collect();
        let spread = vals.iter().cloned().fold(f32::MIN, f32::max)
            - vals.iter().cloned().fold(f32::MAX, f32::min);
        assert!(spread > 0.3, "noise looks flat: {spread}");
    }
}
