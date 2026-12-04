// @ts-check
// The material inspector (docs/design/materials.md §9): the default editor
// of `*.material.toml` and `*.function.toml` (a custom editor, `enso.inspector`:
// clicking one in the Explorer opens it; *Reopen Editor With… → Text Editor*
// shows the TOML), running enso-webview's MaterialInspector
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

/** The custom editor's view type (package.json `customEditors`). */
const VIEW_TYPE = "enso.inspector";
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
    vscode.window.registerCustomEditorProvider(
      VIEW_TYPE,
      {
        // The inspector reads the file from disk (the builder does); the
        // document names it, and takes the inspector's one edit: where the
        // nodes are (`[layout]`).
        resolveCustomTextEditor(document, panel) {
          const at = projects.locateContent(document.uri.fsPath);
          if (!at) {
            panel.webview.html = notInContent(document.uri.fsPath);
            return;
          }
          attach(context, panel, document, at.dir, at.rel, at.file, log);
        },
      },
      // One inspector per file; keep its state while the tab is hidden.
      { webviewOptions: { retainContextWhenHidden: true }, supportsMultipleEditorsPerDocument: false },
    ),
  );
}

/**
 * The page shown for a material or function outside every content folder.
 * @param {string} file
 */
function notInContent(file) {
  const escape = (/** @type {string} */ s) => s.replace(/[&<>"]/g, (c) => `&#${c.charCodeAt(0)};`);
  return `<!doctype html><html><body style="font-family: var(--vscode-font-family); color: var(--vscode-foreground); padding: 1em">
<p>${escape(path.basename(file))} isn't in a content folder of an enso project, so it can't be inspected.</p>
<p>To see its TOML: <b>Reopen Editor With… → Text Editor</b> (the editor's <b>⋯</b> menu).</p></body></html>`;
}

/**
 * Show the inspector of `file` (a path in project `dir`'s content folder
 * `rel`): its custom editor, which VS Code reveals if it's open.
 * @param {vscode.ExtensionContext} _context @param {string} dir @param {string} rel @param {string} file
 * @param {vscode.OutputChannel} _log
 */
async function inspect(_context, dir, rel, file, _log) {
  const full = content.resolveInside(path.join(dir, ...rel.split("/")), file);
  if (full) await vscode.commands.executeCommand("vscode.openWith", vscode.Uri.file(full), VIEW_TYPE);
}

/**
 * Run the inspector in `panel` (a custom editor's, of `document`) for
 * `file` (a path in project `dir`'s content folder `rel`).
 * @param {vscode.ExtensionContext} context @param {vscode.WebviewPanel} panel
 * @param {vscode.TextDocument} document @param {string} dir @param {string} rel @param {string} file @param {vscode.OutputChannel} log
 */
function attach(context, panel, document, dir, rel, file, log) {
  const root = path.join(dir, ...rel.split("/"));
  const full = path.join(root, ...file.split("/"));
  const key = projects.pathKey(full);
  const media = vscode.Uri.joinPath(context.extensionUri, "media");
  panel.webview.options = { enableScripts: true, localResourceRoots: [media] };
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
      if (!disposed) post({ type: "inspection", inspection, text: document.getText() });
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
      case "read":
        // A parameter's texture, for its node's picture.
        if (typeof message.path === "string") post(content.readPreview(root, message.path));
        return;
      case "edit": {
        // Nodes were moved: the file with its `[layout]` changed, this one
        // or (`path`) a function's in the content folder. Only over the
        // text the view had (else it gets the file again, and the user
        // moves again); saved, since the builder reads the file.
        if (typeof message.before !== "string" || typeof message.after !== "string") return;
        let target = document;
        if (typeof message.path === "string") {
          const full = content.resolveInside(root, message.path);
          if (!full) return;
          target = await vscode.workspace.openTextDocument(vscode.Uri.file(full));
        }
        if (target.getText() !== message.before) {
          run();
          return;
        }
        const edit = new vscode.WorkspaceEdit();
        const whole = new vscode.Range(target.positionAt(0), target.positionAt(message.before.length));
        edit.replace(target.uri, whole, message.after);
        if (!(await vscode.workspace.applyEdit(edit)) || !(await target.save())) {
          log.appendLine(`material inspector: ${message.path || file}: couldn't save where the nodes are`);
        }
        return;
      }
      case "open_file": {
        const target = content.resolveInside(root, message.path);
        // As text: "default" is the text editor, not this inspector.
        if (target) await vscode.commands.executeCommand("vscode.openWith", vscode.Uri.file(target), "default", vscode.ViewColumn.Beside);
        return;
      }
    }
  });
  panel.webview.html = webviewHtml(panel.webview, media, "material");
}

module.exports = { register, inspect };
