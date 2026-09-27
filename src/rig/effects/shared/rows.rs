//! 010-T0.1 — row views: a fixture's pixels split into physical rows.
//!
//! The booth canvas is one wired run of 272 px that the wood splits into
//! three rows (150 centre, 88 bottom, 34 top). An effect that wants to draw
//! *across* a row — a comet sweep, a stroke, a wavefront — needs to know
//! where each row starts, how long it is and which way it was wired, and it
//! must keep working when that information is absent (inspector preview,
//! unit tests, `FixtureKind::Group`).
//!
//! [`RowView`] is that description, [`rows_or_single`] is the degrade rule
//! (spec 010 §A2, the row-geometry twin of `coords::pattern_uv`'s): an
//! empty or length-mismatched `EffectInput::rows` becomes one row spanning
//! every pixel, so an effect never has to check it itself.
//!
//! `RigRuntime` fills `EffectInput::rows` from its positions cache, for
//! every fixture kind (010-T0.3); an input that never went through it —
//! a preview, a unit test, a `Group` — degrades to the single row.

use smallvec::SmallVec;

use crate::rig::effects::EffectInput;

/// One physical row inside a fixture's pixel buffer: the pixels
/// `start .. start + len`, wired left-to-right unless `reversed`.
///
/// Indices are into the fixture's own `out` slice (wired order), the same
/// space `EffectInput::positions` uses.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct RowView {
    /// Buffer index of the row's first wired pixel.
    pub start: usize,
    /// Number of pixels in the row.
    pub len: usize,
    /// The row was wired right-to-left: buffer offset `0` is its visually
    /// *rightmost* pixel.
    pub reversed: bool,
}

impl RowView {
    /// Buffer index of the row's `local`-th pixel **in visual order**:
    /// `local = 0` is the visually leftmost pixel, so a `reversed` row
    /// counts down from its far end.
    ///
    /// The inverse of [`row_x`]'s indexing: `row_x(global(v) - start, row)`
    /// is `v / (len − 1)`. `local` past the end clamps to the last pixel
    /// (an effect that computes a spatial index must not be able to panic
    /// on a rounding edge); an empty row returns `start`.
    #[inline]
    pub fn global(&self, local: usize) -> usize {
        if self.len == 0 {
            return self.start;
        }
        let local = local.min(self.len - 1);
        if self.reversed {
            self.start + (self.len - 1 - local)
        } else {
            self.start + local
        }
    }

    /// The **visual → buffer** map, spelled out: buffer index of the pixel
    /// the audience sees at visual position `visual` (0 = visually leftmost).
    /// Same as [`RowView::global`]; the name exists because every effect that
    /// draws a moving point along a row (Comet, Core, Strokes, Riser) needs
    /// this direction and `global` does not say which way it goes.
    #[inline]
    pub fn buf_from_visual(&self, visual: usize) -> usize {
        self.global(visual)
    }

    /// `true` when the row lies inside an `n`-pixel buffer
    /// (`start + len <= n`), so `out[start..start + len]` cannot panic.
    #[inline]
    pub fn fits(&self, n: usize) -> bool {
        self.start.checked_add(self.len).is_some_and(|end| end <= n)
    }
}

/// Visual position of the row's `i`-th **buffer** pixel (`out[row.start +
/// i]`), normalised `0..1` from the row's visual left to its visual right.
///
/// `reversed` flips it, so `x` is always what the audience sees, never what
/// the solder order was. A one-pixel row is `0.5` (it has no left or
/// right); `i` past the end clamps.
#[inline]
pub fn row_x(i: usize, row: &RowView) -> f32 {
    if row.len <= 1 {
        return 0.5;
    }
    let i = i.min(row.len - 1);
    let x = i as f32 / (row.len - 1) as f32;
    if row.reversed { 1.0 - x } else { x }
}

/// The fixture's rows, or one row covering all `n` pixels.
///
/// **Degrade rule** (spec 010 §A2): `input.rows` is used only when it is
/// non-empty, its lengths sum to exactly `n`, *and* every row fits inside
/// the buffer (`start + len <= n`, [`RowView::fits`]) — so an effect may
/// slice `out[row.start..row.start + row.len]` without a guard. Anything else — no
/// geometry at all (preview, tests, `Group`), or rows left over from a
/// fixture of a different size — becomes `[{ start: 0, len: n, reversed:
/// false }]`. Effects call this instead of reading `input.rows`, exactly as
/// patterns call `pattern_uv` instead of indexing `positions`.
pub fn rows_or_single(input: &EffectInput, n: usize) -> SmallVec<[RowView; 4]> {
    let rows = input.rows;
    if !rows.is_empty()
        && rows.iter().map(|r| r.len).sum::<usize>() == n
        && rows.iter().all(|r| r.fits(n))
    {
        return SmallVec::from_slice(rows);
    }
    SmallVec::from_elem(
        RowView {
            start: 0,
            len: n,
            reversed: false,
        },
        1,
    )
}

#[cfg(test)]
mod tests {
    use super::*;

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

    fn with_rows(rows: &[RowView]) -> EffectInput<'_> {
        EffectInput {
            rows,
            ..EffectInput::STILL
        }
    }

    #[test]
    fn degrade_rule_covers_absent_and_mismatched_rows() {
        let single = |n: usize| RowView {
            start: 0,
            len: n,
            reversed: false,
        };

        // No geometry at all.
        assert_eq!(&rows_or_single(&EffectInput::STILL, 60)[..], &[single(60)]);
        // Right rows, right total.
        assert_eq!(&rows_or_single(&with_rows(&BOOTH), 272)[..], &BOOTH[..]);
        // Right rows, wrong fixture length.
        assert_eq!(&rows_or_single(&with_rows(&BOOTH), 271)[..], &[single(271)]);
        assert_eq!(&rows_or_single(&with_rows(&BOOTH), 0)[..], &[single(0)]);
        // Zero pixels, no rows: still exactly one (empty) row, never none.
        assert_eq!(rows_or_single(&EffectInput::STILL, 0).len(), 1);
        // Right total, but a row that starts past the end: degrade, so an
        // effect may slice `out[start..start + len]` unguarded.
        let overlapping = [
            RowView {
                start: 0,
                len: 150,
                reversed: false,
            },
            RowView {
                start: 100,
                len: 88,
                reversed: false,
            },
            RowView {
                start: 300,
                len: 34,
                reversed: false,
            },
        ];
        assert_eq!(
            &rows_or_single(&with_rows(&overlapping), 272)[..],
            &[single(272)]
        );
        assert!(BOOTH.iter().all(|r| r.fits(272)));
        assert!(!overlapping[2].fits(272));
        // The visual → buffer alias is the same map as `global`.
        let rev = RowView {
            start: 10,
            len: 5,
            reversed: true,
        };
        assert_eq!(rev.buf_from_visual(0), rev.global(0));
        assert_eq!(rev.buf_from_visual(0), 14);
    }

    #[test]
    fn global_honours_reversed_and_clamps() {
        let fwd = RowView {
            start: 150,
            len: 88,
            reversed: false,
        };
        assert_eq!(fwd.global(0), 150);
        assert_eq!(fwd.global(87), 237);
        assert_eq!(
            fwd.global(999),
            237,
            "clamps instead of running off the row"
        );

        let rev = RowView {
            start: 150,
            len: 88,
            reversed: true,
        };
        assert_eq!(rev.global(0), 237, "visual left is the far end of the wire");
        assert_eq!(rev.global(87), 150);
        assert_eq!(rev.global(999), 150);

        let empty = RowView {
            start: 7,
            len: 0,
            reversed: true,
        };
        assert_eq!(empty.global(3), 7);
    }

    #[test]
    fn row_x_endpoints_are_visual() {
        let fwd = BOOTH[0];
        assert_eq!(row_x(0, &fwd), 0.0);
        assert_eq!(row_x(149, &fwd), 1.0);
        assert!((row_x(74, &fwd) - 0.5).abs() < 0.01);
        assert_eq!(row_x(999, &fwd), 1.0);

        let rev = RowView {
            reversed: true,
            ..fwd
        };
        assert_eq!(row_x(0, &rev), 1.0);
        assert_eq!(row_x(149, &rev), 0.0);

        // A one-pixel row has no left or right.
        let one = RowView {
            start: 3,
            len: 1,
            reversed: false,
        };
        assert_eq!(row_x(0, &one), 0.5);
        assert_eq!(
            row_x(
                0,
                &RowView {
                    reversed: true,
                    ..one
                }
            ),
            0.5
        );
        assert_eq!(row_x(0, &RowView { len: 0, ..one }), 0.5);
    }

    /// `global` and `row_x` are inverses: the visual position of the pixel
    /// `global(v)` is `v / (len − 1)`, wired either way.
    #[test]
    fn global_and_row_x_are_inverses() {
        for reversed in [false, true] {
            let row = RowView {
                start: 238,
                len: 34,
                reversed,
            };
            for v in 0..row.len {
                let x = row_x(row.global(v) - row.start, &row);
                assert!(
                    (x - v as f32 / 33.0).abs() < 1e-6,
                    "reversed = {reversed}, v = {v}"
                );
            }
        }
    }
}
