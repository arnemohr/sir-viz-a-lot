//! 007-T2.4 — rig blackout reaches the wire.
//!
//! Sibling to `tests/artnet_blackout.rs` (P5.10.3), which covers the
//! Phase-5 fixture-group path. This one covers the *rig* path: the
//! simulator's packed universes (`RigRuntime::tick` →
//! `PackReport::frames`) and the Art-Net sender that forwards them
//! (`RigArtNet::send`).
//!
//! The pure half (packed bytes are all-zero under blackout) runs with no
//! features at all. The wire half is `lighting`-gated and, like
//! `artnet_blackout.rs`, uses a loopback UDP listener rather than
//! `NullTransport`: `NullTransport` swallows the bytes, so it can prove the
//! send path doesn't panic but not that the zeros actually left the
//! process. Loopback is equally hermetic (no node, no LAN traffic — the
//! socket is bound to `127.0.0.1:0`) and asserts the real claim.

use rmap::rig::color::Rgb;
use rmap::rig::effects::EffectInput;
use rmap::rig::runtime::RigRuntime;
use rmap::rig::schema::{
    ColorOrder, FixtureContent, FixtureKind, Patch, Placement, Rig, RigFixture, RigFixtureId,
    UniverseConfig,
};
use rmap::rig::tap::CanvasTap;

/// A rig with one universe and one 24-pixel solid-white strip on it.
/// `artnet_dest` is filled in by the wire test; `None` here.
fn white_strip_rig(dest: Option<String>, rate_hz: u16) -> Rig {
    Rig {
        universes: vec![UniverseConfig {
            id: 1,
            label: "Rig".into(),
            artnet_dest: dest,
            rate_hz,
        }],
        fixtures: vec![RigFixture {
            id: RigFixtureId(1),
            name: "strip".into(),
            kind: FixtureKind::Strip {
                count: 24,
                reverse: false,
            },
            patch: Patch {
                universe: 1,
                start_channel: 1,
                color_order: ColorOrder::Rgb,
                transfer: rmap::rig::schema::Transfer::LEGACY,
            },
            placement: Placement::default(),
            content: FixtureContent::Solid {
                rgb: [255, 255, 255],
            },
            enabled: true,
        }],
    }
}

fn input(t_secs: f32) -> EffectInput<'static> {
    EffectInput {
        t_secs,
        beat_phase: 0.0,
        bar_phase: 0.0,
        bpm: 120.0,
        audio: None,
        seed: 0,
        ..rmap::rig::effects::EffectInput::STILL
    }
}

/// Blackout zeroes the packed DMX bytes *and* the simulated pixels the
/// stage draws — one simulation, both consumers, same frame (spec §5.1).
#[test]
fn rig_blackout_zeroes_packed_frames() {
    let rig = white_strip_rig(None, 44);
    let mut rt = RigRuntime::new();

    let frame = rt.tick(&rig, &input(0.0), None);
    assert_eq!(frame.report.frames.len(), 1);
    assert_eq!(&frame.report.frames[0].data[0..3], &[255, 255, 255]);
    assert!(frame.fixtures[0].colors.iter().all(|c| *c != Rgb(0, 0, 0)));

    rt.set_blackout(true);
    let frame = rt.tick(&rig, &input(0.1), None);
    assert!(
        frame
            .report
            .frames
            .iter()
            .all(|u| u.data.iter().all(|b| *b == 0)),
        "blackout must zero every packed DMX byte"
    );
    assert!(
        frame.fixtures[0].colors.iter().all(|c| *c == Rgb(0, 0, 0)),
        "blackout must zero the pixels the stage draws, in the same frame"
    );

    rt.set_blackout(false);
    let frame = rt.tick(&rig, &input(0.2), None);
    assert_eq!(&frame.report.frames[0].data[0..3], &[255, 255, 255]);
}

/// 008-T1.5 — blackout reaches canvas-sampled pixels too. The sampler
/// writes `slot.colors` from the tap instead of `render_content`, so the
/// blackout branch has to sit *ahead* of it, not inside the content match;
/// a tap that keeps arriving during blackout must not light the rig.
#[test]
fn rig_blackout_zeroes_canvas_sampled_pixels() {
    let mut rig = white_strip_rig(None, 44);
    rig.fixtures[0].content = FixtureContent::CanvasSample {
        params: Default::default(),
    };
    // A tap that stays lit for the whole test — the GPU half keeps its
    // `latest` across a blackout frame by design (spec 008: "the rig zeroes
    // itself on blackout").
    let tap = CanvasTap::solid(64, 64, Rgb(255, 255, 255));
    let mut rt = RigRuntime::new();

    let frame = rt.tick(&rig, &input(0.0), Some(&tap));
    assert_eq!(frame.tap_dims, Some([64, 64]));
    assert!(
        frame.fixtures[0]
            .colors
            .iter()
            .all(|c| *c == Rgb(255, 255, 255)),
        "the tap should paint the strip white before blackout"
    );
    assert_eq!(&frame.report.frames[0].data[0..3], &[255, 255, 255]);

    rt.set_blackout(true);
    let frame = rt.tick(&rig, &input(0.1), Some(&tap));
    assert!(
        frame.fixtures[0].colors.iter().all(|c| *c == Rgb(0, 0, 0)),
        "blackout must zero canvas-sampled pixels on the stage"
    );
    assert!(
        frame
            .report
            .frames
            .iter()
            .all(|u| u.data.iter().all(|b| *b == 0)),
        "blackout must zero every packed DMX byte, tap or no tap"
    );

    rt.set_blackout(false);
    let frame = rt.tick(&rig, &input(0.2), Some(&tap));
    assert_eq!(
        &frame.report.frames[0].data[0..3],
        &[255, 255, 255],
        "release restores the sampled colour (smoothing defaults to 0)"
    );
}

#[cfg(feature = "lighting")]
mod wire {
    use std::net::{SocketAddr, UdpSocket};
    use std::time::{Duration, Instant};

    use artnet_protocol::ArtCommand;
    use rmap::rig::runtime::{RigArtNet, RigRuntime};

    use rmap::rig::color::Rgb;
    use rmap::rig::schema::FixtureContent;
    use rmap::rig::tap::CanvasTap;

    use super::{input, white_strip_rig};

    /// Receive Art-Net packets until one satisfies `pred`, or `timeout`
    /// elapses. Returns the matching packet's DMX payload.
    fn recv_until(
        sock: &UdpSocket,
        timeout: Duration,
        pred: impl Fn(&[u8]) -> bool,
    ) -> Option<Vec<u8>> {
        let deadline = Instant::now() + timeout;
        let mut buf = [0u8; 1024];
        while Instant::now() < deadline {
            let Ok((len, _)) = sock.recv_from(&mut buf) else {
                continue;
            };
            let Ok(ArtCommand::Output(out)) = ArtCommand::from_buffer(&buf[..len]) else {
                continue;
            };
            let data: Vec<u8> = out.data.as_ref().to_vec();
            if pred(&data) {
                return Some(data);
            }
        }
        None
    }

    /// 007-T2.4 — the rig's Art-Net sender puts the simulator's frames on
    /// the wire, and a blacked-out frame arrives as all zeros.
    #[test]
    fn rig_artnet_sends_colour_then_zeros_on_blackout() {
        let listener = UdpSocket::bind("127.0.0.1:0").expect("bind listener");
        listener
            .set_read_timeout(Some(Duration::from_millis(100)))
            .expect("set_read_timeout");
        let addr: SocketAddr = listener.local_addr().expect("local_addr");

        // 200 Hz so the per-universe rate limiter doesn't swallow the
        // blackout frame while the test is waiting on it.
        let rig = white_strip_rig(Some(addr.to_string()), 200);
        let mut rt = RigRuntime::new();
        let mut net = RigArtNet::new();

        // Drive a few frames of white, as the render loop would.
        for i in 0..8 {
            let frame = rt.tick(&rig, &input(i as f32 * 0.005), None);
            net.send(&rig, &frame.report.frames);
            std::thread::sleep(Duration::from_millis(6));
        }

        let lit = recv_until(&listener, Duration::from_secs(2), |d| {
            d[0..3] == [255, 255, 255]
        })
        .expect("expected a lit Art-Net frame from the rig sender");
        assert_eq!(&lit[0..3], &[255, 255, 255]);

        assert!(net.active(), "rig traffic must register as DMX activity");
        assert!(
            net.activity().contains_key(&1),
            "per-universe activity map must carry universe 1 (007-T2.7)"
        );

        // Blackout: the very next simulated frame is zero, and that is what
        // goes out.
        rt.set_blackout(true);
        for i in 0..8 {
            let frame = rt.tick(&rig, &input(0.1 + i as f32 * 0.005), None);
            assert!(
                frame
                    .report
                    .frames
                    .iter()
                    .all(|u| u.data.iter().all(|b| *b == 0)),
                "blackout must zero the packed frame before it is sent"
            );
            net.send(&rig, &frame.report.frames);
            std::thread::sleep(Duration::from_millis(6));
        }

        let dark = recv_until(&listener, Duration::from_secs(2), |d| {
            d.iter().take(72).all(|b| *b == 0)
        })
        .expect("expected an all-zero Art-Net frame after blackout");
        assert!(dark.iter().take(72).all(|b| *b == 0));
    }

    /// 008-T1.10 — spec 008 §Verification: "with a `127.0.0.1` dest the
    /// Art-Net bytes follow". `rig_blackout_zeroes_canvas_sampled_pixels`
    /// (above) proves the tap reaches the *packed* frame; this one proves
    /// the packed frame reaches the wire when the content is
    /// `CanvasSample` rather than a `StripEffect`. Distinguishing colour
    /// (not white) so the assertion also pins the `Rgb` order the packer
    /// emits, and the pixels are sampled from a solid tap, so every LED on
    /// the strip carries it.
    #[test]
    fn rig_artnet_sends_canvas_sampled_colour() {
        let listener = UdpSocket::bind("127.0.0.1:0").expect("bind listener");
        listener
            .set_read_timeout(Some(Duration::from_millis(100)))
            .expect("set_read_timeout");
        let addr: SocketAddr = listener.local_addr().expect("local_addr");

        let mut rig = white_strip_rig(Some(addr.to_string()), 200);
        rig.fixtures[0].content = FixtureContent::CanvasSample {
            params: Default::default(),
        };
        // A solid tap: every sample point, inside the frame or clamped to
        // its edge, returns the same colour.
        let tap = CanvasTap::solid(64, 64, Rgb(200, 40, 90));

        let mut rt = RigRuntime::new();
        let mut net = RigArtNet::new();
        for i in 0..8 {
            let frame = rt.tick(&rig, &input(i as f32 * 0.005), Some(&tap));
            net.send(&rig, &frame.report.frames);
            std::thread::sleep(Duration::from_millis(6));
        }

        let lit = recv_until(&listener, Duration::from_secs(2), |d| {
            d[0..3] == [200, 40, 90]
        })
        .expect("expected the canvas-sampled colour on the wire");
        // 24 px × 3 channels: the whole strip carries it, not just pixel 0.
        assert!(
            lit[0..72].chunks_exact(3).all(|px| px == [200u8, 40, 90]),
            "every pixel of a CanvasSample strip over a solid tap must carry \
             the tap colour; got {:?}",
            &lit[0..12]
        );
        assert!(
            net.active(),
            "canvas-sampled rig traffic registers activity"
        );
    }

    /// A universe with no `artnet_dest` never opens a socket — the rig is a
    /// simulator first; the wire is opt-in per universe.
    #[test]
    fn universe_without_dest_sends_nothing() {
        let rig = white_strip_rig(None, 44);
        let mut rt = RigRuntime::new();
        let mut net = RigArtNet::new();
        for i in 0..4 {
            let frame = rt.tick(&rig, &input(i as f32 * 0.01), None);
            net.send(&rig, &frame.report.frames);
        }
        assert!(!net.active());
        assert!(net.activity().is_empty());
    }

    /// 009-T1.6 — the LED transfer curve is on the wire: a mid-grey solid
    /// strip at `gamma 2.2` arrives as 56s, at identity as 128s, and
    /// blackout is still exact zeros at the curved gamma.
    #[test]
    fn rig_artnet_bytes_follow_the_led_transfer() {
        use rmap::rig::schema::Transfer;
        for (transfer, expect) in [(Transfer::LED, 56u8), (Transfer::LEGACY, 128u8)] {
            let listener = UdpSocket::bind("127.0.0.1:0").expect("bind listener");
            listener
                .set_read_timeout(Some(Duration::from_millis(100)))
                .expect("set_read_timeout");
            let addr: SocketAddr = listener.local_addr().expect("local_addr");
            let mut rig = white_strip_rig(Some(addr.to_string()), 200);
            rig.fixtures[0].content = FixtureContent::Solid {
                rgb: [128, 128, 128],
            };
            rig.fixtures[0].patch.transfer = transfer;
            let mut rt = RigRuntime::new();
            let mut net = RigArtNet::new();
            for i in 0..8 {
                let frame = rt.tick(&rig, &input(i as f32 * 0.005), None);
                net.send(&rig, &frame.report.frames);
                std::thread::sleep(Duration::from_millis(6));
            }
            let got = recv_until(&listener, Duration::from_secs(2), |d| d[0] != 0)
                .expect("expected a lit Art-Net frame");
            assert_eq!(&got[0..3], &[expect; 3], "gamma {}", transfer.gamma);

            rt.set_blackout(true);
            for i in 0..8 {
                let frame = rt.tick(&rig, &input(0.1 + i as f32 * 0.005), None);
                net.send(&rig, &frame.report.frames);
                std::thread::sleep(Duration::from_millis(6));
            }
            let dark = recv_until(&listener, Duration::from_secs(2), |d| {
                d[0..72].iter().all(|&b| b == 0)
            })
            .expect("expected an all-zero frame under blackout");
            assert!(dark[0..72].iter().all(|&b| b == 0));
        }
    }
}
