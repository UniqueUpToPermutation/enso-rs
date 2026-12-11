// @ts-check
// Asking the tab that edits one of a scene's parts (an animation: the
// Timeline; a state machine: State Machines; a behaviour: Behaviours) to
// show it: the content browser asks (double-clicking it inside a scene),
// after opening the scene in its editor. The ask waits until that tab
// shows that scene, then the tab takes it (`take`) and tells its view
// `show { name }`.
"use strict";

const vscode = require("vscode");

/** @typedef {"animation" | "machine" | "behaviour"} PartKind */

/** The tab, by its view's id, for each kind. */
const VIEWS = { animation: "okami.timeline", machine: "okami.machines", behaviour: "okami.behaviours" };

/** @type {{ file: string, kind: string, name: string } | null} */
let pending = null;
const asked = new vscode.EventEmitter();

/**
 * Ask that scene `file` (its absolute path)'s part `name` of `kind` be
 * shown (before opening the scene: its editor then leaves the bottom panel
 * alone, `waiting`). False if `kind` isn't one.
 * @param {string} file @param {string} kind @param {string} name
 */
function ask(file, kind, name) {
  if (!(kind in VIEWS)) return false;
  pending = { file, kind, name };
  asked.fire(undefined);
  return true;
}

/** Bring the tab of `kind` forward. @param {string} kind */
async function focus(kind) {
  const view = VIEWS[/** @type {PartKind} */ (kind)];
  if (view) await vscode.commands.executeCommand(`${view}.focus`);
}

/** Whether a part of scene `file` waits to be shown. @param {string} file */
function waiting(file) {
  return pending !== null && pending.file === file;
}

/**
 * The name asked for, if a part of `kind` of scene `file` is waiting
 * (then it's taken: asked once).
 * @param {PartKind} kind @param {string} file @returns {string | null}
 */
function take(kind, file) {
  if (!pending || pending.kind !== kind || pending.file !== file) return null;
  const { name } = pending;
  pending = null;
  return name;
}

module.exports = { ask, focus, take, waiting, onDidRequest: asked.event };
