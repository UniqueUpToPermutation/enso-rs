# Design: the material compiler as blocks, one graph renderer

**Status:** built (steps 1–3, 2026-12-05). The patch editor question in §4 was settled by removing it. Builds on [materials.md](materials.md) (the
compiler, M1–M18 still hold) and [blocks.md](blocks.md) (the block
platform).

**Owner's brief (2026-12-05):** "rewrite the material compiler with
blocks. Every material node should be a block and we should try to make
it so that the graph renderer is shared between the okami graph and the
material graph. Of course there are differences, but those should be
configured, and there shouldn't be two separate graph renderers."

## Decisions (owner)

B1. **Every material node is a block** (brief): ops, constants,
    parameters, stage inputs, the domain's outputs.
B2. **One graph renderer** for the workstream graph and the material
    graph, the differences configured (brief).
B3. **The renderer is our own canvas** (2026-12-05), grown from the
    workstream viewer's hand-drawn `egui::Scene`, not egui-snarl. The
    material view's editing (moving nodes, saved positions, comments,
    selecting) moves onto it, and snarl leaves the material view.
B4. **Node blocks, then one compile block** (2026-12-05): each node
    block types its inputs and outputs a typed expression; one compile
    block does the whole-graph part (stages, branch and body placement,
    the canonical order, the key, the WGSL), as today's lowering does.
B5. **A function call is a composite block** (2026-12-05), its children
    the function's node blocks, linked through its inputs and outputs; a
    `for_each` is a composite of its body's. Inlining is composition.

## Built so far

- **Step 1 (2026-12-05): the compiler as blocks** (okami-asset
  `graph/blocks.rs`). Checking and compiling build the graph's blocks
  and step them once; expand.rs and the checker's resolver are gone.
  Every compiler, function and built-in test passes unchanged except the
  expansion tests, which now check the call composites' keys. Choices:
  - **Checking makes a call one block** (typed by the signature: the
    library gives checking only signatures); compiling makes it a
    composite. A broken call is reported by checking, before compiling.
  - **Errors in the old order:** the plan walks the graph as the checker
    did and gives each error its place; blocks report into their own
    state, read back after the step.
  - **A `for_each` is a composite** of a head (over, init in; item, acc
    out), its body, and a tail (the body's result in: the loop's term).
  - **Lowering reads terms** (each node's key, op, resolved inputs,
    scope), not node ids; the canonical walk is unchanged, so keys and
    WGSL are too.

- **Step 2 (2026-12-05): one graph canvas** (okami-ui `canvas.rs`,
  `GraphCanvas`). The workstream viewer and the material graph are its
  two configurations (`CanvasViewer`); snarl is left only in the patch
  editor (feature `patch-editor`), so the webview no longer builds it.
  Choices:
  - **The canvas lays a node out, the view fills it:** header, one row
    per pin pair, body, each drawn by the viewer into a `Ui` placed
    there; the canvas sizes the box around them and puts the pins on its
    edges. That's what snarl did for the material view, and the workstream
    viewer fits it by giving its fixed sizes as each node's minimum, so
    it looks exactly as before (screenshots compared byte for byte).
  - **The material view behaves as before:** dragging (every selected
    node), a background drag selecting with a rectangle (right or middle
    pans), right-click menus for comments, functions expanding in place
    with clickable frame titles (now drawn by the canvas under the nodes,
    no longer an overlay window), sizes measured as drawn and laid out
    again.
  - **Not carried over:** snarl's wiring (the view was read-only; wiring
    is the editor's, later).

- **Step 3 (2026-12-05): the inspector from the block graph**. The
  inspection carries the compile workstream as an `EngineGraph`, each
  node naming its block; the material view knows each node's block path,
  and the inspector shows the selected node's block's details (in VS
  Code's Properties tab, since 2026-12-07) and the whole workstream in a
  Blocks tab, both drawn by the
  workstream viewer on the one canvas. Choices:
  - **Beside the authored graph, not instead of it:** §3 proposed drawing
    the blocks as the material graph. The authored view shows things that
    aren't blocks (swizzles, one constant per use with its swatch,
    parameters once per reader, comments, saved places) and the file's
    layout is in its terms, so it stays the graph you edit; the blocks
    are what compiled, linked to it by path.
  - **Paths, not a second id map:** a block's path is the node's id
    under its `for_each`s and calls, which the view already builds keys
    from, so the view names each node's block itself; the `for_each`
    tail was relabelled `next run` so no path names two blocks.
  - **A function opened from a material has no blocks of its own** (its
    blocks are per call, inside each call's composite): no panel there;
    *Inspect* it alone for its own.

## 1. The compile workstream (Proposal)

Compiling a material builds a workstream from its graph and steps it
once. Nothing waits and nothing loops, so it runs where the compile is
called (an importer's `Compile` block, the preview's hot reload, tests).

```text
 material (root: data-defined, like the content build's)
 ├─ tint        Parameter: its slot's expression (vec3)
 ├─ uv          StageInput
 ├─ 0.5         Constant (one per use: a wire never fans out of a literal)
 ├─ texel       Op `sample`: texture, uv → out (vec4)
 ├─ base        Op `mul`: a ← texel (.rgb), b ← tint → out (vec3)
 ├─ lit         Call `functions/lambert` (composite)
 │   ├─ normal      FunctionInput (aliased as lit's `normal` input)
 │   ├─ normal.default   StageInput `normal` (an input left to its default)
 │   ├─ …           the function's nodes
 │   └─ out         aliased as lit's `out` output
 ├─ output      Output: the domain's outputs, checked (color: vec3 or vec4)
 └─ compile     Compile: CompiledMaterial (canonical text, key, WGSL)
```

- **The wire is one Rust type**, `Expr`: the material type it carries
  (`Type`: `f32`..`vec4`, `bool`, `texture`, `light`, `lights`) and the
  term computing it (an `Arc` tree: op, arguments, the node it came from,
  its scope). Block ports are typed by Rust type; material types are
  values, checked by the blocks, as check.rs checks them today.
- **A swizzle or a light's field is on the input** reading it
  (`texel.rgb`), as the inspector shows it today, not a block.
- **Errors keep their wording and their place** (node, input), so the
  inspector marks the same things; each block reports its own.
- **The compile block** reads the output's terms and lowers them as
  `Lowering` does today, walking terms instead of looking node ids up.
  Same canonical text, same keys, same WGSL: the golden images and the
  shared shaders must not change.
- **Functions:** a call's composite is built from the function's file
  (through `FunctionGraphs`, as now); a call in a call nests. A function
  calling itself, even through others, is a build error naming the
  chain. Inspecting a function alone builds its graph with
  `FunctionInput` blocks as sources.
- **Block docs:** an op block's description is its op's (`ops::OPS`
  docs); a call's is the function's own description, if it has one.

What goes: check.rs's resolver and expand.rs (their rules move into the
blocks and the composites). What stays: the file format (file.rs),
ops.rs, the lowering, canonical text, WGSL, the evaluator.

## 2. One graph canvas (Proposal)

A renderer in okami-ui, `graph_canvas`, drawing a generic model: nodes
(title, subtitle, icon, pins), pins (label, a type's icon and colour, a
value or swatch), wires, and groups (a workstream's lane with its phase
bands; a function call's frame). The two views become configurations of
it, converting their data to the model:

| | workstream graph | material graph |
|---|---|---|
| groups | lanes, closed by default; phase bands | a call's frame, expandable in place |
| pins | interface kinds (input, output, inbox, outbox) | material types (dot icons, colours) |
| layout | columns by link depth, rows by order | back from the output; saved positions |
| editing | none | move nodes, comments, select |
| extras | live revision, details panel | swatches, textures, stages, errors |

Shared: the node box and header (today's `canvas`), sharp zoomed text,
wires and their curves, pan and zoom, selection, hover tooltips.

## 3. The inspector from the block graph (Proposal)

The material inspector shows the material's compile workstream: the
blocks are the nodes, so what the view shows is what compiled. The
inspection carries the workstream's snapshot (blocks, interfaces, links)
plus what blocks don't know (each pin's material type, values, textures,
stages, errors), and the canvas draws it in its material configuration.

## 4. Open

- ~~**The patch editor**~~ (the okami app's audio graph, on snarl):
  removed with the app (owner, 2026-12-05), and egui-snarl with it: one
  renderer left.
- **Editing materials** (wiring, adding nodes) stays later work; the
  canvas is built so it can.

## 5. Build order (Proposal)

1. **The compiler as blocks** (§1): same output, every material and
   function test passing, golden images and keys unchanged; check.rs and
   expand.rs retired.
2. **The canvas** (§2): GraphView on it first (no visible change), then
   the material view (snarl gone from it).
3. **The inspector from the block graph** (§3).
