// @ts-check
// `npm test`: the scene editor's file side (sceneText.js).
"use strict";

const test = require("node:test");
const assert = require("node:assert");
const path = require("path");
const { helperRun, setTransform, setTranslation } = require("../sceneText");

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
