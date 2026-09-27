//! 009 Phase 2 — GPU pattern layer tests (`gpu-tests` feature).
//!
//! Drives the public `rmap::render::patterns` surface directly (spec F19),
//! with no `app.rs`:
//!
//! - T2.1: the WGSL prelude library (hash, noise, fbm, circle noise, phase,
//!   coords) matches its CPU original on 64 sample points within 1e-3
//!   (hashes bit-exact), via a compute shader over the real prelude.
//! - T2.4: two layers with the same `pattern_id` and different params render
//!   different images in one frame (per-layer uniform + palette), and the
//!   amber swirl renders true black and amber through the sRGB palette.
//!
//! ```text
//! cargo nextest run --features gpu-tests --test pattern_gpu
//! ```

#![cfg(feature = "gpu-tests")]

use std::collections::HashMap;
use std::sync::mpsc;

use rmap::render::patterns::assemble::PRELUDE_WGSL;
use rmap::render::patterns::gpu::{PatternFrame, PatternUniformValues};
use rmap::render::patterns::{PatternLayerGpu, PatternPipelines, PatternRegistry};
use rmap::rig::effects::shared::{
    Sync, circle_noise_s32, fbm3_s32, kaleido, noise3_s32, phase, soft_edge, stage_uv,
};
use rmap::rig::effects::{EffectInput, hash_u32};

const FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::Rgba8UnormSrgb;

struct Gpu {
    device: wgpu::Device,
    queue: wgpu::Queue,
}

fn gpu() -> Gpu {
    let instance = wgpu::Instance::new(wgpu::InstanceDescriptor {
        backends: wgpu::Backends::all(),
        ..wgpu::InstanceDescriptor::new_without_display_handle()
    });
    let adapter = pollster::block_on(instance.request_adapter(&wgpu::RequestAdapterOptions {
        power_preference: wgpu::PowerPreference::HighPerformance,
        force_fallback_adapter: false,
        compatible_surface: None,
    }))
    .expect("no wgpu adapter for gpu-tests");
    let (device, queue) = pollster::block_on(adapter.request_device(&wgpu::DeviceDescriptor {
        label: Some("pattern_gpu test device"),
        required_features: wgpu::Features::empty(),
        required_limits: wgpu::Limits::downlevel_defaults().using_resolution(adapter.limits()),
        memory_hints: wgpu::MemoryHints::default(),
        trace: wgpu::Trace::Off,
        experimental_features: wgpu::ExperimentalFeatures::default(),
    }))
    .expect("request_device");
    // 009-T3.0 — the app's handler, not wgpu's panicking default.
    rmap::render::gpu_errors::install(&device);
    Gpu { device, queue }
}

fn read_buffer(g: &Gpu, buf: &wgpu::Buffer) -> Vec<u8> {
    let slice = buf.slice(..);
    let (tx, rx) = mpsc::channel();
    slice.map_async(wgpu::MapMode::Read, move |r| {
        let _ = tx.send(r);
    });
    g.device
        .poll(wgpu::PollType::wait_indefinitely())
        .expect("poll");
    rx.recv().unwrap().expect("map_async");
    let out = slice.get_mapped_range().to_vec();
    buf.unmap();
    out
}

/// A `w × h` `Rgba8UnormSrgb` render target.
fn target(g: &Gpu, w: u32, h: u32) -> (wgpu::Texture, wgpu::TextureView) {
    let tex = g.device.create_texture(&wgpu::TextureDescriptor {
        label: Some("pattern test target"),
        size: wgpu::Extent3d {
            width: w,
            height: h,
            depth_or_array_layers: 1,
        },
        mip_level_count: 1,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format: FORMAT,
        usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::COPY_SRC,
        view_formats: &[],
    });
    let view = tex.create_view(&wgpu::TextureViewDescriptor::default());
    (tex, view)
}

/// Tightly packed RGBA8 of `tex`.
fn read_texture(g: &Gpu, tex: &wgpu::Texture, w: u32, h: u32) -> Vec<u8> {
    let padded =
        (w * 4).div_ceil(wgpu::COPY_BYTES_PER_ROW_ALIGNMENT) * wgpu::COPY_BYTES_PER_ROW_ALIGNMENT;
    let buf = g.device.create_buffer(&wgpu::BufferDescriptor {
        label: Some("pattern readback"),
        size: u64::from(padded * h),
        usage: wgpu::BufferUsages::MAP_READ | wgpu::BufferUsages::COPY_DST,
        mapped_at_creation: false,
    });
    let mut enc = g.device.create_command_encoder(&Default::default());
    enc.copy_texture_to_buffer(
        wgpu::TexelCopyTextureInfo {
            texture: tex,
            mip_level: 0,
            origin: wgpu::Origin3d::ZERO,
            aspect: wgpu::TextureAspect::All,
        },
        wgpu::TexelCopyBufferInfo {
            buffer: &buf,
            layout: wgpu::TexelCopyBufferLayout {
                offset: 0,
                bytes_per_row: Some(padded),
                rows_per_image: Some(h),
            },
        },
        wgpu::Extent3d {
            width: w,
            height: h,
            depth_or_array_layers: 1,
        },
    );
    g.queue.submit(Some(enc.finish()));
    let raw = read_buffer(g, &buf);
    let mut out = Vec::with_capacity((w * h * 4) as usize);
    for row in 0..h {
        let s = (row * padded) as usize;
        out.extend_from_slice(&raw[s..s + (w * 4) as usize]);
    }
    out
}

// ---- T2.1: WGSL library parity ------------------------------------------

const PROBE_WGSL: &str = r#"
@group(0) @binding(3) var<storage, read> probe_in: array<vec4<f32>>;
@group(0) @binding(4) var<storage, read_write> probe_out: array<vec4<f32>>;
@group(0) @binding(5) var<storage, read_write> probe_hash: array<u32>;

@compute @workgroup_size(64)
fn cs_main(@builtin(global_invocation_id) id: vec3<u32>) {
    let i = id.x;
    if (i >= arrayLength(&probe_in)) { return; }
    let q = probe_in[i];
    probe_out[2u * i] = vec4<f32>(
        noise3(q.xyz, rmap.seed),
        fbm3(q.xyz, 4u, rmap.seed),
        circle_noise(q.w, 1.5, rmap.seed),
        phase(q.w * 3.0, 0.0),
    );
    probe_out[2u * i + 1u] = vec4<f32>(
        phase(0.7, 2.0),
        soft_edge(q.w, 0.3),
        kaleido(q.x, 5u),
        stage_uv(q.xy, rmap.aspect).x,
    );
    probe_hash[i] = hash_u32(i * 2654435761u + rmap.seed);
}
"#;

#[test]
fn prelude_library_matches_cpu_on_64_points() {
    let g = gpu();
    const N: usize = 64;
    let seed: u32 = 0xC0FF_EE11;
    let (time, bpm, aspect) = (13.37_f32, 128.0_f32, 16.0 / 9.0);

    // Deterministic, well-spread probe points (negative coords included).
    let pts: Vec<[f32; 4]> = (0..N)
        .map(|i| {
            let f = i as f32;
            [
                f * 0.731 - 20.0,
                (f * 1.37).sin() * 9.0,
                f * 0.113 + 0.05,
                (f * 0.0391) - 0.9,
            ]
        })
        .collect();

    let uniform = PatternUniformValues {
        frame: PatternFrame::new(time, bpm, None),
        resolution: [1600, 900],
        seed: 0,
        params: [0.0; 16],
    };
    let mut u = uniform.uniform();
    u.seed = seed; // probe the folded seed directly
    assert!((u.aspect - aspect).abs() < 1e-6);

    let src = format!("{PRELUDE_WGSL}\n{PROBE_WGSL}");
    let module = g.device.create_shader_module(wgpu::ShaderModuleDescriptor {
        label: Some("prelude probe"),
        source: wgpu::ShaderSource::Wgsl(src.into()),
    });
    let pipeline = g
        .device
        .create_compute_pipeline(&wgpu::ComputePipelineDescriptor {
            label: Some("prelude probe"),
            layout: None,
            module: &module,
            entry_point: Some("cs_main"),
            compilation_options: Default::default(),
            cache: None,
        });

    let mk = |label: &str, bytes: &[u8], usage: wgpu::BufferUsages| {
        let b = g.device.create_buffer(&wgpu::BufferDescriptor {
            label: Some(label),
            size: bytes.len() as u64,
            usage,
            mapped_at_creation: false,
        });
        g.queue.write_buffer(&b, 0, bytes);
        b
    };
    let st = wgpu::BufferUsages::STORAGE | wgpu::BufferUsages::COPY_DST;
    let ubuf = mk(
        "u",
        &u.to_bytes(),
        wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
    );
    let inb: Vec<u8> = pts.iter().flatten().flat_map(|f| f.to_le_bytes()).collect();
    let in_buf = mk("in", &inb, st);
    let out_buf = mk(
        "out",
        &vec![0u8; N * 2 * 16],
        st | wgpu::BufferUsages::COPY_SRC,
    );
    let hash_buf = mk("hash", &vec![0u8; N * 4], st | wgpu::BufferUsages::COPY_SRC);
    let bg = g.device.create_bind_group(&wgpu::BindGroupDescriptor {
        label: Some("probe bg"),
        layout: &pipeline.get_bind_group_layout(0),
        entries: &[
            wgpu::BindGroupEntry {
                binding: 0,
                resource: ubuf.as_entire_binding(),
            },
            wgpu::BindGroupEntry {
                binding: 3,
                resource: in_buf.as_entire_binding(),
            },
            wgpu::BindGroupEntry {
                binding: 4,
                resource: out_buf.as_entire_binding(),
            },
            wgpu::BindGroupEntry {
                binding: 5,
                resource: hash_buf.as_entire_binding(),
            },
        ],
    });
    let rb_out = mk(
        "rb out",
        &vec![0u8; N * 2 * 16],
        wgpu::BufferUsages::MAP_READ | wgpu::BufferUsages::COPY_DST,
    );
    let rb_hash = mk(
        "rb hash",
        &vec![0u8; N * 4],
        wgpu::BufferUsages::MAP_READ | wgpu::BufferUsages::COPY_DST,
    );
    let mut enc = g.device.create_command_encoder(&Default::default());
    {
        let mut pass = enc.begin_compute_pass(&Default::default());
        pass.set_pipeline(&pipeline);
        pass.set_bind_group(0, &bg, &[]);
        pass.dispatch_workgroups(1, 1, 1);
    }
    enc.copy_buffer_to_buffer(&out_buf, 0, &rb_out, 0, None);
    enc.copy_buffer_to_buffer(&hash_buf, 0, &rb_hash, 0, None);
    g.queue.submit(Some(enc.finish()));

    let out: Vec<f32> = read_buffer(&g, &rb_out)
        .chunks_exact(4)
        .map(|c| f32::from_le_bytes(c.try_into().unwrap()))
        .collect();
    let hashes: Vec<u32> = read_buffer(&g, &rb_hash)
        .chunks_exact(4)
        .map(|c| u32::from_le_bytes(c.try_into().unwrap()))
        .collect();

    let input = EffectInput {
        t_secs: time,
        bpm,
        ..EffectInput::STILL
    };
    let mut worst = 0.0_f32;
    for (i, q) in pts.iter().enumerate() {
        let p3 = [q[0], q[1], q[2]];
        let cpu = [
            noise3_s32(p3, seed),
            fbm3_s32(p3, 4, seed),
            circle_noise_s32(q[3], 1.5, seed),
            phase(&input, q[3] * 3.0, Sync::Free),
            phase(&input, 0.7, Sync::Bars(2)),
            soft_edge(q[3], 0.3),
            kaleido(q[0], 5),
            stage_uv([q[0], q[1]], aspect)[0],
        ];
        let gpu = &out[i * 8..i * 8 + 8];
        for (k, (c, g)) in cpu.iter().zip(gpu).enumerate() {
            let d = (c - g).abs();
            worst = worst.max(d);
            assert!(
                d <= 1e-3,
                "point {i} fn #{k}: cpu {c} vs gpu {g} (|Δ| {d}) at {q:?}"
            );
        }
        let want = hash_u32((i as u32).wrapping_mul(2_654_435_761).wrapping_add(seed));
        assert_eq!(hashes[i], want, "hash_u32 bit-exact at {i}");
    }
    eprintln!("prelude parity: worst |Δ| = {worst:e} over {N} points × 8 fns");
}

// ---- T2.4: per-layer state ----------------------------------------------

fn render_layers(
    g: &Gpu,
    layers: &[(&str, HashMap<String, f32>, u64, &str)],
    w: u32,
    h: u32,
) -> Vec<Vec<u8>> {
    let registry = PatternRegistry::with_builtins();
    let mut pipelines = PatternPipelines::new(&g.device, FORMAT);
    let mut gpus: Vec<PatternLayerGpu> = Vec::new();
    let mut targets = Vec::new();
    for (id, _, _, palette) in layers {
        pipelines
            .ensure(&g.device, registry.find(id).expect("built-in"))
            .expect("built-in pipeline");
        gpus.push(PatternLayerGpu::new(
            &g.device, &g.queue, &pipelines, palette,
        ));
        targets.push(target(g, w, h));
    }
    // One encoder, one submit: both layers are recorded in the same frame.
    let mut enc = g.device.create_command_encoder(&Default::default());
    for (((id, params, seed, palette), lg), (_, view)) in
        layers.iter().zip(gpus.iter_mut()).zip(&targets)
    {
        let def = registry.def(id).unwrap();
        let values = PatternUniformValues {
            frame: PatternFrame::new(0.0, 120.0, None),
            resolution: [w, h],
            seed: *seed,
            params: def.param_array(params),
        };
        assert!(lg.render(&g.queue, &mut enc, &pipelines, id, palette, view, &values));
    }
    g.queue.submit(Some(enc.finish()));
    assert_eq!(pipelines.len(), 1, "one pipeline per pattern id, shared");
    targets
        .iter()
        .map(|(tex, _)| read_texture(g, tex, w, h))
        .collect()
}

#[test]
fn two_layers_same_pattern_different_params_render_differently() {
    let g = gpu();
    let a: HashMap<String, f32> = [("arms".to_string(), 2.0)].into();
    let b: HashMap<String, f32> = [("arms".to_string(), 5.0), ("twist".to_string(), -3.0)].into();
    let imgs = render_layers(
        &g,
        &[
            ("amber_swirl", a.clone(), 1, "amber"),
            ("amber_swirl", b, 1, "amber"),
            ("amber_swirl", a, 1, "fire"),
        ],
        128,
        72,
    );
    let diff = |x: &[u8], y: &[u8]| x.iter().zip(y).filter(|(p, q)| p != q).count();
    assert!(
        diff(&imgs[0], &imgs[1]) > 1000,
        "params must be per layer: two layers on one pattern rendered the same image"
    );
    assert!(diff(&imgs[0], &imgs[2]) > 1000, "palette must be per layer");
}

#[test]
fn amber_swirl_has_true_black_and_full_amber() {
    let g = gpu();
    let params: HashMap<String, f32> = [("edge".to_string(), 0.2)].into();
    let img = &render_layers(&g, &[("amber_swirl", params, 0, "amber")], 160, 90)[0];
    let px: Vec<&[u8]> = img.chunks_exact(4).collect();
    assert!(px.iter().all(|p| p[3] == 255), "opaque");
    assert!(
        px.iter().any(|p| p[..3] == [0, 0, 0]),
        "soft_edge floor must reach exact black"
    );
    assert!(
        px.iter().any(|p| p[..3] == [0xFF, 0xB0, 0x00]),
        "sRGB palette must round-trip #FFB000 at brightness 1"
    );
}

// ---- T2.6 / T2.7: built-ins, goldens, CPU parity --------------------------

/// Render one built-in at `(w, h)`, time `t`, with `audio`, its own
/// `@palette`, params at their defaults overridden by `overrides`.
fn render_builtin(
    g: &Gpu,
    id: &str,
    overrides: &[(&str, f32)],
    t: f32,
    audio: Option<[f32; 4]>,
    w: u32,
    h: u32,
) -> Vec<u8> {
    let registry = PatternRegistry::with_builtins();
    let entry = registry.find(id).expect("built-in");
    let mut pipelines = PatternPipelines::new(&g.device, FORMAT);
    pipelines
        .ensure(&g.device, entry)
        .expect("built-in pipeline");
    let palette = entry.def.palette.clone().unwrap_or_default();
    let mut lg = PatternLayerGpu::new(&g.device, &g.queue, &pipelines, &palette);
    let (tex, view) = target(g, w, h);
    let map: HashMap<String, f32> = overrides.iter().map(|(k, v)| (k.to_string(), *v)).collect();
    let values = PatternUniformValues {
        frame: PatternFrame::new(t, 120.0, audio),
        resolution: [w, h],
        seed: 1,
        params: entry.def.param_array(&map),
    };
    let mut enc = g.device.create_command_encoder(&Default::default());
    assert!(lg.render(&g.queue, &mut enc, &pipelines, id, &palette, &view, &values));
    g.queue.submit(Some(enc.finish()));
    read_texture(g, &tex, w, h)
}

fn luma_sum(img: &[u8]) -> u64 {
    img.chunks_exact(4)
        .map(|p| u64::from(p[0]) + u64::from(p[1]) + u64::from(p[2]))
        .sum()
}

/// 009-T2.6 — every built-in parses (registry), renders opaque and
/// non-empty headless, with audio off.
#[test]
fn every_builtin_renders_non_empty() {
    let g = gpu();
    let ids: Vec<String> = PatternRegistry::with_builtins()
        .entries()
        .iter()
        .map(|e| e.def.id.clone())
        .collect();
    for want in [
        "amber_swirl",
        "noise_field",
        "plasma",
        "palette_orbit",
        "energy_swirl",
        "bar_wander",
    ] {
        assert!(ids.iter().any(|i| i == want), "missing built-in {want}");
    }
    for id in &ids {
        let img = render_builtin(&g, id, &[], 0.5, None, 128, 72);
        assert!(img.chunks_exact(4).all(|p| p[3] == 255), "{id}: opaque");
        let lit = img
            .chunks_exact(4)
            .filter(|p| p[0].max(p[1]).max(p[2]) > 16)
            .count();
        assert!(
            lit > 128 * 72 / 10,
            "{id}: rendered (nearly) empty — {lit} lit px"
        );
        let distinct: std::collections::HashSet<&[u8]> = img.chunks_exact(4).collect();
        assert!(
            distinct.len() > 16,
            "{id}: flat image ({} colours)",
            distinct.len()
        );
    }
}

/// 009-T2.6 — `energy_swirl` with audio `None` idles on its LFO: never
/// dark, and it moves between two instants even with `speed 0`.
#[test]
fn energy_swirl_idles_on_its_lfo_without_audio() {
    let g = gpu();
    let still = [("speed", 0.0)];
    // idle_speed 0.05 → LFO period 20 s; 0 s and 5 s are sin 0 vs sin π/2.
    let a = render_builtin(&g, "energy_swirl", &still, 0.0, None, 128, 72);
    let b = render_builtin(&g, "energy_swirl", &still, 5.0, None, 128, 72);
    assert!(
        luma_sum(&a) > 0 && luma_sum(&b) > 0,
        "idle must never go dark"
    );
    assert_ne!(a, b, "idle LFO must move the picture with speed 0");
    // Loud audio (level 1) lifts it above the idle trough.
    let loud = render_builtin(
        &g,
        "energy_swirl",
        &still,
        15.0,
        Some([1.0, 1.0, 1.0, 1.0]),
        128,
        72,
    );
    let quiet = render_builtin(&g, "energy_swirl", &still, 15.0, None, 128, 72);
    assert!(
        luma_sum(&loud) > luma_sum(&quiet),
        "energy must brighten the swirl over its idle"
    );
}

const GOLDEN_W: u32 = 256;
const GOLDEN_H: u32 = 144;
const GOLDEN_TOL: u8 = 2;

/// 009-T2.7 — one headless golden per built-in at 256×144, `t = 0.5`,
/// defaults, audio off, seed 1: `tests/golden/pattern_<id>.png`. A new
/// built-in without a golden fails here until `UPDATE_GOLDEN=1` is run
/// (and the PNG eyeballed — `tests/golden/README.md`).
#[test]
fn builtin_pattern_goldens() {
    let g = gpu();
    let update = std::env::var("UPDATE_GOLDEN").as_deref() == Ok("1");
    let mut failures = Vec::new();
    for e in PatternRegistry::with_builtins().entries() {
        let id = &e.def.id;
        let got = render_builtin(&g, id, &[], 0.5, None, GOLDEN_W, GOLDEN_H);
        let path = format!("tests/golden/pattern_{id}.png");
        if update {
            image::RgbaImage::from_raw(GOLDEN_W, GOLDEN_H, got)
                .unwrap()
                .save(&path)
                .expect("write golden");
            eprintln!("UPDATE_GOLDEN=1: wrote {path}");
            continue;
        }
        let golden = match image::open(&path) {
            Ok(i) => i.to_rgba8(),
            Err(err) => {
                failures.push(format!("{path}: {err} — run with UPDATE_GOLDEN=1"));
                continue;
            }
        };
        assert_eq!((golden.width(), golden.height()), (GOLDEN_W, GOLDEN_H));
        let max = golden
            .as_raw()
            .iter()
            .zip(&got)
            .map(|(a, b)| a.abs_diff(*b))
            .max()
            .unwrap_or(0);
        if max > GOLDEN_TOL {
            let actual = format!("{path}.actual.png");
            image::RgbaImage::from_raw(GOLDEN_W, GOLDEN_H, got)
                .unwrap()
                .save(&actual)
                .ok();
            failures.push(format!(
                "{path}: max diff {max} > {GOLDEN_TOL}; wrote {actual}"
            ));
        }
    }
    assert!(failures.is_empty(), "{}", failures.join("\n"));
}

/// 009-T2.7 (spec F2) — the WGSL `amber_swirl` and the CPU `amber_swirl`
/// draw the same picture: the pattern pass straight into a 192×108
/// `Rgba8UnormSrgb` target (no warp, no tap, no master tone), brightness 1,
/// distort 0, vs the CPU effect on a 192×108 grid of pixel-centre positions
/// in `Stage` space. Per-channel max diff ≤ 4, at several clock times and
/// param sets.
#[test]
fn amber_swirl_gpu_matches_cpu() {
    use rmap::rig::effects::{EffectRef, Params, Rgb, find, palettes};
    use rmap::rig::mapper::PixelPos;

    const W: u32 = 192;
    const H: u32 = 108;
    let g = gpu();
    let positions: Vec<PixelPos> = (0..W * H)
        .map(|k| PixelPos {
            xy: [
                ((k % W) as f32 + 0.5) / W as f32,
                ((k / W) as f32 + 0.5) / H as f32,
            ],
        })
        .collect();
    // 010-T0.1 — a pattern with a GPU twin is state-free by construction;
    // the registry entry proves it.
    let EffectRef::Stateless(cpu) = find("amber_swirl").expect("CPU amber_swirl") else {
        panic!("amber_swirl must stay a stateless StripEffect to have a WGSL twin");
    };
    let amber = palettes::find("amber").unwrap();

    let cases: [(f32, &[(&str, f32)]); 3] = [
        (0.0, &[]),
        (2.3, &[("speed", 0.35), ("arms", 3.0), ("twist", -1.5)]),
        (7.0, &[("edge", 0.1), ("twist", 4.0), ("speed", 0.05)]),
    ];
    let mut worst = 0u8;
    for (t, overrides) in cases {
        let mut ov: Vec<(&str, f32)> = vec![("brightness", 1.0), ("distort", 0.0)];
        ov.extend_from_slice(overrides);
        let gpu_img = render_builtin(&g, "amber_swirl", &ov, t, None, W, H);

        let mut map: HashMap<String, f32> = ov.iter().map(|(k, v)| (k.to_string(), *v)).collect();
        map.insert("space".into(), 1.0);
        let input = EffectInput {
            t_secs: t,
            positions: &positions,
            stage_aspect: W as f32 / H as f32,
            ..EffectInput::STILL
        };
        let mut out = vec![Rgb::default(); (W * H) as usize];
        cpu.render(&input, &Params::new(&map), amber, &mut out);

        for (k, (c, gp)) in out.iter().zip(gpu_img.chunks_exact(4)).enumerate() {
            for (ch, (a, b)) in [c.0, c.1, c.2].iter().zip(gp).enumerate() {
                let d = a.abs_diff(*b);
                worst = worst.max(d);
                assert!(
                    d <= 4,
                    "t={t} {overrides:?}: pixel ({}, {}) ch {ch}: cpu {a} gpu {b}",
                    k as u32 % W,
                    k as u32 / W
                );
            }
        }
    }
    eprintln!("amber_swirl GPU vs CPU: worst per-channel diff {worst} (≤ 4)");
}

// ---- T3.0: uncaptured errors log, the frame continues ---------------------

/// 009-T3.0 (spec F4) — a validation error raised outside any error scope
/// reaches `rmap::render::gpu_errors` (logged, counted, queued for a toast)
/// instead of wgpu's default panic, and the next frame renders normally.
#[test]
fn uncaptured_validation_error_logs_and_the_frame_continues() {
    let g = gpu();
    let before = rmap::render::gpu_errors::count();
    // A uniform binding given a buffer without UNIFORM usage: invalid, and
    // no scope is pushed.
    let bgl = g
        .device
        .create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("t3.0 bgl"),
            entries: &[wgpu::BindGroupLayoutEntry {
                binding: 0,
                visibility: wgpu::ShaderStages::FRAGMENT,
                ty: wgpu::BindingType::Buffer {
                    ty: wgpu::BufferBindingType::Uniform,
                    has_dynamic_offset: false,
                    min_binding_size: None,
                },
                count: None,
            }],
        });
    let buf = g.device.create_buffer(&wgpu::BufferDescriptor {
        label: Some("t3.0 not-a-uniform"),
        size: 64,
        usage: wgpu::BufferUsages::COPY_DST,
        mapped_at_creation: false,
    });
    let _bad = g.device.create_bind_group(&wgpu::BindGroupDescriptor {
        label: Some("t3.0 invalid bind group"),
        layout: &bgl,
        entries: &[wgpu::BindGroupEntry {
            binding: 0,
            resource: buf.as_entire_binding(),
        }],
    });
    let _ = g.device.poll(wgpu::PollType::wait_indefinitely());
    assert!(
        rmap::render::gpu_errors::count() > before,
        "the uncaptured error must reach the handler"
    );
    let queued = rmap::render::gpu_errors::drain();
    assert!(!queued.is_empty(), "queued for a toast");
    assert!(
        rmap::render::gpu_errors::drain().is_empty(),
        "drain empties"
    );

    // The frame continues: a pattern renders on the same device.
    let img = render_builtin(&g, "plasma", &[], 0.5, None, 64, 36);
    assert!(luma_sum(&img) > 0);
}

// ---- T3.3: error-scoped build, last good kept ------------------------------

/// Render `id` from `registry` with `pipelines` (params at defaults).
fn render_from(
    g: &Gpu,
    registry: &rmap::render::patterns::SharedPatternRegistry,
    pipelines: &PatternPipelines,
    lg: &mut PatternLayerGpu,
    id: &str,
) -> Vec<u8> {
    let (w, h) = (64, 36);
    let def = registry.read().unwrap().def(id).expect("registered");
    let (tex, view) = target(g, w, h);
    let values = PatternUniformValues {
        frame: PatternFrame::new(0.25, 120.0, None),
        resolution: [w, h],
        seed: 1,
        params: def.param_array(&HashMap::new()),
    };
    let mut enc = g.device.create_command_encoder(&Default::default());
    assert!(lg.render(&g.queue, &mut enc, pipelines, id, "amber", &view, &values));
    g.queue.submit(Some(enc.finish()));
    read_texture(g, &tex, w, h)
}

/// 009-T3.3 (spec D8/F5) — a save that passes the CPU checks but fails
/// `create_render_pipeline` (an extra `@group(1)` binding: valid naga,
/// wrong against the fixed layout) never panics, raises exactly one error
/// notice, records the error for the inspector, and the layer keeps
/// rendering its previous image. The next good save swaps the pipeline.
#[test]
fn broken_save_keeps_the_last_good_pipeline() {
    use rmap::render::patterns::manifest;
    use rmap::render::patterns::user::{NoticeLevel, UserPatternEvent, UserPatternHost};

    let g = gpu();
    let registry = PatternRegistry::with_builtins().shared();
    let mut pipelines = PatternPipelines::new(&g.device, FORMAT);
    let mut host = UserPatternHost::new(std::env::temp_dir().join("rmap-t33-unused"));
    let path = std::path::PathBuf::from("/virtual/t33.wgsl");
    let good = "// @pattern t33 \"T33\"\nfn pattern(p: PatternIn) -> vec4<f32> {\n    return vec4<f32>(palette(p.pos.x).rgb, 1.0);\n}\n";
    // Bypasses `validate_pattern` on purpose (its contract check would
    // refuse the extra global): this is the GPU-side guard under test.
    let bad = "// @pattern t33 \"T33\"\n@group(1) @binding(0) var<uniform> extra: vec4<f32>;\nfn pattern(p: PatternIn) -> vec4<f32> {\n    return extra;\n}\n";
    let good2 = "// @pattern t33 \"T33\"\nfn pattern(p: PatternIn) -> vec4<f32> {\n    return vec4<f32>(palette(1.0 - p.pos.y).rgb, 1.0);\n}\n";
    let ev = |src: &str| UserPatternEvent::Loaded {
        path: path.clone(),
        def: manifest::parse(src).unwrap(),
    };
    let errors_before = rmap::render::gpu_errors::count();

    let n = host.apply(vec![ev(good)], &registry, Some((&g.device, &mut pipelines)));
    assert_eq!(n[0].level, NoticeLevel::Info, "{n:?}");
    let rev = registry.read().unwrap().find("t33").unwrap().revision;
    let mut lg = PatternLayerGpu::new(&g.device, &g.queue, &pipelines, "amber");
    let before = render_from(&g, &registry, &pipelines, &mut lg, "t33");
    assert!(luma_sum(&before) > 0);

    let n = host.apply(vec![ev(bad)], &registry, Some((&g.device, &mut pipelines)));
    assert_eq!(n.len(), 1, "one notice per failing save: {n:?}");
    assert_eq!(n[0].level, NoticeLevel::Error);
    assert!(n[0].msg.contains("last good"), "{}", n[0].msg);
    {
        let r = registry.read().unwrap();
        assert_eq!(
            r.find("t33").unwrap().revision,
            rev,
            "registry keeps the last good"
        );
        assert!(r.error("t33").is_some(), "inspector error line");
    }
    assert_eq!(
        rmap::render::gpu_errors::count(),
        errors_before,
        "the scope caught it; nothing reached the uncaptured handler"
    );
    let after = render_from(&g, &registry, &pipelines, &mut lg, "t33");
    assert_eq!(
        before, after,
        "the layer keeps rendering its previous image"
    );

    let n = host.apply(
        vec![ev(good2)],
        &registry,
        Some((&g.device, &mut pipelines)),
    );
    assert_eq!(n[0].level, NoticeLevel::Info, "{n:?}");
    assert!(registry.read().unwrap().error("t33").is_none());
    let fixed = render_from(&g, &registry, &pipelines, &mut lg, "t33");
    assert_ne!(before, fixed, "a good save swaps the pipeline");
}

/// `PatternPipelines::ensure` on a revision that fails keeps the last good
/// pipeline and reports the failure once.
#[test]
fn ensure_failure_is_reported_once_and_keeps_last_good() {
    let g = gpu();
    let mut reg = PatternRegistry::with_builtins();
    reg.insert_user(
        "// @pattern e33 \"E\"\nfn pattern(p: PatternIn) -> vec4<f32> { return vec4<f32>(1.0); }\n",
    )
    .unwrap();
    let mut pipelines = PatternPipelines::new(&g.device, FORMAT);
    pipelines
        .ensure(&g.device, reg.find("e33").unwrap())
        .expect("good builds");
    reg.insert_user("// @pattern e33 \"E\"\n@group(1) @binding(0) var<uniform> x: vec4<f32>;\nfn pattern(p: PatternIn) -> vec4<f32> { return x; }\n")
        .unwrap();
    let e = pipelines
        .ensure(&g.device, reg.find("e33").unwrap())
        .unwrap_err();
    assert!(e.fresh_failure);
    let e2 = pipelines
        .ensure(&g.device, reg.find("e33").unwrap())
        .unwrap_err();
    assert!(!e2.fresh_failure, "never retried / re-reported");
    assert!(pipelines.pipeline("e33").is_some(), "last good kept");
}

// ---- T3.4b: per-pattern GPU time ------------------------------------------

/// 009-T3.4b (spec F13) — `PatternTimer` exists only on a device with
/// `TIMESTAMP_QUERY` (requested only when the adapter offers it) and then
/// reports a positive time for a timed pattern pass without blocking.
#[test]
fn pattern_timer_only_with_timestamp_query_and_measures_a_pass() {
    use rmap::render::patterns::PatternTimer;
    let g = gpu();
    assert!(
        PatternTimer::new(&g.device, &g.queue).is_none(),
        "the harness device has no TIMESTAMP_QUERY: no timer, no chip"
    );

    let instance = wgpu::Instance::new(wgpu::InstanceDescriptor {
        backends: wgpu::Backends::all(),
        ..wgpu::InstanceDescriptor::new_without_display_handle()
    });
    let adapter = pollster::block_on(instance.request_adapter(&wgpu::RequestAdapterOptions {
        power_preference: wgpu::PowerPreference::HighPerformance,
        force_fallback_adapter: false,
        compatible_surface: None,
    }))
    .expect("adapter");
    let features = adapter.features() & wgpu::Features::TIMESTAMP_QUERY;
    if features.is_empty() {
        eprintln!("adapter lacks TIMESTAMP_QUERY — timer absent, nothing more to check");
        return;
    }
    let (device, queue) = pollster::block_on(adapter.request_device(&wgpu::DeviceDescriptor {
        label: Some("pattern timer device"),
        required_features: features,
        required_limits: wgpu::Limits::downlevel_defaults().using_resolution(adapter.limits()),
        memory_hints: wgpu::MemoryHints::default(),
        trace: wgpu::Trace::Off,
        experimental_features: wgpu::ExperimentalFeatures::default(),
    }))
    .expect("device");
    rmap::render::gpu_errors::install(&device);
    let g = Gpu { device, queue };
    let mut timer = PatternTimer::new(&g.device, &g.queue).expect("timer with TIMESTAMP_QUERY");
    let registry = PatternRegistry::with_builtins();
    let entry = registry.find("noise_field").unwrap();
    let mut pipelines = PatternPipelines::new(&g.device, FORMAT);
    pipelines.ensure(&g.device, entry).unwrap();
    let mut lg = PatternLayerGpu::new(&g.device, &g.queue, &pipelines, "spectrum");
    let (_tex, view) = target(&g, 640, 360);
    let mut got = None;
    for frame in 0..60 {
        timer.begin_frame();
        let mut enc = g.device.create_command_encoder(&Default::default());
        let values = PatternUniformValues {
            frame: PatternFrame::new(frame as f32 / 60.0, 120.0, None),
            resolution: [640, 360],
            seed: 1,
            params: entry.def.param_array(&HashMap::new()),
        };
        let ts = timer.pass_writes("noise_field");
        assert!(lg.render_timed(
            &g.queue,
            &mut enc,
            &pipelines,
            "noise_field",
            "spectrum",
            &view,
            &values,
            ts
        ));
        g.queue.submit(Some(enc.finish()));
        timer.end_frame(&g.device, &g.queue);
        let _ = g.device.poll(wgpu::PollType::wait_indefinitely());
        if let Some((_, ms)) = timer.collect(&g.device).into_iter().last() {
            got = Some(ms);
        }
    }
    let ms = got.expect("a timed pass landed within 60 frames");
    assert!(ms > 0.0 && ms < 100.0, "plausible pass time: {ms} ms");
    assert_eq!(rmap::render::gpu_errors::count(), 0, "no GPU errors");
}

// ---- bar_wander -----------------------------------------------------------

/// Brightness-weighted centre column of the bar on the middle row (the bar
/// has a flat top, so "brightest pixel" would pick an edge of the plateau).
/// Assumes the bar is not straddling the wrap.
fn brightest_column(img: &[u8], w: u32, h: u32) -> u32 {
    let row = (h / 2) as usize * w as usize * 4;
    let (mut sum, mut weight) = (0.0f32, 0.0f32);
    for x in 0..w {
        let v = f32::from(img[row + x as usize * 4]);
        sum += (x as f32 + 0.5) * v;
        weight += v;
    }
    assert!(weight > 0.0, "empty row");
    (sum / weight) as u32
}

/// The bar is vertical (every row identical), sweeps left → right as time
/// advances, and its surroundings are exact black.
#[test]
fn bar_wander_is_a_vertical_bar_moving_right() {
    let g = gpu();
    let (w, h) = (128u32, 72u32);
    let still = [("wander", 0.0), ("speed", 0.1)];
    let a = render_builtin(&g, "bar_wander", &still, 1.0, None, w, h);
    let b = render_builtin(&g, "bar_wander", &still, 3.0, None, w, h);

    // Vertical: every row equals the first row.
    let row_len = w as usize * 4;
    for r in a.chunks_exact(row_len) {
        assert_eq!(r, &a[..row_len], "bar must be vertical");
    }
    // Moves right: phase 0.1 → 0.3 of the canvas width.
    let (xa, xb) = (brightest_column(&a, w, h), brightest_column(&b, w, h));
    assert!(xb > xa, "bar moved {xa} → {xb}, expected rightwards");
    assert!((xa as f32 / w as f32 - 0.1).abs() < 0.03, "t=1 bar at {xa}");
    assert!((xb as f32 / w as f32 - 0.3).abs() < 0.03, "t=3 bar at {xb}");
    // True black away from the bar.
    let far = (xa + w / 2) % w;
    let px = &a[(h / 2) as usize * row_len + far as usize * 4..][..3];
    assert_eq!(px, &[0, 0, 0], "background must be exact black");
}

/// Loop seam: one full period (speed 1 → t = 0 vs t = 1) is the same frame,
/// with the sway on, so the wrap from the right edge back to the left never
/// jumps.
#[test]
fn bar_wander_loop_is_seamless_with_sway() {
    let g = gpu();
    let p = [("speed", 1.0), ("wander", 0.08)];
    let a = render_builtin(&g, "bar_wander", &p, 0.0, None, 128, 72);
    let b = render_builtin(&g, "bar_wander", &p, 1.0, None, 128, 72);
    let max = a
        .iter()
        .zip(&b)
        .map(|(x, y)| x.abs_diff(*y))
        .max()
        .unwrap_or(0);
    assert!(max <= 1, "seam differs by {max}");
}
