// @ts-check
// The material inspector (docs/design/materials.md §9): the default editor
// of `*.material.toml`, `*.texture.toml` (a texture graph: the same graph,
// baked; docs/design/asset-graphs.md) and `*.function.toml` (a custom
// editor, `enso.inspector`:
// clicking one in the Explorer opens it; *Reopen Editor With… → Text Editor*
// shows the TOML), running enso-webview's MaterialInspector
// (crates/enso-webview/src/material.rs). This side asks the project's enso
// to describe the file (`enso-content-builder --inspect`, content.js) and
// sends the result over, and asks again whenever it or a function file of
// its content folder changes. A material's live preview is a process of
// its own, run while the inspector shows it (materialPreview.js). The
// selected block (a node's, or one picked in Blocks) is shown in the
// Properties tab (propertiesView.js): the inspector is one of its sources.
// The selected node is previewed there too, by a second preview process
// (the *node preview*), started when a node is first selected.
// Message formats: the doc comment at the top of material.rs.
"use strict";

const vscode = require("vscode");
const path = require("path");
const content = require("./content");
const materialPreview = require("./materialPreview");
const projects = require("./projects");
const properties = require("./propertiesView");
const { webviewHtml } = require("./webviewHtml");

/** The custom editor's view type (package.json `customEditors`). */
const VIEW_TYPE = "enso.inspector";
/** Wait this long after a change before inspecting again (saves come in bursts). */
const SETTLE_MS = 300;

/**
 * The open inspectors: each one's panel, what Ctrl+S does in it, and how
 * to tell its view something (Ctrl+Z: `undo`).
 * @type {Set<{ panel: vscode.WebviewPanel, save: () => Promise<void>, post: (message: any) => void }>}
 */
const open = new Set();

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
    // Ctrl+S in an inspector (package.json `keybindings`): its file and
    // the function files it changed.
    vscode.commands.registerCommand("enso.saveInspector", async () => {
      for (const inspector of open) {
        if (inspector.panel.active) await inspector.save();
      }
    }),
    // Ctrl+Z, Ctrl+Shift+Z / Ctrl+Y in an inspector: its own history of
    // the changes made in it (the view keeps it; the document's undo
    // would miss the function files it changed).
    vscode.commands.registerCommand("enso.undoInspector", () => tell("undo")),
    vscode.commands.registerCommand("enso.redoInspector", () => tell("redo")),
    vscode.window.registerCustomEditorProvider(
      VIEW_TYPE,
      {
        // The inspector reads the file from disk (the builder does); the
        // document names it, and takes the inspector's edits (where the
        // nodes are, `[layout]`; comments), unsaved until Ctrl+S.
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
 * A document's text with `\n` line ends, as the view holds files (an
 * edit's `\n`s become the document's own line ends, CRLF on Windows: so
 * texts are compared, and sent, this way).
 * @param {vscode.TextDocument} document
 */
function textOf(document) {
  return document.getText().replace(/\r\n/g, "\n");
}

/**
 * Tell the active inspector's view `type` (`undo`, `redo`).
 * @param {string} type
 */
function tell(type) {
  for (const inspector of open) {
    if (inspector.panel.active) inspector.post({ type });
  }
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

  // The Properties tab follows this inspector while it's the active tab:
  // the selected block's details, on the latest inspection's blocks. A
  // link's other end clicked there is selected here (the Blocks tab).
  /** @type {any} */
  let blocks = null;
  /** @type {string | null} */
  let block = null;
  /** The selected node to preview in the Properties tab: `{ node?, output? }`, or null. @type {any} */
  let nodeShown = null;
  /** @type {import("./propertiesView").Source} */
  const source = {
    state: null,
    handle: (/** @type {any} */ message) => {
      if (message.type === "select" && typeof message.block === "string") post({ type: "select_block", block: message.block });
      // The node preview's square: a frame shown, the camera; start again.
      else if (message.type === "preview" && nodePreviewing && message.command && typeof message.command.type === "string") {
        nodePreviewing.send(message.command);
      } else if (message.type === "preview_start") startNodePreview();
    },
    // Followed or not by the Properties tab: its frames held meanwhile,
    // and shown again with what it last said.
    shown: (/** @type {boolean} */ shown) => {
      if (!shown) {
        nodeHeld.hide();
        return;
      }
      if (nodeStatus) properties.stream(source, { type: "preview", event: nodeStatus });
      const { newest, acknowledge } = nodeHeld.show();
      if (newest) properties.stream(source, { type: "preview", event: newest });
      for (let i = 0; i < acknowledge; i++) if (nodePreviewing) nodePreviewing.send({ type: "frame" });
    },
  };
  const showBlock = () => {
    properties.update(
      source,
      blocks ? { type: "block", engine: blocks, block, ...(nodeShown ? { preview: nodeShown } : {}) } : { type: "clear" },
    );
  };

  // The node preview: the same process as the live preview, told to show
  // the selected node (`show { node? , output? }`) and given the values
  // set in Bindings; its frames go to the Properties tab. Started when a
  // node is first selected, it runs until the inspector closes (a node
  // selected again shows at once); with nothing shown, it waits (nothing
  // acknowledged).
  /** @type {{ send: (command: any) => void, stop: () => void } | undefined} */
  let nodePreviewing;
  const nodeHeld = new materialPreview.HeldFrames();
  /** Its last `starting`, `loaded`, `error` or `stopped`, for a Properties tab that comes back. @type {any} */
  let nodeStatus = null;
  /** Bindings' values, as sent to the live preview: given to the node preview too. @type {Map<string, any>} */
  const values = new Map();
  const toNodePreview = (/** @type {any} */ event) => {
    if (event.type !== "frame") nodeStatus = event;
    if (nodeHeld.pass(event)) properties.stream(source, { type: "preview", event });
  };
  const startNodePreview = () => {
    if (nodePreviewing || disposed || !nodeShown || !materialPreview.hasPreview(file)) return;
    toNodePreview({ type: "starting" });
    const handle = materialPreview.startPreview({
      command: "cargo",
      args: materialPreview.previewArgs(file, root, dir),
      cwd: dir,
      onEvent: (event) => {
        if (nodePreviewing !== handle || disposed) return;
        if (event && event.type === "stopped") nodePreviewing = undefined;
        toNodePreview(event);
      },
      log: (line) => log.appendLine(line),
      label: "node preview",
    });
    nodePreviewing = handle;
    for (const [name, value] of values) handle.send({ type: "set", name, value });
    handle.send({ type: "show", ...nodeShown });
  };
  const stopNodePreview = () => {
    const handle = nodePreviewing;
    nodePreviewing = undefined;
    nodeHeld.show();
    if (handle) handle.stop();
  };
  properties.follow(source);
  panel.onDidChangeViewState((e) => {
    if (e.webviewPanel.active) properties.follow(source);
  });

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
      if (!disposed) {
        post({ type: "inspection", inspection, text: textOf(document) });
        blocks = inspection.blocks || null;
        showBlock();
      }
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
    new vscode.RelativePattern(vscode.Uri.file(root), "**/*.{material,texture,function}.toml"),
  );
  watcher.onDidChange(changed);
  watcher.onDidCreate(changed);
  watcher.onDidDelete(changed);

  // The live preview: run while the view wants it (`preview_start` …
  // `preview_stop`), started once the tab is visible; hidden, it's paused
  // (`HeldFrames`), not stopped, so its session under Workstreams (and a
  // graph of it opened over this tab) stays. Functions have none; a
  // texture graph's is the texture, baked on a card.
  let wantPreview = false;
  /** @type {{ send: (command: any) => void, stop: () => void } | undefined} */
  let previewing;
  const held = new materialPreview.HeldFrames();
  const startPreview = () => {
    if (previewing || disposed || !wantPreview || !panel.visible || !materialPreview.hasPreview(file)) return;
    post({ type: "preview", event: { type: "starting" } });
    const handle = materialPreview.startPreview({
      command: "cargo",
      args: materialPreview.previewArgs(file, root, dir),
      cwd: dir,
      // Only the running one's (a stopped one's last words come late).
      onEvent: (event) => {
        if (previewing !== handle || disposed) return;
        if (event && event.type === "stopped") previewing = undefined;
        if (held.pass(event)) post({ type: "preview", event });
      },
      log: (line) => log.appendLine(line),
    });
    previewing = handle;
  };
  const stopPreview = () => {
    const handle = previewing;
    previewing = undefined;
    held.show();
    if (handle) handle.stop();
  };
  panel.onDidChangeViewState(() => {
    if (!panel.visible) {
      held.hide();
      return;
    }
    const { newest, acknowledge } = held.show();
    if (newest) post({ type: "preview", event: newest });
    for (let i = 0; i < acknowledge; i++) if (previewing) previewing.send({ type: "frame" });
    startPreview();
  });

  // The function files changed here (their documents, unsaved): saved
  // with this one.
  /** @type {Map<string, vscode.TextDocument>} */
  const touched = new Map();
  // Whether anything changed here is unsaved, for the view's note.
  const unsaved = () => post({ type: "unsaved", unsaved: [document, ...touched.values()].some((d) => d.isDirty) });
  const save = async () => {
    const documents = [document, ...touched.values()].filter((d) => d.isDirty);
    let saved = true;
    for (const d of documents) saved = (await d.save()) && saved;
    if (!saved) log.appendLine(`material inspector: ${file}: couldn't save every change`);
    if (!disposed) unsaved();
  };
  const inspector = { panel, save, post };
  open.add(inspector);
  // Saved some other way (Save All, the text editor): the functions too.
  const onSave = vscode.workspace.onDidSaveTextDocument((d) => {
    if (d === document) save();
    else if ([...touched.values()].includes(d)) unsaved();
  });
  // The texts the view's own edits make, per document, not yet seen
  // changed to: those changes aren't sent back (by then the view may have
  // made another, and an old text sent back would undo it in the view).
  /** @type {Map<vscode.TextDocument, string[]>} */
  const echoes = new Map();
  // Its text changed (an edit here, an undo, the text editor): the view
  // draws places and comments from the text, saved or not.
  const onChange = vscode.workspace.onDidChangeTextDocument((event) => {
    if (disposed) return;
    const d = event.document;
    const rel = d === document ? undefined : [...touched].find(([, t]) => t === d)?.[0];
    if (d !== document && rel === undefined) return;
    unsaved();
    const text = textOf(d);
    const expected = echoes.get(d) || [];
    if (expected[0] === text) {
      expected.shift();
      return;
    }
    // From elsewhere: the view's edits in flight no longer apply.
    echoes.delete(d);
    post(rel === undefined ? { type: "text", text } : { type: "text", path: rel, text });
  });

  panel.onDidDispose(() => {
    disposed = true;
    open.delete(inspector);
    onSave.dispose();
    onChange.dispose();
    clearTimeout(timer);
    watcher.dispose();
    stopPreview();
    stopNodePreview();
    properties.forget(source);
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
      case "preview_start":
        wantPreview = true;
        startPreview();
        return;
      case "preview_stop":
        wantPreview = false;
        stopPreview();
        return;
      case "block":
        // The selected block: its details in the Properties tab (opened
        // beside, without focus, unless `enso.properties.revealOnSelect`
        // is off).
        block = typeof message.block === "string" ? message.block : null;
        {
          const preview = message.preview && typeof message.preview === "object" ? message.preview : null;
          const changed = JSON.stringify(preview) !== JSON.stringify(nodeShown);
          nodeShown = preview;
          if (preview && changed && nodePreviewing) nodePreviewing.send({ type: "show", ...preview });
          if (preview) startNodePreview();
        }
        showBlock();
        if (block && vscode.workspace.getConfiguration("enso").get("properties.revealOnSelect", true)) properties.reveal();
        return;
      case "preview":
        // A command for the preview process (a frame shown, a value, the camera).
        if (!message.command || typeof message.command.type !== "string") return;
        if (previewing) previewing.send(message.command);
        // Values for the node preview too (kept, for when it starts).
        if (message.command.type === "set" && typeof message.command.name === "string") {
          values.set(message.command.name, message.command.value);
          if (nodePreviewing) nodePreviewing.send(message.command);
        } else if (message.command.type === "reset") {
          if (typeof message.command.name === "string") values.delete(message.command.name);
          else values.clear();
          if (nodePreviewing) nodePreviewing.send(message.command);
        }
        return;
      case "error":
      case "log":
        log.appendLine(`material inspector: ${file}: ${message.message}`);
        return;
      case "open":
        // A material that shares the shader, or a function the graph
        // calls: its own inspector.
        if (typeof message.path === "string") inspect(context, dir, rel, message.path, log);
        return;
      case "read":
        if (typeof message.path !== "string") return;
        if (message.path.endsWith(".function.toml")) {
          // A function file, to change: as the editor has it (an unsaved
          // change of ours included).
          const full = content.resolveInside(root, message.path);
          if (!full) return;
          const target = await vscode.workspace.openTextDocument(vscode.Uri.file(full));
          touched.set(message.path, target);
          post({ type: "bytes", path: message.path, mtime: 0, data: Buffer.from(textOf(target)).toString("base64") });
          return;
        }
        // A parameter's texture, for its node's picture.
        post(content.readPreview(root, message.path));
        return;
      case "edit": {
        // Nodes were moved (or a comment changed): the file with its
        // `[layout]` changed, this one or (`path`) a function's in the
        // content folder. Only over the text the view had (else it gets
        // the file again, and the user moves again). Not saved: the
        // document shows it changed, and Ctrl+S saves it (`save`).
        if (typeof message.before !== "string" || typeof message.after !== "string") return;
        let target = document;
        if (typeof message.path === "string") {
          const full = content.resolveInside(root, message.path);
          if (!full) return;
          target = await vscode.workspace.openTextDocument(vscode.Uri.file(full));
          touched.set(message.path, target);
        }
        if (textOf(target) !== message.before) {
          log.appendLine(`material inspector: ${message.path || file}: changed elsewhere since; inspecting it again`);
          post(message.path ? { type: "text", path: message.path, text: textOf(target) } : { type: "text", text: textOf(target) });
          run();
          return;
        }
        const edit = new vscode.WorkspaceEdit();
        const whole = new vscode.Range(target.positionAt(0), target.positionAt(target.getText().length));
        edit.replace(target.uri, whole, message.after);
        const expected = echoes.get(target) || [];
        expected.push(message.after);
        echoes.set(target, expected);
        if (!(await vscode.workspace.applyEdit(edit))) {
          expected.splice(expected.indexOf(message.after), 1);
          log.appendLine(`material inspector: ${message.path || file}: couldn't change the file`);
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
