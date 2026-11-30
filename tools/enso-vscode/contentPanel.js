// @ts-check
// The content browser: a webview per content folder running enso-webview's
// ContentBrowser (crates/enso-webview/src/content.rs). This side owns the
// files: it lists the folder (and again whenever it changes), sends
// previews when asked, writes and deletes the TOML settings the browser
// edits, makes folders, trashes, stashes, restores and renames (undoably:
// content.js fileOps), copies in what's dropped, and gets the importers'
// settings from `enso-content-builder --describe`.
// Message formats: the doc comment at the top of content.rs.
"use strict";

const vscode = require("vscode");
const fs = require("fs");
const os = require("os");
const path = require("path");
const content = require("./content");
const projects = require("./projects");
const { webviewHtml } = require("./webviewHtml");

/** @type {Map<string, vscode.WebviewPanel>} content folder → its browser */
const panels = new Map();
/**
 * content folder → copies absolute `sources` into it (folder `target`)
 * through its open browser, so the browser can undo it.
 * @type {Map<string, (target: string, sources: string[]) => Promise<void>>}
 */
const importers = new Map();
/** content folder → posts a message to its (loaded) browser. @type {Map<string, (message: any) => void>} */
const posters = new Map();
/** Fires when a browser changed files (so the Projects view's folders can refresh). */
const changed = new vscode.EventEmitter();
/** @type {Map<string, Promise<any>>} project folder → its schema (asked once per session) */
const schemas = new Map();

/**
 * Open (or reveal) the content browser of one of the project's content
 * folders: `rel`, relative to the project (`content`, or
 * `crates/foo/content`; see projects.contentFolders).
 * @param {vscode.ExtensionContext} context @param {string} dir the project
 * @param {vscode.OutputChannel} log @param {string} [rel]
 * @param {string} [folder] the folder in it to show
 * @param {string} [select] a file in it to select (its settings in the inspector)
 */
function showContent(context, dir, log, rel = projects.CONTENT_DIR, folder = "", select = undefined) {
  const root = path.join(dir, ...rel.split("/"));
  const key = projects.pathKey(root);
  const projectKey = projects.pathKey(dir);
  const existing = panels.get(key);
  if (existing) {
    existing.reveal();
    const post = posters.get(key);
    if (post) post({ type: "navigate", folder, select });
    return existing;
  }
  const project = projects.describe(dir).name;
  // The project's own content is just "the content"; a crate's says whose.
  const name = rel === projects.CONTENT_DIR ? project : `${project} · ${rel}`;
  const media = vscode.Uri.joinPath(context.extensionUri, "media");
  const panel = vscode.window.createWebviewPanel(
    "enso.content",
    `enso content · ${name}`,
    vscode.ViewColumn.Active,
    { enableScripts: true, retainContextWhenHidden: true, localResourceRoots: [media] },
  );
  panel.iconPath = vscode.Uri.joinPath(media, "icon.svg");
  panels.set(key, panel);

  let ready = false;
  /** @param {any} message */
  const post = (message) => {
    if (ready) panel.webview.postMessage(message);
  };
  const sendListing = () => {
    if (!fs.existsSync(root)) fs.mkdirSync(root, { recursive: true });
    post({ type: "content", project: name, ...content.scanContent(root) });
  };
  const sendSchema = (fresh = false) => {
    if (!projects.ensoSourceOf(dir)) {
      post({
        type: "schema_error",
        message: `${project} isn't linked to enso on this machine (its .enso link), so its importers can't be asked. Use "Link Project to enso on This Machine…" on the project.`,
      });
      return;
    }
    if (fresh || !schemas.has(projectKey)) schemas.set(projectKey, content.describe(dir));
    post({ type: "status", message: "Asking enso for its importers (the first time compiles the builder)…" });
    /** @type {Promise<any>} */ (schemas.get(projectKey)).then(
      (schema) => post({ type: "schema", schema }),
      (err) => {
        schemas.delete(projectKey);
        log.appendLine(`content browser: enso-content-builder --describe failed:\n${err.message}`);
        post({ type: "schema_error", message: err.message });
      },
    );
  };

  // Rescan on changes, a little after the last one (saves come in bursts).
  /** @type {NodeJS.Timeout | undefined} */
  let timer;
  const watcher = vscode.workspace.createFileSystemWatcher(new vscode.RelativePattern(vscode.Uri.file(root), "**/*"));
  const changed = () => {
    clearTimeout(timer);
    timer = setTimeout(sendListing, 150);
  };
  watcher.onDidChange(changed);
  watcher.onDidCreate(changed);
  watcher.onDidDelete(changed);

  // What undo may need back (deleted things, undone creations), for as
  // long as the panel (and so its history) lives.
  const stashDir = fs.mkdtempSync(path.join(os.tmpdir(), "enso-content-stash-"));
  const ops = content.fileOps(root, stashDir, (full) =>
    Promise.resolve(vscode.workspace.fs.delete(vscode.Uri.file(full), { recursive: true, useTrash: true })),
  );
  /** Run a file operation; failures are shown in the browser and logged. Always relists. */
  const run = async (/** @type {string} */ what, /** @type {() => Promise<any>} */ op) => {
    try {
      return await op();
    } catch (err) {
      const text = `${what}: ${/** @type {Error} */ (err).message}`;
      log.appendLine(`content browser: ${text}`);
      post({ type: "op_error", message: text });
      return undefined;
    } finally {
      sendListing();
      changed.fire(undefined);
    }
  };

  /** Copy `sources` (absolute paths) into `target`; the browser records it for undo. */
  const importPaths = async (/** @type {string} */ target, /** @type {string[]} */ sources) => {
    if (!sources.length) return;
    const created = await vscode.window.withProgress(
      { location: vscode.ProgressLocation.Notification, title: "enso: copying into content…" },
      () => run("Couldn't copy in", () => ops.importPaths(target, sources)),
    );
    if (created && created.length) post({ type: "imported", paths: created });
  };
  importers.set(key, importPaths);

  panel.onDidDispose(() => {
    panels.delete(key);
    importers.delete(key);
    posters.delete(key);
    clearTimeout(timer);
    watcher.dispose();
    fs.rm(stashDir, { recursive: true, force: true }, () => {});
  });

  panel.webview.onDidReceiveMessage(async (message) => {
    switch (message && message.type) {
      case "ready":
        ready = true;
        posters.set(key, post);
        sendListing();
        if (folder || select) post({ type: "navigate", folder, select });
        sendSchema();
        return;
      case "error":
        log.appendLine(`content browser: ${message.message}`);
        return;
      case "read":
        post(content.readPreview(root, message.path));
        return;
      case "write": {
        const file = content.resolveInside(root, message.path, { toml: true });
        if (!file || typeof message.text !== "string") return refuse(log, "write", message.path);
        try {
          await fs.promises.writeFile(file, message.text, "utf8");
        } catch (err) {
          vscode.window.showErrorMessage(`enso: couldn't save content/${message.path}: ${/** @type {Error} */ (err).message}`);
        }
        return;
      }
      case "delete": {
        const file = content.resolveInside(root, message.path, { toml: true });
        if (!file) return refuse(log, "delete", message.path);
        await fs.promises.rm(file, { force: true });
        return;
      }
      case "trash":
        await run("Couldn't delete", () => ops.trash(message.paths, message.stash));
        return;
      case "stash":
        await run("Couldn't undo", () => ops.stash(message.paths, message.stash));
        return;
      case "restore":
        await run("Couldn't bring back", () => ops.restore(message.paths, message.stash));
        return;
      case "rename":
        await run("Couldn't rename", () => ops.rename(message.pairs));
        return;
      case "import": {
        // Dropped onto the browser (media/main.js): paths from VS Code's
        // Explorer, or files the page read from the OS.
        const target = typeof message.target === "string" ? message.target : "";
        if (Array.isArray(message.uris)) {
          const sources = message.uris
            .map((/** @type {string} */ u) => vscode.Uri.parse(u))
            .filter((/** @type {vscode.Uri} */ u) => u.scheme === "file")
            .map((/** @type {vscode.Uri} */ u) => u.fsPath);
          await importPaths(target, sources);
          return;
        }
        const created = await vscode.window.withProgress(
          { location: vscode.ProgressLocation.Notification, title: "enso: copying into content…" },
          () => run("Couldn't copy in", () => ops.importFiles(target, message.files)),
        );
        if (created && created.length) post({ type: "imported", paths: created });
        return;
      }
      case "import_dialog": {
        // The Import… button: VS Code's own picker. Windows and Linux
        // pickers can't take files and folders at once, so the browser asks
        // for one or the other.
        const target = typeof message.target === "string" ? message.target : "";
        const folders = message.folders === true;
        const picked = await vscode.window.showOpenDialog({
          canSelectMany: true,
          canSelectFiles: !folders,
          canSelectFolders: folders,
          openLabel: "Copy into content",
          title: `Copy ${folders ? "folders" : "files"} into ${target ? `${rel}/${target}` : rel}`,
        });
        if (picked) await importPaths(target, picked.map((u) => u.fsPath));
        return;
      }
      case "create_folder": {
        const folder = content.resolveInside(root, message.path);
        if (!folder) return refuse(log, "create the folder", message.path);
        try {
          // Not recursive: the parent must exist, and an existing folder is an error.
          await fs.promises.mkdir(folder);
        } catch (err) {
          vscode.window.showErrorMessage(`enso: couldn't make content/${message.path}: ${/** @type {Error} */ (err).message}`);
        }
        sendListing();
        changed.fire(undefined);
        return;
      }
      case "open": {
        const file = content.resolveInside(root, message.path);
        if (file) await vscode.commands.executeCommand("vscode.open", vscode.Uri.file(file), vscode.ViewColumn.Beside);
        return;
      }
      case "reveal": {
        const file = content.resolveInside(root, message.path);
        if (!file) return;
        // The Explorer view if the file is in the workspace, else the OS's.
        const inWorkspace = vscode.workspace.getWorkspaceFolder(vscode.Uri.file(file));
        await vscode.commands.executeCommand(inWorkspace ? "revealInExplorer" : "revealFileInOS", vscode.Uri.file(file));
        return;
      }
      case "build":
        await vscode.commands.executeCommand("enso.buildContent", { project: { path: dir }, content: rel });
        return;
      case "describe":
        sendSchema(true);
        return;
    }
  });
  panel.webview.html = webviewHtml(panel.webview, media, "content");
  return panel;
}

/**
 * Send `message` to the open (loaded) browser of a project's content
 * folder `rel`; false if there isn't one. The Projects view's folder menu
 * does its work there when it can, so it's undoable.
 * @param {string} dir @param {string} rel @param {any} message
 */
function tellBrowser(dir, rel, message) {
  const post = posters.get(projects.pathKey(path.join(dir, ...rel.split("/"))));
  if (!post) return false;
  post(message);
  return true;
}

/**
 * Copy `sources` (absolute paths) into folder `target` of a project's
 * content folder `rel`: dropped onto it in the Projects view. Through its browser
 * when that's open (so it can be undone there), else directly.
 * @param {string} dir the project @param {string} rel @param {string[]} sources
 * @param {vscode.OutputChannel} log
 */
async function importInto(dir, rel, sources, log, target = "") {
  const root = path.join(dir, ...rel.split("/"));
  const viaPanel = importers.get(projects.pathKey(root));
  if (viaPanel) return viaPanel(target, sources);
  try {
    const ops = content.fileOps(root, os.tmpdir(), async () => {});
    const created = await vscode.window.withProgress(
      { location: vscode.ProgressLocation.Notification, title: "enso: copying into content…" },
      () => ops.importPaths(target, sources),
    );
    changed.fire(undefined);
    vscode.window.showInformationMessage(`enso: copied ${created.join(", ")} into ${rel}${target ? `/${target}` : ""}.`);
  } catch (err) {
    log.appendLine(`content: couldn't copy into ${rel}: ${/** @type {Error} */ (err).message}`);
    vscode.window.showErrorMessage(`enso: couldn't copy into ${rel}: ${/** @type {Error} */ (err).message}`);
  }
}

/** @param {vscode.OutputChannel} log @param {string} what @param {unknown} rel */
function refuse(log, what, rel) {
  log.appendLine(`content browser: refused to ${what} ${JSON.stringify(rel)} (only plain paths inside content/; writes only .toml files)`);
}

module.exports = { showContent, importInto, tellBrowser, onDidChangeFiles: changed.event };
