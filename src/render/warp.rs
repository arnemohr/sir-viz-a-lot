// `needless_range_loop` triggers on Gauss-Jordan inner loops that
// index two parallel rows of the augmented matrix (`m[col][j]` +
// `m[row][j]`), which can't cleanly become an iterator. The render
// API also takes the standard wgpu-multi-borrow shape.
#![allow(clippy::needless_range_loop, clippy::too_many_arguments)]

//! Warp mesh geometry + mask sampling (T-M5-03 … T-M5-06).

use glam::{Mat3, Vec2, Vec3};
use wgpu::util::DeviceExt;

use crate::project::schema::{BezierHandle, BezierMesh, WarpMesh};
use crate::render::sdf::{self, SDF_SIZE};

#[repr(C)]
#[derive(Clone, Copy, Debug)]
struct WarpVertex {
    pos_clip: [f32; 2],
    src_uv: [f32; 2],
}

fn verts_as_bytes(v: &[WarpVertex]) -> &[u8] {
    unsafe { std::slice::from_raw_parts(v.as_ptr().cast::<u8>(), std::mem::size_of_val(v)) }
}

/// Solve 8×8 linear system (augmented column last).
fn gaussian_solve(mut m: [[f32; 9]; 8]) -> Option<[f32; 8]> {
    const N: usize = 8;
    for col in 0..N {
        let mut piv = col;
        while piv < N && m[piv][col].abs() < 1e-10 {
            piv += 1;
        }
        if piv >= N {
            return None;
        }
        if piv != col {
            m.swap(piv, col);
        }
        let div = m[col][col];
        for j in col..=N {
            m[col][j] /= div;
        }
        for row in 0..N {
            if row == col {
                continue;
            }
            let f = m[row][col];
            if f.abs() < 1e-12 {
                continue;
            }
            for j in col..=N {
                m[row][j] -= f * m[col][j];
            }
        }
    }
    let mut x = [0f32; 8];
    for i in 0..N {
        x[i] = m[i][N];
    }
    Some(x)
}

/// Homography H with h₃₃ = 1 mapping homogeneous src (u,v,1) to homogeneous dst so that
/// x = (h₁₁u + h₁₂v + h₁₃) / (h₃₁u + h₃₂v + 1), y analogous.
pub fn solve_homography(src: [[f32; 2]; 4], dst: [[f32; 2]; 4]) -> Option<Mat3> {
    let mut a = [[0f32; 9]; 8];
    for i in 0..4 {
        let u = src[i][0];
        let v = src[i][1];
        let x = dst[i][0];
        let y = dst[i][1];
        a[i * 2] = [u, v, 1.0, 0.0, 0.0, 0.0, -u * x, -v * x, x];
        a[i * 2 + 1] = [0.0, 0.0, 0.0, u, v, 1.0, -u * y, -v * y, y];
    }
    let h = gaussian_solve(a)?;
    Some(Mat3::from_cols(
        Vec3::new(h[0], h[3], h[6]),
        Vec3::new(h[1], h[4], h[7]),
        Vec3::new(h[2], h[5], 1.0),
    ))
}

fn clip_from_normalized_output(xy: Vec2) -> [f32; 2] {
    // Normalized: x right, y down → NDC y up
    [xy.x * 2.0 - 1.0, 1.0 - xy.y * 2.0]
}

/// Tessellate each cell into `sub×sub` micro-quads with per-cell
/// homography (unit square → quad). Under v4 each layer's warp samples
/// the entire layer output; the v3 `source_rect` field is gone, so
/// `src_uv` runs over the full `[0,1]²` domain.
fn build_warp_vertices(mesh: &WarpMesh, sub: u32) -> (Vec<WarpVertex>, Vec<u32>) {
    let sub = sub.max(1);
    let rows = mesh.rows as usize;
    let cols = mesh.cols as usize;
    if rows == 0 || cols == 0 || mesh.grid.len() != rows + 1 {
        return (Vec::new(), Vec::new());
    }

    let nv = (rows * sub as usize + 1) * (cols * sub as usize + 1);
    let mut vertices = Vec::with_capacity(nv);
    let mut indices = Vec::new();

    let cs = cols * sub as usize;
    let rs = rows * sub as usize;

    for gi in 0..(rs + 1) {
        for gj in 0..(cs + 1) {
            let fu = gj as f32 / cs as f32;
            let fv = gi as f32 / rs as f32;
            let gx = fu * cols as f32;
            let gy = fv * rows as f32;
            let ix = (gx.floor() as usize).min(cols.saturating_sub(1));
            let iy = (gy.floor() as usize).min(rows.saturating_sub(1));
            let tx = gx - ix as f32;
            let ty = gy - iy as f32;

            let dst_c = [
                Vec2::from(mesh.grid[iy][ix]),
                Vec2::from(mesh.grid[iy][ix + 1]),
                Vec2::from(mesh.grid[iy + 1][ix + 1]),
                Vec2::from(mesh.grid[iy + 1][ix]),
            ];
            let src_unit = [[0f32, 0.], [1., 0.], [1., 1.], [0., 1.]];
            let dst_sq: [[f32; 2]; 4] = [
                dst_c[0].to_array(),
                dst_c[1].to_array(),
                dst_c[2].to_array(),
                dst_c[3].to_array(),
            ];
            let h = solve_homography(src_unit, dst_sq).unwrap_or(Mat3::IDENTITY);
            let dh = h * Vec3::new(tx, ty, 1.0);
            let w = dh.z.abs().max(1e-8);
            let dst_xy = Vec2::new(dh.x / w, dh.y / w);

            let src_uv = Vec2::new(fu, fv);

            let clip = clip_from_normalized_output(dst_xy);
            vertices.push(WarpVertex {
                pos_clip: clip,
                src_uv: src_uv.to_array(),
            });
        }
    }

    let stride = cs + 1;
    for ci in 0..rs {
        for cj in 0..cs {
            let i0 = ci * stride + cj;
            let i1 = i0 + 1;
            let i2 = i0 + stride + 1;
            let i3 = i0 + stride;
            indices.extend_from_slice(&[
                i0 as u32, i1 as u32, i3 as u32, i1 as u32, i2 as u32, i3 as u32,
            ]);
        }
    }

    (vertices, indices)
}

// ---------------------------------------------------------------------------
// P7.3.2 — Bezier tessellation (Coons patch, CPU-side)
// ---------------------------------------------------------------------------

/// Evaluate a cubic Bezier at parameter `t` ∈ [0, 1].
///
/// When both handles are `None`, the curve degenerates to a straight line
/// `lerp(p0, p3, t)` — the bilinear backward-compat invariant.
#[inline]
fn eval_cubic_bezier(p0: Vec2, h0: BezierHandle, h1: BezierHandle, p3: Vec2, t: f32) -> Vec2 {
    let h0 = h0.map(Vec2::from).unwrap_or_else(|| p0.lerp(p3, 1.0 / 3.0));
    let h1 = h1.map(Vec2::from).unwrap_or_else(|| p0.lerp(p3, 2.0 / 3.0));
    let u = 1.0 - t;
    u * u * u * p0 + 3.0 * u * u * t * h0 + 3.0 * u * t * t * h1 + t * t * t * p3
}

/// 007-T3.1c — bake the SDF a layer's mask should be sampled through:
/// the composed `mask_graph` when the layer has an active one, else the
/// legacy single polygon (`bezier_mesh.mask_polygon`, or `warp`'s for a
/// pre-v10 layer).
///
/// Pure — no device, no queue — so the "does a Subtract node actually
/// reach the projector?" question is answerable in a CPU unit test.
/// `WarpRenderer::sync_mask_from_layer` is the only production caller.
pub fn layer_mask_sdf(cfg: &crate::project::schema::LayerConfig, size: usize) -> Vec<f32> {
    if let Some(graph) = cfg
        .mask_graph
        .as_ref()
        .filter(|g| WarpRenderer::mask_graph_is_active(g))
    {
        return sdf::bake_mask_graph_sdf(graph, size);
    }
    let legacy_poly: &[[f32; 2]] = match &cfg.bezier_mesh {
        Some(bm) => &bm.mask_polygon,
        None => &cfg.warp.mask_polygon,
    };
    sdf::bake_polygon_sdf(legacy_poly, size)
}

/// 007-T3.1 — geometry hash for a `BezierMesh`: dimensions, anchors and
/// both handle grids. Extracted from `sync_bezier_and_mask` so
/// `sync_from_layer` can reuse it after 007-T3.1c split geometry and
/// mask caching apart.
fn bezier_geometry_hash(bm: &BezierMesh) -> u64 {
    use std::hash::Hash;
    let mut hasher = std::collections::hash_map::DefaultHasher::new();
    bm.rows.hash(&mut hasher);
    bm.cols.hash(&mut hasher);
    for row in &bm.anchors {
        for pt in row {
            pt[0].to_bits().hash(&mut hasher);
            pt[1].to_bits().hash(&mut hasher);
        }
    }
    // Both handle grids take part: a handle drag must re-tessellate.
    // (Pre-007-T3.1 only `handles_h` was hashed, so dragging a *vertical*
    // tangent silently kept the stale vertex buffer.)
    for grid in [&bm.handles_h, &bm.handles_v] {
        for row in grid {
            for h in row {
                match h {
                    Some(pt) => {
                        1u8.hash(&mut hasher);
                        pt[0].to_bits().hash(&mut hasher);
                        pt[1].to_bits().hash(&mut hasher);
                    }
                    None => 0u8.hash(&mut hasher),
                }
            }
        }
    }
    std::hash::Hasher::finish(&hasher)
}

/// 007-T3.1c — structural hash of a `MaskGraph`, so an edit to any node
/// (a moved vertex, a new Subtract, a flipped Inverse) invalidates the
/// baked SDF exactly like a legacy polygon edit does.
fn hash_mask_graph(graph: &crate::project::schema::MaskGraph, h: &mut impl std::hash::Hasher) {
    use crate::project::schema::MaskNode;
    use std::hash::Hash;
    graph.nodes.len().hash(h);
    for node in &graph.nodes {
        match node {
            MaskNode::Polygon { points, feather } => {
                0u8.hash(h);
                points.len().hash(h);
                for pt in points {
                    pt[0].to_bits().hash(h);
                    pt[1].to_bits().hash(h);
                }
                feather.to_bits().hash(h);
            }
            MaskNode::Inverse { of } => {
                1u8.hash(h);
                of.hash(h);
            }
            MaskNode::Union { a, b } => {
                2u8.hash(h);
                a.hash(h);
                b.hash(h);
            }
            MaskNode::Subtract { base, sub } => {
                3u8.hash(h);
                base.hash(h);
                sub.hash(h);
            }
            MaskNode::LumaKey {
                threshold,
                softness,
            } => {
                4u8.hash(h);
                threshold.to_bits().hash(h);
                softness.to_bits().hash(h);
            }
            MaskNode::ChromaKey {
                hue_center_deg,
                hue_range_deg,
                saturation_threshold,
                softness,
            } => {
                5u8.hash(h);
                hue_center_deg.to_bits().hash(h);
                hue_range_deg.to_bits().hash(h);
                saturation_threshold.to_bits().hash(h);
                softness.to_bits().hash(h);
            }
        }
    }
}

/// P7.3.2 — Build tessellated vertices for a `BezierMesh` using Coons patches.
///
/// `sub` is the number of sub-divisions per cell edge (≥ 1). Returns the same
/// `(Vec<WarpVertex>, Vec<u32>)` format as `build_warp_vertices`.
///
/// ## Coons patch formula
///
/// For each cell `(r, c)` with 4 corner anchors and 4 edge Bezier curves, the
/// interior is blended as:
///
/// ```text
/// P(s, t) = C_bottom(s)*(1-t) + C_top(s)*t
///         + C_left(t)*(1-s)  + C_right(t)*s
///         - [(1-s)(1-t)*A00 + s(1-t)*A10 + (1-s)t*A01 + st*A11]
/// ```
///
/// where `A00..A11` are the four corner anchors and `C_*` are the edge Bezier
/// curves evaluated at `s` (horizontal edges) or `t` (vertical edges).
///
/// ## Backward-compat invariant
///
/// When every `BezierHandle` in `mesh.handles_h` and `mesh.handles_v` is `None`,
/// each edge degenerates to a straight line and the Coons formula reduces to
/// bilinear interpolation — pixel-identical to `build_warp_vertices`.
fn build_bezier_vertices(mesh: &BezierMesh, sub: u32) -> (Vec<WarpVertex>, Vec<u32>) {
    let sub = sub.max(1) as usize;
    let rows = mesh.rows as usize;
    let cols = mesh.cols as usize;
    if rows == 0 || cols == 0 || mesh.anchors.len() != rows + 1 {
        return (Vec::new(), Vec::new());
    }

    let total_s = cols * sub;
    let total_t = rows * sub;
    let nv = (total_t + 1) * (total_s + 1);
    let mut vertices = Vec::with_capacity(nv);
    let mut indices = Vec::new();

    // Helper: anchor at (row, col).
    let anchor = |row: usize, col: usize| -> Vec2 { Vec2::from(mesh.anchors[row][col]) };

    // Helper: horizontal handle between (row, col) and (row, col+1).
    // `handles_h[row][col]` = right-side handle of anchor (row, col).
    // `handles_h[row][col+1]` = left-side handle of anchor (row, col+1).
    // For Coons: bottom edge of cell (r, c) runs from anchor(r, c) to anchor(r, c+1).
    let h_handle_right = |row: usize, col: usize| -> BezierHandle {
        mesh.handles_h
            .get(row)
            .and_then(|r| r.get(col))
            .copied()
            .flatten()
    };
    let h_handle_left = |row: usize, col: usize| -> BezierHandle {
        // Left handle of anchor (row, col+1) = mirror; stored at handles_h[row][col+1]
        // but negated direction. For now, use the same slot (simplified C1 continuity
        // assumption): handles_h[row][col+1] is the inbound handle.
        mesh.handles_h
            .get(row)
            .and_then(|r| r.get(col + 1))
            .copied()
            .flatten()
    };
    // Vertical handle between (row, col) and (row+1, col).
    let v_handle_top = |row: usize, col: usize| -> BezierHandle {
        mesh.handles_v
            .get(row)
            .and_then(|r| r.get(col))
            .copied()
            .flatten()
    };
    let v_handle_bot = |row: usize, col: usize| -> BezierHandle {
        mesh.handles_v
            .get(row + 1)
            .and_then(|r| r.get(col))
            .copied()
            .flatten()
    };

    // Pre-compute per-cell "all handles None" flag for the homography fallback.
    // Cell (r, c) is degenerate iff all 4 edge handles are None:
    //   h_right(r,c), h_left(r,c), h_right(r+1,c), h_left(r+1,c),
    //   v_top(r,c), v_bot(r,c), v_top(r,c+1), v_bot(r,c+1).
    let cell_degenerate = |row: usize, col: usize| -> bool {
        h_handle_right(row, col).is_none()
            && h_handle_left(row, col).is_none()
            && h_handle_right(row + 1, col).is_none()
            && h_handle_left(row + 1, col).is_none()
            && v_handle_top(row, col).is_none()
            && v_handle_bot(row, col).is_none()
            && v_handle_top(row, col + 1).is_none()
            && v_handle_bot(row, col + 1).is_none()
    };

    for gi in 0..=(total_t) {
        for gj in 0..=(total_s) {
            // Normalised source UV.
            let fu = gj as f32 / total_s as f32;
            let fv = gi as f32 / total_t as f32;

            // Cell indices.
            let col = (gj / sub).min(cols.saturating_sub(1));
            let row = (gi / sub).min(rows.saturating_sub(1));

            // Local parameters s, t within the cell [0, 1].
            let s = (gj - col * sub) as f32 / sub as f32;
            let t = (gi - row * sub) as f32 / sub as f32;

            // 4 corner anchors: A00=bottom-left, A10=bottom-right, A01=top-left, A11=top-right.
            let a00 = anchor(row, col);
            let a10 = anchor(row, col + 1);
            let a01 = anchor(row + 1, col);
            let a11 = anchor(row + 1, col + 1);

            // When all handles on all 4 edges of this cell are None, use the
            // same homography path as `build_warp_vertices` to produce pixel-
            // identical output (backward-compat invariant, P7.3.2).
            let dst_xy = if cell_degenerate(row, col) {
                let dst_sq = [
                    a00.to_array(),
                    a10.to_array(),
                    a11.to_array(),
                    a01.to_array(),
                ];
                let src_unit = [[0f32, 0.], [1., 0.], [1., 1.], [0., 1.]];
                let h = solve_homography(src_unit, dst_sq).unwrap_or(Mat3::IDENTITY);
                let dh = h * Vec3::new(s, t, 1.0);
                let w = dh.z.abs().max(1e-8);
                Vec2::new(dh.x / w, dh.y / w)
            } else {
                // Coons patch: evaluate 4 edge curves and blend.
                // 4 edge curves evaluated at the local parameter.
                // Bottom edge: row, col → col+1, at parameter s.
                let c_bottom = eval_cubic_bezier(
                    a00,
                    h_handle_right(row, col),
                    h_handle_left(row, col),
                    a10,
                    s,
                );
                // Top edge: row+1, col → col+1, at parameter s.
                let c_top = eval_cubic_bezier(
                    a01,
                    h_handle_right(row + 1, col),
                    h_handle_left(row + 1, col),
                    a11,
                    s,
                );
                // Left edge: row → row+1, col, at parameter t.
                let c_left =
                    eval_cubic_bezier(a00, v_handle_top(row, col), v_handle_bot(row, col), a01, t);
                // Right edge: row → row+1, col+1, at parameter t.
                let c_right = eval_cubic_bezier(
                    a10,
                    v_handle_top(row, col + 1),
                    v_handle_bot(row, col + 1),
                    a11,
                    t,
                );

                // Coons blend: lofted surface minus bilinear correction.
                let bilinear = (1.0 - s) * (1.0 - t) * a00
                    + s * (1.0 - t) * a10
                    + (1.0 - s) * t * a01
                    + s * t * a11;
                c_bottom * (1.0 - t) + c_top * t + c_left * (1.0 - s) + c_right * s - bilinear
            };

            let clip = clip_from_normalized_output(dst_xy);
            vertices.push(WarpVertex {
                pos_clip: clip,
                src_uv: [fu, fv],
            });
        }
    }

    let stride = total_s + 1;
    for ci in 0..total_t {
        for cj in 0..total_s {
            let i0 = ci * stride + cj;
            let i1 = i0 + 1;
            let i2 = i0 + stride + 1;
            let i3 = i0 + stride;
            indices.extend_from_slice(&[
                i0 as u32, i1 as u32, i3 as u32, i1 as u32, i2 as u32, i3 as u32,
            ]);
        }
    }

    (vertices, indices)
}

pub struct WarpRenderer {
    pipeline: wgpu::RenderPipeline,
    bind_layout: wgpu::BindGroupLayout,
    sampler_scene: wgpu::Sampler,
    mask_uniform: wgpu::Buffer,
    vertex_buffer: wgpu::Buffer,
    index_buffer: wgpu::Buffer,
    index_count: u32,
    sdf_texture: wgpu::Texture,
    sdf_view: wgpu::TextureView,
    last_mesh_hash: u64,
    last_mask_hash: Option<u64>,
    /// 007-T3.1c — whether the last synced layer has a mask that should
    /// be sampled at all. `render` receives only the legacy `WarpMesh`
    /// and used to derive this from `mask_polygon.len() >= 3`, which is
    /// empty for a layer masked entirely through `mask_graph`.
    mask_active: bool,
    /// 007-T3.1c — feather resolved by `sync_mask_from_layer` (the graph
    /// root polygon's, else the mesh's). `None` until the first sync, in
    /// which case `render` falls back to the mesh it is handed.
    mask_feather: Option<f32>,
}

impl WarpRenderer {
    pub fn new(device: &wgpu::Device, format: wgpu::TextureFormat) -> Self {
        // P0.5.2: prepend the SDF helper so warp.wgsl can call sample_sdf_bilinear(t_sdf, uv).
        // The helper declares no global bindings — warp.wgsl's own @group(0) @binding(2) t_sdf
        // is passed as an explicit function argument.
        let warp_wgsl_full = format!(
            "{}\n{}",
            crate::render::sdf::SDF_HELPER_WGSL,
            include_str!("shaders/warp.wgsl"),
        );
        let shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("warp shader (with sdf helper)"),
            source: wgpu::ShaderSource::Wgsl(warp_wgsl_full.into()),
        });

        let bind_layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("warp bgl"),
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
            array_stride: std::mem::size_of::<WarpVertex>() as u64,
            step_mode: wgpu::VertexStepMode::Vertex,
            attributes: &wgpu::vertex_attr_array![0 => Float32x2, 1 => Float32x2],
        };

        let pipeline_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("warp layout"),
            bind_group_layouts: &[Some(&bind_layout)],
            immediate_size: 0,
        });

        let pipeline = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: Some("warp pipeline"),
            layout: Some(&pipeline_layout),
            vertex: wgpu::VertexState {
                module: &shader,
                entry_point: Some("vs_main"),
                compilation_options: wgpu::PipelineCompilationOptions::default(),
                buffers: &[vb_layout],
            },
            primitive: wgpu::PrimitiveState {
                topology: wgpu::PrimitiveTopology::TriangleList,
                ..Default::default()
            },
            depth_stencil: None,
            multisample: wgpu::MultisampleState::default(),
            fragment: Some(wgpu::FragmentState {
                module: &shader,
                entry_point: Some("fs_main"),
                compilation_options: wgpu::PipelineCompilationOptions::default(),
                targets: &[Some(wgpu::ColorTargetState {
                    format,
                    blend: Some(wgpu::BlendState::REPLACE),
                    write_mask: wgpu::ColorWrites::ALL,
                })],
            }),
            multiview_mask: None,
            cache: None,
        });

        let sampler_scene = device.create_sampler(&wgpu::SamplerDescriptor {
            label: Some("warp scene sampler"),
            address_mode_u: wgpu::AddressMode::ClampToEdge,
            address_mode_v: wgpu::AddressMode::ClampToEdge,
            address_mode_w: wgpu::AddressMode::ClampToEdge,
            mag_filter: wgpu::FilterMode::Linear,
            min_filter: wgpu::FilterMode::Linear,
            mipmap_filter: wgpu::MipmapFilterMode::Nearest,
            ..Default::default()
        });

        let mask_uniform = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("warp mask u"),
            size: 16,
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });

        let (vb, ib, ic, sdf_tex, sdf_v) = empty_mesh_and_dummy_sdf(device);

        Self {
            pipeline,
            bind_layout,
            sampler_scene,
            mask_uniform,
            vertex_buffer: vb,
            index_buffer: ib,
            index_count: ic,
            sdf_texture: sdf_tex,
            sdf_view: sdf_v,
            last_mesh_hash: 0,
            last_mask_hash: None,
            mask_active: false,
            mask_feather: None,
        }
    }

    #[allow(dead_code)] // SDF debug-view overlay (T-M5+) will expose this
    pub fn sdf_view(&self) -> &wgpu::TextureView {
        &self.sdf_view
    }

    /// Hash mesh geometry for rebuild detection.
    pub fn mesh_geometry_hash(mesh: &WarpMesh) -> u64 {
        use std::hash::Hash;
        let mut h = std::collections::hash_map::DefaultHasher::new();
        mesh.rows.hash(&mut h);
        mesh.cols.hash(&mut h);
        serde_json::to_string(&mesh.grid)
            .unwrap_or_default()
            .hash(&mut h);
        std::hash::Hasher::finish(&h)
    }

    /// Hash baker inputs (polygon only) for SDF rebuild detection.
    ///
    /// `mesh.mask_feather` is intentionally NOT in the key: it is sample-time
    /// only (a uniform read in `warp.wgsl`'s smoothstep), never an input to
    /// `bake_polygon_sdf`. Including it would invalidate the cache on every
    /// P7.3.2 — Sync the warp geometry and mask from a `LayerConfig`.
    ///
    /// Dispatches to `build_bezier_vertices` when `cfg.bezier_mesh` is `Some`,
    /// otherwise falls back to the legacy `build_warp_vertices` path.
    ///
    /// 007-T3.1c — the **mask** is then re-derived from `cfg.mask_graph`
    /// when the layer carries a non-identity graph, via
    /// [`sdf::bake_mask_graph_sdf`]. Before this the GPU only ever saw
    /// `bake_polygon_sdf(mesh.mask_polygon, …)`, so the mask-graph
    /// editor's Subtract / Union / Inverse nodes drew on the stage and
    /// changed nothing on the projector. Legacy layers (no graph, or an
    /// identity graph) keep the single-polygon fast path unchanged.
    pub fn sync_from_layer(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        cfg: &crate::project::schema::LayerConfig,
    ) {
        if let Some(bm) = &cfg.bezier_mesh {
            self.sync_bezier_geometry(device, bm);
        } else {
            self.sync_mesh_geometry(device, &cfg.warp);
        }
        self.sync_mask_from_layer(device, queue, cfg);
    }

    /// 007-T3.1c — `true` when this graph would change the rendered
    /// image. Mirrors the legacy `mask_polygon.len() >= 3` gate exactly
    /// for the common migrated case (root is a single `Polygon`), and
    /// treats any operator root (`Subtract` / `Union` / `Inverse` / a
    /// key node) as active.
    ///
    /// Gating matters because `MaskGraph::identity()` — a single
    /// `Polygon` with no points — is what `migrate_v10_to_v11` produced
    /// for every unmasked layer in the show.
    pub fn mask_graph_is_active(graph: &crate::project::schema::MaskGraph) -> bool {
        use crate::project::schema::MaskNode;
        match graph.nodes.first() {
            None => false,
            Some(MaskNode::Polygon { points, .. }) => points.len() >= 3,
            Some(_) => true,
        }
    }

    /// 007-T3.1c — feather for the layer's active mask: the root
    /// polygon's when the graph supplies one, else the mesh's
    /// `mask_feather`. Feather is sample-time (read by the warp shader's
    /// uniform), not baked into the SDF, which is why it is resolved here
    /// and not inside the bake.
    fn layer_mask_feather(cfg: &crate::project::schema::LayerConfig) -> f32 {
        if let Some(graph) = &cfg.mask_graph {
            let base = graph.base_polygon_id();
            if let Some((_, _, feather)) =
                graph.polygons().into_iter().find(|(id, _, _)| *id == base)
            {
                return feather;
            }
        }
        match &cfg.bezier_mesh {
            Some(bm) => bm.mask_feather,
            None => cfg.warp.mask_feather,
        }
    }

    /// 007-T3.1c — bake and upload the layer's mask SDF, from the mask
    /// graph when there is an active one and from the legacy polygon
    /// otherwise. Cached on a hash that covers *both* sources, so
    /// editing a graph node invalidates it exactly like a polygon edit
    /// always did.
    fn sync_mask_from_layer(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        cfg: &crate::project::schema::LayerConfig,
    ) {
        use std::hash::Hash;
        let graph = cfg
            .mask_graph
            .as_ref()
            .filter(|g| Self::mask_graph_is_active(g));
        let legacy_poly: &[[f32; 2]] = match &cfg.bezier_mesh {
            Some(bm) => &bm.mask_polygon,
            None => &cfg.warp.mask_polygon,
        };
        let feather = Self::layer_mask_feather(cfg);

        let mut h = std::collections::hash_map::DefaultHasher::new();
        match graph {
            Some(g) => {
                1u8.hash(&mut h);
                hash_mask_graph(g, &mut h);
            }
            None => {
                0u8.hash(&mut h);
                for pt in legacy_poly {
                    pt[0].to_bits().hash(&mut h);
                    pt[1].to_bits().hash(&mut h);
                }
            }
        }
        feather.to_bits().hash(&mut h);
        let mask_h = std::hash::Hasher::finish(&h);

        // `mask_active` / `mask_feather` are read by `render`, which only
        // receives the legacy `WarpMesh` and would otherwise gate the mask
        // off for a graph-masked layer whose `mask_polygon` is empty.
        self.mask_active = match graph {
            Some(_) => true,
            None => legacy_poly.len() >= 3,
        };
        self.mask_feather = Some(feather);

        if self.last_mask_hash == Some(mask_h) {
            return;
        }
        self.last_mask_hash = Some(mask_h);

        let data = layer_mask_sdf(cfg, SDF_SIZE);
        self.upload_sdf(device, queue, &data, "mask sdf layer");
    }

    /// Recreate the SDF texture from `data` and upload it.
    fn upload_sdf(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        data: &[f32],
        label: &str,
    ) {
        let size = wgpu::Extent3d {
            width: SDF_SIZE as u32,
            height: SDF_SIZE as u32,
            depth_or_array_layers: 1,
        };
        self.sdf_texture = device.create_texture(&wgpu::TextureDescriptor {
            label: Some(label),
            size,
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: wgpu::TextureFormat::R32Float,
            usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
            view_formats: &[],
        });
        self.sdf_view = self
            .sdf_texture
            .create_view(&wgpu::TextureViewDescriptor::default());
        let raw: Vec<u8> = data.iter().flat_map(|&f| f.to_le_bytes()).collect();
        queue.write_texture(
            wgpu::TexelCopyTextureInfo {
                texture: &self.sdf_texture,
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
    }

    /// Geometry-only half of [`WarpRenderer::sync_from_layer`].
    fn sync_mesh_geometry(&mut self, device: &wgpu::Device, mesh: &WarpMesh) {
        let geo_h = Self::mesh_geometry_hash(mesh);
        if geo_h != self.last_mesh_hash {
            self.last_mesh_hash = geo_h;
            let (v, idx) = build_warp_vertices(mesh, 12);
            let (vb, ib, ic) = upload_mesh(device, &v, &idx);
            self.vertex_buffer = vb;
            self.index_buffer = ib;
            self.index_count = ic;
        }
    }

    /// Geometry-only half of [`sync_bezier_and_mask`].
    fn sync_bezier_geometry(&mut self, device: &wgpu::Device, bm: &BezierMesh) {
        let geo_h = bezier_geometry_hash(bm);
        if geo_h != self.last_mesh_hash {
            self.last_mesh_hash = geo_h;
            let (v, idx) = build_bezier_vertices(bm, 12);
            let (vb, ib, ic) = upload_mesh(device, &v, &idx);
            self.vertex_buffer = vb;
            self.index_buffer = ib;
            self.index_count = ic;
        }
    }

    pub fn render(
        &self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        encoder: &mut wgpu::CommandEncoder,
        dst: &wgpu::TextureView,
        scene: &wgpu::TextureView,
        mesh: &WarpMesh,
        load: wgpu::LoadOp<wgpu::Color>,
    ) {
        // 007-T3.1c — prefer the state `sync_mask_from_layer` resolved
        // (which knows about `mask_graph`); fall back to the legacy
        // polygon gate for callers that only ever synced a bare mesh.
        let use_mask = if self.mask_feather.is_some() {
            if self.mask_active { 1.0f32 } else { 0.0 }
        } else if mesh.mask_polygon.len() >= 3 {
            1.0f32
        } else {
            0.0
        };
        let feather = self.mask_feather.unwrap_or(mesh.mask_feather).max(1e-5);
        let u = [use_mask, feather, SDF_SIZE as f32, 0.0];
        let mut b = [0u8; 16];
        for (i, f) in u.iter().enumerate() {
            b[i * 4..(i + 1) * 4].copy_from_slice(&f.to_le_bytes());
        }
        queue.write_buffer(&self.mask_uniform, 0, &b);

        let bg = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("warp bg"),
            layout: &self.bind_layout,
            entries: &[
                wgpu::BindGroupEntry {
                    binding: 0,
                    resource: wgpu::BindingResource::TextureView(scene),
                },
                wgpu::BindGroupEntry {
                    binding: 1,
                    resource: wgpu::BindingResource::Sampler(&self.sampler_scene),
                },
                wgpu::BindGroupEntry {
                    binding: 2,
                    resource: wgpu::BindingResource::TextureView(&self.sdf_view),
                },
                wgpu::BindGroupEntry {
                    binding: 3,
                    resource: self.mask_uniform.as_entire_binding(),
                },
            ],
        });

        let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
            label: Some("warp pass"),
            color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                view: dst,
                depth_slice: None,
                resolve_target: None,
                ops: wgpu::Operations {
                    load,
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
        pass.set_index_buffer(self.index_buffer.slice(..), wgpu::IndexFormat::Uint32);
        pass.draw_indexed(0..self.index_count, 0, 0..1);
    }
}

fn upload_mesh(
    device: &wgpu::Device,
    v: &[WarpVertex],
    idx: &[u32],
) -> (wgpu::Buffer, wgpu::Buffer, u32) {
    let vb = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
        label: Some("warp vb"),
        contents: verts_as_bytes(v),
        usage: wgpu::BufferUsages::VERTEX,
    });
    let ib_bytes: &[u8] = unsafe {
        std::slice::from_raw_parts(idx.as_ptr().cast::<u8>(), std::mem::size_of_val(idx))
    };
    let ib = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
        label: Some("warp ib"),
        contents: ib_bytes,
        usage: wgpu::BufferUsages::INDEX,
    });
    (vb, ib, idx.len() as u32)
}

fn empty_mesh_and_dummy_sdf(
    device: &wgpu::Device,
) -> (
    wgpu::Buffer,
    wgpu::Buffer,
    u32,
    wgpu::Texture,
    wgpu::TextureView,
) {
    let mesh = crate::project::schema::WarpMesh::identity();
    let (v, idx) = build_warp_vertices(&mesh, 1);
    let (vb, ib, ic) = upload_mesh(device, &v, &idx);
    let tex = device.create_texture(&wgpu::TextureDescriptor {
        label: Some("dummy sdf"),
        size: wgpu::Extent3d {
            width: 1,
            height: 1,
            depth_or_array_layers: 1,
        },
        mip_level_count: 1,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format: wgpu::TextureFormat::R32Float,
        usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
        view_formats: &[],
    });
    let tv = tex.create_view(&wgpu::TextureViewDescriptor::default());
    (vb, ib, ic, tex, tv)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn homography_round_trip() {
        let src = [[0f32, 0.], [1., 0.], [1., 1.], [0., 1.]];
        let dst = [[0.1, 0.05], [0.95, 0.0], [0.9, 0.95], [0.05, 0.85]];
        let h = solve_homography(src, dst).expect("solve");
        let inv = h.inverse();
        for i in 0..4 {
            let p = inv * Vec3::new(dst[i][0], dst[i][1], 1.0);
            let u = p.x / p.z;
            let v = p.y / p.z;
            assert!(
                (u - src[i][0]).abs() < 1e-4 && (v - src[i][1]).abs() < 1e-4,
                "corner {i}: got ({u},{v}) want {:?}",
                src[i]
            );
        }
    }

    /// P7.3.2 — CPU backward-compat invariant: all-None-handle BezierMesh
    /// produces the same vertex positions as the equivalent WarpMesh.
    ///
    /// This is the prerequisite for the GPU golden test (gpu-tests feature).
    /// If this CPU test fails, the tessellation algorithm is wrong — fix it
    /// before running the GPU test.
    #[test]
    fn bezier_all_none_handles_matches_bilinear() {
        use crate::project::schema::{BezierMesh, WarpMesh};

        // Build a non-trivial 2×2 WarpMesh.
        let warp = WarpMesh {
            rows: 2,
            cols: 2,
            grid: vec![
                vec![[0.1, 0.1], [0.5, 0.05], [0.9, 0.1]],
                vec![[0.05, 0.5], [0.5, 0.5], [0.95, 0.5]],
                vec![[0.1, 0.9], [0.5, 0.95], [0.9, 0.9]],
            ],
            mask_polygon: Vec::new(),
            mask_feather: 0.02,
            zone_role: None,
            unknown_zone_role_raw: None,
        };

        // Convert to BezierMesh with all handles None.
        let bm = BezierMesh::from_warp_mesh(&warp);
        assert!(
            bm.handles_h.iter().flatten().all(|h| h.is_none()),
            "from_warp_mesh must produce all-None handles_h"
        );
        assert!(
            bm.handles_v.iter().flatten().all(|h| h.is_none()),
            "from_warp_mesh must produce all-None handles_v"
        );

        // Tessellate both at the same subdivision.
        let sub = 4u32;
        let (v_bilinear, idx_bilinear) = build_warp_vertices(&warp, sub);
        let (v_bezier, idx_bezier) = build_bezier_vertices(&bm, sub);

        assert_eq!(
            v_bilinear.len(),
            v_bezier.len(),
            "vertex count must match: bilinear={} bezier={}",
            v_bilinear.len(),
            v_bezier.len()
        );
        assert_eq!(
            idx_bilinear.len(),
            idx_bezier.len(),
            "index count must match"
        );

        // Compare clip positions and UV coordinates.
        for (i, (vb, vz)) in v_bilinear.iter().zip(v_bezier.iter()).enumerate() {
            let dx = (vb.pos_clip[0] - vz.pos_clip[0]).abs();
            let dy = (vb.pos_clip[1] - vz.pos_clip[1]).abs();
            assert!(
                dx < 1e-4 && dy < 1e-4,
                "vertex {i}: bilinear=({:.6},{:.6}) bezier=({:.6},{:.6}) delta=({dx:.2e},{dy:.2e})",
                vb.pos_clip[0],
                vb.pos_clip[1],
                vz.pos_clip[0],
                vz.pos_clip[1],
            );
            let du = (vb.src_uv[0] - vz.src_uv[0]).abs();
            let dv = (vb.src_uv[1] - vz.src_uv[1]).abs();
            assert!(
                du < 1e-4 && dv < 1e-4,
                "vertex {i} UV mismatch: bilinear=({:.6},{:.6}) bezier=({:.6},{:.6})",
                vb.src_uv[0],
                vb.src_uv[1],
                vz.src_uv[0],
                vz.src_uv[1],
            );
        }
    }

    // ── 007-T3.1c: the mask graph drives the render ─────────────────────

    fn layer_with_graph(
        graph: Option<crate::project::schema::MaskGraph>,
    ) -> crate::project::schema::LayerConfig {
        let mut layer =
            crate::project::schema::layer_from_image_path("l1", std::path::PathBuf::from("a.png"));
        layer.bezier_mesh = Some(BezierMesh::from_grid(&layer.warp));
        layer.mask_graph = graph;
        layer
    }

    /// The identity graph `migrate_v10_to_v11` wrote onto every unmasked
    /// layer in the show must NOT arm the mask — otherwise wiring the
    /// graph into the render path would blank the whole project.
    #[test]
    fn an_identity_mask_graph_is_inactive() {
        use crate::project::schema::MaskGraph;
        assert!(!WarpRenderer::mask_graph_is_active(&MaskGraph::identity()));
        assert!(!WarpRenderer::mask_graph_is_active(&MaskGraph {
            nodes: vec![]
        }));
        assert!(WarpRenderer::mask_graph_is_active(
            &MaskGraph::from_polygon(vec![[0.1, 0.1], [0.9, 0.1], [0.9, 0.9]], 0.02)
        ));
    }

    /// 007-T3.1c — a `Subtract` node carves a hole that the **render
    /// path** sees. Before this, `sync_from_layer` always baked
    /// `bake_polygon_sdf(mesh.mask_polygon, …)`, so the mask-graph
    /// editor's nodes were stage-only decoration.
    #[test]
    fn a_subtract_node_reaches_the_render_sdf() {
        use crate::project::schema::{MaskGraph, MaskNode};
        let size = 64;
        // Base covers the whole frame; the subtracted square sits dead centre.
        let graph = MaskGraph {
            nodes: vec![
                MaskNode::Subtract { base: 1, sub: 2 },
                MaskNode::Polygon {
                    points: vec![[0.0, 0.0], [1.0, 0.0], [1.0, 1.0], [0.0, 1.0]],
                    feather: 0.02,
                },
                MaskNode::Polygon {
                    points: vec![[0.4, 0.4], [0.6, 0.4], [0.6, 0.6], [0.4, 0.6]],
                    feather: 0.02,
                },
            ],
        };
        let layer = layer_with_graph(Some(graph));
        let field = layer_mask_sdf(&layer, size);

        let sample = |x: f32, y: f32| -> f32 {
            let tx = ((x * size as f32) as usize).min(size - 1);
            let ty = ((y * size as f32) as usize).min(size - 1);
            field[ty * size + tx]
        };
        assert!(
            sample(0.5, 0.5) > 0.0,
            "the subtracted region must read as OUTSIDE (positive), got {}",
            sample(0.5, 0.5)
        );
        assert!(
            sample(0.1, 0.1) < 0.0,
            "outside the hole but inside the base must stay INSIDE (negative), got {}",
            sample(0.1, 0.1)
        );
    }

    /// A layer with no graph keeps the legacy polygon path bit-for-bit.
    #[test]
    fn a_graphless_layer_still_bakes_its_legacy_polygon() {
        let mut layer = layer_with_graph(None);
        let poly = vec![[0.2, 0.2], [0.8, 0.2], [0.8, 0.8], [0.2, 0.8]];
        layer.bezier_mesh.as_mut().unwrap().mask_polygon = poly.clone();
        let via_layer = layer_mask_sdf(&layer, 32);
        let direct = crate::render::sdf::bake_polygon_sdf(&poly, 32);
        assert_eq!(via_layer, direct);
    }

    /// 007-T3.1 — the geometry hash must react to a *vertical* tangent
    /// drag. The pre-007-T3.1 hash covered `handles_h` only, so bowing an
    /// edge with a vertical handle left the stale vertex buffer bound.
    #[test]
    fn the_bezier_geometry_hash_covers_both_handle_grids() {
        let base = BezierMesh::identity(1, 1);
        let h0 = bezier_geometry_hash(&base);
        let mut with_v = base.clone();
        with_v.handles_v[0][0] = Some([0.05, 0.3]);
        assert_ne!(h0, bezier_geometry_hash(&with_v));
        let mut with_h = base.clone();
        with_h.handles_h[0][0] = Some([0.3, 0.05]);
        assert_ne!(h0, bezier_geometry_hash(&with_h));
    }
}
