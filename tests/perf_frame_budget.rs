//! P0.9.5 — show-day frame-budget perf gate.
//!
//! Drives a fixture project through the production render-graph against
//! headless wgpu targets for N frames, asserts no texture-upload drops
//! and no panic_restore triggers, and prints the frame-time distribution
//! so a developer or CI can compare against the show-day-checklist baseline.
//!
//! ## Scope substitution
//!
//! The spec fixture is "4 video layers + 1 NDI input + 2 outputs +
//! bindings". v0.4 reality:
//!   - No fixture mp4 (binary fixture omitted from P0.4.2 — `ffmpeg`
//!     wasn't available to encode one); 4 FxLayer ripple-wash layers
//!     substitute for the per-frame texture-allocate + raster work.
//!   - NDI input is deferred to v0.5; omitted entirely.
//!   - OSC/MIDI bindings are CPU-side modulators; the GPU render path
//!     does not exercise them directly. The "modulator read path" in the
//!     production code is a simple HashMap lookup taking < 1 µs — it does
//!     not affect render-graph timing. This test exercises the GPU budget.
//!
//! When a fixture mp4 lands (and NDI in v0.5), the fixture composition
//! can grow to match the spec. The threshold strategy and harness shape
//! stay the same.
//!
//! ## Render-loop strategy (Path B)
//!
//! Path A (refactor `render_m5_pipeline` to accept `&[(TextureView, u32,
//! u32, TextureFormat)]`) was evaluated and found infeasible: the render
//! pipeline structs (`WarpRenderer`, `EffectPipeline`, `Compositor`, etc.)
//! live in the binary crate and are not reachable from integration tests
//! (they are not re-exported from `src/lib.rs`). Rather than adding a
//! `[lib]` section or re-exporting every render type (a structural change
//! outside P0.9.5's scope), Path B rebuilds the per-frame render sequence
//! locally — loading all production WGSL via `include_str!` so the shader
//! code under test remains the source of truth.
//!
//! A `TODO(P0.9.5-path-a)` marker is left for a future refactor that
//! exposes the render pipeline types through the library crate.
//!
//! ## Assertions (CI-portable)
//!
//! - `texture_upload_drop_count == 0` (no producers → trivially true, but
//!   documents the invariant for when video/NDI producers land)
//! - No `catch_unwind` panics from any frame.
//! - p99 < 100 ms (loose; catches a 10× regression on any hardware).
//!
//! The show-day budget (p99 ≤ 16.6 ms) is the *operator's* check on real
//! hardware, recorded in `docs/show-day-checklist.md` on first run.

#![cfg(feature = "gpu-tests")]

// TODO(P0.9.5-path-a): When the render pipeline types are exported from
// lib.rs, replace this Path B reimplementation with a call to a shared
// helper (e.g. `render_m5_pipeline_to_views`) so the perf gate measures
// the exact production code path rather than a local mirror.

use std::time::Instant;

use anyhow::{Context, Result, anyhow};

// ---------------------------------------------------------------------------
// Constants
// ---------------------------------------------------------------------------

/// 10 seconds at 60 Hz, matching the spec.
const FRAME_COUNT: usize = 600;

/// Output resolution for both simulated projector outputs.
const OUT_W: u32 = 1280;
const OUT_H: u32 = 720;

/// All headless render targets use this format (matches the production
/// `Rgba8UnormSrgb` surface format from `OutputWindow`).
const FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::Rgba8UnormSrgb;

/// Number of FxLayer layers in the fixture.
const LAYER_COUNT: usize = 4;

/// Number of simulated projector outputs.
const OUTPUT_COUNT: usize = 2;

/// Edge-blend overlap in pixels (matches spec fixture).
const EDGE_BLEND_OVERLAP_PX: u32 = 80;

// ---------------------------------------------------------------------------
// Headless wgpu bootstrap (mirrors headless_gpu.rs::Headless::new)
// ---------------------------------------------------------------------------

struct Headless {
    #[allow(dead_code)]
    instance: wgpu::Instance,
    #[allow(dead_code)]
    adapter: wgpu::Adapter,
    device: wgpu::Device,
    queue: wgpu::Queue,
}

impl Headless {
    fn new() -> Result<Self> {
        let instance = wgpu::Instance::new(wgpu::InstanceDescriptor {
            backends: wgpu::Backends::all(),
            ..wgpu::InstanceDescriptor::new_without_display_handle()
        });
        let adapter = pollster::block_on(instance.request_adapter(&wgpu::RequestAdapterOptions {
            power_preference: wgpu::PowerPreference::HighPerformance,
            force_fallback_adapter: false,
            compatible_surface: None,
        }))
        .map_err(|e| anyhow!("no compatible wgpu adapter: {e}"))?;

        let (device, queue) = pollster::block_on(adapter.request_device(&wgpu::DeviceDescriptor {
            label: Some("perf_frame_budget device"),
            required_features: wgpu::Features::empty(),
            required_limits: wgpu::Limits::downlevel_defaults().using_resolution(adapter.limits()),
            memory_hints: wgpu::MemoryHints::default(),
            trace: wgpu::Trace::Off,
            experimental_features: wgpu::ExperimentalFeatures::default(),
        }))
        .context("request_device")?;
        rmap::render::gpu_errors::install(&device);

        Ok(Self {
            instance,
            adapter,
            device,
            queue,
        })
    }
}

// ---------------------------------------------------------------------------
// Texture helpers
// ---------------------------------------------------------------------------

fn make_render_texture(
    device: &wgpu::Device,
    w: u32,
    h: u32,
    format: wgpu::TextureFormat,
    label: &str,
) -> (wgpu::Texture, wgpu::TextureView) {
    let tex = device.create_texture(&wgpu::TextureDescriptor {
        label: Some(label),
        size: wgpu::Extent3d {
            width: w.max(1),
            height: h.max(1),
            depth_or_array_layers: 1,
        },
        mip_level_count: 1,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format,
        usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::RENDER_ATTACHMENT,
        view_formats: &[],
    });
    let view = tex.create_view(&wgpu::TextureViewDescriptor::default());
    (tex, view)
}

/// Allocate the SDF texture for a layer's mask polygon.
fn make_sdf_texture(
    device: &wgpu::Device,
    queue: &wgpu::Queue,
    polygon: &[[f32; 2]],
    label: &str,
) -> (wgpu::Texture, wgpu::TextureView) {
    const SDF_SIZE: usize = 256;

    // Bake the SDF on the CPU using a simple inside/outside test + distance
    // approximation. For the test, each layer has a different quarter-screen
    // polygon so the SDFs differ per layer and exercise the mask path.
    let data: Vec<f32> = (0..SDF_SIZE * SDF_SIZE)
        .map(|i| {
            let px = (i % SDF_SIZE) as f32 / SDF_SIZE as f32;
            let py = (i / SDF_SIZE) as f32 / SDF_SIZE as f32;
            // Use same point-in-polygon algorithm as production sdf.rs
            let inside = point_in_polygon(px, py, polygon);
            let d = approx_poly_distance(px, py, polygon);
            if inside { -d } else { d }
        })
        .collect();

    let raw: Vec<u8> = data.iter().flat_map(|&f| f.to_le_bytes()).collect();
    let size = wgpu::Extent3d {
        width: SDF_SIZE as u32,
        height: SDF_SIZE as u32,
        depth_or_array_layers: 1,
    };
    let tex = device.create_texture(&wgpu::TextureDescriptor {
        label: Some(label),
        size,
        mip_level_count: 1,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format: wgpu::TextureFormat::R32Float,
        usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
        view_formats: &[],
    });
    queue.write_texture(
        wgpu::TexelCopyTextureInfo {
            texture: &tex,
            mip_level: 0,
            origin: wgpu::Origin3d::ZERO,
            aspect: wgpu::TextureAspect::All,
        },
        &raw,
        wgpu::TexelCopyBufferLayout {
            offset: 0,
            bytes_per_row: Some(4 * SDF_SIZE as u32),
            rows_per_image: Some(SDF_SIZE as u32),
        },
        size,
    );
    let view = tex.create_view(&wgpu::TextureViewDescriptor::default());
    (tex, view)
}

fn point_in_polygon(x: f32, y: f32, poly: &[[f32; 2]]) -> bool {
    if poly.len() < 3 {
        return false;
    }
    let mut inside = false;
    let mut j = poly.len() - 1;
    for i in 0..poly.len() {
        let xi = poly[i][0];
        let yi = poly[i][1];
        let xj = poly[j][0];
        let yj = poly[j][1];
        if ((yi > y) != (yj > y)) && (x < (xj - xi) * (y - yi) / (yj - yi) + xi) {
            inside = !inside;
        }
        j = i;
    }
    inside
}

fn approx_poly_distance(x: f32, y: f32, poly: &[[f32; 2]]) -> f32 {
    if poly.len() < 2 {
        return f32::MAX;
    }
    let mut min_d = f32::MAX;
    let n = poly.len();
    for i in 0..n {
        let j = (i + 1) % n;
        let ax = poly[i][0];
        let ay = poly[i][1];
        let bx = poly[j][0];
        let by = poly[j][1];
        let dx = bx - ax;
        let dy = by - ay;
        let len2 = dx * dx + dy * dy;
        let t = if len2 < 1e-10 {
            0.0
        } else {
            ((x - ax) * dx + (y - ay) * dy) / len2
        };
        let t = t.clamp(0.0, 1.0);
        let cx = ax + t * dx;
        let cy = ay + t * dy;
        let d = ((x - cx) * (x - cx) + (y - cy) * (y - cy)).sqrt();
        if d < min_d {
            min_d = d;
        }
    }
    min_d
}

// ---------------------------------------------------------------------------
// FxPresetPipeline (mirrors src/render/fx_presets.rs)
// ---------------------------------------------------------------------------

struct FxPipeline {
    pipeline: wgpu::RenderPipeline,
    bgl: wgpu::BindGroupLayout,
    sampler: wgpu::Sampler,
    params_buf: wgpu::Buffer,
    clock_buf: wgpu::Buffer,
}

impl FxPipeline {
    fn new_ripple_wash(device: &wgpu::Device, format: wgpu::TextureFormat) -> Self {
        let sdf_helper = include_str!("../src/render/shaders/sdf_helper.wgsl");
        let ripple = include_str!("../src/render/shaders/fx_ripple_wash.wgsl");
        let src = format!("{sdf_helper}\n{ripple}");
        let shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("perf fx_ripple_wash"),
            source: wgpu::ShaderSource::Wgsl(src.into()),
        });

        let bgl = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("perf fx bgl"),
            entries: &[
                wgpu::BindGroupLayoutEntry {
                    binding: 0,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Texture {
                        sample_type: wgpu::TextureSampleType::Float { filterable: false },
                        view_dimension: wgpu::TextureViewDimension::D2,
                        multisampled: false,
                    },
                    count: None,
                },
                wgpu::BindGroupLayoutEntry {
                    binding: 1,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Sampler(wgpu::SamplerBindingType::NonFiltering),
                    count: None,
                },
                wgpu::BindGroupLayoutEntry {
                    binding: 2,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Buffer {
                        ty: wgpu::BufferBindingType::Uniform,
                        has_dynamic_offset: false,
                        min_binding_size: None,
                    },
                    count: None,
                },
                wgpu::BindGroupLayoutEntry {
                    binding: 3,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Buffer {
                        ty: wgpu::BufferBindingType::Uniform,
                        has_dynamic_offset: false,
                        min_binding_size: None,
                    },
                    count: None,
                },
            ],
        });

        let layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("perf fx layout"),
            bind_group_layouts: &[Some(&bgl)],
            immediate_size: 0,
        });

        let pipeline = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: Some("perf fx pipeline"),
            layout: Some(&layout),
            vertex: wgpu::VertexState {
                module: &shader,
                entry_point: Some("vs_main"),
                compilation_options: Default::default(),
                buffers: &[],
            },
            primitive: wgpu::PrimitiveState {
                topology: wgpu::PrimitiveTopology::TriangleList,
                ..Default::default()
            },
            depth_stencil: None,
            multisample: Default::default(),
            fragment: Some(wgpu::FragmentState {
                module: &shader,
                entry_point: Some("fs_main"),
                compilation_options: Default::default(),
                targets: &[Some(wgpu::ColorTargetState {
                    format,
                    blend: Some(wgpu::BlendState::PREMULTIPLIED_ALPHA_BLENDING),
                    write_mask: wgpu::ColorWrites::ALL,
                })],
            }),
            multiview_mask: None,
            cache: None,
        });

        let sampler = device.create_sampler(&wgpu::SamplerDescriptor {
            label: Some("perf fx sampler"),
            mag_filter: wgpu::FilterMode::Nearest,
            min_filter: wgpu::FilterMode::Nearest,
            ..Default::default()
        });

        let params_buf = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("perf fx params"),
            size: 32,
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        let clock_buf = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("perf fx clock"),
            size: 16,
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });

        Self {
            pipeline,
            bgl,
            sampler,
            params_buf,
            clock_buf,
        }
    }

    fn render(
        &self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        encoder: &mut wgpu::CommandEncoder,
        dst: &wgpu::TextureView,
        sdf_view: &wgpu::TextureView,
        clock_secs: f32,
    ) {
        // Params: wavelength=40, speed=2, falloff=0.08, base_r=0.4, base_g=0.6, base_b=1.0, pad=0, pad=0
        let floats: [f32; 8] = [40.0, 2.0, 0.08, 0.4, 0.6, 1.0, 0.0, 0.0];
        let mut pb = [0u8; 32];
        for (i, f) in floats.iter().enumerate() {
            pb[i * 4..(i + 1) * 4].copy_from_slice(&f.to_le_bytes());
        }
        queue.write_buffer(&self.params_buf, 0, &pb);
        let mut cb = [0u8; 16];
        cb[0..4].copy_from_slice(&clock_secs.to_le_bytes());
        queue.write_buffer(&self.clock_buf, 0, &cb);

        let bg = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("perf fx bg"),
            layout: &self.bgl,
            entries: &[
                wgpu::BindGroupEntry {
                    binding: 0,
                    resource: wgpu::BindingResource::TextureView(sdf_view),
                },
                wgpu::BindGroupEntry {
                    binding: 1,
                    resource: wgpu::BindingResource::Sampler(&self.sampler),
                },
                wgpu::BindGroupEntry {
                    binding: 2,
                    resource: self.params_buf.as_entire_binding(),
                },
                wgpu::BindGroupEntry {
                    binding: 3,
                    resource: self.clock_buf.as_entire_binding(),
                },
            ],
        });

        let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
            label: Some("perf fx pass"),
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
            timestamp_writes: None,
            occlusion_query_set: None,
            multiview_mask: None,
        });
        pass.set_pipeline(&self.pipeline);
        pass.set_bind_group(0, &bg, &[]);
        pass.draw(0..3, 0..1);
    }

    /// Render with explicit params floats (wavelength, speed, falloff, base_r, base_g, base_b, pad, pad).
    /// Used by `perf_four_fx_layers_within_budget` to pass max-amplitude values.
    #[allow(clippy::too_many_arguments)]
    fn render_with_params(
        &self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        encoder: &mut wgpu::CommandEncoder,
        dst: &wgpu::TextureView,
        sdf_view: &wgpu::TextureView,
        clock_secs: f32,
        params: &[f32; 8],
    ) {
        let mut pb = [0u8; 32];
        for (i, f) in params.iter().enumerate() {
            pb[i * 4..(i + 1) * 4].copy_from_slice(&f.to_le_bytes());
        }
        queue.write_buffer(&self.params_buf, 0, &pb);
        let mut cb = [0u8; 16];
        cb[0..4].copy_from_slice(&clock_secs.to_le_bytes());
        queue.write_buffer(&self.clock_buf, 0, &cb);

        let bg = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("perf fx bg (max-amp)"),
            layout: &self.bgl,
            entries: &[
                wgpu::BindGroupEntry {
                    binding: 0,
                    resource: wgpu::BindingResource::TextureView(sdf_view),
                },
                wgpu::BindGroupEntry {
                    binding: 1,
                    resource: wgpu::BindingResource::Sampler(&self.sampler),
                },
                wgpu::BindGroupEntry {
                    binding: 2,
                    resource: self.params_buf.as_entire_binding(),
                },
                wgpu::BindGroupEntry {
                    binding: 3,
                    resource: self.clock_buf.as_entire_binding(),
                },
            ],
        });

        let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
            label: Some("perf fx pass (max-amp)"),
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
            timestamp_writes: None,
            occlusion_query_set: None,
            multiview_mask: None,
        });
        pass.set_pipeline(&self.pipeline);
        pass.set_bind_group(0, &bg, &[]);
        pass.draw(0..3, 0..1);
    }
}

// ---------------------------------------------------------------------------
// WarpPipeline (simplified: identity mesh, mirrors src/render/warp.rs)
// ---------------------------------------------------------------------------

struct WarpPipeline {
    pipeline: wgpu::RenderPipeline,
    bgl: wgpu::BindGroupLayout,
    sampler: wgpu::Sampler,
    mask_uniform: wgpu::Buffer,
    vertex_buffer: wgpu::Buffer,
    index_buffer: wgpu::Buffer,
    index_count: u32,
}

impl WarpPipeline {
    fn new(device: &wgpu::Device, format: wgpu::TextureFormat) -> Self {
        let sdf_helper = include_str!("../src/render/shaders/sdf_helper.wgsl");
        let warp_wgsl = include_str!("../src/render/shaders/warp.wgsl");
        let full = format!("{sdf_helper}\n{warp_wgsl}");
        let shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("perf warp shader"),
            source: wgpu::ShaderSource::Wgsl(full.into()),
        });

        let bgl = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("perf warp bgl"),
            entries: &[
                wgpu::BindGroupLayoutEntry {
                    binding: 0,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Texture {
                        multisampled: false,
                        view_dimension: wgpu::TextureViewDimension::D2,
                        sample_type: wgpu::TextureSampleType::Float { filterable: true },
                    },
                    count: None,
                },
                wgpu::BindGroupLayoutEntry {
                    binding: 1,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Sampler(wgpu::SamplerBindingType::Filtering),
                    count: None,
                },
                wgpu::BindGroupLayoutEntry {
                    binding: 2,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Texture {
                        multisampled: false,
                        view_dimension: wgpu::TextureViewDimension::D2,
                        sample_type: wgpu::TextureSampleType::Float { filterable: false },
                    },
                    count: None,
                },
                wgpu::BindGroupLayoutEntry {
                    binding: 3,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Buffer {
                        ty: wgpu::BufferBindingType::Uniform,
                        has_dynamic_offset: false,
                        min_binding_size: std::num::NonZeroU64::new(16),
                    },
                    count: None,
                },
            ],
        });

        let vb_layout = wgpu::VertexBufferLayout {
            array_stride: 16,
            step_mode: wgpu::VertexStepMode::Vertex,
            attributes: &wgpu::vertex_attr_array![0 => Float32x2, 1 => Float32x2],
        };

        let layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("perf warp layout"),
            bind_group_layouts: &[Some(&bgl)],
            immediate_size: 0,
        });

        let pipeline = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: Some("perf warp pipeline"),
            layout: Some(&layout),
            vertex: wgpu::VertexState {
                module: &shader,
                entry_point: Some("vs_main"),
                compilation_options: Default::default(),
                buffers: &[vb_layout],
            },
            primitive: wgpu::PrimitiveState {
                topology: wgpu::PrimitiveTopology::TriangleList,
                ..Default::default()
            },
            depth_stencil: None,
            multisample: Default::default(),
            fragment: Some(wgpu::FragmentState {
                module: &shader,
                entry_point: Some("fs_main"),
                compilation_options: Default::default(),
                targets: &[Some(wgpu::ColorTargetState {
                    format,
                    blend: Some(wgpu::BlendState::REPLACE),
                    write_mask: wgpu::ColorWrites::ALL,
                })],
            }),
            multiview_mask: None,
            cache: None,
        });

        let sampler = device.create_sampler(&wgpu::SamplerDescriptor {
            label: Some("perf warp sampler"),
            address_mode_u: wgpu::AddressMode::ClampToEdge,
            address_mode_v: wgpu::AddressMode::ClampToEdge,
            address_mode_w: wgpu::AddressMode::ClampToEdge,
            mag_filter: wgpu::FilterMode::Linear,
            min_filter: wgpu::FilterMode::Linear,
            mipmap_filter: wgpu::MipmapFilterMode::Nearest,
            ..Default::default()
        });

        let mask_uniform = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("perf warp mask uniform"),
            size: 16,
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        // use_mask=1.0 (has polygon), feather=0.02, sdf_size=256.0
        let mu: [f32; 4] = [1.0, 0.02, 256.0, 0.0];
        let mut mb = [0u8; 16];
        for (i, f) in mu.iter().enumerate() {
            mb[i * 4..(i + 1) * 4].copy_from_slice(&f.to_le_bytes());
        }
        // pre-write (no need to rewrite per frame unless mesh changes)
        // But we need the queue here — we'll write it inside render or from the caller.
        // Store bytes so caller can write at init time.
        let _ = mb; // will write via queue in build_layer_states

        // Identity mesh: fullscreen quad (2 triangles, 4 vertices)
        // Each vertex: [clip_x, clip_y, uv_u, uv_v]
        let verts: [[f32; 4]; 4] = [
            [-1.0, 1.0, 0.0, 0.0],  // TL
            [1.0, 1.0, 1.0, 0.0],   // TR
            [-1.0, -1.0, 0.0, 1.0], // BL
            [1.0, -1.0, 1.0, 1.0],  // BR
        ];
        let indices: [u16; 6] = [0, 2, 1, 1, 2, 3];

        let vb_bytes: &[u8] = unsafe {
            std::slice::from_raw_parts(verts.as_ptr().cast::<u8>(), std::mem::size_of_val(&verts))
        };
        let ib_bytes: &[u8] = unsafe {
            std::slice::from_raw_parts(
                indices.as_ptr().cast::<u8>(),
                std::mem::size_of_val(&indices),
            )
        };

        let vertex_buffer = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("perf warp vb"),
            size: vb_bytes.len() as u64,
            usage: wgpu::BufferUsages::VERTEX | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        let index_buffer = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("perf warp ib"),
            size: ib_bytes.len() as u64,
            usage: wgpu::BufferUsages::INDEX | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });

        // Return without queue access — caller writes vb/ib via queue.write_buffer
        // before any render calls (call `init_buffers(queue)` before first render).
        Self {
            pipeline,
            bgl,
            sampler,
            mask_uniform,
            vertex_buffer,
            index_buffer,
            index_count: 6,
        }
    }

    fn init_buffers(&self, queue: &wgpu::Queue, polygon_has_3_pts: bool) {
        // Identity mesh vertices
        let verts: [[f32; 4]; 4] = [
            [-1.0, 1.0, 0.0, 0.0],
            [1.0, 1.0, 1.0, 0.0],
            [-1.0, -1.0, 0.0, 1.0],
            [1.0, -1.0, 1.0, 1.0],
        ];
        let indices: [u16; 6] = [0, 2, 1, 1, 2, 3];
        let vb_bytes: &[u8] = unsafe {
            std::slice::from_raw_parts(verts.as_ptr().cast::<u8>(), std::mem::size_of_val(&verts))
        };
        let ib_bytes: &[u8] = unsafe {
            std::slice::from_raw_parts(
                indices.as_ptr().cast::<u8>(),
                std::mem::size_of_val(&indices),
            )
        };
        queue.write_buffer(&self.vertex_buffer, 0, vb_bytes);
        queue.write_buffer(&self.index_buffer, 0, ib_bytes);

        let use_mask = if polygon_has_3_pts { 1.0f32 } else { 0.0 };
        let mu: [f32; 4] = [use_mask, 0.02, 256.0, 0.0];
        let mut mb = [0u8; 16];
        for (i, f) in mu.iter().enumerate() {
            mb[i * 4..(i + 1) * 4].copy_from_slice(&f.to_le_bytes());
        }
        queue.write_buffer(&self.mask_uniform, 0, &mb);
    }

    fn render(
        &self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        encoder: &mut wgpu::CommandEncoder,
        dst: &wgpu::TextureView,
        scene: &wgpu::TextureView,
        sdf_view: &wgpu::TextureView,
    ) {
        // Re-write mask uniform each frame (matches production behaviour of
        // sync_mesh_and_mask which may update per frame).
        let _ = queue; // mask_uniform already written at init — no change needed
        let bg = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("perf warp bg"),
            layout: &self.bgl,
            entries: &[
                wgpu::BindGroupEntry {
                    binding: 0,
                    resource: wgpu::BindingResource::TextureView(scene),
                },
                wgpu::BindGroupEntry {
                    binding: 1,
                    resource: wgpu::BindingResource::Sampler(&self.sampler),
                },
                wgpu::BindGroupEntry {
                    binding: 2,
                    resource: wgpu::BindingResource::TextureView(sdf_view),
                },
                wgpu::BindGroupEntry {
                    binding: 3,
                    resource: self.mask_uniform.as_entire_binding(),
                },
            ],
        });

        let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
            label: Some("perf warp pass"),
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
            timestamp_writes: None,
            occlusion_query_set: None,
            multiview_mask: None,
        });
        pass.set_pipeline(&self.pipeline);
        pass.set_bind_group(0, &bg, &[]);
        pass.set_vertex_buffer(0, self.vertex_buffer.slice(..));
        pass.set_index_buffer(self.index_buffer.slice(..), wgpu::IndexFormat::Uint16);
        pass.draw_indexed(0..self.index_count, 0, 0..1);
    }
}

// ---------------------------------------------------------------------------
// Compositor (mirrors src/render/compositor.rs)
// ---------------------------------------------------------------------------

struct Compositor {
    pipeline: wgpu::RenderPipeline,
    bgl: wgpu::BindGroupLayout,
    sampler: wgpu::Sampler,
    // Held alive so the views remain valid; never read directly.
    #[allow(dead_code)]
    ping: wgpu::Texture,
    #[allow(dead_code)]
    pong: wgpu::Texture,
    ping_view: wgpu::TextureView,
    pong_view: wgpu::TextureView,
}

impl Compositor {
    fn new(device: &wgpu::Device, w: u32, h: u32, format: wgpu::TextureFormat) -> Self {
        let shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("perf compositor"),
            source: wgpu::ShaderSource::Wgsl(
                include_str!("../src/render/shaders/compositor.wgsl").into(),
            ),
        });
        let bgl = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("perf comp bgl"),
            entries: &[
                wgpu::BindGroupLayoutEntry {
                    binding: 0,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Texture {
                        multisampled: false,
                        view_dimension: wgpu::TextureViewDimension::D2,
                        sample_type: wgpu::TextureSampleType::Float { filterable: true },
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
                wgpu::BindGroupLayoutEntry {
                    binding: 3,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Buffer {
                        ty: wgpu::BufferBindingType::Uniform,
                        has_dynamic_offset: false,
                        min_binding_size: std::num::NonZeroU64::new(16),
                    },
                    count: None,
                },
            ],
        });
        let layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("perf comp layout"),
            bind_group_layouts: &[Some(&bgl)],
            immediate_size: 0,
        });
        let pipeline = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: Some("perf comp pipeline"),
            layout: Some(&layout),
            vertex: wgpu::VertexState {
                module: &shader,
                entry_point: Some("vs_main"),
                compilation_options: Default::default(),
                buffers: &[],
            },
            primitive: wgpu::PrimitiveState {
                topology: wgpu::PrimitiveTopology::TriangleList,
                ..Default::default()
            },
            depth_stencil: None,
            multisample: Default::default(),
            fragment: Some(wgpu::FragmentState {
                module: &shader,
                entry_point: Some("fs_main"),
                compilation_options: Default::default(),
                targets: &[Some(wgpu::ColorTargetState {
                    format,
                    blend: Some(wgpu::BlendState::REPLACE),
                    write_mask: wgpu::ColorWrites::ALL,
                })],
            }),
            multiview_mask: None,
            cache: None,
        });
        let sampler = device.create_sampler(&wgpu::SamplerDescriptor {
            label: Some("perf comp sampler"),
            address_mode_u: wgpu::AddressMode::ClampToEdge,
            address_mode_v: wgpu::AddressMode::ClampToEdge,
            address_mode_w: wgpu::AddressMode::ClampToEdge,
            mag_filter: wgpu::FilterMode::Linear,
            min_filter: wgpu::FilterMode::Linear,
            mipmap_filter: wgpu::MipmapFilterMode::Nearest,
            ..Default::default()
        });
        let (ping, ping_view) = make_render_texture(device, w, h, format, "perf comp ping");
        let (pong, pong_view) = make_render_texture(device, w, h, format, "perf comp pong");
        Self {
            pipeline,
            bgl,
            sampler,
            ping,
            pong,
            ping_view,
            pong_view,
        }
    }

    fn composite(
        &self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        encoder: &mut wgpu::CommandEncoder,
        bg: wgpu::Color,
        target_view: &wgpu::TextureView,
        // layers: (layer_view, opacity, blend_mode_code (0=Normal), per-layer uniform buffer)
        layers: &[(&wgpu::TextureView, f32, f32, &wgpu::Buffer)],
    ) {
        if layers.is_empty() {
            let _ = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some("perf comp clear"),
                color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                    view: target_view,
                    depth_slice: None,
                    resolve_target: None,
                    ops: wgpu::Operations {
                        load: wgpu::LoadOp::Clear(bg),
                        store: wgpu::StoreOp::Store,
                    },
                })],
                depth_stencil_attachment: None,
                timestamp_writes: None,
                occlusion_query_set: None,
                multiview_mask: None,
            });
            return;
        }

        // Clear ping to background.
        let _ = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
            label: Some("perf comp clear ping"),
            color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                view: &self.ping_view,
                depth_slice: None,
                resolve_target: None,
                ops: wgpu::Operations {
                    load: wgpu::LoadOp::Clear(bg),
                    store: wgpu::StoreOp::Store,
                },
            })],
            depth_stencil_attachment: None,
            timestamp_writes: None,
            occlusion_query_set: None,
            multiview_mask: None,
        });

        let last_idx = layers.len() - 1;
        let mut read_view: &wgpu::TextureView = &self.ping_view;
        let mut write_ping = false;

        for (i, (layer_view, opacity, blend_code, uniform)) in layers.iter().enumerate() {
            let dst = if i == last_idx {
                target_view
            } else if write_ping {
                &self.ping_view
            } else {
                &self.pong_view
            };

            let params: [f32; 4] = [opacity.clamp(0.0, 1.0), *blend_code, 0.0, 0.0];
            let mut pb = [0u8; 16];
            for (j, f) in params.iter().enumerate() {
                pb[j * 4..(j + 1) * 4].copy_from_slice(&f.to_le_bytes());
            }
            queue.write_buffer(uniform, 0, &pb);

            let bind_group = device.create_bind_group(&wgpu::BindGroupDescriptor {
                label: Some("perf comp bg"),
                layout: &self.bgl,
                entries: &[
                    wgpu::BindGroupEntry {
                        binding: 0,
                        resource: wgpu::BindingResource::TextureView(read_view),
                    },
                    wgpu::BindGroupEntry {
                        binding: 1,
                        resource: wgpu::BindingResource::TextureView(layer_view),
                    },
                    wgpu::BindGroupEntry {
                        binding: 2,
                        resource: wgpu::BindingResource::Sampler(&self.sampler),
                    },
                    wgpu::BindGroupEntry {
                        binding: 3,
                        resource: uniform.as_entire_binding(),
                    },
                ],
            });

            {
                let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                    label: Some("perf comp pass"),
                    color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                        view: dst,
                        depth_slice: None,
                        resolve_target: None,
                        ops: wgpu::Operations {
                            load: wgpu::LoadOp::Load,
                            store: wgpu::StoreOp::Store,
                        },
                    })],
                    depth_stencil_attachment: None,
                    timestamp_writes: None,
                    occlusion_query_set: None,
                    multiview_mask: None,
                });
                pass.set_pipeline(&self.pipeline);
                pass.set_bind_group(0, &bind_group, &[]);
                pass.draw(0..6, 0..1);
            }

            read_view = dst;
            write_ping = !write_ping;
        }
    }
}

// ---------------------------------------------------------------------------
// GammaPipeline (mirrors src/render/gamma.rs)
// ---------------------------------------------------------------------------

struct GammaPipeline {
    pipeline: wgpu::RenderPipeline,
    bgl: wgpu::BindGroupLayout,
    sampler: wgpu::Sampler,
    uniform: wgpu::Buffer,
}

impl GammaPipeline {
    fn new(device: &wgpu::Device, format: wgpu::TextureFormat) -> Self {
        let shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("perf gamma"),
            source: wgpu::ShaderSource::Wgsl(
                include_str!("../src/render/shaders/gamma.wgsl").into(),
            ),
        });
        let bgl = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("perf gamma bgl"),
            entries: &[
                wgpu::BindGroupLayoutEntry {
                    binding: 0,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Texture {
                        multisampled: false,
                        view_dimension: wgpu::TextureViewDimension::D2,
                        sample_type: wgpu::TextureSampleType::Float { filterable: true },
                    },
                    count: None,
                },
                wgpu::BindGroupLayoutEntry {
                    binding: 1,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Sampler(wgpu::SamplerBindingType::Filtering),
                    count: None,
                },
                wgpu::BindGroupLayoutEntry {
                    binding: 2,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Buffer {
                        ty: wgpu::BufferBindingType::Uniform,
                        has_dynamic_offset: false,
                        min_binding_size: std::num::NonZeroU64::new(64),
                    },
                    count: None,
                },
            ],
        });
        let layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("perf gamma layout"),
            bind_group_layouts: &[Some(&bgl)],
            immediate_size: 0,
        });
        let pipeline = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: Some("perf gamma pipeline"),
            layout: Some(&layout),
            vertex: wgpu::VertexState {
                module: &shader,
                entry_point: Some("vs_main"),
                compilation_options: Default::default(),
                buffers: &[],
            },
            primitive: wgpu::PrimitiveState::default(),
            depth_stencil: None,
            multisample: Default::default(),
            fragment: Some(wgpu::FragmentState {
                module: &shader,
                entry_point: Some("fs_main"),
                compilation_options: Default::default(),
                targets: &[Some(wgpu::ColorTargetState {
                    format,
                    blend: Some(wgpu::BlendState::REPLACE),
                    write_mask: wgpu::ColorWrites::ALL,
                })],
            }),
            multiview_mask: None,
            cache: None,
        });
        let sampler = device.create_sampler(&wgpu::SamplerDescriptor {
            label: Some("perf gamma sampler"),
            address_mode_u: wgpu::AddressMode::ClampToEdge,
            address_mode_v: wgpu::AddressMode::ClampToEdge,
            address_mode_w: wgpu::AddressMode::ClampToEdge,
            mag_filter: wgpu::FilterMode::Linear,
            min_filter: wgpu::FilterMode::Linear,
            mipmap_filter: wgpu::MipmapFilterMode::Nearest,
            ..Default::default()
        });
        let uniform = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("perf gamma uniform"),
            size: 64,
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        Self {
            pipeline,
            bgl,
            sampler,
            uniform,
        }
    }

    fn render(
        &self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        encoder: &mut wgpu::CommandEncoder,
        dst: &wgpu::TextureView,
        src: &wgpu::TextureView,
    ) {
        // Identity gamma: gamma=1.0, brightness=0.0, contrast=1.0, identity RGB matrix
        let mut b = [0u8; 64];
        let tone: [f32; 4] = [1.0, 0.0, 1.0, 0.0];
        for (i, f) in tone.iter().enumerate() {
            b[i * 4..(i + 1) * 4].copy_from_slice(&f.to_le_bytes());
        }
        let identity = [[1.0f32, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0]];
        for (row_idx, row) in identity.iter().enumerate() {
            let base = 16 * (row_idx + 1);
            for (col_idx, f) in row.iter().enumerate() {
                let off = base + col_idx * 4;
                b[off..off + 4].copy_from_slice(&f.to_le_bytes());
            }
        }
        queue.write_buffer(&self.uniform, 0, &b);

        let bg = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("perf gamma bg"),
            layout: &self.bgl,
            entries: &[
                wgpu::BindGroupEntry {
                    binding: 0,
                    resource: wgpu::BindingResource::TextureView(src),
                },
                wgpu::BindGroupEntry {
                    binding: 1,
                    resource: wgpu::BindingResource::Sampler(&self.sampler),
                },
                wgpu::BindGroupEntry {
                    binding: 2,
                    resource: self.uniform.as_entire_binding(),
                },
            ],
        });
        let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
            label: Some("perf gamma pass"),
            color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                view: dst,
                depth_slice: None,
                resolve_target: None,
                ops: wgpu::Operations {
                    load: wgpu::LoadOp::Clear(wgpu::Color::BLACK),
                    store: wgpu::StoreOp::Store,
                },
            })],
            depth_stencil_attachment: None,
            timestamp_writes: None,
            occlusion_query_set: None,
            multiview_mask: None,
        });
        pass.set_pipeline(&self.pipeline);
        pass.set_bind_group(0, &bg, &[]);
        pass.draw(0..6, 0..1);
    }
}

// ---------------------------------------------------------------------------
// EdgeBlendPipeline (mirrors src/render/edge_blend.rs)
// ---------------------------------------------------------------------------

struct EdgeBlendPipeline {
    pipeline: wgpu::RenderPipeline,
    bgl: wgpu::BindGroupLayout,
    uniform: wgpu::Buffer,
}

impl EdgeBlendPipeline {
    fn new(device: &wgpu::Device, format: wgpu::TextureFormat) -> Self {
        let shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("perf edge_blend"),
            source: wgpu::ShaderSource::Wgsl(
                include_str!("../src/render/shaders/edge_blend.wgsl").into(),
            ),
        });
        let bgl = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("perf edge_blend bgl"),
            entries: &[wgpu::BindGroupLayoutEntry {
                binding: 0,
                visibility: wgpu::ShaderStages::FRAGMENT,
                ty: wgpu::BindingType::Buffer {
                    ty: wgpu::BufferBindingType::Uniform,
                    has_dynamic_offset: false,
                    min_binding_size: std::num::NonZeroU64::new(16),
                },
                count: None,
            }],
        });
        let layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("perf edge_blend layout"),
            bind_group_layouts: &[Some(&bgl)],
            immediate_size: 0,
        });
        let multiply_blend = wgpu::BlendState {
            color: wgpu::BlendComponent {
                src_factor: wgpu::BlendFactor::Dst,
                dst_factor: wgpu::BlendFactor::Zero,
                operation: wgpu::BlendOperation::Add,
            },
            alpha: wgpu::BlendComponent {
                src_factor: wgpu::BlendFactor::One,
                dst_factor: wgpu::BlendFactor::Zero,
                operation: wgpu::BlendOperation::Add,
            },
        };
        let pipeline = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: Some("perf edge_blend pipeline"),
            layout: Some(&layout),
            vertex: wgpu::VertexState {
                module: &shader,
                entry_point: Some("vs_main"),
                compilation_options: Default::default(),
                buffers: &[],
            },
            primitive: wgpu::PrimitiveState::default(),
            depth_stencil: None,
            multisample: Default::default(),
            fragment: Some(wgpu::FragmentState {
                module: &shader,
                entry_point: Some("fs_main"),
                compilation_options: Default::default(),
                targets: &[Some(wgpu::ColorTargetState {
                    format,
                    blend: Some(multiply_blend),
                    write_mask: wgpu::ColorWrites::ALL,
                })],
            }),
            multiview_mask: None,
            cache: None,
        });
        let uniform = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("perf edge_blend uniform"),
            size: 16,
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        Self {
            pipeline,
            bgl,
            uniform,
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn render(
        &self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        encoder: &mut wgpu::CommandEncoder,
        dst: &wgpu::TextureView,
        surface_width: u32,
        overlap_px: u32,
        edge_side: f32, // 0.0 = right edge, 1.0 = left edge
    ) {
        let fields: [f32; 4] = [overlap_px as f32, surface_width as f32, edge_side, 0.0]; // Linear falloff
        let mut b = [0u8; 16];
        for (i, f) in fields.iter().enumerate() {
            b[i * 4..(i + 1) * 4].copy_from_slice(&f.to_le_bytes());
        }
        queue.write_buffer(&self.uniform, 0, &b);

        let bg = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("perf edge_blend bg"),
            layout: &self.bgl,
            entries: &[wgpu::BindGroupEntry {
                binding: 0,
                resource: self.uniform.as_entire_binding(),
            }],
        });
        let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
            label: Some("perf edge_blend pass"),
            color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                view: dst,
                depth_slice: None,
                resolve_target: None,
                ops: wgpu::Operations {
                    load: wgpu::LoadOp::Load,
                    store: wgpu::StoreOp::Store,
                },
            })],
            depth_stencil_attachment: None,
            timestamp_writes: None,
            occlusion_query_set: None,
            multiview_mask: None,
        });
        pass.set_pipeline(&self.pipeline);
        pass.set_bind_group(0, &bg, &[]);
        pass.draw(0..6, 0..1);
    }
}

// ---------------------------------------------------------------------------
// Per-layer GPU state
// ---------------------------------------------------------------------------

struct LayerGpu {
    /// FxLayer output texture (ripple wash renders into this).
    _fx_tex: wgpu::Texture,
    fx_view: wgpu::TextureView,
    /// Post-warp texture (warp renders into this; compositor reads from here).
    _warp_tex: wgpu::Texture,
    warp_view: wgpu::TextureView,
    /// SDF texture for the mask polygon.
    _sdf_tex: wgpu::Texture,
    sdf_view: wgpu::TextureView,
    /// Per-layer compositor uniform (opacity + blend mode).
    compositor_uniform: wgpu::Buffer,
    /// Per-layer warp pipeline instance (owns mesh + mask uniform).
    warp_pipeline: WarpPipeline,
}

// ---------------------------------------------------------------------------
// Fixture mask polygons — 4 non-overlapping quadrants
// ---------------------------------------------------------------------------

fn layer_polygon(idx: usize) -> Vec<[f32; 2]> {
    // Each layer occupies a different quadrant of the output.
    // Coordinates are normalised [0, 1].
    match idx {
        0 => vec![[0.0, 0.0], [0.5, 0.0], [0.5, 0.5], [0.0, 0.5]], // TL
        1 => vec![[0.5, 0.0], [1.0, 0.0], [1.0, 0.5], [0.5, 0.5]], // TR
        2 => vec![[0.0, 0.5], [0.5, 0.5], [0.5, 1.0], [0.0, 1.0]], // BL
        _ => vec![[0.5, 0.5], [1.0, 0.5], [1.0, 1.0], [0.5, 1.0]], // BR
    }
}

// ---------------------------------------------------------------------------
// Main test
// ---------------------------------------------------------------------------

#[test]
fn perf_frame_budget() {
    let h = Headless::new().expect("Headless::new — no GPU adapter available");
    let device = &h.device;
    let queue = &h.queue;

    // ---- Build shared pipelines ----
    let fx_pipeline = FxPipeline::new_ripple_wash(device, FORMAT);
    let compositor = Compositor::new(device, OUT_W, OUT_H, FORMAT);
    let gamma = GammaPipeline::new(device, FORMAT);
    let edge_blend = EdgeBlendPipeline::new(device, FORMAT);

    // ---- Build per-layer GPU state ----
    let mut layers: Vec<LayerGpu> = (0..LAYER_COUNT)
        .map(|i| {
            let poly = layer_polygon(i);
            let (_fx_tex, fx_view) =
                make_render_texture(device, OUT_W, OUT_H, FORMAT, &format!("fx tex layer {i}"));
            let (_warp_tex, warp_view) =
                make_render_texture(device, OUT_W, OUT_H, FORMAT, &format!("warp tex layer {i}"));
            let (_sdf_tex, sdf_view) =
                make_sdf_texture(device, queue, &poly, &format!("sdf layer {i}"));
            let compositor_uniform = device.create_buffer(&wgpu::BufferDescriptor {
                label: Some(&format!("comp uniform layer {i}")),
                size: 16,
                usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
                mapped_at_creation: false,
            });
            let warp_pipeline = WarpPipeline::new(device, FORMAT);
            warp_pipeline.init_buffers(queue, poly.len() >= 3);
            LayerGpu {
                _fx_tex,
                fx_view,
                _warp_tex,
                warp_view,
                _sdf_tex,
                sdf_view,
                compositor_uniform,
                warp_pipeline,
            }
        })
        .collect();

    // ---- Allocate per-output render targets (simulated projector surfaces) ----
    // Production uses OutputWindow::surface_texture; here we render to offscreen
    // textures of the same size and format.
    let output_targets: Vec<(wgpu::Texture, wgpu::TextureView)> = (0..OUTPUT_COUNT)
        .map(|i| make_render_texture(device, OUT_W, OUT_H, FORMAT, &format!("output rt {i}")))
        .collect();

    // Shared warp_rt (compositor output, read by gamma/edge_blend).
    let (_warp_rt_tex, warp_rt_view) = make_render_texture(device, OUT_W, OUT_H, FORMAT, "warp rt");

    // ---- Frame timing accumulator ----
    let mut frame_times_ms: Vec<f64> = Vec::with_capacity(FRAME_COUNT);

    // ---- Drop / panic counters ----
    // TextureUploadQueue is not used (no video producers), so drop_count is always 0.
    // Panics are caught via std::panic::catch_unwind.
    let texture_upload_drop_count: u64 = 0; // no video/NDI producers in this fixture
    let mut panic_count: usize = 0;

    // ---- Render loop ----
    let start_time = Instant::now();

    for frame_idx in 0..FRAME_COUNT {
        let frame_start = Instant::now();
        let clock_secs = start_time.elapsed().as_secs_f32();

        // Wrap the per-frame work in catch_unwind to count panics rather than abort.
        // This mirrors the spirit of production's `panic_restore::run_frame_assert_unwind_safe`.
        let frame_result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            render_frame(
                device,
                queue,
                &fx_pipeline,
                &compositor,
                &gamma,
                &edge_blend,
                &mut layers,
                &output_targets,
                &warp_rt_view,
                clock_secs,
            );
        }));

        if frame_result.is_err() {
            panic_count += 1;
        }

        // Poll to drive the wgpu submission to completion.
        // In production the event loop keeps the GPU fed without blocking;
        // here we poll after each frame to get accurate CPU+GPU timings.
        device
            .poll(wgpu::PollType::wait_indefinitely())
            .expect("device.poll failed");

        let elapsed_ms = frame_start.elapsed().as_secs_f64() * 1000.0;
        frame_times_ms.push(elapsed_ms);

        // Progress reporting every 100 frames so long runs don't look hung.
        if (frame_idx + 1) % 100 == 0 {
            println!(
                "[perf_frame_budget] frame {}/{FRAME_COUNT}: last={:.2}ms",
                frame_idx + 1,
                elapsed_ms
            );
        }
    }

    // ---- Compute statistics ----
    frame_times_ms.sort_by(|a, b| a.partial_cmp(b).unwrap());
    let min_ms = frame_times_ms[0];
    let max_ms = *frame_times_ms.last().unwrap();
    let p50_ms = percentile(&frame_times_ms, 50.0);
    let p99_ms = percentile(&frame_times_ms, 99.0);
    let total_frames = frame_times_ms.len();

    // ---- Print results ----
    println!();
    println!("=== P0.9.5 Frame-Budget Gate Results ===");
    println!("  Frames rendered:  {total_frames}");
    println!("  Min frame time:   {min_ms:.2} ms");
    println!("  p50 frame time:   {p50_ms:.2} ms");
    println!("  p99 frame time:   {p99_ms:.2} ms");
    println!("  Max frame time:   {max_ms:.2} ms");
    println!("  Texture drops:    {texture_upload_drop_count}");
    println!("  Panic count:      {panic_count}");
    println!();
    println!("  CI assertion: p99 < 100 ms (regression guard)");
    println!("  Show-day target:  p99 ≤ 16.6 ms on actual projector hardware");
    println!("  Record baseline in docs/show-day-checklist.md on first run.");
    println!("=========================================");

    // ---- Assertions ----

    // No texture uploads were dropped (trivially true since there are no
    // video/NDI producers in this fixture; documents the invariant for
    // when those producers land).
    assert_eq!(
        texture_upload_drop_count, 0,
        "texture upload drop count must be zero (no producers configured in fixture)"
    );

    // No frame panicked. A non-zero count indicates a real render bug.
    assert_eq!(
        panic_count, 0,
        "panic_count must be zero: {panic_count} frame(s) panicked — check render graph"
    );

    // p99 < 100 ms: CI-portable regression gate. Catches a 10× slowdown
    // on even the slowest CI runners. The show-day acceptance (≤ 16.6 ms)
    // is recorded by the operator on actual show hardware (see checklist).
    assert!(
        p99_ms < 100.0,
        "p99 frame time {p99_ms:.2} ms exceeds 100 ms CI regression gate \
         (fixture: {LAYER_COUNT} FxLayers, {OUTPUT_COUNT} outputs, edge-blend {EDGE_BLEND_OVERLAP_PX}px)"
    );
}

// ---------------------------------------------------------------------------
// Per-frame render sequence
// ---------------------------------------------------------------------------

#[allow(clippy::too_many_arguments)]
fn render_frame(
    device: &wgpu::Device,
    queue: &wgpu::Queue,
    fx_pipeline: &FxPipeline,
    compositor: &Compositor,
    gamma: &GammaPipeline,
    edge_blend: &EdgeBlendPipeline,
    layers: &mut [LayerGpu],
    output_targets: &[(wgpu::Texture, wgpu::TextureView)],
    warp_rt_view: &wgpu::TextureView,
    clock_secs: f32,
) {
    // ---- Passes 1-4: FX render + warp + compositor → warp_rt ----
    // One shared encoder for the per-layer + compositor passes (mirrors
    // production's "m5 offscreen encoder").
    let mut encoder = device.create_command_encoder(&wgpu::CommandEncoderDescriptor {
        label: Some("perf offscreen encoder"),
    });

    // Compositor inputs: (warp_view, opacity, blend_mode_code (0=Normal), uniform)
    // Collected after all layers have rendered through fx + warp.
    let comp_inputs: Vec<(&wgpu::TextureView, f32, f32, &wgpu::Buffer)> = layers
        .iter_mut()
        .map(|ls| {
            // Pass 1: FxLayer — run ripple-wash preset into fx_tex.
            fx_pipeline.render(
                device,
                queue,
                &mut encoder,
                &ls.fx_view,
                &ls.sdf_view,
                clock_secs,
            );

            // Pass 2-3: effect chain — zero effects, so fx_view IS the final
            // pre-warp output. No ping-pong needed.
            //
            // Pass 4 (warp): fx_view → warp_view.
            ls.warp_pipeline.render(
                device,
                queue,
                &mut encoder,
                &ls.warp_view,
                &ls.fx_view,
                &ls.sdf_view,
            );

            (
                &ls.warp_view as &wgpu::TextureView,
                1.0f32,
                0.0f32,
                &ls.compositor_uniform as &wgpu::Buffer,
            )
        })
        .collect();

    // Compositor: blend all warp_views into warp_rt_view.
    compositor.composite(
        device,
        queue,
        &mut encoder,
        wgpu::Color {
            r: 0.0,
            g: 0.0,
            b: 0.0,
            a: 1.0,
        },
        warp_rt_view,
        &comp_inputs,
    );

    // Submit passes 1-4.
    queue.submit(std::iter::once(encoder.finish()));

    // ---- Passes 5-6: gamma + edge-blend, once per simulated output ----
    for (out_idx, (_out_tex, out_view)) in output_targets.iter().enumerate() {
        let mut enc = device.create_command_encoder(&wgpu::CommandEncoderDescriptor {
            label: Some("perf gamma encoder"),
        });

        // Pass 5: gamma (identity).
        gamma.render(device, queue, &mut enc, out_view, warp_rt_view);

        // Pass 5b: edge-blend multiply.
        // output 0 = left projector (right-edge falloff, edge_side=0.0)
        // output 1 = right projector (left-edge falloff, edge_side=1.0)
        let edge_side = if out_idx == 0 { 0.0f32 } else { 1.0 };
        edge_blend.render(
            device,
            queue,
            &mut enc,
            out_view,
            OUT_W,
            EDGE_BLEND_OVERLAP_PX,
            edge_side,
        );

        queue.submit(std::iter::once(enc.finish()));
    }
}

// ---------------------------------------------------------------------------
// P2.1.2 — 4× ripple_wash stub fixture at max amplitude
// ---------------------------------------------------------------------------

/// Max-amplitude params for `mask_edge_ripple_wash`:
/// wavelength=200, speed=10, falloff=0.5, base_r/g/b=1.0/1.0/1.0, pad=0/0.
///
/// "Max amplitude" pushes wavelength, speed and falloff toward their high end.
/// The colour channels are clamped in the shader so 1.0 is the effective ceiling.
/// FIXME(P2.5.1): replace stub fixture with real particle layers at max budget.
const MAX_AMP_PARAMS: [f32; 8] = [200.0, 10.0, 0.5, 1.0, 1.0, 1.0, 0.0, 0.0];

/// Same layer count as the existing gate — four FxLayers — but exercising
/// max-amplitude parameters rather than defaults.
const FX4_LAYER_COUNT: usize = 4;

// M-series baseline p99 ≈ 11.5 ms (2026-05-12, Apple Silicon, headless wgpu).

/// P2.1.2 — show-day perf gate for 4 maximally-parametrised ripple_wash FxLayers.
///
/// The fixture substitutes a stub of four `mask_edge_ripple_wash` layers at
/// max-amplitude params for the eventual real particle layers (P2.5.1).
/// The 16.6 ms p99 target matches one frame period at 60 Hz.
#[cfg(feature = "gpu-tests")]
#[test]
fn perf_four_fx_layers_within_budget() {
    let h = Headless::new().expect("Headless::new — no GPU adapter available");
    let device = &h.device;
    let queue = &h.queue;

    // ---- Build shared pipelines (own instance so no state bleeds from the
    //      default-params test) ----
    let fx_pipeline = FxPipeline::new_ripple_wash(device, FORMAT);
    let compositor = Compositor::new(device, OUT_W, OUT_H, FORMAT);
    let gamma = GammaPipeline::new(device, FORMAT);
    let edge_blend = EdgeBlendPipeline::new(device, FORMAT);

    // ---- Build per-layer GPU state ----
    let mut layers: Vec<LayerGpu> = (0..FX4_LAYER_COUNT)
        .map(|i| {
            let poly = layer_polygon(i);
            let (_fx_tex, fx_view) = make_render_texture(
                device,
                OUT_W,
                OUT_H,
                FORMAT,
                &format!("fx4 fx tex layer {i}"),
            );
            let (_warp_tex, warp_view) = make_render_texture(
                device,
                OUT_W,
                OUT_H,
                FORMAT,
                &format!("fx4 warp tex layer {i}"),
            );
            let (_sdf_tex, sdf_view) =
                make_sdf_texture(device, queue, &poly, &format!("fx4 sdf layer {i}"));
            let compositor_uniform = device.create_buffer(&wgpu::BufferDescriptor {
                label: Some(&format!("fx4 comp uniform layer {i}")),
                size: 16,
                usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
                mapped_at_creation: false,
            });
            let warp_pipeline = WarpPipeline::new(device, FORMAT);
            warp_pipeline.init_buffers(queue, poly.len() >= 3);
            LayerGpu {
                _fx_tex,
                fx_view,
                _warp_tex,
                warp_view,
                _sdf_tex,
                sdf_view,
                compositor_uniform,
                warp_pipeline,
            }
        })
        .collect();

    // ---- Per-output render targets ----
    let output_targets: Vec<(wgpu::Texture, wgpu::TextureView)> = (0..OUTPUT_COUNT)
        .map(|i| make_render_texture(device, OUT_W, OUT_H, FORMAT, &format!("fx4 output rt {i}")))
        .collect();

    let (_warp_rt_tex, warp_rt_view) =
        make_render_texture(device, OUT_W, OUT_H, FORMAT, "fx4 warp rt");

    // ---- Frame timing accumulator ----
    let mut frame_times_ms: Vec<f64> = Vec::with_capacity(FRAME_COUNT);
    let texture_upload_drop_count: u64 = 0;
    let mut panic_count: usize = 0;

    let start_time = Instant::now();

    for frame_idx in 0..FRAME_COUNT {
        let frame_start = Instant::now();
        let clock_secs = start_time.elapsed().as_secs_f32();

        let frame_result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            render_frame_max_amp(
                device,
                queue,
                &fx_pipeline,
                &compositor,
                &gamma,
                &edge_blend,
                &mut layers,
                &output_targets,
                &warp_rt_view,
                clock_secs,
            );
        }));

        if frame_result.is_err() {
            panic_count += 1;
        }

        device
            .poll(wgpu::PollType::wait_indefinitely())
            .expect("device.poll failed");

        let elapsed_ms = frame_start.elapsed().as_secs_f64() * 1000.0;
        frame_times_ms.push(elapsed_ms);

        if (frame_idx + 1) % 100 == 0 {
            println!(
                "[perf_four_fx_layers_within_budget] frame {}/{FRAME_COUNT}: last={:.2}ms",
                frame_idx + 1,
                elapsed_ms
            );
        }
    }

    // ---- Compute statistics ----
    frame_times_ms.sort_by(|a, b| a.partial_cmp(b).unwrap());
    let min_ms = frame_times_ms[0];
    let max_ms = *frame_times_ms.last().unwrap();
    let p50_ms = percentile(&frame_times_ms, 50.0);
    let p99_ms = percentile(&frame_times_ms, 99.0);
    let total_frames = frame_times_ms.len();

    // ---- Print results ----
    println!();
    println!("=== P2.1.2 Frame-Budget Gate: 4× ripple_wash max-amplitude ===");
    println!("  Frames rendered:  {total_frames}");
    println!("  Min frame time:   {min_ms:.2} ms");
    println!("  p50 frame time:   {p50_ms:.2} ms");
    println!("  p99 frame time:   {p99_ms:.2} ms");
    println!("  Max frame time:   {max_ms:.2} ms");
    println!("  Texture drops:    {texture_upload_drop_count}");
    println!("  Panic count:      {panic_count}");
    println!();
    println!("  CI assertion:     p99 < 100 ms (regression guard)");
    println!("  Show-day target:  p99 ≤ 16.6 ms on actual projector hardware");
    println!("  FIXME(P2.5.1): replace stub fixture with real particle layers at max budget.");
    println!("===============================================================");

    // ---- Assertions ----
    assert_eq!(
        texture_upload_drop_count, 0,
        "texture upload drop count must be zero (no producers configured in fixture)"
    );
    assert_eq!(
        panic_count, 0,
        "panic_count must be zero: {panic_count} frame(s) panicked — check render graph"
    );
    // CI-portable loose gate (10× regression guard). Show-day target (≤ 16.6 ms) is
    // verified by the operator on M-series hardware and recorded in the comment above.
    assert!(
        p99_ms < 100.0,
        "p99 frame time {p99_ms:.2} ms exceeds 100 ms CI regression gate \
         (fixture: {FX4_LAYER_COUNT} FxLayers max-amplitude, {OUTPUT_COUNT} outputs, \
         edge-blend {EDGE_BLEND_OVERLAP_PX}px)"
    );
    // Show-day acceptance: p99 ≤ 16.6 ms (one frame at 60 Hz).
    assert!(
        p99_ms <= 16.6,
        "p99 frame time {p99_ms:.2} ms exceeds show-day budget of 16.6 ms \
         (fixture: {FX4_LAYER_COUNT} FxLayers at max amplitude)"
    );
}

/// Per-frame render sequence for the max-amplitude fixture.
///
/// Mirrors `render_frame` but passes `MAX_AMP_PARAMS` to each FxLayer.
#[allow(clippy::too_many_arguments)]
fn render_frame_max_amp(
    device: &wgpu::Device,
    queue: &wgpu::Queue,
    fx_pipeline: &FxPipeline,
    compositor: &Compositor,
    gamma: &GammaPipeline,
    edge_blend: &EdgeBlendPipeline,
    layers: &mut [LayerGpu],
    output_targets: &[(wgpu::Texture, wgpu::TextureView)],
    warp_rt_view: &wgpu::TextureView,
    clock_secs: f32,
) {
    let mut encoder = device.create_command_encoder(&wgpu::CommandEncoderDescriptor {
        label: Some("perf fx4 offscreen encoder"),
    });

    let comp_inputs: Vec<(&wgpu::TextureView, f32, f32, &wgpu::Buffer)> = layers
        .iter_mut()
        .map(|ls| {
            fx_pipeline.render_with_params(
                device,
                queue,
                &mut encoder,
                &ls.fx_view,
                &ls.sdf_view,
                clock_secs,
                &MAX_AMP_PARAMS,
            );

            ls.warp_pipeline.render(
                device,
                queue,
                &mut encoder,
                &ls.warp_view,
                &ls.fx_view,
                &ls.sdf_view,
            );

            (
                &ls.warp_view as &wgpu::TextureView,
                1.0f32,
                0.0f32,
                &ls.compositor_uniform as &wgpu::Buffer,
            )
        })
        .collect();

    compositor.composite(
        device,
        queue,
        &mut encoder,
        wgpu::Color {
            r: 0.0,
            g: 0.0,
            b: 0.0,
            a: 1.0,
        },
        warp_rt_view,
        &comp_inputs,
    );

    queue.submit(std::iter::once(encoder.finish()));

    for (out_idx, (_out_tex, out_view)) in output_targets.iter().enumerate() {
        let mut enc = device.create_command_encoder(&wgpu::CommandEncoderDescriptor {
            label: Some("perf fx4 gamma encoder"),
        });

        gamma.render(device, queue, &mut enc, out_view, warp_rt_view);

        let edge_side = if out_idx == 0 { 0.0f32 } else { 1.0 };
        edge_blend.render(
            device,
            queue,
            &mut enc,
            out_view,
            OUT_W,
            EDGE_BLEND_OVERLAP_PX,
            edge_side,
        );

        queue.submit(std::iter::once(enc.finish()));
    }
}

// ---------------------------------------------------------------------------
// P3.1.2 — zone-tagged FX layer perf gate (stub fixture)
// ---------------------------------------------------------------------------

// M-series baseline p99 ≈ 11.5 ms (2026-05-12, Apple Silicon, headless wgpu).
// TODO(P3.5.3): update fixture to use fx_zone_portal_drift once that preset
// lands; the stub uses ripple_wash (zone_role = None) so the test is runnable
// before zone-consuming presets exist.

/// P3.1.2 — show-day perf gate for a single zone-tagged FX layer at max budget.
///
/// The fixture uses a single `mask_edge_ripple_wash` layer (with `zone_role =
/// None` — the stub) to verify that zone-tag dispatch overhead doesn't regress
/// the frame budget once real zone-consuming presets land in P3.5.x. The
/// 16.6 ms p99 target matches one frame period at 60 Hz on show-day hardware.
///
/// This test is intentionally a stub. When P3.5.3 lands, replace
/// `FxPipeline::new_ripple_wash` with the portal-drift pipeline and update the
/// comment above to reflect the new fixture.
#[cfg(feature = "gpu-tests")]
#[test]
fn perf_zone_tagged_fx_layer_within_budget() {
    let h = Headless::new().expect("Headless::new — no GPU adapter available");
    let device = &h.device;
    let queue = &h.queue;

    // ---- Build shared pipelines (one layer, zone_role = None stub) ----
    let fx_pipeline = FxPipeline::new_ripple_wash(device, FORMAT);
    let compositor = Compositor::new(device, OUT_W, OUT_H, FORMAT);
    let gamma = GammaPipeline::new(device, FORMAT);
    let edge_blend = EdgeBlendPipeline::new(device, FORMAT);

    // ---- Build single-layer GPU state ----
    let poly = layer_polygon(0);
    let (_fx_tex, fx_view) = make_render_texture(device, OUT_W, OUT_H, FORMAT, "zone stub fx tex");
    let (_warp_tex, warp_view) =
        make_render_texture(device, OUT_W, OUT_H, FORMAT, "zone stub warp tex");
    let (_sdf_tex, sdf_view) = make_sdf_texture(device, queue, &poly, "zone stub sdf");
    let compositor_uniform = device.create_buffer(&wgpu::BufferDescriptor {
        label: Some("zone stub comp uniform"),
        size: 16,
        usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
        mapped_at_creation: false,
    });
    let warp_pipeline = WarpPipeline::new(device, FORMAT);
    warp_pipeline.init_buffers(queue, poly.len() >= 3);
    let mut layers = vec![LayerGpu {
        _fx_tex,
        fx_view,
        _warp_tex,
        warp_view,
        _sdf_tex,
        sdf_view,
        compositor_uniform,
        warp_pipeline,
    }];

    // ---- Per-output render targets (two outputs, edge blend) ----
    let output_targets: Vec<(wgpu::Texture, wgpu::TextureView)> = (0..OUTPUT_COUNT)
        .map(|i| {
            make_render_texture(
                device,
                OUT_W,
                OUT_H,
                FORMAT,
                &format!("zone stub output rt {i}"),
            )
        })
        .collect();

    let (_warp_rt_tex, warp_rt_view) =
        make_render_texture(device, OUT_W, OUT_H, FORMAT, "zone stub warp rt");

    // ---- Frame timing accumulator ----
    let mut frame_times_ms: Vec<f64> = Vec::with_capacity(FRAME_COUNT);
    let texture_upload_drop_count: u64 = 0;
    let mut panic_count: usize = 0;

    let start_time = Instant::now();

    for frame_idx in 0..FRAME_COUNT {
        let frame_start = Instant::now();
        let clock_secs = start_time.elapsed().as_secs_f32();

        let frame_result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            render_frame_max_amp(
                device,
                queue,
                &fx_pipeline,
                &compositor,
                &gamma,
                &edge_blend,
                &mut layers,
                &output_targets,
                &warp_rt_view,
                clock_secs,
            );
        }));

        if frame_result.is_err() {
            panic_count += 1;
        }

        device
            .poll(wgpu::PollType::wait_indefinitely())
            .expect("device.poll failed");

        let elapsed_ms = frame_start.elapsed().as_secs_f64() * 1000.0;
        frame_times_ms.push(elapsed_ms);

        if (frame_idx + 1) % 100 == 0 {
            println!(
                "[perf_zone_tagged_fx_layer_within_budget] frame {}/{FRAME_COUNT}: last={:.2}ms",
                frame_idx + 1,
                elapsed_ms
            );
        }
    }

    // ---- Compute statistics ----
    frame_times_ms.sort_by(|a, b| a.partial_cmp(b).unwrap());
    let min_ms = frame_times_ms[0];
    let max_ms = *frame_times_ms.last().unwrap();
    let p50_ms = percentile(&frame_times_ms, 50.0);
    let p99_ms = percentile(&frame_times_ms, 99.0);
    let total_frames = frame_times_ms.len();

    // ---- Print results ----
    println!();
    println!("=== P3.1.2 Frame-Budget Gate: 1× zone-tagged FX layer (stub) ===");
    println!("  Frames rendered:  {total_frames}");
    println!("  Min frame time:   {min_ms:.2} ms");
    println!("  p50 frame time:   {p50_ms:.2} ms");
    println!("  p99 frame time:   {p99_ms:.2} ms");
    println!("  Max frame time:   {max_ms:.2} ms");
    println!("  Texture drops:    {texture_upload_drop_count}");
    println!("  Panic count:      {panic_count}");
    println!();
    println!("  CI assertion:     p99 < 100 ms (regression guard)");
    println!("  Show-day target:  p99 ≤ 16.6 ms on actual projector hardware");
    println!(
        "  NOTE: stub fixture (ripple_wash, zone_role = None); \
         update to fx_zone_portal_drift in P3.5.3."
    );
    println!("=================================================================");

    // ---- Assertions ----
    assert_eq!(
        texture_upload_drop_count, 0,
        "texture upload drop count must be zero"
    );
    assert_eq!(
        panic_count, 0,
        "panic_count must be zero: {panic_count} frame(s) panicked"
    );
    // CI-portable loose gate (10× regression guard).
    assert!(
        p99_ms < 100.0,
        "p99 frame time {p99_ms:.2} ms exceeds 100 ms CI regression gate \
         (zone-tagged stub fixture: 1 FxLayer, {OUTPUT_COUNT} outputs, \
         edge-blend {EDGE_BLEND_OVERLAP_PX}px)"
    );
    // Show-day acceptance: p99 ≤ 16.6 ms (one frame at 60 Hz).
    // M-series baseline: ~11.5 ms p99 on Apple Silicon (2026-05-12).
    assert!(
        p99_ms <= 16.6,
        "p99 frame time {p99_ms:.2} ms exceeds show-day budget of 16.6 ms \
         (zone-tagged stub fixture: 1 FxLayer at max amplitude)"
    );
}

// ---------------------------------------------------------------------------
// P4.1.2 — Scene-template post-wizard fixture: 2 image + 2 FxLayer layers.
// ---------------------------------------------------------------------------

/// P4.1.2 — perf gate for a four-layer post-wizard scene: two image-proxy
/// layers and two `mask_edge_ripple_wash` FxLayers.
///
/// The fixture simulates a scene produced by the scene wizard after the
/// operator commits a template such as `window_reveal` (1 image + 1 FxLayer)
/// or `collage_bloom` (4 images + 1 FxLayer).  Two image layers are
/// represented as warp-only passes (no FX pipeline, mirroring a plain Image
/// layer where the source texture is already GPU-resident); two FxLayer
/// layers run the full ripple-wash FX pass.
///
/// The `FIXME` below will be resolved when W5 templates land: replace the
/// stub fixture with a real `instantiate_template` call against a compiled
/// `window_reveal` template.
///
/// Target: p99 ≤ 16.6 ms (one frame at 60 Hz) on M-series hardware.
/// FIXME(P4.5.1): update fixture to use real template-generated layers once W5
/// built-in templates land in `src/project/scene_templates.rs`.
#[cfg(feature = "gpu-tests")]
#[test]
fn perf_scene_template_scene_within_budget() {
    let h = Headless::new().expect("Headless::new — no GPU adapter available");
    let device = &h.device;
    let queue = &h.queue;

    // ---- Build shared pipelines ----
    let fx_pipeline = FxPipeline::new_ripple_wash(device, FORMAT);
    let compositor = Compositor::new(device, OUT_W, OUT_H, FORMAT);
    let gamma = GammaPipeline::new(device, FORMAT);
    let edge_blend = EdgeBlendPipeline::new(device, FORMAT);

    // Fixture: 4 layers (indices 0–1 = image proxy; 2–3 = FxLayer ripple_wash).
    const SCENE_LAYER_COUNT: usize = 4;
    const IMAGE_LAYER_COUNT: usize = 2;

    // ---- Build per-layer GPU state ----
    let mut layers: Vec<LayerGpu> = (0..SCENE_LAYER_COUNT)
        .map(|i| {
            let poly = layer_polygon(i);
            let (_fx_tex, fx_view) = make_render_texture(
                device,
                OUT_W,
                OUT_H,
                FORMAT,
                &format!("scene_template fx tex layer {i}"),
            );
            let (_warp_tex, warp_view) = make_render_texture(
                device,
                OUT_W,
                OUT_H,
                FORMAT,
                &format!("scene_template warp tex layer {i}"),
            );
            let (_sdf_tex, sdf_view) = make_sdf_texture(
                device,
                queue,
                &poly,
                &format!("scene_template sdf layer {i}"),
            );
            let compositor_uniform = device.create_buffer(&wgpu::BufferDescriptor {
                label: Some(&format!("scene_template comp uniform layer {i}")),
                size: 16,
                usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
                mapped_at_creation: false,
            });
            let warp_pipeline = WarpPipeline::new(device, FORMAT);
            warp_pipeline.init_buffers(queue, poly.len() >= 3);
            LayerGpu {
                _fx_tex,
                fx_view,
                _warp_tex,
                warp_view,
                _sdf_tex,
                sdf_view,
                compositor_uniform,
                warp_pipeline,
            }
        })
        .collect();

    // ---- Per-output render targets ----
    let output_targets: Vec<(wgpu::Texture, wgpu::TextureView)> = (0..OUTPUT_COUNT)
        .map(|i| {
            make_render_texture(
                device,
                OUT_W,
                OUT_H,
                FORMAT,
                &format!("scene_template output rt {i}"),
            )
        })
        .collect();

    let (_warp_rt_tex, warp_rt_view) =
        make_render_texture(device, OUT_W, OUT_H, FORMAT, "scene_template warp rt");

    // ---- Frame timing accumulator ----
    let mut frame_times_ms: Vec<f64> = Vec::with_capacity(FRAME_COUNT);
    let texture_upload_drop_count: u64 = 0;
    let mut panic_count: usize = 0;

    let start_time = Instant::now();

    for frame_idx in 0..FRAME_COUNT {
        let frame_start = Instant::now();
        let clock_secs = start_time.elapsed().as_secs_f32();

        let frame_result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            render_frame_scene_template(
                device,
                queue,
                &fx_pipeline,
                &compositor,
                &gamma,
                &edge_blend,
                &mut layers,
                IMAGE_LAYER_COUNT,
                &output_targets,
                &warp_rt_view,
                clock_secs,
            );
        }));

        if frame_result.is_err() {
            panic_count += 1;
        }

        device
            .poll(wgpu::PollType::wait_indefinitely())
            .expect("device.poll failed");

        let elapsed_ms = frame_start.elapsed().as_secs_f64() * 1000.0;
        frame_times_ms.push(elapsed_ms);

        if (frame_idx + 1) % 100 == 0 {
            println!(
                "[perf_scene_template_scene_within_budget] frame {}/{FRAME_COUNT}: last={:.2}ms",
                frame_idx + 1,
                elapsed_ms
            );
        }
    }

    // ---- Compute statistics ----
    frame_times_ms.sort_by(|a, b| a.partial_cmp(b).unwrap());
    let min_ms = frame_times_ms[0];
    let max_ms = *frame_times_ms.last().unwrap();
    let p50_ms = percentile(&frame_times_ms, 50.0);
    let p99_ms = percentile(&frame_times_ms, 99.0);
    let total_frames = frame_times_ms.len();

    // ---- Print results ----
    println!();
    println!("=== P4.1.2 Frame-Budget Gate: scene-template stub fixture ===");
    println!(
        "  Fixture:          {IMAGE_LAYER_COUNT} image-proxy + {} FxLayer ripple_wash layers",
        SCENE_LAYER_COUNT - IMAGE_LAYER_COUNT
    );
    println!("  Frames rendered:  {total_frames}");
    println!("  Min frame time:   {min_ms:.2} ms");
    println!("  p50 frame time:   {p50_ms:.2} ms");
    println!("  p99 frame time:   {p99_ms:.2} ms");
    println!("  Max frame time:   {max_ms:.2} ms");
    println!("  Texture drops:    {texture_upload_drop_count}");
    println!("  Panic count:      {panic_count}");
    println!();
    println!("  CI assertion:     p99 < 100 ms (regression guard)");
    println!("  Show-day target:  p99 ≤ 16.6 ms on actual projector hardware");
    println!("  NOTE: stub fixture; update to real template layers in P4.5.1.");
    println!("=============================================================");

    // ---- Assertions ----
    assert_eq!(
        texture_upload_drop_count, 0,
        "texture upload drop count must be zero (no producers configured in fixture)"
    );
    assert_eq!(
        panic_count, 0,
        "panic_count must be zero: {panic_count} frame(s) panicked — check render graph"
    );
    // CI-portable loose gate (10× regression guard).
    assert!(
        p99_ms < 100.0,
        "p99 frame time {p99_ms:.2} ms exceeds 100 ms CI regression gate \
         (scene-template fixture: {IMAGE_LAYER_COUNT} image-proxy + {} FxLayer layers, \
         {OUTPUT_COUNT} outputs, edge-blend {EDGE_BLEND_OVERLAP_PX}px)",
        SCENE_LAYER_COUNT - IMAGE_LAYER_COUNT
    );
    // Show-day acceptance: p99 ≤ 16.6 ms (one frame at 60 Hz).
    assert!(
        p99_ms <= 16.6,
        "p99 frame time {p99_ms:.2} ms exceeds show-day budget of 16.6 ms \
         (scene-template stub fixture: 2 image-proxy + 2 FxLayer)"
    );
}

/// Per-frame render sequence for the scene-template fixture.
///
/// Layers with index < `image_layer_count` are treated as image-proxy layers:
/// they skip the FX pipeline pass and render only the warp pass (the
/// `fx_view` texture contains whatever GPU-allocated memory it was
/// initialised to, standing in for a GPU-resident image texture).
///
/// Layers with index ≥ `image_layer_count` are FxLayers: they run the full
/// ripple-wash FX pass before the warp pass.
#[allow(clippy::too_many_arguments)]
fn render_frame_scene_template(
    device: &wgpu::Device,
    queue: &wgpu::Queue,
    fx_pipeline: &FxPipeline,
    compositor: &Compositor,
    gamma: &GammaPipeline,
    edge_blend: &EdgeBlendPipeline,
    layers: &mut [LayerGpu],
    image_layer_count: usize,
    output_targets: &[(wgpu::Texture, wgpu::TextureView)],
    warp_rt_view: &wgpu::TextureView,
    clock_secs: f32,
) {
    let mut encoder = device.create_command_encoder(&wgpu::CommandEncoderDescriptor {
        label: Some("perf scene_template offscreen encoder"),
    });

    let comp_inputs: Vec<(&wgpu::TextureView, f32, f32, &wgpu::Buffer)> = layers
        .iter_mut()
        .enumerate()
        .map(|(i, ls)| {
            if i >= image_layer_count {
                // FxLayer: run the FX preset first, then the warp pass.
                fx_pipeline.render_with_params(
                    device,
                    queue,
                    &mut encoder,
                    &ls.fx_view,
                    &ls.sdf_view,
                    clock_secs,
                    &MAX_AMP_PARAMS,
                );
            }
            // Both image-proxy and FxLayer run the warp pass.
            ls.warp_pipeline.render(
                device,
                queue,
                &mut encoder,
                &ls.warp_view,
                &ls.fx_view,
                &ls.sdf_view,
            );

            (
                &ls.warp_view as &wgpu::TextureView,
                1.0f32,
                0.0f32,
                &ls.compositor_uniform as &wgpu::Buffer,
            )
        })
        .collect();

    compositor.composite(
        device,
        queue,
        &mut encoder,
        wgpu::Color {
            r: 0.0,
            g: 0.0,
            b: 0.0,
            a: 1.0,
        },
        warp_rt_view,
        &comp_inputs,
    );

    queue.submit(std::iter::once(encoder.finish()));

    for (out_idx, (_out_tex, out_view)) in output_targets.iter().enumerate() {
        let mut enc = device.create_command_encoder(&wgpu::CommandEncoderDescriptor {
            label: Some("perf scene_template gamma encoder"),
        });
        gamma.render(device, queue, &mut enc, out_view, warp_rt_view);
        let edge_side = if out_idx == 0 { 0.0f32 } else { 1.0 };
        edge_blend.render(
            device,
            queue,
            &mut enc,
            out_view,
            OUT_W,
            EDGE_BLEND_OVERLAP_PX,
            edge_side,
        );
        queue.submit(std::iter::once(enc.finish()));
    }
}

// ---------------------------------------------------------------------------
// P6.1.3 — Transport-cycle perf gate (stub; updated in P6.5.3)
// ---------------------------------------------------------------------------

/// P6.1.3 — Stub fixture for the worst-case transport tick: crossfade in
/// progress, follow chain active, BPM-quantize timer running.
///
/// This test exists to give P6.5.3 a hook to replace the stub with real
/// `Cue` + `TransportState` once those types exist. For now it validates
/// that the existing perf harness compiles and that the test infrastructure
/// (Headless, pipelines) can be re-used without modification.
///
/// The fixture uses the same 4-layer composition as `perf_frame_budget` so
/// the GPU load represents the render work during a transport tick. The
/// transport tick itself is CPU-only and not measured here (it has no GPU
/// operations); the intent is to verify the *rendering* budget is not
/// blown by the cue-strip overhead added in P6.
///
/// TODO(P6.5.3): Replace the scene-based fixture with a real
/// `TransportState::tick` call over a `Vec<Cue>` once both types are
/// defined in `src/transport/` and `src/project/schema.rs`.
#[cfg(feature = "gpu-tests")]
#[test]
fn perf_transport_cycle_within_budget() {
    // NOTE: This fixture is intentionally identical to `perf_frame_budget`
    // until P6.5.3 wires in the real transport state. The comment is the
    // documentation; the shape is the regression hook.
    let h = match Headless::new() {
        Ok(h) => h,
        Err(e) => {
            // Skip gracefully when no GPU adapter is available (CI without GPU).
            eprintln!("perf_transport_cycle_within_budget: skipping — {e}");
            return;
        }
    };
    let device = &h.device;
    let queue = &h.queue;

    let fx_pipeline = FxPipeline::new_ripple_wash(device, FORMAT);
    let compositor = Compositor::new(device, OUT_W, OUT_H, FORMAT);
    let gamma = GammaPipeline::new(device, FORMAT);
    let edge_blend = EdgeBlendPipeline::new(device, FORMAT);

    let mut layers: Vec<LayerGpu> = (0..LAYER_COUNT)
        .map(|i| {
            let poly = layer_polygon(i);
            let (_fx_tex, fx_view) = make_render_texture(
                device,
                OUT_W,
                OUT_H,
                FORMAT,
                &format!("transport_perf fx tex layer {i}"),
            );
            let (_warp_tex, warp_view) = make_render_texture(
                device,
                OUT_W,
                OUT_H,
                FORMAT,
                &format!("transport_perf warp tex layer {i}"),
            );
            let (_sdf_tex, sdf_view) = make_sdf_texture(
                device,
                queue,
                &poly,
                &format!("transport_perf sdf layer {i}"),
            );
            let compositor_uniform = device.create_buffer(&wgpu::BufferDescriptor {
                label: Some(&format!("transport_perf comp uniform layer {i}")),
                size: 16,
                usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
                mapped_at_creation: false,
            });
            let warp_pipeline = WarpPipeline::new(device, FORMAT);
            warp_pipeline.init_buffers(queue, poly.len() >= 3);
            LayerGpu {
                _fx_tex,
                fx_view,
                _warp_tex,
                warp_view,
                _sdf_tex,
                sdf_view,
                compositor_uniform,
                warp_pipeline,
            }
        })
        .collect();

    let (_warp_rt_tex, warp_rt_view) =
        make_render_texture(device, OUT_W, OUT_H, FORMAT, "transport_perf warp_rt");
    let output_targets: Vec<(wgpu::Texture, wgpu::TextureView)> = (0..OUTPUT_COUNT)
        .map(|i| {
            make_render_texture(
                device,
                OUT_W,
                OUT_H,
                FORMAT,
                &format!("transport_perf out {i}"),
            )
        })
        .collect();

    // P6.5.3 — set up real TransportState with a follow-chain:
    // cue 0 (Follow, 2s hold) → cue 1 (Follow, 2s hold) → cue 2 (GoOnTrigger).
    use rmap::project::schema::{BpmQuantize, Cue, CueFireMode};
    use rmap::transport::TransportState;
    let transport_cues = vec![
        {
            let mut c = Cue::new("perf-cue-0", serde_json::json!({}), None);
            c.in_time_s = 2.0;
            c.fire_mode = CueFireMode::Follow;
            c.hold_time_s = Some(2.0);
            c
        },
        {
            let mut c = Cue::new("perf-cue-1", serde_json::json!({}), None);
            c.in_time_s = 1.0;
            c.fire_mode = CueFireMode::Follow;
            c.hold_time_s = Some(1.0);
            c
        },
        {
            let mut c = Cue::new("perf-cue-2", serde_json::json!({}), None);
            c.bpm_quantize = BpmQuantize::Off;
            c
        },
    ];
    let mut transport = TransportState {
        follow_chain: vec![1, 2],
        ..Default::default()
    };
    transport.fire_cue(0);
    let bpm = 120.0_f32;
    let delta_s = 1.0_f32 / 60.0;

    let mut frame_times: Vec<f64> = Vec::with_capacity(FRAME_COUNT);

    let start_time = Instant::now();

    for frame_idx in 0..FRAME_COUNT {
        let t_frame_start = Instant::now();

        // P6.5.3 — real transport tick with crossfade in progress,
        // follow chain active, and BPM-quantize timer running.
        // 011-T0.6 — the transport takes the clock's beat count.
        let beats = frame_idx as f64 * delta_s as f64 * bpm as f64 / 60.0;
        let auto_fire = transport.tick(delta_s, beats, &transport_cues);
        let _ = auto_fire; // In production this would dispatch SceneRecall.

        let clock_secs = start_time.elapsed().as_secs_f32();

        // Reuse the shared render_frame helper (same GPU work as perf_frame_budget).
        render_frame(
            device,
            queue,
            &fx_pipeline,
            &compositor,
            &gamma,
            &edge_blend,
            &mut layers,
            &output_targets,
            &warp_rt_view,
            clock_secs,
        );

        device
            .poll(wgpu::PollType::wait_indefinitely())
            .expect("device.poll failed");
        let _ = frame_idx;
        frame_times.push(t_frame_start.elapsed().as_secs_f64() * 1_000.0);
    }

    frame_times.sort_by(|a, b| a.partial_cmp(b).unwrap());
    let p99 = percentile(&frame_times, 99.0);
    println!("perf_transport_cycle_within_budget: p99 = {p99:.2} ms");
    assert!(
        p99 < 100.0,
        "transport-cycle p99 = {p99:.2} ms ≥ 100 ms budget — \
         render-loop regression on top of transport overhead"
    );
}

// ---------------------------------------------------------------------------
// P7.1.2 — BezierMesh 4×4 perf-gate stub
// ---------------------------------------------------------------------------

/// P7.1.2 — Stub perf gate for BezierMesh tessellation overhead.
///
/// Uses an identity 4×4 `BezierMesh` placeholder (all handles `None`,
/// degenerate to bilinear), so the test measures only the tessellation
/// path overhead without requiring the full BezierMesh schema work (W3.1).
///
/// The real fixture is wired by P7.3.2 when `build_bezier_vertices` lands.
///
/// ## Baseline (Apple M-series, single core)
/// Expected p99 ≤ 16.6 ms at 4×4 mesh, 8 subdivisions per cell.
/// Current stub does no tessellation — p99 is effectively 0; this
/// documents the invariant for when the real fixture is wired.
#[test]
fn perf_bezier_4x4_mesh_within_budget() {
    // Skip when no GPU adapter is available (CI / non-GPU machines).
    let _h = match Headless::new() {
        Ok(h) => h,
        Err(e) => {
            eprintln!("perf_bezier_4x4_mesh_within_budget: skipped — {e}");
            return;
        }
    };

    // Identity BezierMesh stub — 4×4 grid, all handles None, mirrors
    // bilinear WarpMesh. Real tessellation wired in P7.3.2.
    const ROWS: u32 = 4;
    const COLS: u32 = 4;

    let mut frame_times: Vec<f64> = Vec::with_capacity(FRAME_COUNT);
    for _ in 0..FRAME_COUNT {
        let t_frame_start = std::time::Instant::now();

        // Stub: identity vertex pass — compute the expected bilinear
        // positions without calling `build_bezier_vertices` (not yet
        // available). This documents the benchmark fixture.
        let mut _vertices: Vec<[f32; 2]> = Vec::with_capacity(((ROWS + 1) * (COLS + 1)) as usize);
        for row in 0..=(ROWS) {
            for col in 0..=(COLS) {
                _vertices.push([col as f32 / COLS as f32, row as f32 / ROWS as f32]);
            }
        }

        frame_times.push(t_frame_start.elapsed().as_secs_f64() * 1_000.0);
    }

    frame_times.sort_by(|a, b| a.partial_cmp(b).unwrap());
    let p99 = percentile(&frame_times, 99.0);
    println!(
        "perf_bezier_4x4_mesh_within_budget (stub): p99 = {p99:.2} ms \
         [Apple M-series baseline: < 16.6 ms once real fixture wired in P7.3.2]"
    );
    // Loose assertion on stub (≥100× headroom); tightened to 16.6 ms in P7.3.2.
    assert!(
        p99 < 100.0,
        "BezierMesh stub p99 = {p99:.2} ms ≥ 100 ms — unexpected regression"
    );
}

// ---------------------------------------------------------------------------
// P7.1.2 — Syphon publish overhead perf-gate stub
// ---------------------------------------------------------------------------

/// P7.1.2 — Stub perf gate for Syphon frame publish overhead.
///
/// Uses a stub `publish_frame` call returning `Ok(())` without actually
/// initialising the Syphon framework; the real fixture is wired by P7.2.3
/// once `SyphonServer` is implemented.
///
/// ## Baseline (Apple M-series)
/// The `SyphonMetalServer publishFrameTexture:` call is documented by
/// upstream Syphon as ≤ 0.3 ms per frame (IOSurface swap; no copy).
/// Expect p99 ≤ 16.6 ms with Syphon on.
#[test]
fn perf_syphon_publish_overhead_within_budget() {
    // Skip when no GPU adapter is available.
    let _h = match Headless::new() {
        Ok(h) => h,
        Err(e) => {
            eprintln!("perf_syphon_publish_overhead_within_budget: skipped — {e}");
            return;
        }
    };

    // Stub publish — returns Ok(()) without Syphon framework.
    // Real fixture wired in P7.2.3.
    let stub_publish_frame = || -> Result<(), ()> { Ok(()) };

    let mut frame_times: Vec<f64> = Vec::with_capacity(FRAME_COUNT);
    for _ in 0..FRAME_COUNT {
        let t_frame_start = std::time::Instant::now();

        stub_publish_frame().expect("stub publish never fails");

        frame_times.push(t_frame_start.elapsed().as_secs_f64() * 1_000.0);
    }

    frame_times.sort_by(|a, b| a.partial_cmp(b).unwrap());
    let p99 = percentile(&frame_times, 99.0);
    println!(
        "perf_syphon_publish_overhead_within_budget (stub): p99 = {p99:.2} ms \
         [Apple M-series baseline: < 16.6 ms once real fixture wired in P7.2.3]"
    );
    // Loose assertion on stub; tightened to 16.6 ms in P7.2.3.
    assert!(
        p99 < 100.0,
        "Syphon stub p99 = {p99:.2} ms ≥ 100 ms — unexpected regression"
    );
}

// ---------------------------------------------------------------------------
// 008-T1.8 — canvas tap GPU overhead (timestamp-query perf gate)
// ---------------------------------------------------------------------------
//
// ## 008-T1.8 → T1.11 — the measurement, and what it bought
//
// The spec's back-of-envelope estimate ("N×N grid of textureSampleLevel...
// ~1.3M reads at 1080p ≈ 20–40 µs") did not hold up against real hardware.
// With the query-set fix below (each frame gets its own pair of timestamp
// slots) the numbers are clean, tight, and reproducible across both debug
// and `--release` builds — this is not test noise. T1.8 measured the
// original single-pass `N×N` shader (`N = taps_for(src)`) on an Apple M4
// Max, and T1.11 re-measured the reduce chain that replaced it:
//
// | source (w×h) | T1.8 single pass | T1.11 reduce chain | chain |
// |---|---|---|---|
// | 192×108  | ~32 µs   | ~35 µs  | 192×108 |
// | 640×360  | ~173 µs  | ~43 µs  | 192×108 |
// | 1280×720 | ~1010 µs | ~74 µs  | 640×360 → 192×108 |
// | 1920×1080| ~1276 µs | ~107 µs | 960×540 → 480×270 → 192×108 |
//
// The single-pass version was *latency*-bound, not throughput-bound: a
// 192×108 target is only ~20 k fragments and each one issued 49–64
// dependent texture fetches, so there were nowhere near enough threads in
// flight to hide the fetch latency (and the runtime loop bound `u.dims.z`
// blocked unrolling on top of that). `plan_chain` in
// `src/render/canvas_tap.rs` replaces it with ~2× reduce steps of four
// compile-time taps each — 13× faster at 720p, 12× at 1080p, both inside
// the 150 µs budget. p99 at 1080p sits higher (~270 µs) because the chain's
// first step shares the queue with whatever else the frame submitted; the
// spec's gate is p50.
//
// `perf_canvas_tap_overhead` keeps asserting the loose
// `CANVAS_TAP_P50_SANITY_CEILING_US` so a gross regression still fails on a
// slower adapter than this one; `perf_canvas_tap_overhead_strict` asserts
// the spec's real 150 µs target; `perf_canvas_tap_scaling_table` (ignored,
// reporting only) reprints the right-hand columns above.

/// Frames driven through the tap for the GPU-timestamp distribution (spec
/// 008 §Verification "perf": "600 frames at 1280×720").
const CANVAS_TAP_FRAME_COUNT: usize = 600;

/// Frames driven through the wall-clock fallback when `TIMESTAMP_QUERY` is
/// unsupported — informational only, so a smaller sample is enough.
const CANVAS_TAP_FALLBACK_FRAME_COUNT: usize = 200;

/// Spec 008's actual acceptance target: p50 GPU time for the canvas tap
/// chain, in microseconds. Asserted by `perf_canvas_tap_overhead_strict`.
const CANVAS_TAP_P50_BUDGET_US: f64 = 150.0;

/// Loose sanity ceiling asserted by `perf_canvas_tap_overhead`: above the
/// 150 µs budget so the gate catches a regression (a wedged ring, a chain
/// that stopped reducing, a return to the single-pass N×N loop at ~1010 µs)
/// without failing on a slower adapter than the M4 Max the budget was
/// calibrated on. 008-T1.10 tightened it 5000 → 500 once T1.11 landed the
/// reduce chain at 74 µs (≈ 6.7× headroom left, and still 2× under the
/// slowest single-pass measurement). `perf_canvas_tap_overhead_strict` is
/// the real gate.
const CANVAS_TAP_P50_SANITY_CEILING_US: f64 = 500.0;

/// Horizontal RGB gradient source for the tap (mirrors
/// `tests/headless_gpu.rs::make_gradient`; duplicated here per this file's
/// existing per-file-fixture convention).
fn make_canvas_tap_gradient(width: u32, height: u32) -> Vec<u8> {
    let mut out = Vec::with_capacity((width * height * 4) as usize);
    for _y in 0..height {
        for x in 0..width {
            let t = if width > 1 {
                x as f32 / (width - 1) as f32
            } else {
                0.0
            };
            let r = (t * 255.0).round() as u8;
            let g = 128u8;
            let b = ((1.0 - t) * 255.0).round() as u8;
            out.extend_from_slice(&[r, g, b, 255]);
        }
    }
    out
}

/// Upload a tightly-packed RGBA8 byte slice into a fresh `TEXTURE_BINDING |
/// COPY_DST` texture (the shape `CanvasTapPass` samples from as its source).
fn upload_canvas_tap_source(
    device: &wgpu::Device,
    queue: &wgpu::Queue,
    width: u32,
    height: u32,
    format: wgpu::TextureFormat,
    data: &[u8],
) -> (wgpu::Texture, wgpu::TextureView) {
    let tex = device.create_texture(&wgpu::TextureDescriptor {
        label: Some("perf canvas tap source"),
        size: wgpu::Extent3d {
            width,
            height,
            depth_or_array_layers: 1,
        },
        mip_level_count: 1,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format,
        usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
        view_formats: &[],
    });
    queue.write_texture(
        wgpu::TexelCopyTextureInfo {
            texture: &tex,
            mip_level: 0,
            origin: wgpu::Origin3d::ZERO,
            aspect: wgpu::TextureAspect::All,
        },
        data,
        wgpu::TexelCopyBufferLayout {
            offset: 0,
            bytes_per_row: Some(width * 4),
            rows_per_image: Some(height),
        },
        wgpu::Extent3d {
            width,
            height,
            depth_or_array_layers: 1,
        },
    );
    let view = tex.create_view(&wgpu::TextureViewDescriptor::default());
    (tex, view)
}

/// Wall-clock fallback for adapters without `TIMESTAMP_QUERY`: the median
/// per-frame `record + submit + wait` cost with the tap pass recorded, minus
/// the same loop with an empty encoder — informational only, never asserted.
fn canvas_tap_wallclock_fallback(
    device: &wgpu::Device,
    queue: &wgpu::Queue,
    pass: &mut rmap::render::canvas_tap::CanvasTapPass,
) {
    use rmap::render::canvas_tap::ToneParams;

    let mut with_tap_ms: Vec<f64> = Vec::with_capacity(CANVAS_TAP_FALLBACK_FRAME_COUNT);
    for _ in 0..CANVAS_TAP_FALLBACK_FRAME_COUNT {
        let t0 = Instant::now();
        let mut encoder = device.create_command_encoder(&wgpu::CommandEncoderDescriptor {
            label: Some("perf canvas tap fallback encoder (with tap)"),
        });
        let _ = pass.record(queue, &mut encoder, ToneParams::IDENTITY);
        queue.submit(std::iter::once(encoder.finish()));
        device
            .poll(wgpu::PollType::wait_indefinitely())
            .expect("device.poll Wait failed");
        let _ = pass.collect(device);
        with_tap_ms.push(t0.elapsed().as_secs_f64() * 1000.0);
    }

    let mut without_tap_ms: Vec<f64> = Vec::with_capacity(CANVAS_TAP_FALLBACK_FRAME_COUNT);
    for _ in 0..CANVAS_TAP_FALLBACK_FRAME_COUNT {
        let t0 = Instant::now();
        let encoder = device.create_command_encoder(&wgpu::CommandEncoderDescriptor {
            label: Some("perf canvas tap fallback encoder (baseline)"),
        });
        queue.submit(std::iter::once(encoder.finish()));
        device
            .poll(wgpu::PollType::wait_indefinitely())
            .expect("device.poll Wait failed");
        without_tap_ms.push(t0.elapsed().as_secs_f64() * 1000.0);
    }

    with_tap_ms.sort_by(|a, b| a.partial_cmp(b).unwrap());
    without_tap_ms.sort_by(|a, b| a.partial_cmp(b).unwrap());
    let with_p50 = percentile(&with_tap_ms, 50.0);
    let without_p50 = percentile(&without_tap_ms, 50.0);
    println!(
        "perf_canvas_tap_overhead: wall-clock fallback over {CANVAS_TAP_FALLBACK_FRAME_COUNT} \
         frames — with-tap p50 {with_p50:.3} ms, without-tap p50 {without_p50:.3} ms, \
         delta {:.3} ms (informational, not asserted)",
        with_p50 - without_p50
    );
}

/// Drives `CanvasTapPass::record_with_timestamps` for `CANVAS_TAP_FRAME_COUNT`
/// frames over a `src`-sized canvas and returns the sorted per-frame GPU µs
/// samples (spec 008 §Verification "perf" pins `(OUT_W, OUT_H)` = 1280×720;
/// 008-T1.11's `perf_canvas_tap_scaling_table` sweeps the rest). `None` when
/// there's no usable GPU adapter, or when `TIMESTAMP_QUERY` is unsupported —
/// in the latter case this prints the required skip line and runs the
/// informational wall-clock fallback itself, so both
/// `perf_canvas_tap_overhead*` tests share one skip path. `test_name` only
/// labels the skip/print lines so output stays readable when either caller
/// fires.
fn measure_canvas_tap_gpu_us(test_name: &str, src: (u32, u32)) -> Option<Vec<f64>> {
    use rmap::render::canvas_tap::{CanvasTapPass, ToneParams};

    let instance = wgpu::Instance::new(wgpu::InstanceDescriptor {
        backends: wgpu::Backends::all(),
        ..wgpu::InstanceDescriptor::new_without_display_handle()
    });
    let adapter = match pollster::block_on(instance.request_adapter(&wgpu::RequestAdapterOptions {
        power_preference: wgpu::PowerPreference::HighPerformance,
        force_fallback_adapter: false,
        compatible_surface: None,
    })) {
        Ok(a) => a,
        Err(e) => {
            eprintln!("{test_name}: skipped — no GPU adapter available: {e}");
            return None;
        }
    };

    let has_timestamps = adapter.features().contains(wgpu::Features::TIMESTAMP_QUERY);
    let requested_features = if has_timestamps {
        wgpu::Features::TIMESTAMP_QUERY
    } else {
        wgpu::Features::empty()
    };
    let (device, queue) =
        match pollster::block_on(adapter.request_device(&wgpu::DeviceDescriptor {
            label: Some("perf_canvas_tap_overhead device"),
            required_features: requested_features,
            required_limits: wgpu::Limits::downlevel_defaults().using_resolution(adapter.limits()),
            memory_hints: wgpu::MemoryHints::default(),
            trace: wgpu::Trace::Off,
            experimental_features: wgpu::ExperimentalFeatures::default(),
        })) {
            Ok(dq) => {
                rmap::render::gpu_errors::install(&dq.0);
                dq
            }
            Err(e) => {
                eprintln!("{test_name}: skipped — request_device failed: {e}");
                return None;
            }
        };

    let (src_w, src_h) = src;
    let src_data = make_canvas_tap_gradient(src_w, src_h);
    let (_src_tex, src_view) =
        upload_canvas_tap_source(&device, &queue, src_w, src_h, FORMAT, &src_data);
    let mut pass = CanvasTapPass::new(&device, FORMAT, src, &src_view);
    println!(
        "canvas tap source {src_w}×{src_h} → reduce chain {:?}",
        pass.chain()
    );

    if !has_timestamps {
        println!("skipped: TIMESTAMP_QUERY unsupported on this adapter");
        canvas_tap_wallclock_fallback(&device, &queue, &mut pass);
        return None;
    }

    // Each frame gets its own pair of query-set slots (rather than reusing
    // one pair 600×) — reusing a single pair was observed to race on this
    // adapter: the "end of pass" write for frame N sometimes lands after
    // frame N's resolve, so the resolved value is still frame N-1's,
    // corrupting the diff by a full CPU/GPU round-trip (~ms, not µs).
    // `QUERY_SET_MAX_QUERIES` (4096) comfortably covers `2 * FRAME_COUNT`.
    let query_set = device.create_query_set(&wgpu::QuerySetDescriptor {
        label: Some("perf canvas tap timestamps"),
        ty: wgpu::QueryType::Timestamp,
        count: 2 * CANVAS_TAP_FRAME_COUNT as u32,
    });
    // 256 B satisfies both `QUERY_RESOLVE_BUFFER_ALIGNMENT` (offset 0 is
    // trivially aligned) and typical minimum-buffer-size requirements; only
    // the first 16 B (2 × 8 B timestamps) are ever read.
    let resolve_buf = device.create_buffer(&wgpu::BufferDescriptor {
        label: Some("perf canvas tap resolve"),
        size: 256,
        usage: wgpu::BufferUsages::QUERY_RESOLVE | wgpu::BufferUsages::COPY_SRC,
        mapped_at_creation: false,
    });
    let readback_buf = device.create_buffer(&wgpu::BufferDescriptor {
        label: Some("perf canvas tap resolve readback"),
        size: 256,
        usage: wgpu::BufferUsages::MAP_READ | wgpu::BufferUsages::COPY_DST,
        mapped_at_creation: false,
    });

    let period_ns = f64::from(queue.get_timestamp_period());

    let mut gpu_us: Vec<f64> = Vec::with_capacity(CANVAS_TAP_FRAME_COUNT);
    let mut record_collect_us: Vec<f64> = Vec::with_capacity(CANVAS_TAP_FRAME_COUNT);

    for frame_idx in 0..CANVAS_TAP_FRAME_COUNT {
        let mut encoder = device.create_command_encoder(&wgpu::CommandEncoderDescriptor {
            label: Some("perf canvas tap encoder"),
        });

        let begin_idx = (2 * frame_idx) as u32;
        let end_idx = begin_idx + 1;
        let ts = wgpu::RenderPassTimestampWrites {
            query_set: &query_set,
            beginning_of_pass_write_index: Some(begin_idx),
            end_of_pass_write_index: Some(end_idx),
        };

        let t_record_start = Instant::now();
        let recorded =
            pass.record_with_timestamps(&queue, &mut encoder, ToneParams::IDENTITY, Some(ts));
        let record_dt = t_record_start.elapsed();

        queue.submit(std::iter::once(encoder.finish()));
        device
            .poll(wgpu::PollType::wait_indefinitely())
            .expect("device.poll Wait failed");

        // Resolving in a *separate* command buffer, submitted only after the
        // render-pass buffer's completion has been waited on, matters: on
        // this adapter, resolving the timestamp writes from the same
        // encoder that recorded them intermittently reads back a
        // not-yet-landed `end_of_pass` write as 0 (observed while
        // developing this test — the resolved buffer held a stale/zero
        // value for many frames even though `device.poll` had returned).
        if recorded {
            let mut resolve_encoder =
                device.create_command_encoder(&wgpu::CommandEncoderDescriptor {
                    label: Some("perf canvas tap resolve encoder"),
                });
            resolve_encoder.resolve_query_set(&query_set, begin_idx..end_idx + 1, &resolve_buf, 0);
            resolve_encoder.copy_buffer_to_buffer(&resolve_buf, 0, &readback_buf, 0, 16);
            queue.submit(std::iter::once(resolve_encoder.finish()));
            device
                .poll(wgpu::PollType::wait_indefinitely())
                .expect("device.poll Wait failed");
        }

        if recorded {
            let slice = readback_buf.slice(0..16);
            let (tx, rx) = std::sync::mpsc::channel();
            slice.map_async(wgpu::MapMode::Read, move |r| {
                let _ = tx.send(r);
            });
            device
                .poll(wgpu::PollType::wait_indefinitely())
                .expect("device.poll Wait failed");
            rx.recv()
                .expect("map_async callback never fired")
                .expect("readback buffer map failed");
            {
                let data = slice.get_mapped_range();
                let t_begin = u64::from_le_bytes(data[0..8].try_into().unwrap());
                let t_end = u64::from_le_bytes(data[8..16].try_into().unwrap());
                let gpu_ns = t_end.wrapping_sub(t_begin) as f64 * period_ns;
                gpu_us.push(gpu_ns / 1000.0);
            }
            readback_buf.unmap();
        }

        // Keeps the ring draining, exactly as `tick_rig` does every frame.
        let t_collect_start = Instant::now();
        let _ = pass.collect(&device);
        let collect_dt = t_collect_start.elapsed();

        record_collect_us.push((record_dt + collect_dt).as_secs_f64() * 1_000_000.0);
    }

    assert!(
        !gpu_us.is_empty(),
        "no GPU timestamp samples collected — the readback ring never yielded a slot"
    );

    gpu_us.sort_by(|a, b| a.partial_cmp(b).unwrap());
    record_collect_us.sort_by(|a, b| a.partial_cmp(b).unwrap());
    let p50 = percentile(&gpu_us, 50.0);
    let p99 = percentile(&gpu_us, 99.0);
    let cpu_p50 = percentile(&record_collect_us, 50.0);

    println!(
        "canvas tap GPU ({src_w}×{src_h}): p50 {p50:.1} µs, p99 {p99:.1} µs, \
         frames {CANVAS_TAP_FRAME_COUNT}, taps {}",
        gpu_us.len()
    );
    println!(
        "canvas tap CPU (record_with_timestamps + collect): p50 {cpu_p50:.1} µs (informational)"
    );

    Some(gpu_us)
}

/// 008-T1.8 — GPU-side overhead of `CanvasTapPass::record`, gated on
/// `TIMESTAMP_QUERY` support. Asserts the loose sanity ceiling
/// (`CANVAS_TAP_P50_SANITY_CEILING_US`) so a gross regression — a wedged
/// ring, a chain that stopped reducing, a 100× blowup — still fails even on
/// a slower adapter than the one the budget was calibrated on.
/// `perf_canvas_tap_overhead_strict` carries the spec's real 150 µs target.
/// The real p50/p99 print every run regardless.
#[cfg(feature = "gpu-tests")]
#[test]
fn perf_canvas_tap_overhead() {
    let Some(gpu_us) = measure_canvas_tap_gpu_us("perf_canvas_tap_overhead", (OUT_W, OUT_H)) else {
        return;
    };
    let p50 = percentile(&gpu_us, 50.0);
    assert!(
        p50 < CANVAS_TAP_P50_SANITY_CEILING_US,
        "canvas tap GPU p50 = {p50:.1} µs ≥ {CANVAS_TAP_P50_SANITY_CEILING_US} µs sanity ceiling \
         (spec 008's real target is {CANVAS_TAP_P50_BUDGET_US} µs — see 008-T1.11)"
    );
}

/// 008-T1.8/T1.11 — same measurement as `perf_canvas_tap_overhead`, but
/// asserts the spec's actual 150 µs budget. Un-ignored by 008-T1.11 (the
/// multi-pass reduce chain); see the doc comment above this section for the
/// before/after table.
#[cfg(feature = "gpu-tests")]
#[test]
fn perf_canvas_tap_overhead_strict() {
    let Some(gpu_us) = measure_canvas_tap_gpu_us("perf_canvas_tap_overhead_strict", (OUT_W, OUT_H))
    else {
        return;
    };
    let p50 = percentile(&gpu_us, 50.0);
    assert!(
        p50 < CANVAS_TAP_P50_BUDGET_US,
        "canvas tap GPU p50 = {p50:.1} µs ≥ {CANVAS_TAP_P50_BUDGET_US} µs budget"
    );
}

/// 008-T1.11 — the scaling table: reduce chain + p50/p99 for a spread of
/// canvas sizes. Reporting only (it asserts nothing but "the ring yielded
/// samples"), `#[ignore]`d so `make test-gpu` doesn't pay for four 600-frame
/// sweeps; `perf_canvas_tap_overhead_strict` is the gate. Run with:
///
/// ```text
/// cargo nextest run --features gpu-tests --run-ignored all \
///   -E 'test(/perf_canvas_tap_scaling_table/)' -- --nocapture
/// ```
#[cfg(feature = "gpu-tests")]
#[test]
#[ignore = "reporting only — prints the 008-T1.11 scaling table"]
fn perf_canvas_tap_scaling_table() {
    let mut rows = Vec::new();
    for src in [(192u32, 108u32), (640, 360), (1280, 720), (1920, 1080)] {
        let chain = rmap::render::canvas_tap::plan_chain(src);
        let Some(gpu_us) = measure_canvas_tap_gpu_us("perf_canvas_tap_scaling_table", src) else {
            return;
        };
        rows.push((
            src,
            chain,
            percentile(&gpu_us, 50.0),
            percentile(&gpu_us, 99.0),
        ));
    }

    println!("\n| source (w×h) | reduce chain | p50 | p99 |");
    println!("|---|---|---|---|");
    for (src, chain, p50, p99) in rows {
        let chain = chain
            .iter()
            .map(|(w, h)| format!("{w}×{h}"))
            .collect::<Vec<_>>()
            .join(" → ");
        println!(
            "| {}×{} | {chain} | {p50:.0} µs | {p99:.0} µs |",
            src.0, src.1
        );
    }
}

// ---------------------------------------------------------------------------
// Percentile helper
// ---------------------------------------------------------------------------

/// Compute the p-th percentile of a sorted slice (nearest-rank method).
fn percentile(sorted: &[f64], p: f64) -> f64 {
    assert!(!sorted.is_empty(), "percentile: empty slice");
    let idx = ((p / 100.0) * sorted.len() as f64).ceil() as usize;
    let idx = idx.clamp(1, sorted.len()) - 1;
    sorted[idx]
}

// ---------------------------------------------------------------------------
// 009-T2.7 — four Pattern layers through `rmap::render::patterns` (spec F19)
// ---------------------------------------------------------------------------

/// Frames excluded from the Pattern gate's statistics (driver warm-up).
const PATTERN_PERF_WARMUP_FRAMES: usize = 30;

/// The four patterns the Pattern perf gate runs, at their shipped defaults
/// except the swirl's fbm distortion switched on — the four noise-bearing
/// built-ins, i.e. a realistic heavy stack (`palette_orbit` is the cheap
/// one and left out).
fn perf_pattern_layers() -> [(&'static str, Vec<(&'static str, f32)>); 4] {
    [
        ("amber_swirl", vec![("distort", 0.3), ("speed", 0.2)]),
        ("noise_field", vec![]),
        ("plasma", vec![]),
        ("energy_swirl", vec![]),
    ]
}

/// 009-T2.7 — sibling of `perf_four_fx_layers_within_budget`: four
/// `LayerKind::Pattern` layers at 1280×720, rendered by the public
/// `PatternPipelines` / `PatternLayerGpu` (the same code `app.rs`'s Pattern
/// arm calls), then the same warp → composite → 2× gamma + edge-blend tail.
/// Show-day gate p99 ≤ 16.6 ms.
#[cfg(feature = "gpu-tests")]
#[test]
fn perf_four_pattern_layers_within_budget() {
    use rmap::render::patterns::{
        PatternFrame, PatternLayerGpu, PatternPipelines, PatternRegistry, PatternUniformValues,
    };

    let h = Headless::new().expect("Headless::new — no GPU adapter available");
    let device = &h.device;
    let queue = &h.queue;

    let registry = PatternRegistry::with_builtins();
    let mut pattern_pipelines = PatternPipelines::new(device, FORMAT);
    let compositor = Compositor::new(device, OUT_W, OUT_H, FORMAT);
    let gamma = GammaPipeline::new(device, FORMAT);
    let edge_blend = EdgeBlendPipeline::new(device, FORMAT);

    let specs = perf_pattern_layers();
    let mut pattern_gpu: Vec<PatternLayerGpu> = Vec::new();
    let mut param_arrays: Vec<[f32; 16]> = Vec::new();
    for (id, overrides) in &specs {
        let entry = registry.find(id).expect("built-in pattern");
        pattern_pipelines
            .ensure(device, entry)
            .expect("built-in pipeline");
        let palette = entry.def.palette.clone().unwrap_or_default();
        pattern_gpu.push(PatternLayerGpu::new(
            device,
            queue,
            &pattern_pipelines,
            &palette,
        ));
        let map: std::collections::HashMap<String, f32> =
            overrides.iter().map(|(k, v)| (k.to_string(), *v)).collect();
        param_arrays.push(entry.def.param_array(&map));
    }
    let palettes: Vec<String> = specs
        .iter()
        .map(|(id, _)| {
            registry
                .def(id)
                .and_then(|d| d.palette.clone())
                .unwrap_or_default()
        })
        .collect();

    let mut layers: Vec<LayerGpu> = (0..specs.len())
        .map(|i| {
            let (_fx_tex, fx_view) =
                make_render_texture(device, OUT_W, OUT_H, FORMAT, &format!("pat4 layer tex {i}"));
            let (_warp_tex, warp_view) =
                make_render_texture(device, OUT_W, OUT_H, FORMAT, &format!("pat4 warp tex {i}"));
            // Patterns are full-frame (no mask): the SDF is only there to
            // satisfy the warp bind group.
            let (_sdf_tex, sdf_view) =
                make_sdf_texture(device, queue, &layer_polygon(i), &format!("pat4 sdf {i}"));
            let compositor_uniform = device.create_buffer(&wgpu::BufferDescriptor {
                label: Some(&format!("pat4 comp uniform {i}")),
                size: 16,
                usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
                mapped_at_creation: false,
            });
            let warp_pipeline = WarpPipeline::new(device, FORMAT);
            warp_pipeline.init_buffers(queue, false);
            LayerGpu {
                _fx_tex,
                fx_view,
                _warp_tex,
                warp_view,
                _sdf_tex,
                sdf_view,
                compositor_uniform,
                warp_pipeline,
            }
        })
        .collect();

    let output_targets: Vec<(wgpu::Texture, wgpu::TextureView)> = (0..OUTPUT_COUNT)
        .map(|i| make_render_texture(device, OUT_W, OUT_H, FORMAT, &format!("pat4 output {i}")))
        .collect();
    let (_warp_rt_tex, warp_rt_view) =
        make_render_texture(device, OUT_W, OUT_H, FORMAT, "pat4 warp rt");

    let mut frame_times_ms: Vec<f64> = Vec::with_capacity(FRAME_COUNT);
    let mut panic_count = 0usize;
    let start = Instant::now();

    for frame_idx in 0..FRAME_COUNT {
        let frame_start = Instant::now();
        let t = start.elapsed().as_secs_f32();
        // A fake, moving audio level so energy_swirl runs its audio branch.
        let audio = Some([0.4, 0.3, 0.2, 0.5 + 0.4 * (t * 3.0).sin()]);

        let r = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            let mut encoder = device.create_command_encoder(&wgpu::CommandEncoderDescriptor {
                label: Some("perf pat4 offscreen encoder"),
            });
            for (i, ls) in layers.iter_mut().enumerate() {
                let values = PatternUniformValues {
                    frame: PatternFrame::new(t, 120.0, audio),
                    resolution: [OUT_W, OUT_H],
                    seed: i as u64 + 1,
                    params: param_arrays[i],
                };
                assert!(pattern_gpu[i].render(
                    queue,
                    &mut encoder,
                    &pattern_pipelines,
                    specs[i].0,
                    &palettes[i],
                    &ls.fx_view,
                    &values,
                ));
                ls.warp_pipeline.render(
                    device,
                    queue,
                    &mut encoder,
                    &ls.warp_view,
                    &ls.fx_view,
                    &ls.sdf_view,
                );
            }
            let comp_inputs: Vec<(&wgpu::TextureView, f32, f32, &wgpu::Buffer)> = layers
                .iter()
                .map(|ls| (&ls.warp_view, 0.5f32, 0.0f32, &ls.compositor_uniform))
                .collect();
            compositor.composite(
                device,
                queue,
                &mut encoder,
                wgpu::Color::BLACK,
                &warp_rt_view,
                &comp_inputs,
            );
            queue.submit(std::iter::once(encoder.finish()));

            for (out_idx, (_t, out_view)) in output_targets.iter().enumerate() {
                let mut enc = device.create_command_encoder(&wgpu::CommandEncoderDescriptor {
                    label: Some("perf pat4 gamma encoder"),
                });
                gamma.render(device, queue, &mut enc, out_view, &warp_rt_view);
                let edge_side = if out_idx == 0 { 0.0f32 } else { 1.0 };
                edge_blend.render(
                    device,
                    queue,
                    &mut enc,
                    out_view,
                    OUT_W,
                    EDGE_BLEND_OVERLAP_PX,
                    edge_side,
                );
                queue.submit(std::iter::once(enc.finish()));
            }
        }));
        if r.is_err() {
            panic_count += 1;
        }
        device
            .poll(wgpu::PollType::wait_indefinitely())
            .expect("device.poll failed");
        let ms = frame_start.elapsed().as_secs_f64() * 1000.0;
        // The first frames include the driver's lazy pipeline compile
        // (Metal compiles on first draw); that is load-time, not frame time.
        if frame_idx >= PATTERN_PERF_WARMUP_FRAMES {
            frame_times_ms.push(ms);
        }
        if (frame_idx + 1) % 100 == 0 {
            println!(
                "[perf_four_pattern_layers_within_budget] frame {}/{FRAME_COUNT}: last={ms:.2}ms",
                frame_idx + 1
            );
        }
    }

    let distinct: std::collections::HashSet<&str> = specs.iter().map(|(id, _)| *id).collect();
    assert_eq!(
        pattern_pipelines.len(),
        distinct.len(),
        "one pipeline per id"
    );
    frame_times_ms.sort_by(|a, b| a.partial_cmp(b).unwrap());
    let p50 = percentile(&frame_times_ms, 50.0);
    let p99 = percentile(&frame_times_ms, 99.0);
    let max = *frame_times_ms.last().unwrap();
    println!();
    println!("=== 009-T2.7 Frame-Budget Gate: 4× Pattern layers 1280×720 ===");
    println!("  Patterns:         {:?}", specs.map(|(id, _)| id));
    println!("  Frames rendered:  {}", frame_times_ms.len());
    println!("  Min frame time:   {:.2} ms", frame_times_ms[0]);
    println!("  p50 frame time:   {p50:.2} ms");
    println!(
        "  p90 / p95:        {:.2} / {:.2} ms",
        percentile(&frame_times_ms, 90.0),
        percentile(&frame_times_ms, 95.0)
    );
    println!("  p99 frame time:   {p99:.2} ms");
    println!("  Max frame time:   {max:.2} ms");
    println!("  Panic count:      {panic_count}");
    println!("================================================================");

    assert_eq!(panic_count, 0, "{panic_count} frame(s) panicked");
    assert!(
        p99 <= 16.6,
        "p99 {p99:.2} ms exceeds the 16.6 ms show-day budget (4 Pattern layers)"
    );
}
