# Design: scenes made of generators

**Status:** draft (2026-12-07), nothing built. Changes
[asset-graphs.md](asset-graphs.md) (generated assets stop being files of
their own) and builds on [scenes.md](scenes.md) (the scene format,
prefabs), [materials.md](materials.md) (the graph format, the compiler),
[scene-editor.md](scene-editor.md) (the editor) and the block platform.

## Owner's brief (2026-12-07)

> I want to change the design a little bit. I want a scene to contain a
> collection of generators (these will be graphs like the texture and
> shader graphs). Each generator creates a set of output assets,
> generators can reference the outputs of other generators as inputs. We
> won't have any stand alone generated textures / shaders / meshes, they
> will all be a part of a scene. Then, in my scene preview I should be
> able to see all of the generators, assets, and entities in my scene. We
> will use this pattern to create prefabs that the user will be able to
> place into levels.

## Decisions (owner)

G1. **A scene holds generators**: graphs like today's texture and
    material graphs, each making a set of named output assets (brief).
G2. **Generators read each other's outputs** as inputs (brief).
G3. **No standalone generated assets**: every generated texture, shader
    (material) and mesh belongs to a scene (brief).
G4. **The scene editor shows generators, assets and entities** (brief).
G5. **Prefabs are scenes made this way, placed into levels** (brief).
G6. **Generators are written inline in the scene file** (2026-12-07): a
    prefab is one self-contained file.
G7. **A generator may make assets of different kinds** (2026-12-07):
    textures, materials and meshes from one graph, from the start.
G8. **A scene may name another scene's outputs** (2026-12-07), by path
    and part: `prefabs/rock.scene.toml#rock.material`.
G9. **A placement may change a prefab's parameters** (2026-12-07):
    designed now, built after the first slices. Identical settings still
    share one generated asset.
G10. **References are `#generator.output`** (2026-12-07; another
    scene's: `<path>#generator.output`).
G11. **Generators that make entities come later** (2026-12-07).
G12. **Baked values reach a shader only as textures** (2026-12-07): a
    material that reads a baked node directly is an error saying to make
    it a texture output and sample it (§3). An automatic hidden texture
    may come later as a convenience.

## 1. Words

- **Generator:** one graph in a scene, under `[generators.<name>]`. The
  graph format is today's (`[parameters]`, `[nodes]`, `[layout]`,
  `[comments]`, the ops, function files), with typed **outputs**.
- **Output:** one asset a generator makes: a texture, a material or a
  mesh, named (`albedo`, `material`, `mesh`). Named from the scene as
  `#<generator>.<output>`, from elsewhere as
  `<scene path>#<generator>.<output>`.
- **Prefab:** a scene meant to be placed (`[entity.Prefab] scene = ...`,
  as today). Nothing in the file marks it: any scene can be placed.
- **Level:** a scene that places prefabs. Also nothing special.
- **Source asset:** what isn't generated: pictures, fonts, later glTF and
  sounds. These stay files of their own (G3 is about generated assets),
  as do **function files** (a library generators call, shared by every
  scene).

## 2. The file (Proposal)

```toml
# content/prefabs/rock.scene.toml

[parameters]                       # the scene's own (§6): what a placement may change
seed  = { type = "f32", default = 1.0 }
tint  = { type = "vec3", default = [0.42, 0.38, 0.33] }

# ---- one generator, three kinds of output (G7) -------------------------

[generators.rock]
size = 256                         # a texture output's default size, as today's graph's

[generators.rock.nodes]
cells = { op = "engine:functions/voronoi", p = { op = "mul", a = "uv", b = 5.0 }, jitter = "scene.seed" }
face  = { op = "smoothstep", low = 0.0, high = 0.3, x = "cells.edge" }
soft  = { op = "blur", x = "face", radius = 0.006 }
# Read by the material: compiled into its shader (§3).
texel = { op = "sample", texture = "albedo", uv = "uv" }
bump  = { op = "engine:functions/normal_from_map", texel = "bumps.rgb" }
bumps = { op = "sample", texture = "normal", uv = "uv" }
light = { op = "max", a = { op = "dot", a = "bump.normal", b = [0.37, 0.86, 0.28] }, b = 0.2 }

[generators.rock.outputs.albedo]   # a texture: baked
kind  = "texture"
value = { op = "mix", a = [0.08, 0.07, 0.06], b = "scene.tint", t = "face" }

[generators.rock.outputs.normal]
kind  = "texture"
srgb  = false
value = { op = "height_normal", height = "soft", strength = 0.12 }

[generators.rock.outputs.material] # a material: a shader for its domain
kind   = "material"
domain = "mesh"
color  = { op = "mul", a = "texel.rgb", b = "light" }

[generators.rock.outputs.mesh]     # a mesh: built
kind  = "mesh"
value = { op = "sphere", radius = 0.5, segments = 24, rings = 12 }

[generators.rock.layout]
cells = [0.0, 0.0]

# ---- entities, as today; generated assets named by part ----------------

[[entity]]
name = "rock"
[entity.MeshDraw]
mesh     = "#rock.mesh"
material = "#rock.material"
```

And a level placing it:

```toml
# content/levels/beach.scene.toml
[[entity]]
name = "rock 1"
[entity.Transform]
translation = [2.0, 0.0, -1.0]
[entity.Prefab]
scene = "prefabs/rock.scene.toml"
parameters = { seed = 4.0 }        # §6, built later (G9)

[[entity]]
name = "pier"
[entity.MeshDraw]
mesh     = "#pier.mesh"
material = "prefabs/rock.scene.toml#rock.material"   # another scene's output (G8)
```

- **`#` means "a part of a file"**, as `rock.texture.toml#normal` does
  today; `#rock.material` alone is a part of this file.
- **Inside a generator**, its own outputs are names like nodes
  (`texture = "albedo"` above), another generator's are
  `"#other.albedo"`, another scene's
  `"prefabs/stone.scene.toml#stone.albedo"`, and the scene's parameters
  `scene.<name>`.
- **A scene with no entities** is fine: a library of shared assets
  (`content/materials.scene.toml` holding the project's common
  materials).
- **Editing stays per table:** the graph editor writes a generator's
  `[layout]` and `[comments]` into its own table (`toml_edit`, as
  today), so the rest of the file keeps its formatting.

## 3. Mixing kinds in one generator (G7, Proposal)

One graph, three ways a value is computed:

| where a node's value is used | how it's made | today's |
|---|---|---|
| by a `texture` output (or by a node that is) | baked on the CPU, a texture at a time | texture graphs |
| by a `mesh` output | built on the CPU when the mesh is | `.mesh.toml` primitives |
| by a `material` output | compiled into its shader, per pixel or vertex | material graphs |

- **A node's stage is found from what reads it**, as a material's nodes
  get their stage (vertex or fragment) today. **Values cross from baking
  to a shader only as textures** (G12). A material
  reads a baked value by sampling a texture output (or a `texture`
  node), never by referring to a per-texel node directly. A node that
  both a texture output and a material read directly is an error that
  names both and suggests making it an output. This keeps every shader
  input explicit (a texture slot) and the build order plain.
- **Meshes can read baked textures** (displacement, vertex colours from
  a texture) through `sample` at build time; a material can read a mesh
  only through its vertices (as today).
- **The build splits a generator by output kind** and orders the parts:
  textures, then meshes (which may sample them), then materials (whose
  texture slots are bound to the baked outputs). The same split happens
  across generators: what's ordered is the outputs, so generators may
  read each other both ways as long as no output reads itself (a cycle
  is an error naming its path).

## 4. Building (Proposal)

- **The scene importer builds its generators** (G3): today's texture,
  material and mesh importers become the per-kind steps it runs.
  `.texture.toml`, `.material.toml` and `.mesh.toml` are no longer
  importers of their own (§8 says how the examples move).
- **No duplicates, as now:** each output's key is its canonical text
  (every node it reads, the outputs and parameter values it reads by
  their keys, not by names), so the same texture made by two generators,
  or two scenes, is one file. Outputs go to `@textures/<key>.ktx2`,
  `@shaders/<key>.shader` (plus the material), `@meshes/<key>.mesh`.
- **The compiled scene** is the scene with its generators taken out and
  every `#gen.out` replaced by the file it became: what the run time loads
  is entities and plain asset paths, as today, so the sim and the
  renderer don't change. A scene naming another's output depends on that
  scene's build.
- **A scene is a block graph per build**, as a material is: a block per
  output of each generator (its bake, mesh build or compile underneath,
  today's blocks), linked by what reads what, so independent outputs
  build side by side and the inspector's Blocks tab can show it.

## 5. The scene editor (G4, Proposal)

- **The Scene panel** gets three groups:
  - **Generators**, each listing its outputs;
  - **Assets**: every asset the scene uses (its generated outputs,
    source files, other scenes' outputs), each marked by kind;
  - **Entities**: the tree as today.
- **Selecting a generator** opens its graph in the graph editor (today's
  material inspector, now editing one table of the scene file; the
  document is the scene's, so Ctrl+S and Ctrl+Z are the scene editor's).
  Its Blocks tab shows that generator's build.
- **Selecting an asset** shows it in the Properties tab: a texture on a
  card, a material on its stand-in (the ball, the tube, a sprite), a mesh
  turned slowly; selecting a node in the graph editor previews that node
  (as today, in the same place).
- **The viewport** shows the entities, as now, with generated assets made
  in the helper from the text being edited. Each output is cached by its
  key, so moving an entity doesn't rebuild anything and changing one
  node rebuilds only the outputs that read it. A spinner on an
  entity's generator shows while its output is rebuilding.
- **A prefab** opens like any scene; a level shows its placed prefabs as
  entities (their insides not editable from the level, §9).

## 6. Placement parameters (G9: designed now, built later)

- A scene declares **`[parameters]`** (name, type, default): its
  interface. Its generators read them as `scene.<name>`.
- A placement overrides some (`[entity.Prefab] parameters = { seed = 4.0
  }`). The build generates the prefab once per distinct set of values; a
  set's outputs share files with any equal outputs, so changing only
  `tint` rebakes only what reads `tint`.
- At run time a placement names its variant (the compiled level says
  which), so instancing stays what it is today.
- Not in the first slices: overrides are refused with "placement
  parameters come later" until then, so files written now stay valid.

## 7. What changes, crate by crate (Proposal)

- **enso-asset:** the graph format gains typed outputs (`kind`, per-kind
  settings), `scene.<name>` references and `#part` references to outputs;
  `graph::plan` splits a generator by kind (bake plan, mesh plan, material
  compile). The texture, material and mesh importers become the steps
  the scene build calls.
- **enso-ecs:** `SceneImporter` builds generators and writes the
  compiled scene; `Prefab` gains `parameters` (later).
- **enso-content:** the build graph orders scenes by what they name of
  each other; the manifest's keys cover generator outputs.
- **enso-preview:** previews an asset or node of a generator, as it does
  a material's or texture graph's today. Its own stand-in scenes become
  scenes with generators (its card and label materials too).
- **enso-editor:** builds generators from the text, caching outputs by key.
- **Extension:** the Scene panel's groups; the graph editor opened on a
  scene's generator; Properties previews of assets.

## 8. Migration (Proposal)

- **The example projects** move their materials, texture graphs and
  meshes into scenes: shared ones into a `content/assets.scene.toml`
  library, the rest into the scene that uses them. Keys come from
  content, not names, so **the golden images must not change**: that's
  the migration's test.
- **The engine's own content** (enso-preview's card and label materials,
  the sky) moves the same way.
- **Function files, pictures and fonts** stay as they are.
- The old file kinds are refused once the examples have moved, with a
  message saying where they go.

## 9. Open

- **Editing a placed prefab from a level** (open it from its entity, or
  change it in place as an override): later.
- **Run-time generation** (a level placing a prefab with values only known
  while playing, say from MIDI): the build can't make those ahead. That
  could be a later "generate in the sim" path.
- **Generators that make entities** (scatter rocks on a terrain): later
  (G11); an output kind `entities` would fit here.

## 10. Build order (Proposal)

1. **Format:** `[generators]` in scenes, typed outputs, `#part` and
   `scene.` references, parsed and checked (kinds, cycles, the
   texture-to-shader rule), with errors naming generator and node. Tests
   only, nothing uses it yet.
2. **Build:** the scene importer builds generators (textures, materials,
   meshes, one kind per generator still allowed), dedupes by key, writes
   the compiled scene. Migrate one example and keep its golden image.
3. **Mixed generators:** one generator of several kinds; meshes sampling
   textures. Migrate the other examples and the engine's own content;
   refuse the old file kinds.
4. **Editor:** the helper builds generators from text (cached); the
   Scene panel's groups; the graph editor on a scene's generator; asset
   previews in Properties.
5. **Placement parameters** (§6).
