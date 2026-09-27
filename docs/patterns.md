# Writing patterns

A **pattern** is a generative field rmap renders full-frame into a Pattern
layer — the layer then goes through the normal Look chain, warp, mask and
composite, and LED strips on *Canvas sample* pick it up. rmap ships five
built-ins (`amber_swirl`, `noise_field`, `plasma`, `palette_orbit`, `bar_wander`,
`energy_swirl`); this page is for writing your own.

Spec: `specs/009-generative-patterns.md` (D5–D8). Code:
`src/render/patterns/` and `src/render/shaders/patterns/`.

## Quick start

1. `+ Add layer ▾ → Pattern… → New pattern file…` writes a commented
   template (`my_pattern_1.wgsl`) into the patterns folder and opens it in
   your default editor.
2. Save. rmap validates the file on a worker thread and, if it is good,
   swaps the pipeline between frames (well under a second). It then appears
   in the picker and in the Source inspector's pattern combo.
3. Save a mistake and nothing breaks: the layer keeps rendering its last
   good version, one toast names the problem, and the Source inspector
   shows the error with the line and column **in your file**.

The folder is `~/Library/Application Support/rmap/patterns/` (created on
first use; `RMAP_PATTERNS_DIR` overrides it). Every `*.wgsl` file in it is
one pattern. Sub-folders are not scanned.

**Reloads are frozen in GoLive and in the Perform workspace**: saves queue
("Reload queued" in the inspector) and apply when you go back to Build.

## The contract

A pattern file is **one WGSL function plus a manifest**:

```wgsl
// @pattern rings "Rings"
// @description Soft rings drifting outward.
// @param speed "Speed" 0 2 0.25 cyc/s
// @param rings "Rings" 1 12 4
// @palette amber

fn pattern(p: PatternIn) -> vec4<f32> {
    let v = fract(length(p.uv) * param(1u) - rmap.time * param(0u));
    return vec4<f32>(palette(v).rgb, 1.0);
}
```

rmap prepends a **prelude** (the uniform, the palette texture, the library
below) and appends the entry points. You never declare bindings:

- `fn pattern(p: PatternIn) -> vec4<f32>` must exist with exactly that
  signature.
- No `@group` / `@binding` / `var<uniform>` / `var<private>` globals, no
  `@vertex` / `@fragment` / `@compute` functions. (`const` and helper `fn`s
  are fine.)
- Don't redefine a library name (`palette`, `noise3`, `PI`, …) — that is a
  WGSL redefinition error.
- Return **premultiplied RGBA in linear light**. Alpha 1 = opaque layer.
  Never apply gamma: the output and every LED fixture (its *LED gamma*) do
  that.
- Stateless: you get time, not memory. The same inputs give the same pixel.

### Manifest

Line comments anywhere in the file (conventionally at the top):

| Line | Meaning |
|---|---|
| `// @pattern <id> "<Name>"` | Required. `id` is `A–Z a–z 0–9 _ -`; it is what shows store. Must not be a built-in's id (the built-in wins, the audit warns). Name the file `<id>.wgsl`. |
| `// @description <text>` | Picker / hover text. |
| `// @param <key> "<Label>" <min> <max> <default> [unit]` | Up to 16, in order. Param *i* (0-based, declaration order) is `param(iu)`. Values are clamped to `min..max`; a slider appears in the inspector. |
| `… [unit] choices=a\|b\|c` or `choices="Slow fade\|Hard cut"` | Makes the param a **combo** instead of a slider. Choice *k* is the value `min + k`, so `min`/`max`/`default` must be whole numbers and there must be exactly `max − min + 1` labels. `param(i)` receives the rounded value — compare with `== 2.0` or `u32(param(i))`. Example: `// @param sync "Sync" 0 4 0 choices="Free\|1 bar\|2 bars\|4 bars\|8 bars"`. |
| `// @palette <id>` | Default palette when the layer picks this pattern: `spectrum`, `ember`, `ice`, `forest`, `magenta_gold`, `ocean`, `sunset`, `mono_warm`, `amber`. The layer can override it. |

Manifest errors (missing `@pattern`, `min > max`, default out of range,
duplicate key, more than 16 params) report their line.

Every slider `@param` is **bindable** in the Source inspector (chip at the
end of the row: LFO, BPM, audio, OSC, MIDI; right-click the label to
MIDI-learn). The binding is resolved on the CPU each frame, clamped to
`min..max`, and arrives in `param(i)` like a slider value — your shader
never knows the difference. `rmap.time` is the show clock's *musical* time: it
stands still while the show clock is paused (`P`) and runs faster at a
speed above 1×, so a pattern that reads time only through `rmap.time`,
`rmap.beat_phase` and `rmap.bar_phase` pauses and scales for free.

## Inputs

`p: PatternIn` — per pixel:

| Field | Meaning |
|---|---|
| `p.uv` | Centred, aspect-correct stage coordinate: `(0, 0)` at the centre, the **longer** axis spans −0.5..0.5, **y down**. A circle is a circle on the wall. Same maths as the CPU `stage_uv`. |
| `p.pos` | Canvas position 0..1, y down. |
| `p.px`, `p.res` | Pixel coordinate (centres at .5) and target size in pixels. Resolution-dependent — prefer `uv`. |

`rmap` (the uniform) — per frame:

| Field | Meaning |
|---|---|
| `rmap.time` | Show-clock (musical) seconds, endless; pauses with `P`, scales with the clock speed. |
| `rmap.bpm`, `rmap.beat_phase`, `rmap.bar_phase`, `rmap.bar_index` | Tempo; phases are 0..1, `bar_index` counts bars (4/4). |
| `rmap.audio` | `vec4(low, mid, high, level)`, 0..1-ish; all 0 without audio. `audio_active()` is `true` while an audio input runs. |
| `rmap.seed` | The layer's seed (`u32`) — two layers on one pattern can differ. |
| `rmap.resolution`, `rmap.aspect` | Target size and width / height. |

## Library

| Function | Notes |
|---|---|
| `param(i: u32) -> f32` | The *i*-th `@param`. |
| `palette(t) -> vec4<f32>` | Clamped ramp: `t = 0` first stop, `t = 1` last (for intensity). Linear light. |
| `palette_wrap(t) -> vec4<f32>` | Wrapping cycle: `t` and `t + 1` are the same colour, no seam (for hue loops). |
| `phase(speed, sync) -> f32` | Loop position 0..1. `sync` 0 = free at `speed` loops/s; 1/2/3/4 = locked to 1/2/4/8 bars (ignores `speed`). |
| `polar(uv) -> vec2(r, theta)` | `theta` in (−π, π], on screen (y down). |
| `kaleido(theta, n: u32) -> f32` | Fold an angle into `n` mirrored wedges. |
| `soft_edge(x, width) -> f32` | Smooth step centred at 0.5; **exactly 0** below `0.5 − width/2` (true black gaps). |
| `smoothstep01(e0, e1, x)` | Plain smoothstep. |
| `noise3(p: vec3, seed: u32) -> f32` | Gradient noise −1..1, endless. |
| `fbm3(p: vec3, octaves: u32, seed: u32) -> f32` | Fractal sum, 1..6 octaves. Each octave costs one `noise3`. |
| `circle_noise(phase, radius, seed) -> f32` | Noise on a circle: loops exactly when `phase` goes 0 → 1. |
| `hash_u32(u32) -> u32`, `hash01(u32) -> f32` | Integer hash / 0..1. |
| `PI`, `TAU` | Constants. |

The library matches the CPU strip-effect library (`src/rig/effects/shared`)
number for number, so a pattern ported between the two looks the same.

## Recipes

- **Loop seamlessly** — read time only through `phase()` (or
  `circle_noise(phase(..), ..)`); then the frame at the end of a loop equals
  the first.
- **Lock to the music** — `phase(speed, 2.0)` loops every 2 bars; drive
  brightness / size with `rmap.audio.w` (level). Don't drive *speed* with
  audio: without accumulated phase, `time · speed(t)` jumps when `speed`
  changes (see `energy_swirl.wgsl`).
- **True black** — shape with `soft_edge` and a palette whose first stop is
  black (`amber`), so gaps send DMX 0 to the LEDs.
- **Two layers, one pattern** — each layer has its own params, palette and
  seed; use `rmap.seed` for variation.

## Errors and safety

- Every save is checked off the render thread: manifest → WGSL parse of
  prelude + your file → the contract check → full validation. Errors point
  at **your** line/column; an error the checker can't place in your file is
  reported as `contract: …`.
- The GPU pipeline is then built between frames inside a wgpu error scope.
  If the driver still rejects it, the layer keeps its last good pipeline.
- A show that uses a pattern not in the folder loads with an audit warning;
  the layer renders transparent (it keeps its place in the stack).
- A layer remembers a hash of the user pattern's source it was set up with.
  When the file changes, the audit and the Source inspector say so;
  **Accept current source** stores the new hash (undoable).
- Scene packs carry the user patterns their layers use, and importing one
  installs them (a different local file with the same id is kept).

## Performance

Each Pattern layer is one full-frame fragment pass at output resolution. On
a GPU with timestamp queries the Source inspector shows `GPU x.xx ms` for
the pattern (amber above the 2 ms budget). Rough costs at 1280×720 on an
M-series GPU: `noise_field` (3 octaves) ≈ 0.5 ms, the swirls ≈ 0.2 ms,
`plasma` ≈ 0.1 ms. `fbm3` octaves, loops and texture-free trig are where the
time goes.

## Porting from GLSL / Shadertoy / ISF

| GLSL / ISF | rmap WGSL |
|---|---|
| `void mainImage(out vec4 c, in vec2 fragCoord)` / ISF `main()` | `fn pattern(p: PatternIn) -> vec4<f32>` returning the colour |
| `fragCoord`, `iResolution` | `p.px`, `p.res` (y is **down** here, up in GLSL — flip with `p.res.y - p.px.y`, or better use `p.uv` and flip `uv.y`) |
| `fragCoord / iResolution.xy` | `p.pos` (y down) |
| `iTime` / ISF `TIME` | `rmap.time` |
| ISF `INPUTS` / Shadertoy uniforms | `// @param` lines + `param(iu)` (floats only, ≤ 16) |
| `vec3`, `vec2`, `mat2` | `vec3<f32>`, `vec2<f32>`, `mat2x2<f32>` |
| `float x = 1.;` | `let x = 1.0;` (immutable) or `var x = 1.0;` |
| `mix`, `fract`, `smoothstep`, `clamp`, `mod(a, b)` | same, except `mod` → `rem_euclid(a, b)` (GLSL `mod` floors; WGSL `%` truncates) |
| `atan(y, x)` | `atan2(y, x)` |
| `texture(iChannel0, uv)` | not available — no input textures; use `palette()` / noise |
| `for (int i = 0; i < N; i++)` | `for (var i = 0; i < N; i = i + 1)` (or `i++`) |
| ternary `a ? b : c` | `select(c, b, a)` (note the order) |
| implicit int → float | explicit: `f32(i)` |
| output in sRGB (most Shadertoys) | rmap expects **linear**: a shader tuned by eye on Shadertoy looks darker/more saturated here. Roughly `pow(col, vec3(2.2))` before returning, or retune; palette colours are already right. |

What does not port: multipass buffers / feedback (patterns are stateless —
use the Look chain's Feedback node on the layer instead), input images and
audio textures (use `rmap.audio`), mouse input, ISF `IMPORTED` / `PASSES`,
and integer / bool / colour / point params (floats only for now; choice
params are Phase 5).
