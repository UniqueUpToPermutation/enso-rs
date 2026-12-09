// @ts-check
// `npm test`: the scene editor's file side (sceneText.js).
"use strict";

const test = require("node:test");
const assert = require("node:assert");
const path = require("path");
const {
  helperRun,
  setTransform,
  setTranslation,
  entityModel,
  parseValue,
  formatValue,
  setComponentKey,
  addComponent,
  removeComponent,
} = require("../sceneText");

const SCENE = `# a scene
[[entity]]
name = "camera"
[entity.Camera]

[[entity]]
name = "cube"
[entity.Transform]
scale = [2, 2, 2]
translation = [0, 0, 0] # the start
[entity.MeshDraw]
mesh = "meshes/cube.mesh.toml"

[[entity]]
name = "ball"
[entity.Transform]
scale = [1, 1, 1]
`;

test("a translation replaces the line, its comment kept", () => {
  const text = setTranslation(SCENE, 1, [1.25, -0.00001, 3]);
  assert.ok(text);
  assert.match(text, /\ntranslation = \[1\.25, 0, 3\] # the start\n\[entity\.MeshDraw\]/);
  assert.equal(text.split("\n").length, SCENE.split("\n").length);
});

test("added to the Transform table, or the table added at the entity's end", () => {
  const ball = setTranslation(SCENE, 2, [1, 2, 3]);
  assert.ok(ball);
  assert.match(ball, /name = "ball"\n\[entity\.Transform\]\ntranslation = \[1, 2, 3\]\nscale/);
  const camera = setTranslation(SCENE, 0, [0, 1.5, 4]);
  assert.ok(camera);
  assert.match(camera, /\[entity\.Camera\]\n\[entity\.Transform\]\ntranslation = \[0, 1\.5, 4\]\n\n\[\[entity\]\]/);
  assert.equal(setTranslation(SCENE, 3, [0, 0, 0]), null);
});

test("an array over several lines is replaced whole", () => {
  const text = "[[entity]]\n[entity.Transform]\ntranslation = [\n  1,\n  2,\n  3,\n]\nscale = [1, 1, 1]\n";
  assert.equal(setTranslation(text, 0, [4, 5, 6]), "[[entity]]\n[entity.Transform]\ntranslation = [4, 5, 6]\nscale = [1, 1, 1]\n");
});

test("a rotation in degrees replaces a quaternion; an even scale is one number", () => {
  const text = "[[entity]]\n[entity.Transform]\nrotation = [\n  0, 0, 0, 1,\n] # quaternion\nscale = [2, 2, 2]\n";
  assert.equal(
    setTransform(text, 0, { rotation_degrees: [0, 0, -45.000001] }),
    "[[entity]]\n[entity.Transform]\nrotation_degrees = [0, 0, -45]\nscale = [2, 2, 2]\n",
  );
  const degrees = "[[entity]]\n[entity.Transform]\nrotation_degrees = [10, 0, 0]\nscale = 2 # big\n";
  assert.equal(
    setTransform(degrees, 0, { rotation_degrees: [20, 0, 0], scale: [3, 3, 3] }),
    "[[entity]]\n[entity.Transform]\nrotation_degrees = [20, 0, 0]\nscale = 3 # big\n",
  );
  assert.equal(
    setTransform(degrees, 0, { scale: [1.5, 2, 2] }),
    "[[entity]]\n[entity.Transform]\nrotation_degrees = [10, 0, 0]\nscale = [1.5, 2, 2] # big\n",
  );
  assert.match(setTransform(SCENE, 0, { scale: [2, 2, 2] }) || "", /\[entity\.Camera\]\n\[entity\.Transform\]\nscale = 2\n\n/);
  assert.equal(setTransform(SCENE, 9, { scale: [2, 2, 2] }), null);
});

test("an entity's components and values, as the Properties tab shows them", () => {
  const model = entityModel(SCENE, 1);
  assert.deepEqual(model, {
    entity: 1,
    name: "cube",
    parent: null,
    components: [
      {
        name: "Transform",
        fields: [
          { key: "scale", value: [2, 2, 2], text: "[2, 2, 2]" },
          { key: "translation", value: [0, 0, 0], text: "[0, 0, 0]" },
        ],
      },
      { name: "MeshDraw", fields: [{ key: "mesh", value: "meshes/cube.mesh.toml", text: '"meshes/cube.mesh.toml"' }] },
    ],
  });
  assert.equal(entityModel(SCENE, 7), null);

  // With the helper's defaults: what the file leaves out too, dimmed, in the
  // component's order (fields with no default, a mesh's path, first).
  const defaults = {
    Transform: [
      { field: "translation", value: "[0.0, 0.0, 0.0]" },
      { field: "rotation_degrees", value: "[0.0, 0.0, 0.0]" },
      { field: "scale", value: "1.0" },
    ],
    MeshDraw: [{ field: "color", value: "[1.0, 1.0, 1.0, 1.0]" }],
  };
  const full = entityModel(SCENE, 1, undefined, defaults);
  assert.deepEqual(full && full.components, [
    {
      name: "Transform",
      fields: [
        { key: "translation", value: [0, 0, 0], text: "[0, 0, 0]" },
        { key: "rotation_degrees", value: [0, 0, 0], text: "[0.0, 0.0, 0.0]", default: true },
        { key: "scale", value: [2, 2, 2], text: "[2, 2, 2]" },
      ],
    },
    {
      name: "MeshDraw",
      fields: [
        { key: "mesh", value: "meshes/cube.mesh.toml", text: '"meshes/cube.mesh.toml"' },
        { key: "color", value: [1, 1, 1, 1], text: "[1.0, 1.0, 1.0, 1.0]", default: true },
      ],
    },
  ]);
  const quaternion = entityModel("[[entity]]\n[entity.Transform]\nrotation = [0, 0, 0, 1]\n", 0, undefined, defaults);
  assert.deepEqual(
    quaternion && quaternion.components[0].fields.map((f) => f.key),
    ["rotation", "translation", "scale"],
    "a quaternion written: no Euler default beside it",
  );
  const flying = '[[entity]]\nname = "cam"\n[entity.Camera]\ntarget = [0, 0, 0]\n\n[[track]]\nentity = "cam"\nfield = "Camera.eye"\nkeys = [{ time = 0, value = [0, 1, 2] }]\n';
  const camera = entityModel(flying, 0, "main", { Camera: [{ field: "eye", value: "[0.0, 2.0, 6.0]" }, { field: "target", value: "[0.0, 0.0, 0.0]" }] });
  assert.deepEqual(camera && camera.components[0].fields[0], { key: "eye", value: [0, 2, 6], text: "[0.0, 2.0, 6.0]", default: true, animated: true });
  const multi = entityModel("[[entity]]\n[entity.A]\nv = [\n  1.5, # x\n  2,\n]\nt = { a = 1 }\ns = 'lit # not a comment'\n", 0);
  assert.deepEqual(multi && multi.components[0].fields, [
    { key: "v", value: [1.5, 2], text: "[\n  1.5,\n  2,\n]" },
    { key: "t", value: undefined, text: "{ a = 1 }" },
    { key: "s", value: "lit # not a comment", text: "'lit # not a comment'" },
  ]);
});

test("TOML values read and written", () => {
  assert.deepEqual(parseValue(' [1, -2.5e1, true, "a\\"b"] # c'), [1, -25, true, 'a"b']);
  assert.equal(parseValue(" 1_000"), 1000);
  assert.equal(parseValue(" 1979-05-27"), undefined);
  assert.equal(parseValue(' "a" extra'), undefined);
  assert.equal(formatValue([1, 2.5], "[1.0, 2.0]"), "[1.0, 2.5]");
  assert.equal(formatValue(3, "2"), "3");
  assert.equal(formatValue(3, "2.5"), "3.0");
  assert.equal(formatValue(0.123456), "0.1235");
  assert.equal(formatValue('say "hi"'), '"say \\"hi\\""');
  assert.equal(formatValue({ a: 1 }), null);
});

test("a component's value set, a component added and removed", () => {
  const text = setComponentKey(SCENE, 1, "MeshDraw", "mesh", '"meshes/ball.mesh.toml"');
  assert.match(text || "", /\[entity\.MeshDraw\]\nmesh = "meshes\/ball\.mesh\.toml"\n/);
  const added = setComponentKey(SCENE, 0, "Camera", "fov_y_degrees", "50");
  assert.match(added || "", /\[entity\.Camera\]\nfov_y_degrees = 50\n\n/);
  const orbit = addComponent(SCENE, 2, "Orbit");
  assert.match(orbit || "", /scale = \[1, 1, 1\]\n\[entity\.Orbit\]\n$/);
  assert.equal(addComponent(SCENE, 1, "MeshDraw"), null, "it has one");
  const removed = removeComponent(SCENE, 1, "Transform");
  assert.match(removed || "", /name = "cube"\n\[entity\.MeshDraw\]/);
  assert.match(removeComponent(SCENE, 1, "MeshDraw") || "", /# the start\n\n\[\[entity\]\]\nname = "ball"/);
  assert.equal(removeComponent(SCENE, 1, "Nope"), null);
});

test("the helper: a project's app, or an example in the enso source", () => {
  const project = path.join(path.sep, "work", "my-game");
  assert.deepEqual(helperRun(project).args, ["run", "--quiet", "-p", "app"]);
  const enso = path.resolve(__dirname, "..", "..", "..");
  const example = path.join(enso, "crates", "enso-examples", "projects", "static_mesh");
  const run = helperRun(example);
  assert.deepEqual(run.args, ["run", "--quiet", "--manifest-path", "../../../../Cargo.toml", "-p", "enso-examples", "--example", "static_mesh"]);
  assert.equal(run.cwd, example);
});

const TREE = `[[entity]]
name = "ring"
[entity.Transform]

[[entity]]
name = "cube"
parent = "ring"
[entity.MeshDraw]
mesh = "meshes/cube.mesh.toml"

[[entity]]
[entity.Light]
`;

const { entities, hierarchy, addEntity, deleteEntity, renameEntity, reparentEntity } = require("../sceneText");

test("entities: names, parents, components, in file order; the hierarchy by name", () => {
  const list = entities(TREE);
  assert.deepEqual(list, [
    { index: 0, name: "ring", parent: null, components: ["Transform"] },
    { index: 1, name: "cube", parent: "ring", components: ["MeshDraw"] },
    { index: 2, name: null, parent: null, components: ["Light"] },
  ]);
  const { roots, children } = hierarchy(list);
  assert.deepEqual(roots, [0, 2]);
  assert.deepEqual(children.get(0), [1]);
  assert.deepEqual(entities(`[[entity]]\nname = 'lit "x"'\nparent = "a \\"b\\""\n`)[0], { index: 0, name: 'lit "x"', parent: 'a "b"', components: [] });
});

test("added at the end with a free name; under an unnamed parent, the parent is named", () => {
  const top = addEntity(TREE, null);
  assert.equal(top.index, 3);
  assert.ok(top.text.endsWith(`[entity.Light]\n\n[[entity]]\nname = "entity"\n`), top.text);
  const child = addEntity(top.text, 2);
  assert.deepEqual(entities(child.text).map((e) => [e.name, e.parent]), [
    ["ring", null], ["cube", "ring"], ["entity 2", null], ["entity", null], ["entity 3", "entity 2"],
  ]);
  assert.deepEqual(addEntity("", null), { text: `[[entity]]\nname = "entity"\n`, index: 0 });
});

test("deleted with everything under it", () => {
  assert.deepEqual(entities(deleteEntity(TREE, 0)).map((e) => e.components), [["Light"]]);
  assert.deepEqual(entities(deleteEntity(TREE, 1)).map((e) => e.name), ["ring", null]);
});

test("a scene's generators after its last entity are kept out of it", () => {
  const text = `${TREE}\n# The scene's generators.\n[generators.ball.outputs.mesh]\nkind = "mesh"\nvalue = { op = "sphere", radius = 0.5 }\n\n[generators.ball.layout]\nout = [1.0, 2.0]\n`;
  assert.deepEqual(entities(text)[2].components, ["Light"]);
  const gone = deleteEntity(text, 2);
  assert.ok(gone.includes("# The scene's generators.\n[generators.ball.outputs.mesh]") && gone.includes("[generators.ball.layout]"), gone);
  assert.ok(!gone.includes("[entity.Light]"), gone);
  // An array's lines aren't headers.
  const arrays = `[[entity]]\n[entity.Points]\nat = [\n  [1.0, 0.0],\n  [0.0, 1.0],\n]\n`;
  assert.equal(deleteEntity(arrays, 0).trim(), "");
});

test("renamed, its children following; a taken or empty name refused", () => {
  const text = renameEntity(TREE, 0, "orbit");
  assert.ok(text);
  assert.deepEqual(entities(text).map((e) => [e.name, e.parent]), [["orbit", null], ["cube", "orbit"], [null, null]]);
  assert.equal(renameEntity(TREE, 1, "ring"), null);
  assert.equal(renameEntity(TREE, 1, "  "), null);
  const named = renameEntity(TREE, 2, "sun");
  assert.ok(named && named.includes(`[[entity]]\nname = "sun"\n[entity.Light]`), named || "");
});

test("reparented, to the top, never under itself", () => {
  const under = reparentEntity(TREE, 2, 1);
  assert.ok(under);
  assert.deepEqual(entities(under)[2].parent, "cube");
  const top = reparentEntity(TREE, 1, null);
  assert.ok(top);
  assert.equal(entities(top)[1].parent, null);
  assert.ok(!top.includes("parent"));
  assert.equal(reparentEntity(TREE, 0, 1), null, "under its own child");
  assert.equal(reparentEntity(TREE, 0, 0), null);
});

// ---- animation tracks ----------------------------------------------------------------

const { tracks, animations, fps, trackFields, keyTrack, editTrack, editAnimation, setFps } = require("../sceneText");

const ANIMATED = `[[entity]]
name = "cube"
[entity.Transform]
translation = [0, 0, 0]
scale = 1.0

[[entity]]
name = "lamp"
[entity.Light]
intensity = 2.0

# Over and over.
[[animation]]
name = "bounce"
length = 4
loop = true

[[track]]
animation = "bounce"
entity = "cube"
field = "Mover.position"
keys = [
  { time = 0, value = [0, 0, 0] },
  { time = 2, value = [0, 1, 0], interpolation = "linear" },
]

# The lamp's flicker.
[[track]]
entity = "lamp"
field = "Light.intensity"
keys = [{ time = 0.5, value = 1.0 }, { time = 1, value = 3 }]
`;

test("tracks are read in file order, keys and all; entities end before them", () => {
  const list = tracks(ANIMATED);
  assert.deepEqual(
    list.map((t) => [t.animation, t.entity, t.field, t.keys]),
    [
      ["bounce", "cube", "Mover.position", [{ time: 0, value: [0, 0, 0] }, { time: 2, value: [0, 1, 0], interpolation: "linear" }]],
      ["main", "lamp", "Light.intensity", [{ time: 0.5, value: 1 }, { time: 1, value: 3 }]],
    ],
  );
  assert.deepEqual(entities(ANIMATED).map((e) => e.components), [["Transform"], ["Light"]]);
  assert.deepEqual([...trackFields(ANIMATED, "cube")], ["Mover.position"]);
  assert.deepEqual([...trackFields(ANIMATED, "cube", "main")], []);
  const cube = entityModel(ANIMATED, 0);
  assert.deepEqual(cube && cube.components[0].fields.map((f) => [f.key, !!f.animated]), [["translation", false], ["scale", false]]);
  // Unreadable keys: null (the Timeline says why), the rest still read.
  assert.equal(tracks(`[[track]]\nentity = "a"\nfield = "A.b"\nkeys = [{ time = 0, value = "x" }]\n`)[0].keys, null);
});

test("animations: declared ones in order, then those only tracks name; the frame rate", () => {
  assert.deepEqual(
    animations(ANIMATED).map((a) => [a.name, a.length, a.loop, a.autoplay, !!a.range]),
    [["bounce", 4, true, true, true], ["main", null, false, true, false]],
  );
  assert.equal(fps(ANIMATED), 24);
  assert.equal(fps(`[timeline]\nfps = 30\n`), 30);
  const set = setFps(ANIMATED, 30);
  assert.ok(set && set.includes(`intensity = 2.0\n\n[timeline]\nfps = 30\n\n# Over and over.\n[[animation]]`), set || "");
  assert.equal(fps(setFps(set || "", 12) || ""), 12);
  assert.equal(setFps(ANIMATED, 0), null);
  assert.equal(fps(setFps("", 60) || ""), 60);
});

test("keying: a new key, a key replaced at its time, a new track at the end", () => {
  const added = keyTrack(ANIMATED, "bounce", "cube", "Mover.position", 1, [5, 0, 0]);
  assert.ok(added);
  assert.deepEqual(tracks(added)[0].keys?.map((k) => k.time), [0, 1, 2]);
  assert.ok(added.includes(`keys = [\n  { time = 0, value = [0, 0, 0] },\n  { time = 1, value = [5, 0, 0] },\n  { time = 2, value = [0, 1, 0], interpolation = "linear" },\n]`), added);
  const replaced = keyTrack(ANIMATED, "bounce", "cube", "Mover.position", 2, [9, 9, 9]);
  assert.deepEqual(replaced && tracks(replaced)[0].keys?.[1], { time: 2, value: [9, 9, 9], interpolation: "linear" });
  const fresh = keyTrack(ANIMATED, "main", "lamp", "Light.range", 0.25, 2);
  assert.ok(fresh && fresh.endsWith(`[[track]]\nentity = "lamp"\nfield = "Light.range"\nkeys = [\n  { time = 0.25, value = 2 },\n]\n`), fresh || "");
  // Another animation's track of that field: a new one in this animation.
  const other = keyTrack(ANIMATED, "main", "cube", "Mover.position", 0, [1, 1, 1]);
  assert.ok(other && other.endsWith(`[[track]]\nentity = "cube"\nfield = "Mover.position"\nkeys = [\n  { time = 0, value = [1, 1, 1] },\n]\n`), other || "");
  const named = keyTrack(ANIMATED, "wave", "lamp", "Light.intensity", 0, 1);
  assert.ok(named && named.includes(`[[track]]\nanimation = "wave"\nentity = "lamp"`), named || "");
  assert.deepEqual(named && animations(named).map((a) => a.name), ["bounce", "main", "wave"]);
  // Shapes: a number on a track of lists is spread; a list on a track of numbers spreads its keys.
  const spread = keyTrack(ANIMATED, "bounce", "cube", "Mover.position", 3, 1);
  assert.deepEqual(spread && tracks(spread)[0].keys?.[2].value, [1, 1, 1]);
  const widened = keyTrack(ANIMATED, "main", "lamp", "Light.intensity", 2, [1, 2]);
  assert.deepEqual(widened && tracks(widened)[1].keys?.map((k) => k.value), [[1, 1], [3, 3], [1, 2]]);
  assert.equal(keyTrack(ANIMATED, "main", "cube", "translation", 0, 1), null, "not Component.field");
  assert.equal(keyTrack(ANIMATED, "main", "cube", "Mover.position", -1, [0, 0, 0]), null);
  assert.equal(keyTrack(ANIMATED, "main", "cube", "Mover.position", 0, "x"), null);
  assert.equal(keyTrack(ANIMATED, "", "cube", "Mover.position", 0, 1), null);
});

test("timeline edits: move (onto another replaces it), change, delete; checked against the track", () => {
  const at = (/** @type {number} */ track) => ({ track, ...(track === 0 ? { entity: "cube", field: "Mover.position" } : { entity: "lamp", field: "Light.intensity" }) });
  const moved = editTrack(ANIMATED, { kind: "set_key", ...at(1), key: 0, time: 1.5 });
  assert.deepEqual(moved && tracks(moved)[1].keys, [{ time: 1, value: 3 }, { time: 1.5, value: 1 }]);
  const onto = editTrack(ANIMATED, { kind: "set_key", ...at(1), key: 0, time: 1 });
  assert.deepEqual(onto && tracks(onto)[1].keys, [{ time: 1, value: 1 }]);
  const smooth = editTrack(ANIMATED, { kind: "set_key", ...at(0), key: 1, interpolation: "bezier", value: [1, 1, 1] });
  assert.deepEqual(smooth && tracks(smooth)[0].keys?.[1], { time: 2, value: [1, 1, 1] });
  const stepped = editTrack(ANIMATED, { kind: "set_key", ...at(0), key: 0, interpolation: "constant" });
  assert.deepEqual(stepped && tracks(stepped)[0].keys?.[0], { time: 0, value: [0, 0, 0], interpolation: "constant" });
  const fewer = editTrack(ANIMATED, { kind: "delete_key", ...at(0), key: 0 });
  assert.equal(fewer && tracks(fewer)[0].keys?.length, 1);
  const none = editTrack(fewer || "", { kind: "delete_key", ...at(0), key: 0 });
  assert.deepEqual(none && tracks(none).map((t) => t.entity), ["lamp"], "its last key: the track goes");
  const gone = editTrack(ANIMATED, { kind: "delete_track", ...at(1) });
  assert.ok(gone && !gone.includes("lamp's flicker") && !gone.includes("Light.intensity\""), gone || "");
  assert.ok(gone && gone.endsWith(`]\n`) && !gone.includes("\n\n\n"), gone || "");
  // The text changed meanwhile (another track at that index): refused.
  assert.equal(editTrack(ANIMATED, { kind: "delete_track", track: 1, entity: "cube", field: "Mover.position" }), null);
  assert.equal(editTrack(ANIMATED, { kind: "set_key", ...at(0), key: 7, time: 1 }), null);
  assert.equal(editTrack(ANIMATED, { kind: "set_track", ...at(0), loop: true }), null, "loops are the animation's");
});

test("animation edits: add, set (its table made if only tracks name it), rename, delete", () => {
  const added = editAnimation(ANIMATED, { kind: "add", name: "wave" });
  assert.ok(added && added.includes(`loop = true\n\n[[animation]]\nname = "wave"\n\n[[track]]`), added || "");
  assert.equal(editAnimation(ANIMATED, { kind: "add", name: "bounce" }), null, "taken");
  assert.equal(editAnimation(ANIMATED, { kind: "add", name: " " }), null);
  const once = editAnimation(ANIMATED, { kind: "set", name: "bounce", loop: false, autoplay: false, length: null });
  assert.ok(once && once.includes(`[[animation]]\nname = "bounce"\nautoplay = false\n\n[[track]]`), once || "");
  const long = editAnimation(ANIMATED, { kind: "set", name: "bounce", length: 6.5 });
  assert.deepEqual(long && animations(long)[0].length, 6.5);
  assert.equal(editAnimation(ANIMATED, { kind: "set", name: "bounce", length: -1 }), null);
  const main = editAnimation(ANIMATED, { kind: "set", name: "main", loop: true });
  assert.deepEqual(main && animations(main).map((a) => [a.name, a.loop, !!a.range]), [["bounce", true, true], ["main", true, true]]);
  const renamed = editAnimation(ANIMATED, { kind: "rename", name: "bounce", to: "hop" });
  assert.deepEqual(renamed && tracks(renamed).map((t) => t.animation), ["hop", "main"]);
  assert.ok(renamed && renamed.includes(`name = "hop"`) && !renamed.includes("bounce"), renamed || "");
  const intoMain = editAnimation(editAnimation(ANIMATED, { kind: "rename", name: "main", to: "flicker" }) || "", { kind: "rename", name: "bounce", to: "main" });
  assert.ok(intoMain && !intoMain.includes(`animation = "main"`), intoMain || "");
  assert.deepEqual(intoMain && tracks(intoMain).map((t) => t.animation), ["main", "flicker"]);
  assert.equal(editAnimation(ANIMATED, { kind: "rename", name: "bounce", to: "main" }), null, "taken");
  const deleted = editAnimation(ANIMATED, { kind: "delete", name: "bounce" });
  assert.ok(deleted && !deleted.includes("bounce") && !deleted.includes("Over and over") && !deleted.includes("\n\n\n"), deleted || "");
  assert.deepEqual(deleted && tracks(deleted).map((t) => t.entity), ["lamp"]);
  assert.equal(editAnimation(ANIMATED, { kind: "delete", name: "nope" }), null);
});

test("a Transform is one track: each key the parts keyed then; rotations near their neighbours", () => {
  const SCENE = `[[entity]]
name = "cube"
[entity.Transform]
translation = [0, 0, 0]

[[track]]
entity = "cube"
field = "Transform"
keys = [
  { time = 0, rotation_degrees = [0, 0, 0], interpolation = "linear" },
  { time = 2, rotation_degrees = [0, 180, 0] },
]
`;
  assert.deepEqual(tracks(SCENE)[0].keys, [
    { time: 0, rotation_degrees: [0, 0, 0], interpolation: "linear" },
    { time: 2, rotation_degrees: [0, 180, 0] },
  ]);
  assert.deepEqual([...trackFields(SCENE, "cube")], ["Transform.rotation_degrees"]);
  // Properties: the parts keyed are animated.
  const model = entityModel(keyTrack(SCENE, "main", "cube", "Transform.translation", 1, [0, 2, 0]) || "", 0);
  assert.deepEqual(model && model.components[0].fields.map((f) => [f.key, !!f.animated]), [["translation", true]]);
  // A translation at a new time: a key of its own, in the same track.
  const moved = keyTrack(SCENE, "main", "cube", "Transform.translation", 1, [0, 2, 0]);
  assert.deepEqual(moved && tracks(moved).length, 1);
  assert.ok(moved && moved.includes(`  { time = 1, translation = [0, 2, 0] },\n`), moved || "");
  assert.deepEqual(moved && [...trackFields(moved, "cube")], ["Transform.translation", "Transform.rotation_degrees"]);
  // At a key's time: that key gets it, its rotation and interpolation kept.
  const both = keyTrack(SCENE, "main", "cube", "Transform.translation", 0, [1, 0, 0]);
  assert.ok(both && both.includes(`{ time = 0, translation = [1, 0, 0], rotation_degrees = [0, 0, 0], interpolation = "linear" }`), both || "");
  // A rotation as the gizmo reads it (X 180, Y 45, Z 180 is Y 135): near its neighbours.
  const turned = keyTrack(SCENE, "main", "cube", "Transform.rotation_degrees", 1.5, [180, 45, 180]);
  assert.deepEqual(turned && tracks(turned)[0].keys?.[1], { time: 1.5, rotation_degrees: [0, 135, 0] });
  // An even scale as a number; a new track for an entity with none.
  const fresh = keyTrack(SCENE, "pop", "cube", "Transform.scale", 0, [2, 2, 2]);
  assert.ok(fresh && fresh.endsWith(`[[track]]\nanimation = "pop"\nentity = "cube"\nfield = "Transform"\nkeys = [\n  { time = 0, scale = 2 },\n]\n`), fresh || "");
  assert.equal(keyTrack(SCENE, "main", "cube", "Transform.rotation", 0, [0, 0, 0, 1]), null, "parts as files key them");
  // The Timeline: a part changed, a part taken away (the last: the key goes).
  const at = { track: 0, entity: "cube", field: "Transform" };
  const set = editTrack(both || "", { kind: "set_key", ...at, key: 0, part: "translation", value: [5, 0, 0] });
  assert.deepEqual(set && tracks(set)[0].keys?.[0].translation, [5, 0, 0]);
  const less = editTrack(both || "", { kind: "set_key", ...at, key: 0, part: "translation", value: null });
  assert.deepEqual(less && tracks(less)[0].keys?.[0], { time: 0, rotation_degrees: [0, 0, 0], interpolation: "linear" });
  const gone = editTrack(SCENE, { kind: "set_key", ...at, key: 1, part: "rotation_degrees", value: null });
  assert.equal(gone && tracks(gone)[0].keys?.length, 1);
  assert.equal(editTrack(SCENE, { kind: "set_key", ...at, key: 0, part: "scale", value: [1, 2] }), null);
  // Removing the Transform removes its track.
  const removed = removeComponent(SCENE, 0, "Transform");
  assert.deepEqual(removed && tracks(removed), []);
});

test("renaming an entity renames its tracks; deleting it or the component deletes them", () => {
  const renamed = renameEntity(ANIMATED, 0, "box");
  assert.deepEqual(renamed && tracks(renamed).map((t) => t.entity), ["box", "lamp"]);
  assert.deepEqual(tracks(deleteEntity(ANIMATED, 1)).map((t) => t.entity), ["cube"]);
  const removed = removeComponent(ANIMATED, 1, "Light");
  assert.deepEqual(removed && tracks(removed).map((t) => t.entity), ["cube"]);
  assert.equal(removeComponent(ANIMATED, 1, "Transform"), null);
});
