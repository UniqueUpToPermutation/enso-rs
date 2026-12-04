# Design: materials as shader graphs

**Status:** draft (2026-12-03). The owner's decisions are under
*Decisions*; sections marked **Proposal** are the agent's; **Open** marks
questions for the owner. Builds on [render-blocks.md](render-blocks.md)
(materials and shaders are assets; a pass per kind) and
[assets.md](assets.md).

**Owner's brief (2026-12-03):** a material system like Unreal Engine's.
Material definitions are stored in TOML, but a material is effectively a
**set of shader graphs, one per shader stage**; the **material compiler**
generates all the shader code. Common things (**shading models** such as
Cook-Torrance and Blinn-Phong, and other useful primitives) live in
**material function** files. Compiling a material produces the shader
graphs it needs and its **set of bindings**; the graphs are then compared
against a **registry of every shader graph in the project**, and a match
reuses that shader instead of compiling one per material. A **material
inspector** shows the graphs of each material.

## Decisions (owner)

M1. **Materials are graphs, written in TOML** (brief).
M2. **One graph per shader stage** (brief).
M3. **The material compiler generates the shader code** (brief).
M4. **Material functions** in their own files hold shared pieces,
    shading models included (brief).
M5. **Shaders are shared** by comparing compiled graphs against a
    project-wide registry (brief).
M6. **A material inspector** shows each material's graphs (brief).

## Today

- A `Material` (enso-asset) is one hand-written WGSL `Shader` plus
  textures (`texture0..3`), blend, double-sided, and defaults for the
  fields of the shader's own `struct Material`.
- The renderer glues each shader to fixed parts before compiling it
  (enso-visual `shader.rs`): globals (group 0), the material bindings
  (group 1, `material.wgsl`), and the prelude of its kind (`mesh`,
  `skinned`, `sky`, `sprite`, `text`: vertex inputs, `struct Instance`,
  helpers). naga reflects `struct Material` and `struct Instance`, and
  values are then set by name (`Param`, `MaterialValues`,
  `InstanceValues`).
- Pipelines are already shared per (shader, blend, double-sided): two
  materials on one shader cost one pipeline. Writing shaders by hand is
  what keeps that from happening more.
- **There are no lights.** `lit.wgsl` hardcodes a direction. A shading
  model needs lights to shade with (§6).

## 1. Words

- **Material:** a `.material.toml` file. Its domain (which pass), blend,
  parameters (with defaults), and a graph per stage.
- **Stage graph:** nodes, and the stage's outputs wired to them. A mesh
  material has `vertex` and `fragment` graphs; a sky has only
  `fragment`.
- **Material function:** a `.function.toml` file. Typed inputs and
  outputs, and a graph (or WGSL) between them. Used in a graph as a node.
- **Compiled graph:** a stage graph after compiling: functions
  expanded, types inferred, constants folded, dead nodes dropped,
  parameters replaced by binding **slots**, put in a canonical order.
  Its canonical text is its identity.
- **Shader:** the WGSL generated from a domain's compiled graphs. One
  per distinct graph set in the project, however many materials use it.
- **Bindings:** what a material puts into a shared shader: which
  parameter goes in which slot, its default value, its textures.

## 2. The files (Proposal)

A material, in full:

```toml
# content/materials/brick.material.toml
domain = "mesh"          # the pass: mesh, skinned, sprite, text, sky
blend = "opaque"         # as now; double_sided = false too

[parameters]             # the knobs: set by name, from files and from code
tint      = { type = "vec3", default = [1.0, 0.9, 0.8] }
roughness = { type = "f32",  default = 0.6, range = [0.0, 1.0] }
albedo    = { type = "texture", default = "textures/brick.png" }
sway      = { type = "f32", default = 0.0, per = "instance" }   # an `Instance` field

[vertex.nodes]
up     = { op = "vec3", x = 0.0, y = "sway", z = 0.0 }

[vertex.output]
offset = "up"            # added to the object-space position

[fragment.nodes]
uv     = { op = "uv" }
texel  = { op = "sample", texture = "albedo", uv = "uv" }
base   = { op = "mul", a = "texel.rgb", b = "tint" }
lit    = { op = "functions/cook_torrance", base_color = "base",
           roughness = "roughness", metallic = 0.0, normal = "world_normal" }

[fragment.output]
color  = "lit"
```

- **A node** is a table named by its id: `op` (a built-in op, or a
  function's path), and its inputs by name.
- **An input** is a constant (a number, or an array for a vector) or a
  string naming where the value comes from:
  - a node (`"base"`), or one of its outputs (`"lit.color"`);
  - a parameter (`"tint"`);
  - a stage input (`"world_normal"`, `"time"`).
  
  A swizzle may follow (`"texel.rgb"`). Node ids and parameter names
  must not clash (an error naming both).
- **The outputs** depend on the domain (§3). Each one is optional and
  has a default: no `offset` means no offset. A vertex graph may also
  pass values on, as `[vertex.varyings] name = "node"`, which the
  fragment graph reads as `"vertex.name"`.
- **Parameters** are `f32`, `vec2`, `vec3`, `vec4` or `texture`, with a
  default. `per = "instance"` makes one a `struct Instance` field (set per
  draw, as `InstanceValues` is now); the default is per material.

A material function:

```toml
# content/functions/lambert.function.toml
[inputs]
base_color = "vec3"
normal     = "vec3"

[outputs]
color = "vec3"

[nodes]
n_dot_l = { op = "dot", a = "normal", b = "light_dir" }
diffuse = { op = "max", a = "n_dot_l", b = 0.0 }
color   = { op = "mul", a = "base_color", b = "diffuse" }

[output]
color = "color"
```

- **A function** is a graph, or **WGSL**: `wgsl = """..."""`, with the
  same `[inputs]` and `[outputs]`. Shading models want loops over
  lights, which graphs don't have, so the Cook-Torrance one is WGSL.
- A function calls other functions; a cycle is an error that names it.
- **A `wgsl` node** in a material is Unreal's *Custom* node: an
  expression over named inputs, for what no op covers.
- **Built-in ops:**
  - arithmetic: `add`, `sub`, `mul`, `div`;
  - functions: `dot`, `cross`, `normalize`, `mix`, `clamp`, `pow`,
    `sin`, `cos`, `fract`, …;
  - building and splitting vectors: `vec2..4`, `split`;
  - textures: `sample`;
  - stage inputs: `uv`, `world_position`, `world_normal`, `view_dir`,
    `time`, `vertex_color`, …
  
  Types are inferred. A scalar widens to a vector (as WGSL's `vec3(x)`);
  anything else that mismatches is an error, naming the node and input.
- **Hand-written materials stay** (see Open): `shader =
  "shaders/lit.wgsl"` instead of graphs, compiled as now. Nothing in the
  examples has to move at once.

## 3. Domains, stages and outputs (Proposal)

| Domain | Stages | Outputs |
|---|---|---|
| `mesh`, `skinned` | vertex, fragment | vertex: `offset`, `normal`; fragment: `color` (vec4, or vec3 with `opacity`) |
| `sprite`, `text` | fragment (the quad is the pass's) | `color`, `opacity` |
| `sky` | fragment | `color` |

The prelude of each domain stays the contract: it fixes the vertex inputs
and the stage inputs. The generated code takes the place of today's
`vs_main` and `fs_main`.

The shading model is not a property of the material, as it is in Unreal.
It's a function node the fragment graph ends in, as the brief asks. A
material without one is unlit.

## 4. The compiler (Proposal)

In enso-asset, beside the importers (`enso_asset::material::graph`), so
the content builder, the runtime and the inspector all share it:

1. **Read:** the material, and the functions it names (recorded as
   dependencies, the way scenes name assets: changing a function rebuilds
   the materials that use it).
2. **Check:** types inferred along the graph. Errors are values, each
   naming its file, node and input; a broken material fails alone.
3. **Expand:** function nodes are inlined, graph functions as their
   nodes and WGSL functions as calls (each emitted once).
4. **Simplify:** constants folded, common subexpressions merged, nodes
   no output reaches dropped (and the parameters only they used).
5. **Canonicalise:**
   - parameters become slots, numbered by type in order of first use
     (`f0`, `v3_0`, `t0`, …), so names don't matter;
   - node ids become their position in a topological order, with ties
     broken by content.
   
   The result is the **compiled graph**, a value with a canonical text
   form. Two materials that compute the same thing from different
   parameter names and values have equal compiled graphs.
6. **Generate:** WGSL from the domain's prelude, a `struct Material` of
   the slots, `texture0..n` for the texture slots, and `vs_main` and
   `fs_main` from the graphs. Today's reflection (`ParamLayout`) works on
   it unchanged.
7. **Bindings:** per material, parameter name → slot, each default, and
   its textures in slot order. `MaterialValues` and `Param::new("tint")`
   keep working by name: the material backend maps names to the shared
   shader's fields.

**Constants stay constants** (see Open): `metallic = 0.0` is in the
graph, so a material with `0.5` there has another shader. Make it a
parameter to share one.

## 5. The shader registry (Proposal)

- **At build time** the content builder keeps the project's compiled
  graphs: key = (domain, a hash of each stage's canonical text), with
  the full text kept so a hash collision can't merge two shaders. A
  material's compiled file names its shader by that key.
  - The shader is written once, to
    `target/content/@shaders/<key>.wgsl.shader`.
  - The manifest records which materials use each shader. A shader no
    material uses is deleted.
- **At run time** a material's shader is an ordinary
  `Resource<Shader>` at that generated path: loaded once, counted, and
  released when its last material goes. Content waits for it before
  sending the material, as it does for the assets a scene names.
- **Editing a material** that only changes values, textures or blend
  rebuilds its bindings, and nothing is recompiled. A change to the graph
  finds or makes another shader.
- **Pipelines** are shared per (shader, blend, double-sided), as now.
  With fewer shaders there are fewer pipelines, and passes batch more.

## 6. Lights (Proposal, needed by §2's shading models)

Shading models need lights, and the engine has none. Proposed minimum:

- `Light` components in the scene: directional and point, with colour
  and intensity, from scene files and stores, sent to the renderer
  like other `RenderSet` components.
- The first N of them go into a `lights` uniform in group 0, beside the
  globals.
- The built-in shading functions loop over `lights`; `light_dir` is the
  first directional light, for simple ones such as Lambert.
- Shadows and image-based lighting are later.

## 7. Built-in functions (Proposal)

They ship with the engine, under an `engine:` path namespace
(`engine:functions/cook_torrance`), embedded in the binary. A project's
own functions are ordinary content files.

- **Shading models:** `unlit`, `lambert`, `blinn_phong`, `cook_torrance`
  (GGX, Smith, Schlick).
- **Primitives:**
  - `fresnel_schlick`, `normal_from_map` (tangent space; needs tangents
    in meshes, see Open);
  - `rim`, `triplanar`, `remap`, `noise` (value and gradient), `rotate_uv`;
  - `srgb_to_linear` and back.

## 8. The material inspector (Proposal)

A VS Code webview, like the content browser: the same wasm module
(`enso-webview`), a new app `material`. It opens from a material in the
content browser or the Projects tree (*Inspect Material*).

- **Graphs:** each stage drawn as a node graph (egui-snarl, already in
  enso-ui), laid out in columns by depth. Read-only to begin with.
  - Clicking a function node opens its graph.
  - A toggle switches between the **authored** graph and the
    **compiled** one (functions expanded, slots, canonical order),
    which shows why two materials share a shader.
- **Bindings:** parameter, slot, type, default, value.
- **Shader:** its key, the generated WGSL, and the other materials that
  share it, each one a link.
- **Errors** in place: the node and input a message names are marked.
- **Where the data comes from:**
  - `enso-content-builder --inspect <material>` prints an
    `enso_protocol::material::MaterialInspection` (JSON), as
    `--describe` prints the schema now;
  - the extension runs it again when the material, or a function it
    uses, changes.

Editing graphs in the inspector (moving nodes, wiring, writing the TOML
back) is a later step: the format is made to allow it, since every node
has an id and positions can go in an optional `[layout]` table.

## 9. Open

- **One graph per stage, or one graph split by the compiler?** Unreal
  authors one graph; the compiler decides what runs per vertex and what
  per pixel. The brief says a graph per stage, so this proposal has
  `[vertex]` and `[fragment]`, with varyings between them. Still per
  stage?
- **Hand-written WGSL materials:** keep them, as an escape and so the
  examples needn't move at once (proposed), or graphs only?
- **Sharing across parameter names** (§4.5): shaders shared whatever the
  parameters are called (proposed), or names as part of a shader's
  identity?
- **Constants:** baked into the graph (proposed: simple, and the generated
  code stays readable), or every constant made a slot so more materials
  share?
- **Static switches** (Unreal's compile-time parameters, one shader per
  value): later, or now?
- **Where the built-in functions live:** `engine:` paths embedded in
  the binary (proposed), or copied into each new project's `content/`
  by the template, where they can be edited?
- **Lights (§6):** this minimum now, as part of materials, or a design
  of their own first?
- **Tangents:** normal maps need them; meshes don't have them yet. Add
  them (generated for primitives, read from files)?
- **The inspector** in VS Code (proposed, beside the content browser),
  or in the engine's window too?

## 10. Build order (Proposal)

1. **The graph model** (enso-asset): the TOML format, built-in ops,
   types and checking, errors naming node and input. Tests.
2. **Functions:** `.function.toml` (graph or WGSL), expansion,
   cycles, dependencies.
3. **The compiler:** simplify, canonicalise, generate WGSL per domain,
   bindings. Tests: equal graphs from different names and values give
   one compiled graph; the generated WGSL validates with naga for every
   domain.
4. **The registry** in content: shaders by key, written once, the
   manifest's users, unused ones deleted, value-only edits recompiling
   nothing.
5. **The renderer:** a material's bindings over a shared shader (name →
   slot). The examples' materials as graphs where it reads well. Golden
   images unchanged.
6. **Lights** (§6) and the **built-in functions** (§7), with an example
   lit by Cook-Torrance (a new golden image).
7. **The inspector** (§8): protocol types, `--inspect`, the webview app
   (graphs, bindings, shader, sharing).
8. Docs: enso-asset.md, enso-content.md, enso-visual.md, enso-vscode.md,
   AGENTS.md, decisions.
