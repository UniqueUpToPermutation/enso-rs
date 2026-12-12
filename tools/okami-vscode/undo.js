// @ts-check
// The undo history shared by all of okami's panels: content browsers, the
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
const references = require("./references");

/** Steps kept; older ones are forgotten. */
const LIMIT = 200;

/**
 * `inCode`: where Rust code still names what was moved (references.js).
 * @typedef {{ label: string, undo: () => Promise<void>, redo: () => Promise<void>, inCode?: { file: string, line: number, name: string }[] }} Step
 */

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

  /** The next steps' labels ("renaming logo.png"). */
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
 * @param {(paths: string[]) => string | null} [unsaved] the name of an open file with unsaved changes that's one of these (absolute), or in one
 */
function contentSteps(root, stashDir, trashFn, id, unsaved = () => null) {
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
  /**
   * Move each [from, to], and change what names them (references.js): all or
   * nothing. Undoing moves them back the same way, so other edits made to
   * those files since are kept.
   * @returns {Promise<Step>}
   */
  const move = async (/** @type {[string, string][]} */ pairs, /** @type {string} */ label) => {
    if (references.isEngineContent(root)) {
      throw new Error("okami's code lists its own assets by path (crates/okami-asset/src): move it there by hand");
    }
    const run = async (/** @type {[string, string][]} */ list) => {
      const edits = references.plan(root, list);
      const open = unsaved([...list.map(([from]) => path.join(root, ...from.split("/"))), ...edits.map((e) => e.from)]);
      if (open) throw new Error(`${open} has unsaved changes: save it first`);
      /** What puts back what was done, the last first. @type {(() => Promise<void>)[]} */
      const back = [];
      try {
        for (const [from, to] of list) {
          await ops.rename([[from, to]]);
          back.unshift(() => ops.rename([[to, from]]));
        }
        for (const { to, before, after } of edits) {
          back.unshift(() => fs.promises.writeFile(to, before, "utf8"));
          await fs.promises.writeFile(to, after, "utf8");
        }
      } catch (err) {
        for (const undo of back) await undo().catch(() => {});
        throw err;
      }
    };
    await run(pairs);
    const back = pairs.map(([from, to]) => /** @type {[string, string]} */ ([to, from])).reverse();
    return { label, undo: () => run(back), redo: () => run(pairs), inCode: references.inCode(root, pairs) };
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
      try {
        await ops.trash(paths, stash);
      } catch (err) {
        // All or nothing: those gone come back (one in use stops the rest).
        for (const p of paths) await ops.restore([p], stash).catch(() => {});
        throw err;
      }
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
    /** Rename each [from, to] in order ([`move`](move)). @returns {Promise<Step>} */
    async rename(/** @type {[string, string][]} */ pairs) {
      return move(pairs, `renaming ${name(pairs[0][0])}`);
    },
    /**
     * Move each [from, to] (content.js's `movePairs`); `count` things, for
     * the label (their settings files aren't counted).
     * @returns {Promise<Step>}
     */
    async move(/** @type {[string, string][]} */ pairs, count = pairs.length) {
      return move(pairs, `moving ${count === 1 ? name(pairs[0][0]) : `${count} items`}`);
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
  const dir = fs.mkdtempSync(path.join(tmp, "okami-undo-"));
  let n = 0;
  return { dir, id: () => `s${++n}`, dispose: () => fs.rmSync(dir, { recursive: true, force: true }) };
}

module.exports = { History, contentSteps, makeStash, LIMIT };
