// @ts-check
// The undo history shared by all of enso's panels: content browsers, the
// Properties view, and the Projects view's folder commands. Panels send
// changes; the extension makes them and records each as a step here, and
// undoes and redoes them itself (so a step outlives the panel that made
// it). No `vscode` import, so it's testable with plain Node.
//
// A step is { label, undo(), redo() } (async). Steps for content files are
// made by `contentSteps` from content.js's fileOps; deleted things are
// copied into a stash folder first so they can come back (VS Code can't
// restore from the OS trash).
"use strict";

const fs = require("fs");
const path = require("path");
const content = require("./content");

/** Steps kept; older ones are forgotten. */
const LIMIT = 200;

/** @typedef {{ label: string, undo: () => Promise<void>, redo: () => Promise<void> }} Step */

class History {
  constructor() {
    /** @type {Step[]} */
    this.undoStack = [];
    /** @type {Step[]} */
    this.redoStack = [];
    /** Something to wait for before undoing (panels writing what's pending). @type {() => Promise<void>} */
    this.beforeUndo = async () => {};
    /** @type {Set<(labels: { undo: string | null, redo: string | null }) => void>} */
    this.listeners = new Set();
    /** Undo/redo run one at a time. */
    this.busy = Promise.resolve();
  }

  /** The next steps' labels ("renaming logo.png"), for the panels' buttons. */
  labels() {
    const last = (/** @type {Step[]} */ stack) => (stack.length ? stack[stack.length - 1].label : null);
    return { undo: last(this.undoStack), redo: last(this.redoStack) };
  }

  /** Call `listener` with the labels now and whenever they change; returns a function that stops it. */
  subscribe(listener) {
    this.listeners.add(listener);
    listener(this.labels());
    return () => this.listeners.delete(listener);
  }

  changed() {
    const labels = this.labels();
    for (const listener of this.listeners) listener(labels);
  }

  /** Record a step that was just done (a new change: redo is gone). @param {Step} step */
  push(step) {
    this.redoStack = [];
    this.undoStack.push(step);
    if (this.undoStack.length > LIMIT) this.undoStack.shift();
    this.changed();
  }

  /** Undo the last step. A step that fails is dropped (its files are in an unknown state) and the error thrown. */
  undo() {
    return this.run(this.undoStack, this.redoStack, (step) => step.undo());
  }

  redo() {
    return this.run(this.redoStack, this.undoStack, (step) => step.redo());
  }

  /** @param {Step[]} from @param {Step[]} to @param {(step: Step) => Promise<void>} act */
  run(from, to, act) {
    const go = async () => {
      await this.beforeUndo();
      const step = from.pop();
      if (!step) return;
      try {
        await act(step);
        to.push(step);
      } finally {
        this.changed();
      }
    };
    const done = this.busy.then(go, go);
    this.busy = done.catch(() => {});
    return done;
  }
}

/**
 * Steps for one content folder `root` (and the shared `stashDir`), each
 * done when made: `make(...)` does the change and returns its step. `id()`
 * names stashes (unique across the session).
 * @param {string} root @param {string} stashDir @param {(full: string) => Promise<void>} trashFn
 * @param {() => string} id
 */
function contentSteps(root, stashDir, trashFn, id) {
  const ops = content.fileOps(root, stashDir, trashFn);
  const name = (/** @type {string} */ p) => p.split("/").pop() || p;
  const names = (/** @type {string[]} */ paths) => (paths.length === 1 ? name(paths[0]) : `${paths.length} items`);
  /** Write a settings file's text (null: no file). @param {string} rel @param {string | null} text */
  const setText = async (rel, text) => {
    const full = content.resolveInside(root, rel, { toml: true });
    if (!full) throw new Error(`not a settings file in the content folder: ${JSON.stringify(rel)}`);
    if (text === null) await fs.promises.rm(full, { force: true });
    else await fs.promises.writeFile(full, text, "utf8");
  };
  return {
    /** A settings file went from `before` to `after` (written now). @returns {Promise<Step>} */
    async settings(/** @type {string} */ rel, /** @type {string | null} */ before, /** @type {string | null} */ after) {
      await setText(rel, after);
      return { label: `settings change in ${name(rel)}`, undo: () => setText(rel, before), redo: () => setText(rel, after) };
    },
    /** Move `paths` to the trash (copied to the stash first). @returns {Promise<Step>} */
    async trash(/** @type {string[]} */ paths) {
      const stash = id();
      await ops.trash(paths, stash);
      return {
        label: `deleting ${names(paths)}`,
        undo: () => ops.restore(paths, stash),
        redo: () => ops.trash(paths, stash),
      };
    },
    /** `paths` were just made (a new folder, things copied in); undo moves them into the stash. @returns {Step} */
    created(/** @type {string[]} */ paths, /** @type {string} */ what = "adding") {
      const stash = id();
      return {
        label: `${what} ${names(paths)}`,
        undo: () => ops.stash(paths, stash),
        redo: () => ops.restore(paths, stash),
      };
    },
    /** Rename each [from, to] in order. @returns {Promise<Step>} */
    async rename(/** @type {[string, string][]} */ pairs) {
      await ops.rename(pairs);
      const back = pairs.map(([from, to]) => [to, from]).reverse();
      return { label: `renaming ${name(pairs[0][0])}`, undo: () => ops.rename(back), redo: () => ops.rename(pairs) };
    },
    /** Make folder `rel` (its parent exists). @returns {Promise<Step>} */
    async newFolder(/** @type {string} */ rel) {
      const full = content.resolveInside(root, rel);
      if (!full) throw new Error(`not a folder in the content folder: ${JSON.stringify(rel)}`);
      await fs.promises.mkdir(full);
      return this.created([rel], "making folder");
    },
    ops,
  };
}

/** A stash folder for the session, and stash names in it. @param {string} tmp */
function makeStash(tmp) {
  const dir = fs.mkdtempSync(path.join(tmp, "enso-undo-"));
  let n = 0;
  return { dir, id: () => `s${++n}`, dispose: () => fs.rmSync(dir, { recursive: true, force: true }) };
}

module.exports = { History, contentSteps, makeStash, LIMIT };
