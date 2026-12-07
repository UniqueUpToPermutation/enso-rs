# Asset graphs: generating content

Status: **step 1 built (textures)**; meshes, scenes and mixing them still
to come.

## The brief (owner, 2026-12-07)

> I want to expand the scope of the material editor to create a
> programmatic content creator. The content creator will be able to
> create textures, meshes, materials, scenes, etc. Probably the majority
> of my game will be based around procedurally generated things. Graphs
> for textures and meshes look very much similar to graphs for shaders
> and they can all be intermingled, but obviously the compiler needs to
> separate out actual build targets (e.g., shaders, textures, meshes,
> scenes) and build each to its own artifact in the content output
> directory. Let's begin with textures [...] some can be shared with the
> shader editor, e.g., uv input, etc. [...] it should still be possible
> to use imported textures [...] everything asset related (textures,
> meshes, etc.) is organized as an asset generation graph. And every
> asset generation graph will spit out its generated assets into an
> asset folder. Furthermore, the content system should be smart and
> avoid duplicates like it does for the shader generation system. If two
> things generate the same mesh, there should only be one output.

## One graph format, a domain per target

A material, a texture graph (and later a mesh or scene graph) are one
file format: the material graph's (materials.md): `[parameters]`,
`[nodes]`, `[output]`, `[layout]`, `[comments]`, the same ops, the same
function files. **`domain` says what it builds** (`graph::Domain`):

| domain | file | builds | output |
|---|---|---|---|
| `mesh`, `skinned`, `sky`, `sprite`, `text` | `.material.toml` | a material (a shader for that pass) | `@shaders/<key>.shader` + the material |
| `texture` | `.texture.toml` | a texture, baked | `@textures/<key>.ktx2` + a redirect |

The file's suffix picks the importer (one per asset type: the
`TextureImporter` takes pictures and texture graphs alike, so a texture
has one loader). A domain in the wrong file is an error naming the
right one; keys belong to their domain (`blend` in a texture graph, or
`size` in a material, is an error).

## Textures (step 1, built)

```toml
# textures/cobbles.texture.toml
domain = "texture"
size = 256            # or [width, height]; at most 4096
srgb = true           # colour (default); false for data: normals, masks
mips = true           # the smaller levels (default)

[parameters]
stones = { type = "f32", default = 6.0 }

[nodes]
cells = { op = "engine:functions/voronoi", p = { op = "mul", a = "uv", b = "stones" } }

[output]
color = { op = "vec3", x = "cells.edge", y = "cells.edge", z = "cells.edge" }
```

- **What a texture has:** the stage inputs `uv` (0..1, (0, 0) the
  top-left texel's corner), `pixel` (the texel's centre, in texels) and
  `texture_size`. Outputs `color` (vec3, or vec4 with alpha) and
  `opacity`. Anything else (`world_normal`, `time`, lights) is refused,
  naming what it has; so is `sample` (a texture graph can't read
  textures yet).
- **Baked on the CPU** (`graph::bake`: the compiled graph run by the
  evaluator once per texel, rows in parallel with rayon), not on the GPU:
  the same graph gives the same bytes on every machine, which is what
  lets one file serve every graph that makes it, and the content builder
  needs no GPU. ~0.35 s for 512² of four octaves of noise (enso-asset is
  `opt-level = 3` in dev builds; ~3 s without).
- **Colours are linear**, as a material's: an sRGB texture stores them
  encoded, so a shader sampling it gets the value back.
- **No duplicates:** the texels go to `@textures/<key>.ktx2`, keyed by
  what the graph computes (its canonical text: names and layout don't
  count), its parameters' values and its settings (`texture::bake_key`).
  The graph's own output is a **redirect** (`enso-redirect
  @textures/<key>.ktx2`), which every loader follows. The build's shared
  outputs (materials.md M14–M16) do the rest: written once, deleted
  when nothing names them.
- **Pictures still work** as before; a material's texture parameter
  names either (`default = "textures/cobbles.texture.toml"`).
- **The inspector** opens `.texture.toml` as it does a material: the
  graph, blocks, Bindings, errors. Its live preview bakes the texture and
  shows it on a card; a value set in Bindings bakes it again at once.

### Built-in functions (shared with materials)

In `crates/enso-asset/content/functions/`, tested by value
(`tests/builtins.rs`) and as WGSL (enso-visual `tests/material_wgsl.rs`):
`checker`, `tile` (each tile's uv and cell), `bricks` (brick/mortar,
cell, uv), `disc`, `hash2`, `fbm` (five octaves of `noise`, `gain`,
`lacunarity`), `voronoi` (distance, edge, id per cell; `jitter`), and the
earlier `noise`, `hash`, `remap`, `rotate_uv`. A graph has no loops, so
`fbm` and `voronoi` are written out.

## Next steps (proposed)

1. **Meshes** (`.mesh.toml` graphs: today's primitives become ops; a
   graph of points, displacement by a texture function, instancing),
   deduplicated as textures are (`@meshes/<key>.mesh`).
2. **Intermingling:** a material calling a texture graph (baked at
   build time, a texture slot at run time); a mesh graph sampling one;
   a scene placing generated meshes. The build splits a graph into its
   targets by domain and orders them (a bake before what reads it).
3. **Scenes** generated by graphs.
4. **Texture graphs reading textures** (`sample` on the CPU), tileable
   noise, and faster baking if it needs it (the evaluator allocates per
   texel).
5. **GPU dedupe:** two graphs making the same texture load it twice
   today (the registry is by path); a load by the redirect's target
   would share it.
