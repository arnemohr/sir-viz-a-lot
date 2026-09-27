// rmap pattern entry points (spec 009 D5) — appended after every pattern
// file. Fixed for every pattern: a fullscreen triangle and a fragment stage
// that builds `PatternIn` and calls the author's `pattern()`.

struct PatternVsOut {
    @builtin(position) clip: vec4<f32>,
};

@vertex
fn vs_main(@builtin(vertex_index) vi: u32) -> PatternVsOut {
    // (−1,−1), (3,−1), (−1,3): one triangle covering the viewport.
    let x = f32((vi << 1u) & 2u) * 2.0 - 1.0;
    let y = f32(vi & 2u) * 2.0 - 1.0;
    var out: PatternVsOut;
    out.clip = vec4<f32>(x, y, 0.0, 1.0);
    return out;
}

@fragment
fn fs_main(in: PatternVsOut) -> @location(0) vec4<f32> {
    let res = max(rmap.resolution, vec2<f32>(1.0, 1.0));
    var p: PatternIn;
    // Framebuffer coordinates: origin top-left, y down, pixel centres at .5.
    p.px = in.clip.xy;
    p.res = res;
    p.pos = in.clip.xy / res;
    p.uv = stage_uv(p.pos, rmap.aspect);
    return pattern(p);
}
