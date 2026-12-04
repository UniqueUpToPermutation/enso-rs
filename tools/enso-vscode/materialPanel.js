// @ts-check
// The material inspector (docs/design/materials.md §9): a tab per material
// or function, running enso-webview's MaterialInspector
// (crates/enso-webview/src/material.rs). This side asks the project's enso
// to describe the file (`enso-content-builder --inspect`, content.js) and
// sends the result over, and asks again whenever it or a function file of
// its content folder changes. Message formats: the doc comment at the top of material.rs.
"use strict";

const vscode = require("vscode");
const path = require("path");
const content = require("./content");
const projects = require("./projects");
const { webviewHtml } = require("./webviewHtml");

/** Open inspectors, by the material's absolute path. @type {Map<string, vscode.WebviewPanel>} */
const panels = new Map();
/** Wait this long after a change before inspecting again (saves come in bursts). */
const SETTLE_MS = 300;

/**
 * Register `enso.inspectMaterial` and `enso.inspectFunction` (at
 * activation; the same thing, two menu titles). The argument names the
 * file: `{ project: { path }, content, file }` (a Projects view item, or
 * the content browser's request).
 * @param {vscode.ExtensionContext} context @param {vscode.OutputChannel} log
 */
function register(context, log) {
  /** @param {any} item */
  const run = (item) => {
    if (item && item.project && typeof item.content === "string" && typeof item.file === "string") {
      inspect(context, item.project.path, item.content, item.file, log);
    }
  };
  context.subscriptions.push(
    vscode.commands.registerCommand("enso.inspectMaterial", run),
    vscode.commands.registerCommand("enso.inspectFunction", run),
  );
}

/**
 * Show the inspector of `file` (a path in project `dir`'s content folder
 * `rel`), opening it if needed.
 * @param {vscode.ExtensionContext} context @param {string} dir @param {string} rel @param {string} file
 * @param {vscode.OutputChannel} log
 */
function inspect(context, dir, rel, file, log) {
  const root = path.join(dir, ...rel.split("/"));
  const full = content.resolveInside(root, file);
  if (!full) return;
  const key = projects.pathKey(full);
  const existing = panels.get(key);
  if (existing) {
    existing.reveal();
    return;
  }
  const media = vscode.Uri.joinPath(context.extensionUri, "media");
  const panel = vscode.window.createWebviewPanel(
    "enso.material",
    `${path.basename(file)} · ${file.toLowerCase().endsWith(".function.toml") ? "function" : "material"}`,
    vscode.ViewColumn.Active,
    { enableScripts: true, retainContextWhenHidden: true, localResourceRoots: [media] },
  );
  panel.iconPath = vscode.Uri.joinPath(media, "icon.svg");
  panels.set(key, panel);
  /** @param {any} message */
  const post = (message) => panel.webview.postMessage(message);
  // Where Build puts this content folder (which other materials share
  // the shader, as of then).
  const out = projects.outputFolder(dir, rel);

  // One inspection at a time; a change during one runs another after it.
  let ready = false;
  let running = false;
  let again = false;
  let disposed = false;
  const run = async () => {
    if (!ready || disposed) return;
    if (running) {
      again = true;
      return;
    }
    running = true;
    post({ type: "busy" });
    try {
      const inspection = await content.inspectMaterial(dir, file, root, out);
      if (!disposed) post({ type: "inspection", inspection });
    } catch (err) {
      const message = String(/** @type {Error} */ (err).message || err);
      log.appendLine(`material inspector: ${file}: ${message}`);
      if (!disposed) post({ type: "error", message });
    }
    running = false;
    if (again) {
      again = false;
      run();
    }
  };

  // Again when the material or a function changes (any function: which
  // ones it reads is the compiler's to say, and they're small).
  /** @type {NodeJS.Timeout | undefined} */
  let timer;
  const changed = (/** @type {vscode.Uri} */ uri) => {
    const name = uri.fsPath.toLowerCase();
    if (projects.pathKey(uri.fsPath) !== key && !name.endsWith(".function.toml")) return;
    clearTimeout(timer);
    timer = setTimeout(run, SETTLE_MS);
  };
  const watcher = vscode.workspace.createFileSystemWatcher(
    new vscode.RelativePattern(vscode.Uri.file(root), "**/*.{material,function}.toml"),
  );
  watcher.onDidChange(changed);
  watcher.onDidCreate(changed);
  watcher.onDidDelete(changed);

  panel.onDidDispose(() => {
    disposed = true;
    clearTimeout(timer);
    watcher.dispose();
    panels.delete(key);
  });
  panel.webview.onDidReceiveMessage(async (message) => {
    switch (message && message.type) {
      case "ready":
        ready = true;
        run();
        return;
      case "refresh":
        run();
        return;
      case "error":
        log.appendLine(`material inspector: ${message.message}`);
        return;
      case "open":
        // A material that shares the shader, or a function the graph
        // calls: its own inspector.
        if (typeof message.path === "string") inspect(context, dir, rel, message.path, log);
        return;
      case "open_file": {
        const target = content.resolveInside(root, message.path);
        if (target) await vscode.commands.executeCommand("vscode.open", vscode.Uri.file(target), vscode.ViewColumn.Beside);
        return;
      }
    }
  });
  panel.webview.html = webviewHtml(panel.webview, media, "material");
}

module.exports = { register, inspect };
