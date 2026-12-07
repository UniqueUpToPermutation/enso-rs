# Asset graphs: generating content

Status: **step 1 built (textures, a texture at a time)**; meshes, scenes and mixing them still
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

**A texture at a time** (owner, 2026-12-07: "can we have texture graphs
operate on the scale of textures, rather than pixels? Blocks that take in
textures will spit out other textures"). Every node of a texture graph is
a block that makes a texture (one per output) from the textures its
inputs name: Substance's model, not a shader's.

```toml
# textures/rock_normal.texture.toml
domain = "texture"
size = 256            # the graph's size: its output's; or [width, height]; at most 4096
srgb = false          # colour (default true); false for data: normals, masks
mips = true           # the smaller levels (default)

[parameters]
strength = { type = "f32", default = 0.12 }
photo    = { type = "texture", default = "textures/photo.png" }   # a picture, as an input

[nodes]
cells  = { op = "engine:functions/voronoi", p = { op = "mul", a = "uv", b = 5.0 } }
height = { op = "smoothstep", low = 0.0, high = 0.3, x = "cells.edge", resolution = "graph/2" }
soft   = { op = "blur", x = "height", radius = 0.006 }
normal = { op = "height_normal", height = "soft", strength = "strength" }

[output]
color = "normal"
```

The owner's choices (2026-12-07):

- **Texel-wise ops and pixel nodes stay.** `add`, `mix`, `smoothstep`
  ... take textures (or numbers) and run once per texel of their node's
  texture; a function (`engine:functions/fbm`, a project's) runs once per
  texel over its input textures and gives a texture per output
  (Substance's *pixel processor*). Beside them, **whole-texture ops**:
  - `lookup { x, uv }`: x's texture read at `uv` (smoothly, wrapping), not
    where the texel is: move, tile, turn, warp;
  - `blur { x, radius }`: a Gaussian, radius a part of the size, wrapping;
  - `autolevels { x }`: each channel stretched to 0..1;
  - `height_normal { height, strength }`: a normal map (0..1, green up);
  - `sample { texture, uv }` on a texture parameter: **a picture as an
    input** (decoded from sRGB to linear).
  They're refused in a material and in a function (a texture graph runs
  a function per texel): "works on whole textures".
- **Each node has its own resolution** (`resolution` on the node):
  `256`, `[512, 256]`, or relative: `"input"` (its first texture input's;
  the default, the graph's size when it reads none), `"graph"`, scaled
  (`"input/2"`, `"graph*2"`). An input of another size is read smoothly
  where the texel is (bilinear, wrapping); the output is the graph's
  `size`. Only a texture graph's nodes have one.

How it's built (agent's choices):

- **Planned, then blocks** (`graph::plan_bake` → `BakePlan`): the graph is
  checked as a material is (types, references, functions), then planned
  from the output: each node's kind, its inputs' sources (a number or
  parameter value, `uv`/`pixel`/`texture_size`, another node's output and
  swizzle, a picture), its size. `BakePlan::workstream()` builds it as a
  phased workstream, `start` (Nothing) → `bake` (Parallel: a `BakeNode`
  per node, linked by what it reads, and `encode`) → `done`, so the nodes
  run side by side where the links allow (and each node's rows in
  parallel). The inspector's Blocks tab shows that workstream; each node
  of the graph names its block.
- **Per-texel work reuses the material evaluator:** a built-in op is
  `graph::apply_op`; a function call is compiled once per node as a
  texture graph of one call whose parameters are the inputs it's given
  (`free_outputs`: its outputs are the function's) and evaluated per texel
  with those parameters' slots set (`Point::uniforms`).
- **Fields are f32** (`Field`: a type per texel, 1–4 floats, rows
  top-down), so precision isn't lost between nodes; the output is
  quantised to 8-bit RGBA at the end (`Encode`).
- **The key is the plan's canonical text** (`BakePlan::key`): every
  node's op, inputs and size, numbered from the output (names don't
  count), a function by its compiled key, a picture by a hash of its
  texels, the settings and a bake version.
- **Baked on the CPU**, not the GPU: the same graph gives the same bytes
  on every machine, which is what lets one file serve every graph that
  makes it, and the content builder needs no GPU. ~0.6 s for 512² of four
  octaves of noise (enso-asset is `opt-level = 3` in dev builds).
- **Colours are linear**, as a material's: an sRGB texture stores them
  encoded, so a shader sampling it gets the value back.
- **No duplicates:** the texels go to `@textures/<key>.ktx2`; the graph's
  own output is a **redirect** (`enso-redirect @textures/<key>.ktx2`),
  which every loader follows. The build's shared outputs (materials.md
  M14–M16) do the rest: written once, deleted when nothing names them. A
  picture a graph reads is a dependency: changing it rebuilds the graph.
- **Pictures still work** as textures of their own; a material's texture
  parameter names either (`default = "textures/cobbles.texture.toml"`).
- **The inspector** opens `.texture.toml` as it does a material (graph,
  bake blocks, Bindings, errors). Its live preview bakes the texture and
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
4. **Tileable noise** (the noise functions don't wrap at the texture's
   edge, so a warp or blur shows a seam), more whole-texture ops (edge
   detect, distance, a gradient map, histogram), a node's own texture in
   the inspector (click a node, see what it made), and faster per-texel
   functions if needed (the evaluator allocates per texel).
5. **GPU dedupe:** two graphs making the same texture load it twice
   today (the registry is by path); a load by the redirect's target
   would share it.
