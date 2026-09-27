//! 010-T0.6 — the booth family's shared helper layer: WLED's `bf_*` helpers
//! plus the slice of FastLED byte math the booth effects are written in.
//!
//! Every item here names the C++ it replaces, because the port's whole
//! value is that the *look* survives: these are not "a smoothstep" and "a
//! blur", they are **the** ones the booth was tuned against. Two of them
//! are easy to swap for a lookalike and get a subtly wrong picture:
//!
//! - [`smootherstep`] is `bf_smooth` (quintic, `6t⁵−15t⁴+10t³`). The
//!   pattern library's `shared::smoothstep` is the *cubic*
//!   `t²(3−2t)` — a different curve with a different tail. Every WLED
//!   envelope in this family uses the quintic one.
//! - [`blur1d`]'s `amount` is FastLED's `fract8` blur amount, **not** a
//!   radius in pixels. WLED's per-row "blur 40" is `blur1d(row, 40)`.
//!
//! The byte math ([`scale8`], [`qadd8`], [`nscale8`], [`blend`]) is FastLED
//! semantics, verified against
//! `.pio/libdeps/esp32dev/FastLED/src/{lib8tion/scale8.h, lib8tion/math8.h,
//! colorutils.cpp, pixeltypes.h}` — including `FASTLED_SCALE8_FIXED 1`,
//! which is the library default (`fastled_config.h:42`) and changes
//! `scale8` from `(i·s)>>8` to `(i·(s+1))>>8`. Saturating adds and integer
//! truncation are load-bearing: they are what stops a bloom from wrapping
//! and what makes a dying ember reach exact black.
//!
//! Everything is pure and allocation-free; the only state is [`Rng32`] and
//! [`SeqTracker`], both of which an effect owns in its `StepEffect::State`.

use crate::rig::color::Rgb;
use crate::rig::effects::{hash_u32, seed32, unit_f32};

// Row geometry is spec 010 §A2's, shared with the rest of the effect
// library — re-exported so a booth effect imports one module. Not every
// re-export has a caller in the binary crate yet (`main.rs` compiles the
// modules itself), same as `effects::shared`'s.
#[allow(unused_imports)]
pub use crate::rig::effects::shared::rows::{RowView, row_x, rows_or_single};

// ---------------------------------------------------------------------------
// Envelopes and scalar math
// ---------------------------------------------------------------------------

/// WLED `bf_smooth` (`FX.cpp:5890`): **smoother**step, `t³(t(6t−15)+10)`,
/// with `t` clamped to `0..1` first.
///
/// **Distinct from `effects::shared::smoothstep`**, which is the classic
/// *cubic* `t²(3−2t)`. The quintic additionally has zero second derivative
/// at both ends, so a swell leaves and reaches its plateau without the
/// faint kink the cubic shows on a slow 20-second fade — which is exactly
/// the timescale this family lives on. Every booth envelope (pre-cut dim,
/// ember cool-down, riser build, night-arc lanes) uses this one; reach for
/// the cubic only when porting code that genuinely used `smoothstep`.
#[inline]
pub fn smootherstep(t: f32) -> f32 {
    // `is_nan` first: NaN must not propagate into a pixel value.
    if t.is_nan() || t <= 0.0 {
        return 0.0;
    }
    if t >= 1.0 {
        return 1.0;
    }
    t * t * t * (t * (t * 6.0 - 15.0) + 10.0)
}

/// WLED `mapf` (`util.cpp:608`): the float twin of Arduino's `map()`,
/// `(x − in_min)·(out_max − out_min)/(in_max − in_min) + out_min`.
///
/// **No clamping**, exactly like the original — `x` outside `in_min..in_max`
/// extrapolates. The booth `@`-metadata slider decoding relies on that
/// (`mapf(SEGMENT.custom1, 0, 255, lo, hi)` with a slider value that is
/// already in range), so a clamping version would silently change
/// nothing today and hide a real out-of-range bug tomorrow.
#[inline]
pub fn mapf(x: f32, in_min: f32, in_max: f32, out_min: f32, out_max: f32) -> f32 {
    (x - in_min) * (out_max - out_min) / (in_max - in_min) + out_min
}

/// The one-pole coefficient of WLED's `KTAU(tau)` macro: `dt / (tau + dt)`,
/// the fraction of the way an exponential smoother with time constant
/// `tau` travels toward its target in a step of `dt`.
///
/// **Seconds, not milliseconds.** WLED computed `dt` in ms and wrote
/// `KTAU(400)`; rmap's `EffectInput::dt_secs` is seconds, so the same
/// smoother is `ktau(0.4, dt)`. Divide every ported WLED tau by 1000.
///
/// `0.0` when `dt <= 0` (a paused show clock, or a fixture's first frame):
/// a frozen clock must freeze the envelope, not snap it.
#[inline]
pub fn ktau(tau_s: f32, dt_s: f32) -> f32 {
    if dt_s <= 0.0 {
        return 0.0;
    }
    dt_s / (tau_s + dt_s).max(1e-9)
}

/// One step of an exponential smoother: `cur + (target − cur)·ktau(tau, dt)`.
///
/// `tau_s` in **seconds** (see [`ktau`]). Frame-rate independent, so a
/// dropped frame catches up instead of stalling the envelope, and a paused
/// clock (`dt_s == 0`) returns `cur` unchanged.
#[inline]
pub fn ema(cur: f32, target: f32, tau_s: f32, dt_s: f32) -> f32 {
    cur + (target - cur) * ktau(tau_s, dt_s)
}

// ---------------------------------------------------------------------------
// FastLED byte math
// ---------------------------------------------------------------------------

/// FastLED `scale8` (`lib8tion/scale8.h:30`) in its **`FASTLED_SCALE8_FIXED`
/// form**, `(i·(s+1)) >> 8`, which is the library default
/// (`fastled_config.h:42` defines it as `1`).
///
/// That `+1` is why `scale8(x, 255) == x` exactly — the un-fixed
/// `(i·s)>>8` loses a step at full scale. This is **not** `scale8_video`
/// (`scale8.h:112`), which adds one to any non-zero input so a fading pixel
/// never reaches black; the booth wants the plain form, because
/// [`blur1d`] and the black floors depend on colours actually reaching 0.
///
/// Verified against `nscale8x3` (`scale8.h:357`), the function
/// `CRGB::nscale8` — and therefore `blur1d` — actually calls.
#[inline]
pub fn scale8(i: u8, s: u8) -> u8 {
    ((i as u16 * (s as u16 + 1)) >> 8) as u8
}

/// FastLED `qadd8` (`lib8tion/math8.h:28`): add, saturating at 255.
#[inline]
pub fn qadd8(a: u8, b: u8) -> u8 {
    a.saturating_add(b)
}

/// FastLED `CRGB::nscale8(u8)` (`pixeltypes.h:399` → `nscale8x3`): scale
/// every channel by `s/256` with [`scale8`].
#[inline]
pub fn nscale8(c: Rgb, s: u8) -> Rgb {
    Rgb(scale8(c.0, s), scale8(c.1, s), scale8(c.2, s))
}

/// FastLED `CRGB::operator+=` (per-channel [`qadd8`]) — additive compositing
/// that clips to white instead of wrapping to black.
#[inline]
pub fn add_sat(a: Rgb, b: Rgb) -> Rgb {
    Rgb(qadd8(a.0, b.0), qadd8(a.1, b.1), qadd8(a.2, b.2))
}

/// FastLED `CRGB::operator|=` (`pixeltypes.h:444`): per-channel **maximum**,
/// verified from the header — `|` on a `CRGB` is not a bitwise or.
///
/// Strokes composites overlapping strokes with it: two strokes crossing
/// keep the brighter colour instead of summing to a white hotspot.
#[inline]
pub fn max_channel(a: Rgb, b: Rgb) -> Rgb {
    Rgb(a.0.max(b.0), a.1.max(b.1), a.2.max(b.2))
}

/// FastLED `blend(p1, p2, amountOfP2)` (`colorutils.cpp:317` → `nblend` →
/// `blend8`), per channel: `((a·256 + b) + b·amt − a·amt) >> 8`.
///
/// The `FASTLED_SCALE8_FIXED` formula, so `amount == 0` is exactly `a` and
/// `amount == 255` is exactly `b` (the un-fixed form can never reach `b`).
/// Computed in `u32` here; the C++ relies on that expression fitting `u16`
/// exactly, which it does, so the results are identical.
#[inline]
pub fn blend(a: Rgb, b: Rgb, amount: u8) -> Rgb {
    #[inline]
    fn blend8(a: u8, b: u8, amt: u8) -> u8 {
        let partial = ((a as u32) << 8) + b as u32 + b as u32 * amt as u32 - a as u32 * amt as u32;
        (partial >> 8) as u8
    }
    Rgb(
        blend8(a.0, b.0, amount),
        blend8(a.1, b.1, amount),
        blend8(a.2, b.2, amount),
    )
}

/// FastLED `blur1d` (`colorutils.cpp:429`), the booth's only spatial
/// filter, applied **per row** (WLED: 44 Aurora, 40 Riser, 26 Embers, 24
/// Core, 18 Comet, 10 Strokes).
///
/// `amount` is a `fract8` blur **amount**, not a radius: the kernel is a
/// fixed 3 taps, `[seep, keep, seep]` with `keep = 255 − amount` and
/// `seep = amount >> 1`, and `amount` only decides how much of each pixel
/// leaks to its two neighbours. `0` is the identity, `172` is the widest
/// even spread, above that it flickers. WLED's "blur 40" is
/// `blur1d(row, 40)`.
///
/// Single pass, `O(n)`, in place: each pixel hands its `seep` share
/// backwards to `i−1` immediately and forwards to `i+1` through
/// `carryover`. Adds saturate, and `scale8` truncates, so total light is
/// **not** exactly conserved — by design in FastLED, so repeated blurring
/// slowly clears to black. (For a single lit pixel and an even `amount` it
/// happens to be exact: `keep + 2·seep == 255`.)
pub fn blur1d(row: &mut [Rgb], amount: u8) {
    let keep = 255 - amount;
    let seep = amount >> 1;
    let mut carryover = Rgb(0, 0, 0);
    for i in 0..row.len() {
        let px = row[i];
        let part = nscale8(px, seep);
        let cur = add_sat(nscale8(px, keep), carryover);
        if i > 0 {
            row[i - 1] = add_sat(row[i - 1], part);
        }
        row[i] = cur;
        carryover = part;
    }
}

// ---------------------------------------------------------------------------
// Black floors
// ---------------------------------------------------------------------------

/// WLED `bf_black_floor` (`FX.cpp:5895`): black out a pixel whose channel
/// **sum** is at or below `thresh`.
///
/// The gentlest of the three. Its comment in FX.cpp is the reason it
/// exists: on `BF_FESTIVAL` amber the per-channel form
/// ([`black_floor_rgb`] at `40,16,4`) fires up to a scaled brightness of
/// ~35/255, i.e. it eats ~86 % of Riser's rest-field range and leaves a
/// visible band. The sum test fires at ~5/255 instead — same speck floor,
/// no band. **Riser** uses it with `thresh = 8`.
#[inline]
pub fn black_floor_sum(c: Rgb, thresh: u16) -> Rgb {
    if c.0 as u16 + c.1 as u16 + c.2 as u16 <= thresh {
        Rgb(0, 0, 0)
    } else {
        c
    }
}

/// Black out a pixel whose **brightest** channel is at or below `thresh`
/// (`FX.cpp:7522, 8165, 8359`: `uint8_t mx = max(max(r,g),b); if (mx <= T)`).
///
/// **Comet** uses 40, **Embers** and **Strokes** 20 — a "gentle snap" so an
/// isolated dying particle does not step to zero with a visible pop while
/// the palette is already near-black there.
#[inline]
pub fn black_floor_max(c: Rgb, thresh: u8) -> Rgb {
    if c.0.max(c.1).max(c.2) <= thresh {
        Rgb(0, 0, 0)
    } else {
        c
    }
}

/// Black out a pixel only when **all three** channels are at or below their
/// own threshold (`FX.cpp:7728, 7956`: `if (c.r <= R && c.g <= G && c.b <= B)`).
///
/// The strictest shape, and the one tuned to warm content: the thresholds
/// descend `r > g > b` because a dim amber speck is mostly red. **Core**
/// uses `(40, 16, 4)`, **Aurora** the quieter `(24, 10, 3)`.
#[inline]
pub fn black_floor_rgb(c: Rgb, r: u8, g: u8, b: u8) -> Rgb {
    if c.0 <= r && c.1 <= g && c.2 <= b {
        Rgb(0, 0, 0)
    } else {
        c
    }
}

// ---------------------------------------------------------------------------
// Warm white
// ---------------------------------------------------------------------------

/// The booth's white: `CRGB(255, 224, 170)` (`FX.cpp:7292`). Not `#FFFFFF` —
/// a beat accent gets its contrast from colour *temperature* against the
/// amber field, and a pure white reads as a cold club strobe in a meadow.
pub const WARM_WHITE: Rgb = Rgb(255, 224, 170);

/// Channel ratios of the post-blur warm-white **bloom**,
/// `c += CRGB(fv, fv·0.9, fv·0.6)` (`FX.cpp:6095` and six twins). Used by
/// the field-style effects for the swell that sits on top of the palette.
pub const WARM_BLOOM: [f32; 3] = [1.0, 0.9, 0.6];

/// Channel ratios of a particle **head** pop,
/// `buf[idx] += CRGB(w, w·0.88, w·0.6)` (`FX.cpp:7497, 7512, 7722`) — Comet's
/// head and Core's pulse crest. A hair more amber than [`WARM_BLOOM`]
/// (green 0.88 vs 0.9): a moving head is already the brightest thing on
/// the row, so it buys its contrast with luminance and stays on the warm
/// side rather than punching toward white.
pub const WARM_HEAD: [f32; 3] = [1.0, 0.88, 0.6];

/// Add `w` (in **0..255 colour units**, not 0..1) of warm white to `c`,
/// weighted per channel by `ratio` — the port of
/// `c += CRGB(fv, (uint8_t)(fv·0.9), (uint8_t)(fv·0.6))`.
///
/// Matches the C++ down to the rounding: each channel is **truncated** to
/// `u8` (the `(uint8_t)` cast), then added with [`qadd8`], so the result
/// clips to white instead of wrapping. Negative or NaN `w` contributes
/// nothing. Pass [`WARM_BLOOM`] or [`WARM_HEAD`] as `ratio`.
#[inline]
pub fn warm_add(c: Rgb, w: f32, ratio: [f32; 3]) -> Rgb {
    #[inline]
    fn byte(v: f32) -> u8 {
        if v.is_nan() || v <= 0.0 {
            return 0;
        }
        if v >= 255.0 { 255 } else { v as u8 }
    }
    add_sat(
        c,
        Rgb(byte(w * ratio[0]), byte(w * ratio[1]), byte(w * ratio[2])),
    )
}

// ---------------------------------------------------------------------------
// Rows
// ---------------------------------------------------------------------------

/// WLED's `rowOff` (`FX.cpp:5805` and five twins): a small horizontal
/// offset per row — row 0 → `0.0`, odd rows → `+0.06`, even rows → `−0.06`.
///
/// The booth's three rows sit on slightly different planes of the wood, so
/// the field effects shear their sample position by this much to stop the
/// rows reading as one flat wall. WLED hard-coded the three-row case
/// (`r==1 ? .06 : r==2 ? -.06 : 0`); generalising by parity keeps that
/// exact behaviour and gives a sane answer for a 5-row fixture.
#[inline]
pub fn row_offset(r: usize) -> f32 {
    if r == 0 {
        0.0
    } else if r % 2 == 1 {
        0.06
    } else {
        -0.06
    }
}

/// Pick a row with probability proportional to its pixel count — the
/// generalisation of WLED's hard-coded `rr = hw_random16(272); row = rr <
/// 150 ? 0 : rr < 238 ? 1 : 2` (`FX.cpp:8095, 8126, 8299`).
///
/// Spawning uniformly *per row* would crowd the 34-px top row with as many
/// embers as the 150-px centre; spawning uniformly *per pixel* keeps the
/// density even, which is what the booth was tuned to look like. Returns
/// `0` for an empty slice or all-zero lengths (never panics, never indexes
/// past the end).
pub fn weighted_row(rng: &mut Rng32, rows: &[RowView]) -> usize {
    let total: usize = rows.iter().map(|r| r.len).sum();
    if rows.is_empty() || total == 0 {
        return 0;
    }
    let mut pick = rng.below(total as u32) as usize;
    for (i, row) in rows.iter().enumerate() {
        if pick < row.len {
            return i;
        }
        pick -= row.len;
    }
    rows.len() - 1
}

// ---------------------------------------------------------------------------
// Randomness and event counters
// ---------------------------------------------------------------------------

/// The booth's deterministic RNG, replacing WLED's `hw_random8`/`hw_random16`
/// (which read the ESP32's hardware entropy and are therefore unreproducible).
///
/// A counter run through `effects::hash_u32` (`lowbias32`): cheap, no
/// multiply-heavy state, and — the point — **seeded from
/// `EffectInput::seed`**, so a golden test replays the exact spark field
/// the last run drew. Seed it once in the effect's `State`, never per
/// frame, or consecutive frames draw the same numbers.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Rng32 {
    /// Counter state. `next_u32` increments it and hashes the result.
    pub s: u32,
}

impl Rng32 {
    /// Seed from an `EffectInput::seed`, folded to 32 bits by
    /// `effects::seed32` (the same fold the pattern library and the GPU
    /// `PatternUniform.seed` use).
    #[inline]
    pub fn new(seed: u64) -> Self {
        Self { s: seed32(seed) }
    }

    /// Next raw word: `hash_u32(s += 1)`.
    #[inline]
    pub fn next_u32(&mut self) -> u32 {
        self.s = self.s.wrapping_add(1);
        hash_u32(self.s)
    }

    /// A value in `0..n`. Multiply-shift rather than `%`, so the
    /// distribution does not skew toward low values for an `n` that is not
    /// a power of two. `0` when `n == 0` — a caller that just asked for a
    /// row index of an empty fixture gets a usable answer, not a panic.
    #[inline]
    pub fn below(&mut self, n: u32) -> u32 {
        if n == 0 {
            return 0;
        }
        ((self.next_u32() as u64 * n as u64) >> 32) as u32
    }

    /// A float in `[0, 1)` (`effects::unit_f32`: the top 24 bits, exact in
    /// `f32`).
    #[inline]
    pub fn unit(&mut self) -> f32 {
        unit_f32(self.next_u32())
    }

    /// `true` with probability `p`. `p <= 0` never fires, `p >= 1` always
    /// does (`unit()` is `< 1.0`).
    #[inline]
    pub fn chance(&mut self, p: f32) -> bool {
        self.unit() < p
    }
}

/// 010-T0.4's [`SeqTracker`](crate::modulators::SeqTracker), re-exported
/// so a booth effect imports one module.
///
/// It consumes a monotonic audio event counter (`AudioFeatures::onset_seq`
/// / `kick_seq`): the FFT hop (~43 Hz) and the frame rate (~60 Hz) do not
/// divide, so a boolean "there was an onset" would be read twice or
/// missed, while `take(seq)` returns how many events happened since the
/// previous call and can never double-count. A spawner still acts **once
/// per frame** no matter what it returns — after a stall or a resumed show
/// clock it can be a burst of a dozen.
#[allow(unused_imports)]
pub use crate::modulators::SeqTracker;

#[cfg(test)]
mod tests {
    use super::*;

    // -----------------------------------------------------------------
    // Envelopes
    // -----------------------------------------------------------------

    #[test]
    fn smootherstep_endpoints_midpoint_and_monotonicity() {
        assert_eq!(smootherstep(0.0), 0.0);
        assert_eq!(smootherstep(1.0), 1.0);
        assert_eq!(smootherstep(-3.0), 0.0, "clamps below");
        assert_eq!(smootherstep(4.0), 1.0, "clamps above");
        assert_eq!(smootherstep(f32::NAN), 0.0, "NaN must not reach a pixel");
        assert!(
            (smootherstep(0.5) - 0.5).abs() < 1e-6,
            "symmetric about 0.5"
        );

        // Monotone to within f32: the quintic's tails are flat enough
        // that consecutive samples near 1.0 can differ by a few ulps in
        // the wrong direction (0.9999999 -> 0.9999994 at t = 0.998).
        let mut prev = 0.0f32;
        for i in 0..=1000 {
            let v = smootherstep(i as f32 / 1000.0);
            assert!(v >= prev - 1e-6, "not monotone at {i}: {prev} -> {v}");
            assert!((0.0..=1.0).contains(&v));
            prev = prev.max(v);
        }

        // The quintic is flatter than the cubic near both ends — the whole
        // reason this family does not reuse `shared::smoothstep`.
        let cubic = crate::rig::effects::smoothstep(0.0, 1.0, 0.25);
        assert!(
            smootherstep(0.25) < cubic,
            "quintic {} should sit below cubic {cubic} at t = 0.25",
            smootherstep(0.25)
        );
    }

    #[test]
    fn mapf_matches_the_arduino_formula_and_does_not_clamp() {
        assert_eq!(mapf(0.0, 0.0, 255.0, 2.0, 8.0), 2.0);
        assert_eq!(mapf(255.0, 0.0, 255.0, 2.0, 8.0), 8.0);
        assert!((mapf(127.5, 0.0, 255.0, 2.0, 8.0) - 5.0).abs() < 1e-5);
        assert_eq!(mapf(-255.0, 0.0, 255.0, 2.0, 8.0), -4.0, "extrapolates");
        assert_eq!(mapf(510.0, 0.0, 255.0, 2.0, 8.0), 14.0, "extrapolates");
        // Inverted output range is legitimate (WLED uses it for reversed sliders).
        assert_eq!(mapf(0.0, 0.0, 1.0, 10.0, 0.0), 10.0);
    }

    #[test]
    fn ktau_is_zero_without_time_and_ema_converges() {
        assert_eq!(ktau(0.4, 0.0), 0.0, "a paused clock freezes the envelope");
        assert_eq!(ktau(0.4, -1.0), 0.0);
        assert_eq!(ema(0.25, 1.0, 0.4, 0.0), 0.25);

        // One time constant covers ~1 − 1/e of the distance when stepped
        // finely; the coefficient itself is dt/(tau+dt).
        assert!((ktau(1.0, 1.0) - 0.5).abs() < 1e-6);

        let mut v = 0.0;
        for _ in 0..2000 {
            v = ema(v, 1.0, 0.1, 0.01);
        }
        assert!((v - 1.0).abs() < 1e-3, "did not converge: {v}");

        // And back down again — symmetric, no drift.
        for _ in 0..2000 {
            v = ema(v, 0.0, 0.1, 0.01);
        }
        assert!(v.abs() < 1e-3, "did not release: {v}");
    }

    // -----------------------------------------------------------------
    // FastLED byte math
    // -----------------------------------------------------------------

    #[test]
    fn scale8_is_the_fixed_variant() {
        // The `+1` form: full scale is exact, unlike (i*s)>>8.
        assert_eq!(scale8(255, 255), 255);
        assert_eq!(scale8(200, 255), 200);
        assert_eq!(scale8(255, 0), 0, "not scale8_video: zero is reachable");
        assert_eq!(scale8(1, 1), 0);
        assert_eq!(scale8(255, 128), 128);
        // scale8(255, s) == s for every s — what makes blur1d's kernel sum to 255.
        for s in 0..=255u8 {
            assert_eq!(scale8(255, s), s, "scale8(255, {s})");
        }
    }

    #[test]
    fn saturating_and_max_composites() {
        assert_eq!(qadd8(200, 100), 255);
        assert_eq!(qadd8(200, 55), 255);
        assert_eq!(qadd8(200, 54), 254);
        assert_eq!(add_sat(Rgb(250, 10, 0), Rgb(10, 10, 10)), Rgb(255, 20, 10));
        assert_eq!(
            max_channel(Rgb(10, 200, 30), Rgb(90, 100, 30)),
            Rgb(90, 200, 30),
            "`|=` on a CRGB is a per-channel max, not a bitwise or"
        );
        assert_eq!(nscale8(Rgb(255, 128, 0), 128), Rgb(128, 64, 0));
        assert_eq!(nscale8(Rgb(255, 128, 3), 0), Rgb(0, 0, 0));
    }

    #[test]
    fn blend_reaches_both_endpoints() {
        let a = Rgb(0, 40, 200);
        let b = Rgb(255, 10, 0);
        assert_eq!(blend(a, b, 0), a);
        assert_eq!(blend(a, b, 255), b);
        let mid = blend(a, b, 128);
        assert!(mid.0 > 120 && mid.0 < 136, "{mid:?}");
        assert!(mid.1 > 20 && mid.1 < 30, "{mid:?}");
        assert!(mid.2 > 95 && mid.2 < 105, "{mid:?}");
        // Monotone in `amount`, per channel.
        let mut prev = 0u8;
        for amt in 0..=255u8 {
            let v = blend(Rgb(0, 0, 0), Rgb(255, 255, 255), amt).0;
            assert!(v >= prev, "not monotone at {amt}");
            prev = v;
        }
    }

    // -----------------------------------------------------------------
    // blur1d
    // -----------------------------------------------------------------

    fn lit(n: usize, at: usize, v: u8) -> Vec<Rgb> {
        let mut row = vec![Rgb(0, 0, 0); n];
        row[at] = Rgb(v, v, v);
        row
    }

    fn sum(row: &[Rgb]) -> u32 {
        row.iter().map(|c| c.0 as u32).sum()
    }

    #[test]
    fn blur1d_spreads_symmetrically_and_keeps_the_light() {
        for amount in [26u8, 40, 44, 64, 172] {
            let mut row = lit(11, 5, 255);
            blur1d(&mut row, amount);
            assert_eq!(
                row[4], row[6],
                "amount {amount}: the 3-tap kernel is symmetric"
            );
            if amount <= 170 {
                // `keep >= seep` only while amount <= 170; above that
                // FastLED's kernel inverts and the neighbours outshine the
                // centre — its documented "wider spreading, but increasing
                // flicker" regime (173..255).
                assert!(
                    row[5].0 > row[4].0,
                    "amount {amount}: centre stays brightest"
                );
            }
            assert_eq!(sum(&row), 255 - (amount & 1) as u32, "amount {amount}");
            // Nothing leaks past one pixel in a single pass.
            assert!(row[..4].iter().all(|c| *c == Rgb(0, 0, 0)));
            assert!(row[7..].iter().all(|c| *c == Rgb(0, 0, 0)));
        }
    }

    #[test]
    fn blur1d_amount_zero_is_the_identity() {
        let before = lit(8, 3, 200);
        let mut row = before.clone();
        blur1d(&mut row, 0);
        assert_eq!(row, before);
    }

    #[test]
    fn blur1d_never_panics_on_degenerate_rows() {
        blur1d(&mut [], 64);
        let mut one = vec![Rgb(255, 255, 255)];
        blur1d(&mut one, 64);
        // keep = 191, seep = 32: the forward seep has nowhere to go.
        assert_eq!(one[0], Rgb(191, 191, 191));
        let mut two = vec![Rgb(255, 0, 0), Rgb(0, 0, 0)];
        blur1d(&mut two, 64);
        assert_eq!(two, vec![Rgb(191, 0, 0), Rgb(32, 0, 0)]);
    }

    #[test]
    fn blur1d_repeated_clears_to_black() {
        // FastLED's documented behaviour: light is not conserved across
        // many passes, so a blur eventually acts as a slow fade.
        let mut row = lit(32, 16, 255);
        for _ in 0..400 {
            blur1d(&mut row, 64);
        }
        assert!(sum(&row) < 255, "repeated blur should lose light");
    }

    // -----------------------------------------------------------------
    // Black floors
    // -----------------------------------------------------------------

    #[test]
    fn black_floors_fire_at_their_threshold_and_not_above() {
        // Riser: sum 8.
        assert_eq!(black_floor_sum(Rgb(3, 3, 2), 8), Rgb(0, 0, 0));
        assert_eq!(black_floor_sum(Rgb(3, 3, 3), 8), Rgb(3, 3, 3));
        assert_eq!(black_floor_sum(Rgb(0, 0, 0), 8), Rgb(0, 0, 0));

        // Comet: max 40. Embers/Strokes: max 20.
        assert_eq!(black_floor_max(Rgb(40, 40, 40), 40), Rgb(0, 0, 0));
        assert_eq!(black_floor_max(Rgb(41, 0, 0), 40), Rgb(41, 0, 0));
        assert_eq!(black_floor_max(Rgb(20, 8, 1), 20), Rgb(0, 0, 0));
        assert_eq!(black_floor_max(Rgb(20, 21, 1), 20), Rgb(20, 21, 1));

        // Core (40,16,4) and Aurora (24,10,3): all three must be under.
        assert_eq!(black_floor_rgb(Rgb(40, 16, 4), 40, 16, 4), Rgb(0, 0, 0));
        assert_eq!(black_floor_rgb(Rgb(41, 16, 4), 40, 16, 4), Rgb(41, 16, 4));
        assert_eq!(black_floor_rgb(Rgb(40, 17, 4), 40, 16, 4), Rgb(40, 17, 4));
        assert_eq!(black_floor_rgb(Rgb(40, 16, 5), 40, 16, 4), Rgb(40, 16, 5));
        assert_eq!(black_floor_rgb(Rgb(24, 10, 3), 24, 10, 3), Rgb(0, 0, 0));
        assert_eq!(black_floor_rgb(Rgb(25, 10, 3), 24, 10, 3), Rgb(25, 10, 3));

        // The sum floor is the gentler one on warm content: a mid-amber
        // speck the per-channel floor would eat survives it.
        let speck = Rgb(35, 16, 3);
        assert_eq!(black_floor_rgb(speck, 40, 16, 4), Rgb(0, 0, 0));
        assert_eq!(black_floor_sum(speck, 8), speck);
    }

    // -----------------------------------------------------------------
    // Warm white
    // -----------------------------------------------------------------

    #[test]
    fn warm_add_is_warm_truncating_and_saturating() {
        assert_eq!(WARM_WHITE, Rgb(255, 224, 170));

        let c = warm_add(Rgb(0, 0, 0), 100.0, WARM_BLOOM);
        assert_eq!(c, Rgb(100, 90, 60), "truncated like the (uint8_t) cast");
        let h = warm_add(Rgb(0, 0, 0), 100.0, WARM_HEAD);
        assert_eq!(h, Rgb(100, 88, 60));
        assert!(
            h.1 < c.1,
            "the head pop is a touch more amber than the field bloom"
        );

        // Saturates to white rather than wrapping to black.
        assert_eq!(
            warm_add(Rgb(250, 250, 250), 255.0, WARM_BLOOM),
            Rgb(255, 255, 255)
        );
        assert_eq!(
            warm_add(Rgb(200, 0, 0), 1000.0, WARM_BLOOM),
            Rgb(255, 255, 255)
        );

        // Nothing at or below zero, and NaN contributes nothing.
        assert_eq!(warm_add(Rgb(10, 10, 10), 0.0, WARM_BLOOM), Rgb(10, 10, 10));
        assert_eq!(
            warm_add(Rgb(10, 10, 10), -50.0, WARM_BLOOM),
            Rgb(10, 10, 10)
        );
        assert_eq!(
            warm_add(Rgb(10, 10, 10), f32::NAN, WARM_BLOOM),
            Rgb(10, 10, 10)
        );
    }

    // -----------------------------------------------------------------
    // Rows
    // -----------------------------------------------------------------

    #[test]
    fn row_offset_generalises_wleds_three_row_rule() {
        assert_eq!(row_offset(0), 0.0);
        assert_eq!(row_offset(1), 0.06);
        assert_eq!(row_offset(2), -0.06);
        assert_eq!(row_offset(3), 0.06);
        assert_eq!(row_offset(4), -0.06);
    }

    const BOOTH: [RowView; 3] = [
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

    #[test]
    fn weighted_row_is_proportional_to_pixel_count() {
        let mut rng = Rng32::new(0xB007);
        let mut hits = [0u32; 3];
        const N: u32 = 10_000;
        for _ in 0..N {
            hits[weighted_row(&mut rng, &BOOTH)] += 1;
        }
        let expect = [150.0 / 272.0, 88.0 / 272.0, 34.0 / 272.0];
        for r in 0..3 {
            let got = hits[r] as f32 / N as f32;
            assert!(
                (got - expect[r]).abs() < 0.03,
                "row {r}: got {got}, want {}",
                expect[r]
            );
        }
    }

    #[test]
    fn weighted_row_degenerate_inputs_return_zero() {
        let mut rng = Rng32::new(7);
        assert_eq!(weighted_row(&mut rng, &[]), 0);
        let empty = [RowView {
            start: 0,
            len: 0,
            reversed: false,
        }; 2];
        assert_eq!(weighted_row(&mut rng, &empty), 0);
        // A single row is always row 0, whatever the draw.
        let one = [RowView {
            start: 0,
            len: 272,
            reversed: false,
        }];
        for _ in 0..64 {
            assert_eq!(weighted_row(&mut rng, &one), 0);
        }
        // Zero-length rows are never selected.
        let mixed = [
            RowView {
                start: 0,
                len: 0,
                reversed: false,
            },
            RowView {
                start: 0,
                len: 10,
                reversed: false,
            },
        ];
        for _ in 0..256 {
            assert_eq!(weighted_row(&mut rng, &mixed), 1);
        }
    }

    // -----------------------------------------------------------------
    // Rng32 / SeqTracker
    // -----------------------------------------------------------------

    #[test]
    fn rng32_is_deterministic_per_seed() {
        let a: Vec<u32> = (0..32).map(|_| Rng32::new(42).next_u32()).collect();
        assert!(a.iter().all(|v| *v == a[0]), "a fresh Rng32 replays");

        let mut x = Rng32::new(42);
        let mut y = Rng32::new(42);
        let mut z = Rng32::new(43);
        let xs: Vec<u32> = (0..64).map(|_| x.next_u32()).collect();
        let ys: Vec<u32> = (0..64).map(|_| y.next_u32()).collect();
        let zs: Vec<u32> = (0..64).map(|_| z.next_u32()).collect();
        assert_eq!(xs, ys, "same seed, same stream");
        assert_ne!(xs, zs, "different seed, different stream");
        assert!(
            xs.windows(2).any(|w| w[0] != w[1]),
            "the stream must advance"
        );
    }

    #[test]
    fn rng32_below_stays_in_range_and_unit_in_zero_one() {
        let mut rng = Rng32::new(0xDEAD_BEEF_CAFE);
        assert_eq!(rng.below(0), 0, "no panic, no division by zero");
        for n in 1..=37u32 {
            for _ in 0..200 {
                assert!(rng.below(n) < n, "below({n}) out of range");
            }
        }
        assert_eq!(rng.below(1), 0);
        for _ in 0..1000 {
            let u = rng.unit();
            assert!((0.0..1.0).contains(&u), "unit() = {u}");
        }
        assert!(!rng.chance(0.0), "p = 0 never fires");
        assert!(rng.chance(1.0), "p = 1 always fires (unit() < 1.0)");
    }

    #[test]
    fn seq_tracker_counts_each_event_once_and_wraps() {
        let mut t = SeqTracker::default();
        assert_eq!(t.take(0), 0);
        assert_eq!(t.take(3), 3, "a burst after a stall");
        assert_eq!(t.take(3), 0, "no double count on an idle frame");
        assert_eq!(t.take(4), 1);
        // A primed tracker ignores the counter's history.
        let mut p = SeqTracker::new(1000);
        assert_eq!(p.take(1000), 0);
        assert_eq!(p.take(1002), 2);

        // Wrapping: the counter is free to run forever.
        let mut w = SeqTracker::new(u32::MAX - 1);
        assert_eq!(w.take(1), 3);
        assert_eq!(w.take(1), 0);
    }
}
