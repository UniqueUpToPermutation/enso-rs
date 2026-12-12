# Navigation

**Status: built (2026-12-11).**

> I would like to introduce a navigation graph into the engine. The
> navigation graph is a component that lives on an entity and it consists of
> nodes connected to each other. It should implement a behavior find_path
> that finds the two closest nodes in the graph to the from and to inputs
> and finds the shortest path between them using A*. (Owner, 2026-12-11)

## The component

`NavGraph` (okami-sim, `navigation.rs`), in its entity's own space:

```toml
[entity.NavGraph]
nodes = [[0, 0, 0], [2, 0, 0], [2, 0, 3]]
edges = [[0, 1], [1, 2, 5.0]]   # two nodes (from 0), then a cost if not its length
```

Edges go both ways. Wrong ones (a node there isn't, a cost below 0) fail the
scene's load, saying which. A game makes one with `NavGraph::new(nodes,
edges)` and sets it as any component.

## `find_path { graph, from, to }`

A pure node. `graph` is the entity with the `NavGraph`; `from` and `to` are
places in the world. It goes from the node nearest `from` to the node nearest
`to`:

| Output | |
|---|---|
| `found` | Whether something joins them. False too with no graph there, or an empty one |
| `path` | The nodes' places in the world, in order, **both ends included** (a list of points) |
| `cost` | What the edges cost together; 0: both are nearest the same node |

`cost > 0` asks "is there a way, and somewhere to go" at once (it's none
when nothing is found, and a branch takes none as false).

From Rust: `graph.find_path(placed, from, to)`, `nearest`, `path_between`.

## Seeing it

VS Code's **okami Debugging** tab → *Visualizers* → **Navigation graphs**
draws every graph over the scene, in a running game and in the scene editor
([debug-draw](debug-draw.md) §4). One a game makes when it runs shows only
while it does.

## How

A*: nodes by what reaching them cost plus the least that can be ahead, the
straight distance to the end times the graph's cheapest cost for each unit
(1 if no edge has a cost of its own). So it's right whatever edges cost; the
nearer costs are to lengths, the fewer nodes it looks at. Ties go the same
way every time.

## Not yet

- The nearest node is found by looking at every one: a tree (okami-geometry
  has one) if graphs get large.
- One-way edges; editing a graph in the scene editor; making
  one from a scene's colliders.
