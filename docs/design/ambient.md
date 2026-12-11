# Design: ambient light (and the environment BRDF table)

Status: **built** (2026-12-11). Owner: "Let's implement ambient, but we
should do it correctly for Cook Torrance."

Before this, the engine had no ambient light: the shading functions added
up the `Light`s only, so whatever no light reached was black, and
materials that didn't want that hard-coded a floor of their own (the glTF
material's `0.2 · albedo · occlusion`, some examples' "0.2 ambient").

## Decisions (owner, 2026-12-11)

1. **Ambient is uniform light from every direction**, set by the scene,
   and shaded correctly by `cook_torrance`: its specular share through
   the environment BRDF table, the rest diffused.
2. **The table is baked offline and checked in** (option 3 of three: not
   baked at startup, not built as content): `cargo xtask env-brdf` writes
   it, the program compiles it in (`include_bytes!`), a test bakes texels
   again and compares.

## 1. The maths

A surface lit by radiance `L` from every direction alike sends back
`L · ∫ f(l, v) (n·l) dl` over the hemisphere: `L` times the BRDF's
*directional albedo* at the view. Two parts:

- **The highlight (GGX, Smith, Schlick).** Its albedo depends on `n·v`
  and roughness and, through Schlick's Fresnel `F0 + (1 − F0)(1 − v·h)⁵`,
  linearly on `F0`: it is `F0 · a + b`, with `a` and `b` integrals of the
  BRDF without its Fresnel, weighted by `1 − (1 − v·h)⁵` and `(1 − v·h)⁵`.
  `a` and `b` are the **environment BRDF table**: two numbers per
  (`n·v`, roughness), Karis's split sum ("Real Shading in Unreal Engine
  4", 2013). For light that's the same everywhere the split sum isn't an
  approximation: the "prefiltered environment" is `L` itself.
- **The diffuse part.** Lambert's albedo is the base colour, at any
  angle. What the highlight reflects isn't also diffused: the direct
  lights weigh the diffuse by `1 − F(v·h)`, which has no single value over
  the hemisphere; its counterpart for light from everywhere is `1 − E`,
  `E = F0 · a + b` (Fdez-Agüera, "A Multiple-Scattering Microfacet Model
  for Real-Time Image-Based Lighting", 2019). The same table, so one
  table serves both.

So `cook_torrance` adds, per pixel:

```
E       = F0 · a + b                     (a, b = okami_env_brdf(n·v, roughness))
ambient = L · occlusion · (diffuse · (1 − E) + E)
```

**Units.** The shading functions are scaled by π (a light of intensity 1
meeting a white diffuse surface head-on makes it 1), and so is ambient:
an `Ambient` of intensity 1 lights a white diffuse surface to 1. No π
appears anywhere.

**The table's G.** Smith with Schlick-GGX, `k = alpha / 2` (`alpha =
roughness²`): Karis's remapping for image-based light. The direct lights
keep `(roughness + 1)² / 8`, his remapping for a light from one point. D is
the direct lights' GGX, so the table follows `cook_torrance`.

## 2. The table

- **`okami_asset::env_brdf`**: `bake.rs` (plain `std`, no dependencies,
  so xtask includes the same file by `#[path]` and stays free of
  dependencies), the file `env_brdf.rg16f`, `bytes()`, `texel(x, y)` and
  `lookup(n_dot_v, roughness)` (bilinear between texel centres, clamped:
  as the GPU's sampler).
- **128 × 128 texels**, `n·v` across, roughness down, each value at its
  texel's centre (`(i + 0.5) / 128`); two 16-bit floats each (wgpu's
  `Rg16Float`, 64 KiB). 1024 Hammersley samples a texel, importance
  sampled from GGX: deterministic, 0.4 s to bake.
- **Checked:** the file is the bake (texels baked again in a test, 1e-3);
  nothing reflects more than arrives, a smooth dielectric seen head-on
  reflects F0, a grazing view most; and (once, by hand) the bake against
  a brute-force integral over the hemisphere, which agrees to 0.002.
- **Why okami-asset:** the graph evaluator (the CPU's version of a
  material, used by the built-in functions' tests) has to compute
  `env_brdf` too, and okami-visual depends on okami-asset, not the other
  way round.

## 3. The engine

- **`Ambient { color, intensity }`** (okami-visual, beside `Light`): a
  scene component in `RenderSet`, `[entity.Ambient]` in scene files. The
  scene's first is used; none, no ambient. Default: white, 0.2. Not a
  `Light` kind: it has no direction, casts no shadows and isn't one of the
  lights the loop runs over.
- **Group 0:** the ambient (colour × intensity) in `OkamiLights`'s first
  16 bytes, where the count's padding was (`ambient: vec3<f32>, count:
  u32`: the size doesn't change); the table at binding 5, a filtering,
  clamping sampler at 6, both made once in `RenderContext::new`. Shaders
  get `okami_ambient() -> vec3<f32>` and `okami_env_brdf(n_dot_v,
  roughness) -> vec2<f32>`.
- **Graph ops:** `ambient` (a stage value, every shader domain; not a
  texture's) and `env_brdf` (two `f32`s: a `vec2`).
- **Shading functions:** each takes `occlusion` (default 1: darkens the
  ambient only; the lights cast shadows of their own).
  - `cook_torrance`: the formula above.
  - `lambert`: `base_color · (lights + ambient · occlusion)`.
  - `blinn_phong`: its diffuse part only (its highlight has no sound
    counterpart for light from everywhere).
- **The glTF material** passes its occlusion map to `cook_torrance` and
  lost its own `0.2 · albedo`; the chess scene has an `Ambient` instead.
- **The `lights` example's `ridged` function** starts its light loop from
  `ambient` instead of a fixed 2%; its scene's sun has an `Ambient` of
  0.02 (the same picture).
- **Previews:** the generator preview's stand-in scenes and thumbnails of
  scenes without lights get the default `Ambient` (thumbnails' `VERSION`
  went to 3).
- **The `ambient` example** (okami-visual): balls by roughness, gold metal
  and red plastic, under ambient light alone; its test checks every
  ball's middle (`n·v` = 1) against the table, to 4/255 (it fails with
  the table's coordinates swapped).

## 4. Later

- **Energy lost at high roughness.** Single-scattering GGX drops the light
  that bounces between facets: a rough metal seen head-on returns about
  31% under uniform light. Kulla and Conty's compensation (2017) would
  add a third channel to the same table.
- **Hemisphere ambient** (a sky colour and a ground colour), then
  **ambient from the sky's own material** (irradiance and a prefiltered
  environment): the specular part would then need the reflected
  direction; the table stays as it is.
- **Specular occlusion** (occlusion is applied to the highlight's share
  as to the diffuse one, for now).
