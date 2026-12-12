// @ts-check
// `npm test`: the shared undo history (undo.js).
"use strict";

const test = require("node:test");
const assert = require("node:assert");
const fs = require("fs");
const os = require("os");
const path = require("path");
const { History, contentSteps, makeStash } = require("../undo");

function scratch() {
  return fs.mkdtempSync(path.join(os.tmpdir(), "okami-undo-test-"));
}

/** @param {string} root @param {Record<string, string>} files */
function write(root, files) {
  for (const [rel, text] of Object.entries(files)) {
    const full = path.join(root, ...rel.split("/"));
    fs.mkdirSync(path.dirname(full), { recursive: true });
    fs.writeFileSync(full, text);
  }
}

const read = (root, rel) => fs.readFileSync(path.join(root, ...rel.split("/")), "utf8");
const exists = (root, rel) => fs.existsSync(path.join(root, ...rel.split("/")));

function fixture() {
  const root = scratch();
  const stash = makeStash(os.tmpdir());
  const trashed = [];
  const steps = contentSteps(
    root,
    stash.dir,
    async (p) => {
      trashed.push(p);
      await fs.promises.rm(p, { recursive: true });
    },
    stash.id,
  );
  return { root, steps, history: new History(), trashed };
}

test("one history: undo and redo across kinds of step, labels for the panels", async () => {
  const { root, steps, history } = fixture();
  write(root, { "ui/a.png": "png", "ui/a.png.toml": "mips = false\n" });
  /** @type {any[]} */
  const seen = [];
  history.subscribe((labels) => seen.push(labels));
  history.push(await steps.settings("ui/a.png.toml", "mips = false\n", "mips = true\n"));
  history.push(await steps.rename([["ui/a.png", "ui/b.png"], ["ui/a.png.toml", "ui/b.png.toml"]]));
  history.push(await steps.newFolder("ui/new"));
  assert.deepStrictEqual(history.labels(), { undo: "making folder new", redo: null });

  await history.undo(); // the folder
  assert.ok(!exists(root, "ui/new"));
  await history.undo(); // the rename
  assert.strictEqual(read(root, "ui/a.png.toml"), "mips = true\n");
  await history.undo(); // the setting
  assert.strictEqual(read(root, "ui/a.png.toml"), "mips = false\n");
  assert.deepStrictEqual(history.labels(), { undo: null, redo: "settings change in a.png.toml" });
  await history.redo();
  await history.redo();
  await history.redo();
  assert.ok(exists(root, "ui/new") && exists(root, "ui/b.png") && read(root, "ui/b.png.toml") === "mips = true\n");
  assert.deepStrictEqual(seen[0], { undo: null, redo: null });
  assert.deepStrictEqual(seen.at(-1), { undo: "making folder new", redo: null });
});

test("deleting goes to the trash and comes back from the stash", async () => {
  const { root, steps, history, trashed } = fixture();
  write(root, { "a.png": "png", "a.png.toml": "x = 1\n" });
  history.push(await steps.trash(["a.png", "a.png.toml"]));
  assert.strictEqual(trashed.length, 2);
  assert.ok(!exists(root, "a.png"));
  await history.undo();
  assert.strictEqual(read(root, "a.png.toml"), "x = 1\n");
  await history.redo();
  assert.ok(!exists(root, "a.png"));
});

test("a new change clears redo; undo waits for the panels first", async () => {
  const { root, steps, history } = fixture();
  let flushed = 0;
  history.beforeUndo = async () => {
    flushed++;
  };
  history.push(await steps.settings("a.toml", null, "x = 1\n"));
  await history.undo();
  assert.strictEqual(flushed, 1);
  assert.ok(!exists(root, "a.toml"), "undoing a new settings file removes it");
  history.push(await steps.settings("a.toml", null, "x = 2\n"));
  assert.deepStrictEqual(history.labels(), { undo: "settings change in a.toml", redo: null });
});

test("a step that fails is dropped and reported", async () => {
  const { root, steps, history } = fixture();
  write(root, { "a.png": "png" });
  history.push(await steps.rename([["a.png", "b.png"]]));
  write(root, { "a.png": "something new" }); // in the way of undoing
  await assert.rejects(history.undo(), /exists/);
  assert.deepStrictEqual(history.labels(), { undo: null, redo: null });
  await assert.rejects(steps.settings("../x.toml", null, "x"), /not a settings file/);
});

test("several things moved are one step, and none are if one can't be", async () => {
  const { root, steps, history } = fixture();
  write(root, { "a.png": "a", "a.png.toml": "x = 1\n", "ui/b.png": "b", "to/keep.png": "k" });
  /** @type {[string, string][]} */
  const pairs = [["a.png", "to/a.png"], ["a.png.toml", "to/a.png.toml"], ["ui", "to/ui"]];
  history.push(await steps.move(pairs, 2));
  assert.strictEqual(history.labels().undo, "moving 2 items");
  assert.ok(exists(root, "to/a.png.toml") && exists(root, "to/ui/b.png") && !exists(root, "a.png"));
  await history.undo();
  assert.ok(exists(root, "a.png") && exists(root, "ui/b.png") && !exists(root, "to/ui"));
  await history.redo();
  assert.ok(exists(root, "to/ui/b.png"));
  await history.undo();
  await assert.rejects(steps.move([["a.png", "to/a.png"], ["ui/b.png", "to/keep.png"]]), /exists/);
  assert.ok(exists(root, "a.png") && !exists(root, "to/a.png"), "the first is back");
});

test("a delete that fails part way brings back what went", async () => {
  const root = scratch();
  const stash = makeStash(os.tmpdir());
  const steps = contentSteps(
    root,
    stash.dir,
    async (p) => {
      if (p.endsWith("busy.png")) throw new Error("in use");
      await fs.promises.rm(p, { recursive: true });
    },
    stash.id,
  );
  write(root, { "a.png": "a", "busy.png": "b" });
  await assert.rejects(steps.trash(["a.png", "busy.png"]), /in use/);
  assert.strictEqual(read(root, "a.png"), "a");
  assert.strictEqual(read(root, "busy.png"), "b");
});
