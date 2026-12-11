// @ts-check
// `npm test`: finding a Rust type's definition from its path (typeSource.js).
"use strict";

const test = require("node:test");
const assert = require("node:assert");
const { shortName, rank, definitionsIn } = require("../typeSource");

test("the name is the path's last segment", () => {
  assert.strictEqual(shortName("okami_visual::scene::RenderSceneGlobals"), "RenderSceneGlobals");
  assert.strictEqual(shortName("Plain"), "Plain");
});

test("the file matching the crate and modules wins", () => {
  const places = [
    { file: "/w/crates/okami-sim/src/blocks.rs" },
    { file: "/w/crates/okami-visual/src/text/mod.rs" },
    { file: "/w/crates/okami-visual/src/scene.rs" },
  ];
  assert.strictEqual(rank("okami_visual::scene::RenderSceneGlobals", places)[0].file, "/w/crates/okami-visual/src/scene.rs");
  // A module that's a folder (`text/mod.rs`).
  assert.strictEqual(rank("okami_visual::text::TextDraw", places)[0].file, "/w/crates/okami-visual/src/text/mod.rs");
  // Nothing matches: the first found stays first.
  assert.strictEqual(rank("other::Thing", places)[0].file, "/w/crates/okami-sim/src/blocks.rs");
});

test("definitions are found by keyword and whole name", () => {
  const text = [
    "use crate::RenderSceneGlobals;",
    "/// The globals.",
    "#[derive(Debug)]",
    "pub struct RenderSceneGlobals {",
    "    pub(crate) struct SceneGlobalsMore;",
    "pub(crate) enum Mode { A }",
    "pub type RenderSet = (A, B);",
    "trait Component {}",
  ].join("\n");
  assert.deepStrictEqual(definitionsIn(text, "RenderSceneGlobals"), [{ line: 3, column: 11 }]);
  assert.deepStrictEqual(definitionsIn(text, "Mode"), [{ line: 5, column: 16 }]);
  assert.deepStrictEqual(definitionsIn(text, "RenderSet"), [{ line: 6, column: 9 }]);
  assert.deepStrictEqual(definitionsIn(text, "Component"), [{ line: 7, column: 6 }]);
  assert.deepStrictEqual(definitionsIn(text, "Missing"), []);
});
