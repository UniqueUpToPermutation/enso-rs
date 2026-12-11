// @ts-check
// The extension's one undo history (undo.js), shared by every okami panel:
// content browsers (contentPanel.js), the Properties view
// (propertiesView.js) and the Projects view's folder commands
// (projectsPage.js). Panels `record` the changes they make, `subscribe`
// to hear of a change, and call `undo` / `redo` (Ctrl/Cmd+Z, or the okami:
// Undo / Redo commands; no buttons, owner 2026-12-07). Content browsers
// register a flusher, so their waiting settings edits are written before
// anything is undone.
"use strict";

const vscode = require("vscode");
const os = require("os");
const { History, contentSteps, makeStash } = require("./undo");

/** @type {History} */
let history;
/** @type {ReturnType<typeof makeStash>} */
let stash;
/** @type {vscode.OutputChannel} */
let log;
/** @type {Set<() => Promise<void>>} */
const flushers = new Set();

/** @param {vscode.ExtensionContext} context @param {vscode.OutputChannel} output */
function init(context, output) {
  log = output;
  history = new History();
  // Deleted things wait here so undo can bring them back; gone with the session.
  stash = makeStash(os.tmpdir());
  history.beforeUndo = async () => {
    await Promise.all([...flushers].map((flush) => flush()));
  };
  context.subscriptions.push(
    { dispose: () => stash.dispose() },
    vscode.commands.registerCommand("okami.undo", () => undo()),
    vscode.commands.registerCommand("okami.redo", () => redo()),
  );
}

/** The steps for a content folder (absolute path), made in the shared stash. @param {string} root */
function stepsFor(root) {
  return contentSteps(
    root,
    stash.dir,
    (full) => Promise.resolve(vscode.workspace.fs.delete(vscode.Uri.file(full), { recursive: true, useTrash: true })),
    stash.id,
  );
}

/** Record a step that was just done. @param {import("./undo").Step} step */
function push(step) {
  history.push(step);
}

/** @param {"undo" | "redo"} which */
async function apply(which) {
  try {
    await (which === "undo" ? history.undo() : history.redo());
  } catch (err) {
    const message = `okami: couldn't ${which}: ${/** @type {Error} */ (err).message}`;
    log.appendLine(message);
    vscode.window.showErrorMessage(message);
  }
}

function undo() {
  return apply("undo");
}

function redo() {
  return apply("redo");
}

/** Labels now and on every change. @param {(labels: { undo: string | null, redo: string | null }) => void} listener */
function subscribe(listener) {
  return history.subscribe(listener);
}

/** Run before every undo/redo (a content browser writing what's pending); returns a remover. @param {() => Promise<void>} flush */
function addFlusher(flush) {
  flushers.add(flush);
  return () => flushers.delete(flush);
}

function labels() {
  return history.labels();
}

module.exports = { init, stepsFor, push, undo, redo, subscribe, addFlusher, labels };
