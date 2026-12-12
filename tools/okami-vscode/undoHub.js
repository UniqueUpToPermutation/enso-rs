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
const path = require("path");
const { pathKey } = require("./projects");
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
  history.beforeUndo = flush;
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
    unsaved,
  );
}

/** The name of an open file with unsaved changes that's one of `paths` or in one. @param {string[]} paths */
function unsaved(paths) {
  const places = paths.map((p) => pathKey(p));
  const doc = vscode.workspace.textDocuments.find((d) => {
    if (!d.isDirty || d.uri.scheme !== "file") return false;
    const key = pathKey(d.uri.fsPath);
    return places.some((place) => key === place || key.startsWith(place + path.sep));
  });
  return doc ? path.basename(doc.uri.fsPath) : null;
}

/** Record a step that was just done. @param {import("./undo").Step} step */
function push(step) {
  history.push(step);
  if (step.inCode && step.inCode.length) tellCode(step.inCode);
}

/** Rust code naming something moved isn't changed: say where. @param {{ file: string, line: number, name: string }[]} places */
async function tellCode(places) {
  const { file, line, name } = places[0];
  const more = places.length > 1 ? ` and ${places.length - 1} more` : "";
  for (const p of places) log.appendLine(`moved, but still named in code: ${p.name} at ${p.file}:${p.line + 1}`);
  const show = await vscode.window.showWarningMessage(
    `okami: Rust code still names ${name} where it was (${path.basename(file)}:${line + 1}${more}). Change it there too; the okami log lists them all.`,
    "Show",
  );
  if (show) await vscode.window.showTextDocument(vscode.Uri.file(file), { selection: new vscode.Range(line, 0, line, 0) });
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

/** Have the content browsers write what they're waiting to (before files are moved or deleted under them). */
async function flush() {
  await Promise.all([...flushers].map((write) => write()));
}

function labels() {
  return history.labels();
}

module.exports = { init, stepsFor, push, undo, redo, subscribe, addFlusher, flush, labels };
