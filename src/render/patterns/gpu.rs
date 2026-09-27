//! 009-T2.1 / T2.4 — GPU side of pattern layers (spec D5, D7).
//!
//! - [`PatternUniform`]: `#[repr(C)]` mirror of the prelude's WGSL struct,
//!   128 bytes; its offsets are pinned against
//!   `assemble::PATTERN_UNIFORM_LAYOUT` (which `build.rs` checks against
//!   naga's layout of the WGSL side).
//! - [`PatternPipelines`]: one render pipeline per `pattern_id`, built
//!   lazily from the registry; all share one fixed bind-group layout
//!   (uniform · palette texture · sampler) — the binding contract authors
//!   never see.
//! - [`PatternLayerGpu`]: **per layer** uniform buffer + palette texture +
//!   bind group, so two layers on the same pattern never share params (the
//!   FX-preset shared-buffer bug, avoided by construction).
//!
//! Usable without `app.rs` (spec F19): the headless tests and the perf
//! sibling drive exactly this code.

use std::borrow::Cow;
use std::collections::HashMap;

use super::assemble;
use super::registry::PatternEntry;
use crate::rig::effects::{Palette, palettes, seed32};

/// Mirror of the WGSL `PatternUniform` (prelude.wgsl). Field order and
/// offsets must match `assemble::PATTERN_UNIFORM_LAYOUT`.
#[repr(C)]
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct PatternUniform {
    pub time: f32,
    pub bpm: f32,
    pub beat_phase: f32,
    pub bar_phase: f32,
    pub resolution: [f32; 2],
    pub aspect: f32,
    pub bar_index: f32,
    pub audio: [f32; 4],
    pub seed: u32,
    pub flags: u32,
    pub _pad0: u32,
    pub _pad1: u32,
    pub params: [[f32; 4]; 4],
}

/// `PatternUniform.flags` bit 0.
pub const FLAG_AUDIO_ACTIVE: u32 = 1;

impl PatternUniform {
    /// Little-endian bytes in the WGSL layout.
    pub fn to_bytes(self) -> [u8; assemble::PATTERN_UNIFORM_SIZE as usize] {
        let mut b = [0u8; assemble::PATTERN_UNIFORM_SIZE as usize];
        let mut put = |off: usize, v: [u8; 4]| b[off..off + 4].copy_from_slice(&v);
        put(0, self.time.to_le_bytes());
        put(4, self.bpm.to_le_bytes());
        put(8, self.beat_phase.to_le_bytes());
        put(12, self.bar_phase.to_le_bytes());
        put(16, self.resolution[0].to_le_bytes());
        put(20, self.resolution[1].to_le_bytes());
        put(24, self.aspect.to_le_bytes());
        put(28, self.bar_index.to_le_bytes());
        for (i, a) in self.audio.iter().enumerate() {
            put(32 + 4 * i, a.to_le_bytes());
        }
        put(48, self.seed.to_le_bytes());
        put(52, self.flags.to_le_bytes());
        put(56, self._pad0.to_le_bytes());
        put(60, self._pad1.to_le_bytes());
        for (r, row) in self.params.iter().enumerate() {
            for (c, v) in row.iter().enumerate() {
                put(64 + 16 * r + 4 * c, v.to_le_bytes());
            }
        }
        b
    }
}

/// Show-clock inputs shared by every Pattern layer in one frame.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct PatternFrame {
    /// `Clock::elapsed` seconds — the endless time axis.
    pub time: f32,
    pub bpm: f32,
    /// 011-T0.4 — the clock's stored beat count (`Clock::beats`). Beat /
    /// bar phase and `bar_index` come from this, never `time × bpm`.
    pub beats: f64,
    /// `[low, mid, high, level]` from `AudioBands::from_fft_bands`, or
    /// `None` while no audio provider runs (flags bit 0 clear).
    pub audio: Option<[f32; 4]>,
}

impl PatternFrame {
    /// A frame at constant tempo since `t = 0` (`beats = time × bpm / 60`)
    /// — tests and stills. The live frame uses [`PatternFrame::with_beats`].
    pub fn new(time: f32, bpm: f32, audio: Option<[f32; 4]>) -> Self {
        // f32 exactly as the pre-011 uniform computed it (goldens stay
        // bit-identical at constant tempo).
        let beats = (time * bpm.max(1.0) / 60.0) as f64;
        Self::with_beats(time, bpm, beats, audio)
    }

    /// 011-T0.4 — the live frame: the clock's seconds, BPM and beat count.
    pub fn with_beats(time: f32, bpm: f32, beats: f64, audio: Option<[f32; 4]>) -> Self {
        Self {
            time,
            bpm,
            beats,
            audio,
        }
    }

    /// The modulator sample for this frame's Pattern params.
    pub fn time_sample(&self) -> crate::modulators::TimeSample {
        crate::modulators::TimeSample {
            t: self.time,
            bpm: self.bpm,
            beats: self.beats,
        }
    }
}

/// Everything one layer's uniform is built from.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct PatternUniformValues {
    pub frame: PatternFrame,
    /// Target size in pixels (the layer texture).
    pub resolution: [u32; 2],
    /// The layer's `u64` seed; folded with `seed32` for the GPU.
    pub seed: u64,
    /// Declared params in manifest order (`PatternDef::param_array`).
    pub params: [f32; 16],
}

impl PatternUniformValues {
    /// Build the uniform. Beat/bar derive from the clock's beat count
    /// exactly as `tick_rig` and `shared::phase::bar_index` do (4/4), so a
    /// bar-locked pattern lands on the same downbeat as the CPU path.
    pub fn uniform(&self) -> PatternUniform {
        let bpm = self.frame.bpm.max(1.0);
        let beats = self.frame.beats;
        let w = self.resolution[0].max(1) as f32;
        let h = self.resolution[1].max(1) as f32;
        let mut params = [[0.0; 4]; 4];
        for (i, v) in self.params.iter().enumerate() {
            params[i / 4][i % 4] = *v;
        }
        PatternUniform {
            time: self.frame.time,
            bpm,
            beat_phase: beats.rem_euclid(1.0) as f32,
            bar_phase: (beats / 4.0).rem_euclid(1.0) as f32,
            resolution: [w, h],
            aspect: w / h,
            bar_index: (beats / 4.0) as f32,
            audio: self.frame.audio.unwrap_or([0.0; 4]),
            seed: seed32(self.seed),
            flags: if self.frame.audio.is_some() {
                FLAG_AUDIO_ACTIVE
            } else {
                0
            },
            _pad0: 0,
            _pad1: 0,
            params,
        }
    }
}

/// Width of the palette lookup texture.
pub const PALETTE_WIDTH: u32 = 256;
/// Rows of the palette lookup texture: row 0 the clamped ramp
/// (`palette()`), row 1 the wrapping ramp (`palette_wrap()`).
pub const PALETTE_HEIGHT: u32 = 2;

/// Palette texture format: sRGB, so the display bytes the CPU palette holds
/// decode to linear on sampling and re-encode on the sRGB target — a
/// palette byte round-trips (spec F2).
pub const PALETTE_FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::Rgba8UnormSrgb;

/// RGBA8 bytes of the 256×2 palette texture: row 0 is
/// `palette.sample_clamped(i / 255)` (t = 0 and t = 1 on texel centres 0
/// and 255), row 1 is the wrapping `palette.sample(i / 256)` — the segment
/// from the last stop back to the first lives there, so `palette_wrap`
/// never shows a seam where the clamped ramp would jump.
pub fn palette_bytes(palette: &Palette) -> Vec<u8> {
    let mut out = Vec::with_capacity((PALETTE_WIDTH * PALETTE_HEIGHT) as usize * 4);
    for i in 0..PALETTE_WIDTH {
        let c = palette.sample_clamped(i as f32 / (PALETTE_WIDTH - 1) as f32);
        out.extend_from_slice(&[c.0, c.1, c.2, 255]);
    }
    for i in 0..PALETTE_WIDTH {
        let c = palette.sample(i as f32 / PALETTE_WIDTH as f32);
        out.extend_from_slice(&[c.0, c.1, c.2, 255]);
    }
    out
}

/// Resolve a layer's palette: its own id when set, else the pattern's
/// `@palette`, else `spectrum` (`palettes::find` falls back too).
pub fn resolve_palette<'a>(layer_palette: &'a str, pattern_palette: Option<&'a str>) -> &'a str {
    if !layer_palette.is_empty() {
        layer_palette
    } else {
        pattern_palette.unwrap_or("spectrum")
    }
}

/// One cached pattern id.
struct PipelineSlot {
    /// Registry revision `pipeline` was built from.
    revision: u64,
    /// The **last good** pipeline — kept when a newer revision fails.
    pipeline: Option<wgpu::RenderPipeline>,
    /// A revision that failed to build, and why (never retried).
    failed: Option<(u64, String)>,
}

/// One pipeline per pattern id, sharing the fixed contract layout.
pub struct PatternPipelines {
    format: wgpu::TextureFormat,
    bgl: wgpu::BindGroupLayout,
    layout: wgpu::PipelineLayout,
    sampler: wgpu::Sampler,
    /// id → last good pipeline + the revision bookkeeping.
    pipelines: HashMap<String, PipelineSlot>,
}

impl PatternPipelines {
    /// `format` = the layer texture format (the surface format in the app,
    /// `Rgba8UnormSrgb` headless).
    pub fn new(device: &wgpu::Device, format: wgpu::TextureFormat) -> Self {
        let bgl = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("pattern bgl"),
            entries: &[
                wgpu::BindGroupLayoutEntry {
                    binding: 0,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Buffer {
                        ty: wgpu::BufferBindingType::Uniform,
                        has_dynamic_offset: false,
                        min_binding_size: std::num::NonZeroU64::new(u64::from(
                            assemble::PATTERN_UNIFORM_SIZE,
                        )),
                    },
                    count: None,
                },
                wgpu::BindGroupLayoutEntry {
                    binding: 1,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Texture {
                        multisampled: false,
                        view_dimension: wgpu::TextureViewDimension::D2,
                        sample_type: wgpu::TextureSampleType::Float { filterable: true },
                    },
                    count: None,
                },
                wgpu::BindGroupLayoutEntry {
                    binding: 2,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Sampler(wgpu::SamplerBindingType::Filtering),
                    count: None,
                },
            ],
        });
        let layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("pattern layout"),
            bind_group_layouts: &[Some(&bgl)],
            immediate_size: 0,
        });
        let sampler = device.create_sampler(&wgpu::SamplerDescriptor {
            label: Some("pattern palette sampler"),
            address_mode_u: wgpu::AddressMode::ClampToEdge,
            address_mode_v: wgpu::AddressMode::ClampToEdge,
            address_mode_w: wgpu::AddressMode::ClampToEdge,
            mag_filter: wgpu::FilterMode::Linear,
            min_filter: wgpu::FilterMode::Linear,
            mipmap_filter: wgpu::MipmapFilterMode::Nearest,
            ..Default::default()
        });
        Self {
            format,
            bgl,
            layout,
            sampler,
            pipelines: HashMap::new(),
        }
    }

    pub fn format(&self) -> wgpu::TextureFormat {
        self.format
    }

    /// Build a pipeline from a pattern source (assembled with prelude +
    /// entry) **inside an error scope** (spec D8/F5, 009-T3.3): wgpu 29
    /// reports shader and pipeline errors through scopes, not `Result`s, so
    /// `Validation` and `Internal` scopes are pushed around module +
    /// pipeline creation and popped (via `pollster`) before the pipeline is
    /// returned. A caught error drops the new pipeline before it is ever
    /// bound. Scopes are thread-local — call on the render thread.
    ///
    /// This is the single place pattern pipelines are created.
    pub fn build_pipeline(
        &self,
        device: &wgpu::Device,
        label: &str,
        user_source: &str,
    ) -> Result<wgpu::RenderPipeline, String> {
        let src = assemble::assemble_pattern(user_source);
        // Stack order: pop the inner (Validation) scope first.
        let internal = device.push_error_scope(wgpu::ErrorFilter::Internal);
        let validation = device.push_error_scope(wgpu::ErrorFilter::Validation);
        let module = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some(label),
            source: wgpu::ShaderSource::Wgsl(Cow::Owned(src)),
        });
        let pipeline = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: Some(label),
            layout: Some(&self.layout),
            vertex: wgpu::VertexState {
                module: &module,
                entry_point: Some("vs_main"),
                compilation_options: wgpu::PipelineCompilationOptions::default(),
                buffers: &[],
            },
            primitive: wgpu::PrimitiveState::default(),
            depth_stencil: None,
            multisample: wgpu::MultisampleState::default(),
            fragment: Some(wgpu::FragmentState {
                module: &module,
                entry_point: Some("fs_main"),
                compilation_options: wgpu::PipelineCompilationOptions::default(),
                targets: &[Some(wgpu::ColorTargetState {
                    format: self.format,
                    blend: Some(wgpu::BlendState::REPLACE),
                    write_mask: wgpu::ColorWrites::ALL,
                })],
            }),
            multiview_mask: None,
            cache: None,
        });
        let v = pollster::block_on(validation.pop());
        let i = pollster::block_on(internal.pop());
        match v.or(i) {
            None => Ok(pipeline),
            Some(e) => {
                drop(pipeline);
                Err(gpu_error_text(&e))
            }
        }
    }

    /// Make sure `entry`'s pipeline exists at its current revision.
    ///
    /// On a build failure the previous (last good) pipeline stays in place,
    /// the failing revision is remembered and never retried, and the error
    /// text is returned — every frame until the registry moves on, so
    /// callers log at most once (`Err` with `fresh_failure == false` is a
    /// repeat).
    pub fn ensure(
        &mut self,
        device: &wgpu::Device,
        entry: &PatternEntry,
    ) -> Result<(), EnsureError> {
        if let Some(slot) = self.pipelines.get(&entry.def.id) {
            if slot.revision == entry.revision && slot.pipeline.is_some() {
                return Ok(());
            }
            if let Some((rev, msg)) = &slot.failed {
                if *rev == entry.revision {
                    return Err(EnsureError {
                        msg: msg.clone(),
                        fresh_failure: false,
                    });
                }
            }
        }
        let label = format!("pattern {}", entry.def.id);
        match self.build_pipeline(device, &label, &entry.def.source) {
            Ok(p) => {
                self.install(&entry.def.id, entry.revision, p);
                Ok(())
            }
            Err(msg) => {
                let slot = self
                    .pipelines
                    .entry(entry.def.id.clone())
                    .or_insert(PipelineSlot {
                        revision: 0,
                        pipeline: None,
                        failed: None,
                    });
                slot.failed = Some((entry.revision, msg.clone()));
                Err(EnsureError {
                    msg,
                    fresh_failure: true,
                })
            }
        }
    }

    /// Install a pipeline built by [`Self::build_pipeline`] for `id` at
    /// `revision` (the hot-reload path builds first, registers second).
    pub fn install(&mut self, id: &str, revision: u64, pipeline: wgpu::RenderPipeline) {
        self.pipelines.insert(
            id.to_string(),
            PipelineSlot {
                revision,
                pipeline: Some(pipeline),
                failed: None,
            },
        );
    }

    /// Forget `id` (its user file was removed).
    pub fn remove(&mut self, id: &str) {
        self.pipelines.remove(id);
    }

    /// The revision the cached pipeline for `id` was built from.
    pub fn revision(&self, id: &str) -> Option<u64> {
        self.pipelines
            .get(id)
            .filter(|s| s.pipeline.is_some())
            .map(|s| s.revision)
    }

    /// The last good pipeline for `id`.
    pub fn pipeline(&self, id: &str) -> Option<&wgpu::RenderPipeline> {
        self.pipelines.get(id).and_then(|s| s.pipeline.as_ref())
    }

    /// Number of cached pipelines (one per distinct pattern id in use).
    pub fn len(&self) -> usize {
        self.pipelines
            .values()
            .filter(|s| s.pipeline.is_some())
            .count()
    }

    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }
}

/// [`PatternPipelines::ensure`] failed; the last good pipeline (if any)
/// keeps rendering.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EnsureError {
    pub msg: String,
    /// `true` the first time this revision failed (log / toast once).
    pub fresh_failure: bool,
}

/// First meaningful lines of a wgpu error, for a toast / inspector line.
fn gpu_error_text(e: &wgpu::Error) -> String {
    let full = e.to_string();
    let mut lines = full.lines().map(str::trim).filter(|l| !l.is_empty());
    let head = lines.next().unwrap_or("GPU error").to_string();
    // wgpu puts the useful cause on the following lines ("Caused by: …").
    match lines.find(|l| !l.starts_with("Caused by")) {
        Some(cause) => format!("{head} {cause}"),
        None => head,
    }
    .chars()
    .take(300)
    .collect()
}

/// Per-layer GPU state of a Pattern layer.
pub struct PatternLayerGpu {
    uniform_buf: wgpu::Buffer,
    palette_tex: wgpu::Texture,
    _palette_view: wgpu::TextureView,
    bind_group: wgpu::BindGroup,
    /// Palette id currently uploaded (re-upload on change, spec F3).
    palette_id: String,
}

impl PatternLayerGpu {
    pub fn new(
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        pipelines: &PatternPipelines,
        palette_id: &str,
    ) -> Self {
        let uniform_buf = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("pattern layer uniform"),
            size: u64::from(assemble::PATTERN_UNIFORM_SIZE),
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        let palette_tex = device.create_texture(&wgpu::TextureDescriptor {
            label: Some("pattern layer palette"),
            size: wgpu::Extent3d {
                width: PALETTE_WIDTH,
                height: PALETTE_HEIGHT,
                depth_or_array_layers: 1,
            },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: PALETTE_FORMAT,
            usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
            view_formats: &[],
        });
        let palette_view = palette_tex.create_view(&wgpu::TextureViewDescriptor::default());
        let bind_group = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("pattern layer bg"),
            layout: &pipelines.bgl,
            entries: &[
                wgpu::BindGroupEntry {
                    binding: 0,
                    resource: uniform_buf.as_entire_binding(),
                },
                wgpu::BindGroupEntry {
                    binding: 1,
                    resource: wgpu::BindingResource::TextureView(&palette_view),
                },
                wgpu::BindGroupEntry {
                    binding: 2,
                    resource: wgpu::BindingResource::Sampler(&pipelines.sampler),
                },
            ],
        });
        let mut me = Self {
            uniform_buf,
            palette_tex,
            _palette_view: palette_view,
            bind_group,
            palette_id: String::new(),
        };
        me.upload_palette(queue, palette_id);
        me
    }

    pub fn palette_id(&self) -> &str {
        &self.palette_id
    }

    fn upload_palette(&mut self, queue: &wgpu::Queue, palette_id: &str) {
        let pal = palettes::find(palette_id).unwrap_or(&palettes::builtin()[0]);
        queue.write_texture(
            wgpu::TexelCopyTextureInfo {
                texture: &self.palette_tex,
                mip_level: 0,
                origin: wgpu::Origin3d::ZERO,
                aspect: wgpu::TextureAspect::All,
            },
            &palette_bytes(pal),
            wgpu::TexelCopyBufferLayout {
                offset: 0,
                bytes_per_row: Some(PALETTE_WIDTH * 4),
                rows_per_image: Some(PALETTE_HEIGHT),
            },
            wgpu::Extent3d {
                width: PALETTE_WIDTH,
                height: PALETTE_HEIGHT,
                depth_or_array_layers: 1,
            },
        );
        self.palette_id = palette_id.to_string();
    }

    /// Re-upload the palette texture only when the id changed.
    pub fn sync_palette(&mut self, queue: &wgpu::Queue, palette_id: &str) {
        if self.palette_id != palette_id {
            self.upload_palette(queue, palette_id);
        }
    }

    /// Write this layer's uniform and record the pattern pass into `dst`
    /// (cleared to transparent first). Returns `false` — nothing recorded —
    /// when `pattern_id` has no pipeline in `pipelines` (call
    /// [`PatternPipelines::ensure`] first).
    #[allow(clippy::too_many_arguments)]
    pub fn render(
        &mut self,
        queue: &wgpu::Queue,
        encoder: &mut wgpu::CommandEncoder,
        pipelines: &PatternPipelines,
        pattern_id: &str,
        palette_id: &str,
        dst: &wgpu::TextureView,
        values: &PatternUniformValues,
    ) -> bool {
        self.render_timed(
            queue, encoder, pipelines, pattern_id, palette_id, dst, values, None,
        )
    }

    /// [`Self::render`] with optional pass timestamps
    /// ([`PatternTimer::pass_writes`], 009-T3.4b).
    #[allow(clippy::too_many_arguments)]
    pub fn render_timed(
        &mut self,
        queue: &wgpu::Queue,
        encoder: &mut wgpu::CommandEncoder,
        pipelines: &PatternPipelines,
        pattern_id: &str,
        palette_id: &str,
        dst: &wgpu::TextureView,
        values: &PatternUniformValues,
        timestamps: Option<wgpu::RenderPassTimestampWrites<'_>>,
    ) -> bool {
        let Some(pipeline) = pipelines.pipeline(pattern_id) else {
            return false;
        };
        self.sync_palette(queue, palette_id);
        queue.write_buffer(&self.uniform_buf, 0, &values.uniform().to_bytes());
        let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
            label: Some("pattern pass"),
            color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                view: dst,
                depth_slice: None,
                resolve_target: None,
                ops: wgpu::Operations {
                    load: wgpu::LoadOp::Clear(wgpu::Color::TRANSPARENT),
                    store: wgpu::StoreOp::Store,
                },
            })],
            depth_stencil_attachment: None,
            timestamp_writes: timestamps,
            occlusion_query_set: None,
            multiview_mask: None,
        });
        pass.set_pipeline(pipeline);
        pass.set_bind_group(0, &self.bind_group, &[]);
        pass.draw(0..3, 0..1);
        true
    }
}

// ---- 009-T3.4b: per-pattern GPU time ---------------------------------------

/// GPU time one pattern pass may take before the inspector chip warns, ms.
/// Four pattern layers plus the rest of the frame have to fit 16.6 ms.
pub const PATTERN_GPU_BUDGET_MS: f32 = 2.0;

/// Pattern passes timed per frame (later passes go untimed).
pub const TIMED_PASSES: u32 = 16;
const TIMER_SLOTS: usize = 3;
const SLOT_QUERIES: u32 = TIMED_PASSES * 2;
const SLOT_BYTES: u64 = SLOT_QUERIES as u64 * 8;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[repr(u8)]
enum SlotState {
    Free = 0,
    InFlight = 1,
    Mapped = 2,
    Failed = 3,
}

impl SlotState {
    fn load(a: &std::sync::atomic::AtomicU8) -> Self {
        match a.load(std::sync::atomic::Ordering::Acquire) {
            1 => Self::InFlight,
            2 => Self::Mapped,
            3 => Self::Failed,
            _ => Self::Free,
        }
    }
}

/// Timestamp queries around each pattern pass, read back through a small
/// async ring (never blocks the render thread). Exists only when the device
/// was created with `TIMESTAMP_QUERY` (requested only when the adapter
/// offers it, spec F13) — otherwise [`PatternTimer::new`] is `None` and the
/// inspector shows no chip.
pub struct PatternTimer {
    query_set: wgpu::QuerySet,
    resolve: wgpu::Buffer,
    readback: Vec<wgpu::Buffer>,
    state: Vec<std::sync::Arc<std::sync::atomic::AtomicU8>>,
    /// Pattern ids timed in each slot, in pass order.
    ids: Vec<Vec<String>>,
    /// Slot being recorded this frame.
    current: Option<usize>,
    period_ns: f32,
    /// Smoothed ms per pattern id.
    ema: HashMap<String, f32>,
}

impl PatternTimer {
    pub fn new(device: &wgpu::Device, queue: &wgpu::Queue) -> Option<Self> {
        if !device.features().contains(wgpu::Features::TIMESTAMP_QUERY) {
            return None;
        }
        let query_set = device.create_query_set(&wgpu::QuerySetDescriptor {
            label: Some("pattern timestamps"),
            ty: wgpu::QueryType::Timestamp,
            count: SLOT_QUERIES * TIMER_SLOTS as u32,
        });
        let resolve = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("pattern timestamp resolve"),
            size: SLOT_BYTES * TIMER_SLOTS as u64,
            usage: wgpu::BufferUsages::QUERY_RESOLVE | wgpu::BufferUsages::COPY_SRC,
            mapped_at_creation: false,
        });
        let readback = (0..TIMER_SLOTS)
            .map(|_| {
                device.create_buffer(&wgpu::BufferDescriptor {
                    label: Some("pattern timestamp readback"),
                    size: SLOT_BYTES,
                    usage: wgpu::BufferUsages::MAP_READ | wgpu::BufferUsages::COPY_DST,
                    mapped_at_creation: false,
                })
            })
            .collect();
        Some(Self {
            query_set,
            resolve,
            readback,
            state: (0..TIMER_SLOTS)
                .map(|_| std::sync::Arc::new(std::sync::atomic::AtomicU8::new(0)))
                .collect(),
            ids: vec![Vec::new(); TIMER_SLOTS],
            current: None,
            period_ns: queue.get_timestamp_period(),
            ema: HashMap::new(),
        })
    }

    /// Start a frame: claim a free slot (none free → this frame is untimed).
    pub fn begin_frame(&mut self) {
        self.current =
            (0..TIMER_SLOTS).find(|&i| SlotState::load(&self.state[i]) == SlotState::Free);
        if let Some(i) = self.current {
            self.ids[i].clear();
        }
    }

    /// Timestamp writes for the next pattern pass (for `id`), or `None`
    /// when this frame is untimed or already has [`TIMED_PASSES`].
    pub fn pass_writes(&mut self, id: &str) -> Option<wgpu::RenderPassTimestampWrites<'_>> {
        let slot = self.current?;
        let n = self.ids[slot].len() as u32;
        if n >= TIMED_PASSES {
            return None;
        }
        self.ids[slot].push(id.to_string());
        let base = slot as u32 * SLOT_QUERIES + 2 * n;
        Some(wgpu::RenderPassTimestampWrites {
            query_set: &self.query_set,
            beginning_of_pass_write_index: Some(base),
            end_of_pass_write_index: Some(base + 1),
        })
    }

    /// After the frame's submit: resolve this frame's queries in a separate
    /// submission (resolving on the recording encoder has read back
    /// not-yet-landed end writes on this hardware, see `perf_frame_budget`)
    /// and start the async map.
    pub fn end_frame(&mut self, device: &wgpu::Device, queue: &wgpu::Queue) {
        let Some(slot) = self.current.take() else {
            return;
        };
        let n = self.ids[slot].len() as u32;
        if n == 0 {
            return;
        }
        let first = slot as u32 * SLOT_QUERIES;
        let offset = slot as u64 * SLOT_BYTES;
        let mut enc = device.create_command_encoder(&wgpu::CommandEncoderDescriptor {
            label: Some("pattern timestamp resolve"),
        });
        enc.resolve_query_set(&self.query_set, first..first + 2 * n, &self.resolve, offset);
        enc.copy_buffer_to_buffer(
            &self.resolve,
            offset,
            &self.readback[slot],
            0,
            u64::from(2 * n) * 8,
        );
        let handle = self.state[slot].clone();
        handle.store(
            SlotState::InFlight as u8,
            std::sync::atomic::Ordering::Release,
        );
        enc.map_buffer_on_submit(&self.readback[slot], wgpu::MapMode::Read, .., move |r| {
            let next = if r.is_ok() {
                SlotState::Mapped
            } else {
                SlotState::Failed
            };
            handle.store(next as u8, std::sync::atomic::Ordering::Release);
        });
        queue.submit(Some(enc.finish()));
    }

    /// Poll (never wait), fold every landed slot into the smoothed times,
    /// and return the ids whose time changed with their new ms.
    pub fn collect(&mut self, device: &wgpu::Device) -> Vec<(String, f32)> {
        let _ = device.poll(wgpu::PollType::Poll);
        let mut out = Vec::new();
        for slot in 0..TIMER_SLOTS {
            match SlotState::load(&self.state[slot]) {
                SlotState::Mapped => {
                    let n = self.ids[slot].len();
                    {
                        let view = self.readback[slot].slice(..).get_mapped_range();
                        for (k, id) in self.ids[slot].iter().enumerate().take(n) {
                            let at = |q: usize| {
                                let b: [u8; 8] =
                                    view[q * 8..q * 8 + 8].try_into().unwrap_or([0; 8]);
                                u64::from_le_bytes(b)
                            };
                            let (t0, t1) = (at(2 * k), at(2 * k + 1));
                            // A zero / reversed pair is a not-yet-landed
                            // write; skip rather than record nonsense.
                            if t0 == 0 || t1 <= t0 {
                                continue;
                            }
                            let ms = (t1 - t0) as f32 * self.period_ns / 1.0e6;
                            let e = self.ema.entry(id.clone()).or_insert(ms);
                            *e += (ms - *e) * 0.1;
                            out.push((id.clone(), *e));
                        }
                    }
                    self.readback[slot].unmap();
                    self.state[slot]
                        .store(SlotState::Free as u8, std::sync::atomic::Ordering::Release);
                }
                // Never mapped: nothing to unmap, just reclaim.
                SlotState::Failed => {
                    self.state[slot]
                        .store(SlotState::Free as u8, std::sync::atomic::Ordering::Release);
                }
                SlotState::Free | SlotState::InFlight => {}
            }
        }
        out
    }

    /// Smoothed ms for `id` so far.
    pub fn ms(&self, id: &str) -> Option<f32> {
        self.ema.get(id).copied()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::mem::{offset_of, size_of};

    #[test]
    fn uniform_layout_matches_the_wgsl_table() {
        assert_eq!(
            size_of::<PatternUniform>(),
            assemble::PATTERN_UNIFORM_SIZE as usize
        );
        let rust: [(&str, usize); 13] = [
            ("time", offset_of!(PatternUniform, time)),
            ("bpm", offset_of!(PatternUniform, bpm)),
            ("beat_phase", offset_of!(PatternUniform, beat_phase)),
            ("bar_phase", offset_of!(PatternUniform, bar_phase)),
            ("resolution", offset_of!(PatternUniform, resolution)),
            ("aspect", offset_of!(PatternUniform, aspect)),
            ("bar_index", offset_of!(PatternUniform, bar_index)),
            ("audio", offset_of!(PatternUniform, audio)),
            ("seed", offset_of!(PatternUniform, seed)),
            ("flags", offset_of!(PatternUniform, flags)),
            ("_pad0", offset_of!(PatternUniform, _pad0)),
            ("_pad1", offset_of!(PatternUniform, _pad1)),
            ("params", offset_of!(PatternUniform, params)),
        ];
        assert_eq!(rust.len(), assemble::PATTERN_UNIFORM_LAYOUT.len());
        for ((rn, ro), (wn, wo)) in rust.iter().zip(assemble::PATTERN_UNIFORM_LAYOUT) {
            assert_eq!((*rn, *ro as u32), (*wn, *wo));
        }
        // WGSL alignment rules the table must satisfy: vec2 → 8, vec4 and
        // array<vec4> → 16.
        assert_eq!(offset_of!(PatternUniform, resolution) % 8, 0);
        assert_eq!(offset_of!(PatternUniform, audio) % 16, 0);
        assert_eq!(offset_of!(PatternUniform, params) % 16, 0);
    }

    #[test]
    fn to_bytes_writes_each_field_at_its_offset() {
        let u = PatternUniformValues {
            frame: PatternFrame::new(3.0, 120.0, Some([0.1, 0.2, 0.3, 0.4])),
            resolution: [1920, 1080],
            seed: 7,
            params: std::array::from_fn(|i| i as f32),
        }
        .uniform();
        let b = u.to_bytes();
        let f = |o: usize| f32::from_le_bytes(b[o..o + 4].try_into().unwrap());
        let w = |o: usize| u32::from_le_bytes(b[o..o + 4].try_into().unwrap());
        assert_eq!(f(0), 3.0);
        assert_eq!(f(4), 120.0);
        // 3 s at 120 BPM = 6 beats = 1.5 bars.
        assert_eq!(f(8), 0.0);
        assert!((f(12) - 0.5).abs() < 1e-6);
        assert_eq!((f(16), f(20)), (1920.0, 1080.0));
        assert!((f(24) - 16.0 / 9.0).abs() < 1e-6);
        assert!((f(28) - 1.5).abs() < 1e-6);
        assert_eq!(f(44), 0.4);
        assert_eq!(w(48), seed32(7));
        assert_eq!(w(52), FLAG_AUDIO_ACTIVE);
        assert_eq!(f(64 + 16 * 2 + 4 * 3), 11.0, "param 11 = params[2].w");
        assert_eq!(f(124), 15.0);
    }

    #[test]
    fn no_audio_clears_the_flag() {
        let u = PatternUniformValues {
            frame: PatternFrame::new(0.0, 0.0, None),
            resolution: [0, 0],
            seed: 0,
            params: [0.0; 16],
        }
        .uniform();
        assert_eq!(u.flags, 0);
        assert_eq!(u.audio, [0.0; 4]);
        assert_eq!(u.bpm, 1.0, "bpm floor matches the CPU path");
        assert_eq!(u.aspect, 1.0, "zero size never divides by zero");
    }

    #[test]
    fn palette_bytes_round_trip_the_cpu_palette() {
        let amber = palettes::find("amber").unwrap();
        let b = palette_bytes(amber);
        assert_eq!(b.len(), 2048);
        assert_eq!(&b[..4], &[0, 0, 0, 255]);
        assert_eq!(&b[1020..1024], &[0xFF, 0xB0, 0x00, 255]);
        // Row 1 wraps: texel 0 is sample(0); the last texel is on the way
        // from the last stop back to the first (amber → black).
        let spectrum = palettes::find("spectrum").unwrap();
        let w = palette_bytes(spectrum);
        let s0 = spectrum.sample(0.0);
        assert_eq!(&w[1024..1028], &[s0.0, s0.1, s0.2, 255]);
        let s_last = spectrum.sample(255.0 / 256.0);
        assert_eq!(&w[2044..], &[s_last.0, s_last.1, s_last.2, 255]);
        assert_eq!(resolve_palette("", Some("amber")), "amber");
        assert_eq!(resolve_palette("fire", Some("amber")), "fire");
        assert_eq!(resolve_palette("", None), "spectrum");
    }
}
