//! 009-T1.8 — CPU golden image for the generative-pattern path.
//!
//! Ungated (no `gpu-tests`): patterns are pure CPU, so the picture they draw
//! on a panel can be pinned in every `make test`. Renders `amber_swirl` at
//! default params, phase 0, on a 64×36 panel through the *real* runtime
//! (placement → `pixel_positions` → `EffectInput` geometry → pattern), and
//! compares against `tests/golden/amber_swirl_panel.png` at a per-channel
//! tolerance of 2. Rewrite with:
//!
//! ```text
//! UPDATE_GOLDEN=1 cargo nextest run --test pattern_golden
//! ```

use std::path::Path;

use image::{ImageBuffer, Rgba};
use rmap::rig::effects::EffectInput;
use rmap::rig::mapper::panel_cell_for_index;
use rmap::rig::runtime::RigRuntime;
use rmap::rig::schema::{
    FixtureContent, FixtureKind, PanelOrigin, Patch, Placement, Rig, RigFixture, RigFixtureId,
    Wiring,
};

const W: u16 = 64;
const H: u16 = 36;
const GOLDEN: &str = "tests/golden/amber_swirl_panel.png";

fn swirl_panel_rig() -> Rig {
    Rig {
        universes: vec![],
        fixtures: vec![RigFixture {
            id: RigFixtureId(1),
            name: "swirl panel".into(),
            kind: FixtureKind::Panel {
                cols: W,
                rows: H,
                wiring: Wiring::Progressive,
                origin: PanelOrigin::default(),
            },
            patch: Patch::default(),
            placement: Placement {
                pos: [0.5, 0.5],
                size: [0.9, 0.9],
                rotation_deg: 0.0,
            },
            content: FixtureContent::Effect {
                effect_id: "amber_swirl".into(),
                params: Default::default(),
                palette: "amber".into(),
            },
            enabled: true,
        }],
    }
}

/// Render the panel to a row-major RGBA8 image (wire order → grid cell).
fn render() -> Vec<u8> {
    let rig = swirl_panel_rig();
    let mut rt = RigRuntime::new();
    let frame = rt.tick(&rig, &EffectInput::STILL, None);
    let colors = &frame.fixtures[0].colors;
    let kind = &rig.fixtures[0].kind;
    let mut img = vec![0u8; usize::from(W) * usize::from(H) * 4];
    for (i, c) in colors.iter().enumerate() {
        let (col, row) = panel_cell_for_index(kind, i);
        let o = (usize::from(row) * usize::from(W) + usize::from(col)) * 4;
        img[o..o + 4].copy_from_slice(&[c.0, c.1, c.2, 255]);
    }
    img
}

#[test]
fn amber_swirl_panel_golden() {
    let got = render();
    let (w, h) = (u32::from(W), u32::from(H));
    if std::env::var("UPDATE_GOLDEN").as_deref() == Ok("1") {
        let img: ImageBuffer<Rgba<u8>, Vec<u8>> = ImageBuffer::from_raw(w, h, got).unwrap();
        img.save(GOLDEN).expect("write golden");
        eprintln!("UPDATE_GOLDEN=1: wrote {GOLDEN}");
        return;
    }
    let golden = image::open(GOLDEN)
        .unwrap_or_else(|e| panic!("open {GOLDEN}: {e} — run once with UPDATE_GOLDEN=1"))
        .to_rgba8();
    assert_eq!((golden.width(), golden.height()), (w, h));
    let max = golden
        .as_raw()
        .iter()
        .zip(&got)
        .map(|(a, b)| a.abs_diff(*b))
        .max()
        .unwrap_or(0);
    if max > 2 {
        let actual = format!("{GOLDEN}.actual.png");
        let img: ImageBuffer<Rgba<u8>, Vec<u8>> = ImageBuffer::from_raw(w, h, got).unwrap();
        img.save(Path::new(&actual)).ok();
        panic!("{GOLDEN}: max channel diff {max} > 2; wrote {actual}");
    }
}

/// Sanity on the picture itself, independent of the stored PNG: the
/// swirl leaves true-black gaps and never emits blue on the amber ramp.
#[test]
fn amber_swirl_panel_has_black_gaps_and_no_blue() {
    let got = render();
    let px: Vec<&[u8]> = got.chunks(4).collect();
    assert!(
        px.iter().any(|p| p[0..3] == [0, 0, 0]),
        "no true-black pixel"
    );
    assert!(px.iter().any(|p| p[0] > 200), "no bright amber pixel");
    assert!(px.iter().all(|p| p[2] == 0), "blue channel must stay 0");
}
