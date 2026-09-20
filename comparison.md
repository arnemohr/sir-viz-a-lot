# rmap vs Ghost Arcade Community

## What GAC is

Web stack (Svelte 5 / Three.js / Electron), AGPL-3.0, forked from a paid "Pro" codebase. ~1000 files. Single creator (Justin Wood). Aimed at the maximalist live-VJ / shader-playground audience.

## On the two axes you asked about

### Layers

| | rmap | GAC |
|---|---|---|
| Source types | 5: `Svg`, `Image`, `Video`, `FxLayer` (procedural, mask SDF), `Ndi` (scaffold) | 11: shader, video, image, 3D model, point cloud, Gaussian splat, SVG, lines, text, light painting, Three.js scene |
| Composition model | Linear stack, per-layer effect chain, Treatment (pre-FX) + Effects + Warp | Per-layer + per-clip effects, layer-sequencer, VJ clip launcher on top |
| Mask-driven FX | First-class direction (Anchor B in roadmap) — SDF gradient → particle field; only `mask_edge_ripple_wash` is shipped today | No equivalent concept — masks are visibility shapes, not boundary fields |

GAC's surface is dramatically wider — Gaussian splats and point clouds in particular are things rmap has no plan to add. But rmap's *mask-as-field* idea (use the SDF as boundary, source, and vector field for an FX layer) isn't in GAC's model at all. The two are diverging, not converging.

### Effects / shaders

| | rmap | GAC |
|---|---|---|
| Built-in post-fx | 4 real (`Color`, `Blur`, `Transform`, `External`) + `Tint` stub | 81 curated, 16 categories — color, stylize, blur, distort, keying, light/glow, atmosphere, 3D, depth, feedback, trails… |
| Pre-fx "treatments" | 6 (`tone_map`, `blur_mask`, `luminance_reveal`, `texture_overlay`, `palette_extract`, `collage`) | Conceptually folded into per-layer effect chain |
| FX-layer presets | 1 (`mask_edge_ripple_wash`) | n/a — they go via shader layer |
| Shader runtime | ~25 hand-written WGSL files, naga-validated at `cargo build` | ISF v2 — 700+ `.fs` files in `ISF/` + `geometric-shader-pack/` + `public/ISF/`, live in-browser editor, cloud sync |
| Audio reactivity | Cargo-gated, not wired through FX params | FFT bands + onsets feed any param, system audio or mic |
| Extensibility | `Effect::External` registry hook (empty) | ISF playground is the extensibility path; users author their own |

On raw effect/shader count: GAC has ~20× the surface. On effect *quality* it's harder to judge from a tree listing — many ISF entries are visual gimmicks (matrix rain, ASCII, braille) that work fine but aren't deep. rmap's `Color` / `Blur` / `Transform` are deliberate primitives but the catalogue past those is small and there's no operator-facing way to add more.

## Honest assessment

**Where GAC pulls ahead, by a lot:**
- Effect/shader catalog breadth — not even close
- ISF playground for in-app shader authoring + cloud library
- Layer-type richness (point cloud, splat, 3D model, Three.js scene)
- Audio reactivity wired into params
- MIDI Learn, mobile companion, output recording, dual-deck VJ, A/B crossfader (Pro)
- Cross-platform out of the box

**Where rmap is making a different bet that GAC isn't competing for:**
- *Single-projector, single-machine, photo-driven scene composition* — explicit non-goal of generic media-server breadth (`specs/roadmap.md` §1)
- *Projection + DMX/Art-Net light as one scene* — GAC has a "light painting" layer but no Art-Net story; rmap's Phase 5 makes Blackout / Go-live / Cue / BPM fan out to both surfaces in the same frame
- *Mask-as-field FX layers* — particles whose motion is driven by the mask's SDF gradient. This is novel and not present in GAC
- *Show-day reliability machinery* — `panic_restore` frame wrapper, `IOPMAssertion` sleep prevention, atomic temp-file project saves, project audit (e.g. `ZeroScale` detection), release-show profile (LTO, `panic=abort`, stripped). GAC ships unsigned Electron binaries with a SmartScreen warning.
- *Typed `Mutation` / `ReverseStorage` undo with proptest round-trip* — a level of state-correctness discipline that's the opposite of an Electron VJ codebase optimising for surface area

**Where rmap is genuinely behind regardless of strategy:**
- No user-facing way to author or paste in shaders. The `External` registry exists but is empty. Even within the "narrow target" framing, operators will hit this wall.
- The effect catalog past Color / Blur / Transform is essentially empty. The `Tint` variant is in the schema but has no pipeline (`Effect::Tint is not yet implemented`). For a v0.4-class tool that's defensible; for one that wants to be visually distinctive it's the thing to fix next.
- Audio reactivity is gated and unwired. For a "live show" tool that's a real gap, not a strategic choice.
- No mobile / companion control surface and no MIDI Learn polish in `src/controls/` (only basic source poll).
- Single shipped FX preset means Anchor B is still ~10% built — the *strategic differentiator* hasn't actually shipped yet.

## TL;DR

GAC wins decisively on raw breadth — 81 effects, 700+ ISF shaders, 11 layer types, audio reactivity, ISF playground, multi-platform. If you scored both on a media-server feature checklist, GAC is two orders of magnitude ahead.

rmap is not trying to win that checklist; the roadmap says so out loud. The bet is: *fewer, more coherent primitives + mask-shaped GPU effects + projection-plus-light as one surface + show-day reliability that an Electron tool can't credibly match*. That bet is mostly **unproven in the current code**: the mask-FX anchor has one preset, the effect chain has three real variants, the light-as-one-scene story is roadmap text. Once those land, the comparison stops being "rmap is the tiny one" and becomes "different category." Until then, an honest reading is that rmap looks under-equipped against GAC unless you already buy the framing.

The right next things, in priority order if you want to make the comparison fair:

1. Ship more FX-layer presets so Anchor B is real.
2. Wire audio reactivity into modulators.
3. Build out the post-FX catalog beyond Color / Blur / Transform (or expose `External` to operators via a manifest).
4. Decide whether you want any kind of user-authored shader path — even just "paste WGSL, naga-validate, hot-reload" would close most of the ISF gap for a focused tool.
