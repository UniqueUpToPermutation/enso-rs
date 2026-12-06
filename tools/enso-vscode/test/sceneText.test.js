// @ts-check
// `npm test`: the scene editor's file side (sceneText.js).
"use strict";

const test = require("node:test");
const assert = require("node:assert");
const path = require("path");
const { helperRun, setTranslation } = require("../sceneText");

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

test("the helper: a project's app, or an example in the enso source", () => {
  const project = path.join(path.sep, "work", "my-game");
  assert.deepEqual(helperRun(project).args, ["run", "--quiet", "-p", "app"]);
  const enso = path.resolve(__dirname, "..", "..", "..");
  const example = path.join(enso, "crates", "enso-examples", "projects", "static_mesh");
  const run = helperRun(example);
  assert.deepEqual(run.args, ["run", "--quiet", "--manifest-path", "../../../../Cargo.toml", "-p", "enso-examples", "--example", "static_mesh"]);
  assert.equal(run.cwd, example);
});
