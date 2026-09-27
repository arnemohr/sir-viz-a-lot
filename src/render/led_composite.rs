//! 009-T4.2 (spec D9 / F11) — the LED composite and the canvas tap's source.
//!
//! A layer's [`LayerOutputs`](crate::project::schema::LayerOutputs) says
//! whether it composites into the projector (`warp_rt`) and/or the LEDs (the
//! canvas tap that `CanvasSample` fixtures read). While every enabled,
//! visible layer is on both, the two composites are the same image: the tap
//! samples `warp_rt` and nothing is added to the frame. When some layer is on
//! exactly one ([`Project::led_composite_needed`]), `render_m5_pipeline`
//! records a second `Compositor::composite` over the LED subset into
//! [`LedComposite::view`] — on the passes-1–4 encoder, before
//! `canvas_tap.record` and before that encoder's submit (the pattern
//! timestamps resolve right after it) — and the tap is re-pointed here.
//!
//! The target is allocated with `warp_rt` (same size and format, via
//! `make_warp_render_target`) and replaced with it in `resize_m5_gpu`, so
//! toggling a layer mid-show never allocates. The tap is rebound only when
//! its source *changes* (or on resize), never per frame.
//!
//! [`Project::led_composite_needed`]: crate::project::Project::led_composite_needed

/// Which render target the canvas tap currently samples.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TapSource {
    /// `warp_rt` — the projector composite (the default; no extra pass).
    Projector,
    /// `led_rt` — the LED composite (some layer is on one output only).
    Leds,
}

/// The LED render target plus the tap-source bookkeeping.
pub struct LedComposite {
    texture: wgpu::Texture,
    view: wgpu::TextureView,
    tap_source: TapSource,
    /// Tap rebinds caused by a source switch (not by resize). Diagnostic.
    source_switches: u64,
}

impl LedComposite {
    /// Wrap a freshly made `led_rt` (from `make_warp_render_target`, same
    /// size and format as `warp_rt`). The tap starts on the projector.
    pub fn new(texture: wgpu::Texture, view: wgpu::TextureView) -> Self {
        Self {
            texture,
            view,
            tap_source: TapSource::Projector,
            source_switches: 0,
        }
    }

    /// The LED composite's target view.
    pub fn view(&self) -> &wgpu::TextureView {
        &self.view
    }

    /// The target texture (`COPY_SRC`, like `warp_rt`).
    // Read by the render-graph test; the binary only uses the view.
    #[allow(dead_code)]
    pub fn texture(&self) -> &wgpu::Texture {
        &self.texture
    }

    /// Which target the tap samples right now.
    #[allow(dead_code)]
    pub fn tap_source(&self) -> TapSource {
        self.tap_source
    }

    /// How many times the tap was re-pointed because its source changed.
    #[allow(dead_code)]
    pub fn source_switches(&self) -> u64 {
        self.source_switches
    }

    /// Replace the target after a resize (`resize_m5_gpu`, alongside
    /// `warp_rt`) and re-point the tap at whichever source it was on, at
    /// the new size. `warp_rt_view` must already be the replacement.
    pub fn resize(
        &mut self,
        device: &wgpu::Device,
        texture: wgpu::Texture,
        view: wgpu::TextureView,
        tap: &mut crate::render::canvas_tap::CanvasTapPass,
        warp_rt_view: &wgpu::TextureView,
    ) {
        self.texture = texture;
        self.view = view;
        let size = (self.texture.width(), self.texture.height());
        let src = match self.tap_source {
            TapSource::Projector => warp_rt_view,
            TapSource::Leds => &self.view,
        };
        tap.rebind(device, size, src);
    }

    /// Point the tap at the source this frame needs: `led_rt` when
    /// `split`, `warp_rt` otherwise. Rebinds only on a change. Call before
    /// `canvas_tap.record`, on the frame's encoder timeline.
    pub fn select_tap_source(
        &mut self,
        device: &wgpu::Device,
        split: bool,
        tap: &mut crate::render::canvas_tap::CanvasTapPass,
        warp_rt_view: &wgpu::TextureView,
    ) {
        let want = if split {
            TapSource::Leds
        } else {
            TapSource::Projector
        };
        if want == self.tap_source {
            return;
        }
        let size = (self.texture.width(), self.texture.height());
        let src = match want {
            TapSource::Projector => warp_rt_view,
            TapSource::Leds => &self.view,
        };
        tap.rebind(device, size, src);
        self.tap_source = want;
        self.source_switches += 1;
        tracing::debug!(source = ?want, "canvas tap source switched");
    }
}
