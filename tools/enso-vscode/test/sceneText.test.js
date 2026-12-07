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
