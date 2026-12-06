// @ts-check
// The scene editor (docs/design/scene-editor.md): the default editor of
// `*.scene.toml` (a custom text editor, `enso.sceneEditor`; *Reopen Editor
// With… → Text Editor* shows the TOML). The document is the truth: its
// text, saved or not, goes to the project's **helper** (its own program in
// editor mode, crates/enso-editor, run with `ENSO_EDITOR`), which draws it
// offscreen and streams frames into the tab (media/sceneView.js). Edits made
// here (a gizmo drag) change the document: unsaved until Ctrl+S, undone
// with Ctrl+Z, as any text edit (VS Code's own, the file being one).
"use strict";

const vscode = require("vscode");
const path = require("path");
const crypto = require("crypto");
const materialPreview = require("./materialPreview");
const projects = require("./projects");
const sceneText = require("./sceneText");

/** The custom editor's view type (package.json `customEditors`). */
const VIEW_TYPE = "enso.sceneEditor";
/** Typing in the text editor beside it: send the text once it pauses this long. */
const SEND_MS = 40;

/**
 * An open scene editor, as the Scene panel (sceneTree.js) sees it.
 * @typedef {{
 *   document: vscode.TextDocument,
 *   panel: vscode.WebviewPanel,
 *   selected: number | null,
 *   select: (index: number | null) => void,
 *   edit: (after: string) => Promise<boolean>,
 * }} SceneEditor
 */

/** @type {Set<SceneEditor>} */
const editors = new Set();
/** The one the Scene panel shows: the last active. @type {SceneEditor | undefined} */
let current;
/** Fired when `current` changes, or its text. */
const changed = new vscode.EventEmitter();

/** The scene editor the Scene panel shows, if any. */
function currentEditor() {
  return current;
}

/**
 * Register the scene editor (at activation).
 * @param {vscode.ExtensionContext} context @param {vscode.OutputChannel} log
 */
function register(context, log) {
  context.subscriptions.push(
    vscode.window.registerCustomEditorProvider(
      VIEW_TYPE,
      {
        resolveCustomTextEditor(document, panel) {
          const at = projects.locateContent(document.uri.fsPath);
          if (!at) {
            panel.webview.html = notInProject(document.uri.fsPath);
            return;
          }
          attach(context, panel, document, at.dir, at.file, log);
        },
      },
      // Its frames and camera kept while the tab is hidden.
      { webviewOptions: { retainContextWhenHidden: true }, supportsMultipleEditorsPerDocument: false },
    ),
  );
}

/** @param {string} s */
const escape = (s) => s.replace(/[&<>"]/g, (c) => `&#${c.charCodeAt(0)};`);

/** @param {string} file */
function notInProject(file) {
  return `<!doctype html><html><body style="font-family: var(--vscode-font-family); color: var(--vscode-foreground); padding: 1em">
<p>${escape(path.basename(file))} isn't in a content folder of an enso project, so it can't be shown.</p>
<p>To see its TOML: <b>Reopen Editor With… → Text Editor</b> (the editor's <b>⋯</b> menu).</p></body></html>`;
}

/** Where this window's inspection server listens (as extension.js's `config`). */
function inspectionAddress() {
  const c = vscode.workspace.getConfiguration("enso");
  return `${c.get("host", "127.0.0.1")}:${c.get("port", 7878)}`;
}

/** @param {vscode.TextDocument} document: its text with `\n` line ends. */
function textOf(document) {
  return document.getText().replace(/\r\n/g, "\n");
}

/**
 * Run the scene editor in `panel` for `document`, the scene `file` (its
 * path in project `dir`'s content folder).
 * @param {vscode.ExtensionContext} context @param {vscode.WebviewPanel} panel
 * @param {vscode.TextDocument} document @param {string} dir @param {string} file @param {vscode.OutputChannel} log
 */
function attach(context, panel, document, dir, file, log) {
  const media = vscode.Uri.joinPath(context.extensionUri, "media");
  panel.webview.options = { enableScripts: true, localResourceRoots: [media] };
  /** @param {any} message */
  const post = (message) => panel.webview.postMessage(message);
  let disposed = false;

  /** @type {{ send: (command: any) => void, stop: () => void } | undefined} */
  let helper;
  /** The helper said `ready`: it takes the scene. */
  let ready = false;
  /** The viewport's last size, for a helper (re)started after it was said. */
  /** @type {any} */
  let size;
  /** The gizmo's mode the viewport last chose (`gizmo` command), likewise. */
  /** @type {any} */
  let gizmo;
  /** @type {SceneEditor} */
  const editor = {
    document,
    panel,
    // The entity the gizmo is on: the Scene panel's selection.
    selected: null,
    select(index) {
      if (editor.selected === index) return;
      editor.selected = index;
      if (helper && ready) helper.send({ type: "select", entity: index });
    },
    // The whole text replaced, as one edit (one Ctrl+Z), unsaved.
    async edit(after) {
      if (textOf(document) === after) return true;
      const edit = new vscode.WorkspaceEdit();
      edit.replace(document.uri, new vscode.Range(document.positionAt(0), document.positionAt(document.getText().length)), after);
      const done = await vscode.workspace.applyEdit(edit);
      if (!done) log.appendLine(`scene editor: ${file}: couldn't change the file`);
      return done;
    },
  };
  editors.add(editor);
  current = editor;
  changed.fire(undefined);
  panel.onDidChangeViewState(() => {
    if (panel.active && current !== editor) {
      current = editor;
      changed.fire(undefined);
    }
  });

  const sendScene = () => {
    if (helper && ready) helper.send({ type: "scene", text: textOf(document) });
  };
  const start = () => {
    if (helper || disposed) return;
    ready = false;
    post({ type: "event", event: { type: "starting" } });
    const run = sceneText.helperRun(dir);
    const handle = materialPreview.startPreview({
      ...run,
      label: "scene editor helper",
      // Editor mode (the scene's path, its name in VS Code); its engine
      // under Workstreams, where this window listens.
      env: { ENSO_EDITOR: file, ENSO_VSCODE: inspectionAddress() },
      onEvent: (event) => {
        if (helper !== handle || disposed || !event) return;
        switch (event.type) {
          case "ready":
            ready = true;
            if (size) handle.send(size);
            if (gizmo) handle.send(gizmo);
            sendScene();
            handle.send({ type: "select", entity: editor.selected });
            break;
          case "moved":
            moved(event.entity, event);
            break;
          case "stopped":
            helper = undefined;
            ready = false;
            break;
        }
        post({ type: "event", event });
      },
      log: (line) => log.appendLine(line),
    });
    helper = handle;
  };
  const stop = () => {
    const handle = helper;
    helper = undefined;
    ready = false;
    if (handle) handle.stop();
  };

  /**
   * The gizmo let go of entity `index`: what it changed (`translation`,
   * `rotation_degrees` or `scale`) into the text, as one edit (one Ctrl+Z).
   * @param {number} index @param {any} event
   */
  const moved = async (index, event) => {
    const vector = (/** @type {any} */ v) => Array.isArray(v) && v.length === 3 && v.every(Number.isFinite);
    /** @type {any} */
    const change = {};
    for (const key of ["translation", "rotation_degrees", "scale"]) if (vector(event[key])) change[key] = event[key];
    if (!Number.isInteger(index) || Object.keys(change).length === 0) return;
    const after = sceneText.setTransform(textOf(document), index, change);
    if (after === null) {
      log.appendLine(`scene editor: ${file}: no entity ${index} to move`);
      return;
    }
    await editor.edit(after);
  };

  // The text changed (an edit here, an undo, the text editor): drawn as it is.
  /** @type {NodeJS.Timeout | undefined} */
  let sendTimer;
  const onChange = vscode.workspace.onDidChangeTextDocument((event) => {
    if (event.document !== document || disposed) return;
    clearTimeout(sendTimer);
    sendTimer = setTimeout(sendScene, SEND_MS);
    if (current === editor) changed.fire(undefined);
  });

  panel.onDidDispose(() => {
    disposed = true;
    editors.delete(editor);
    if (current === editor) {
      current = [...editors].pop();
      changed.fire(undefined);
    }
    onChange.dispose();
    clearTimeout(sendTimer);
    stop();
  });
  panel.webview.onDidReceiveMessage((message) => {
    switch (message && message.type) {
      case "ready":
        start();
        return;
      case "restart":
        stop();
        start();
        return;
      case "command": {
        const command = message.command;
        if (!command || typeof command.type !== "string") return;
        if (command.type === "resize") size = command;
        if (command.type === "gizmo") gizmo = command;
        if (helper) helper.send(command);
        return;
      }
    }
  });
  panel.webview.html = pageHtml(panel.webview, media);
}

/** The gizmo modes' toolbar icons (16 × 16, drawn in the text colour): mode, tooltip, SVG. */
const ICONS = [
  [
    "translate",
    "Move along an axis (W)",
    // Four arrows out from the middle.
    `<svg viewBox="0 0 16 16"><path d="M8 1.5v13M1.5 8h13M6 3.5l2-2 2 2M6 12.5l2 2 2-2M3.5 6l-2 2 2 2M12.5 6l2 2-2 2"/></svg>`,
  ],
  [
    "rotate",
    "Turn around an axis (E)",
    // Most of a circle, an arrowhead at its end.
    `<svg viewBox="0 0 16 16"><path d="M13.5 8a5.5 5.5 0 1 1-1.6-3.9"/><path d="M12.4 1.6v2.9H9.5"/></svg>`,
  ],
  [
    "scale",
    "Scale along its axes, or evenly from the middle (R)",
    // A small box in a corner, an arrow out to the opposite corner.
    `<svg viewBox="0 0 16 16"><rect x="1.5" y="8.5" width="6" height="6"/><path d="M7.5 8.5l7-7M10 1.5h4.5V6"/></svg>`,
  ],
];
/** The Home button's icon: a house. */
const HOME_ICON = `<svg viewBox="0 0 16 16"><path d="M1.5 7.5L8 1.8l6.5 5.7M3.5 6v8.5h3.5v-4h2v4h3.5V6"/></svg>`;

/**
 * The scene editor's page: the viewport, a toolbar, the status.
 * @param {vscode.Webview} webview @param {vscode.Uri} media
 */
function pageHtml(webview, media) {
  const nonce = crypto.randomBytes(16).toString("base64");
  const script = webview.asWebviewUri(vscode.Uri.joinPath(media, "sceneView.js"));
  const csp = [
    "default-src 'none'",
    `script-src 'nonce-${nonce}' ${webview.cspSource}`,
    `style-src 'unsafe-inline'`,
    `img-src ${webview.cspSource} data:`,
  ].join("; ");
  return `<!doctype html>
<html lang="en">
<head>
<meta charset="utf-8">
<meta http-equiv="Content-Security-Policy" content="${csp}">
<meta name="viewport" content="width=device-width, initial-scale=1">
<style>
  html, body { margin: 0; padding: 0; width: 100%; height: 100%; overflow: hidden; background: #1b1b1b;
               font-family: var(--vscode-font-family); font-size: var(--vscode-font-size); color: var(--vscode-foreground); }
  #viewport { position: absolute; inset: 0; touch-action: none; cursor: default; }
  #view { width: 100%; height: 100%; display: block; user-select: none; }
  #toolbar { position: absolute; top: 6px; right: 6px; display: flex; gap: 4px; }
  button { background: var(--vscode-button-secondaryBackground); color: var(--vscode-button-secondaryForeground);
           border: none; padding: 3px 9px; border-radius: 2px; cursor: pointer; font: inherit; }
  #toolbar button { width: 26px; height: 26px; padding: 0; display: flex; align-items: center; justify-content: center; }
  #toolbar svg { width: 16px; height: 16px; fill: none; stroke: currentColor; stroke-width: 1.4;
                 stroke-linecap: round; stroke-linejoin: round; }
  button:hover { background: var(--vscode-button-secondaryHoverBackground); }
  button.on { background: var(--vscode-button-background); color: var(--vscode-button-foreground); }
  #modes { display: flex; gap: 1px; margin-right: 6px; }
  #status { position: absolute; left: 0; right: 0; top: 40%; text-align: center; white-space: pre-wrap; padding: 0 2em;
            color: var(--vscode-descriptionForeground); }
  #status-box { position: absolute; inset: 0; pointer-events: none; }
  #status-box button { pointer-events: auto; }
  #restart { display: none; margin: 1em auto; }
  #error { display: none; position: absolute; left: 6px; right: 6px; bottom: 6px; padding: 6px 9px; white-space: pre-wrap;
           background: var(--vscode-inputValidation-errorBackground); border: 1px solid var(--vscode-inputValidation-errorBorder); }
  #hint { position: absolute; left: 8px; top: 8px; color: var(--vscode-descriptionForeground); opacity: 0.7; pointer-events: none; }
</style>
</head>
<body>
<div id="viewport"><img id="view" alt=""></div>
<div id="hint">drag: turn · Shift/middle drag: pan · wheel: zoom · W/E/R: move/rotate/scale</div>
<div id="toolbar"><div id="modes">${ICONS.map(([mode, title, svg]) => `<button data-mode="${mode}" title="${title}" aria-label="${title}">${svg}</button>`).join("")}</div><button id="home" title="The camera back where it started" aria-label="Home">${HOME_ICON}</button></div>
<div id="status-box"><div id="status">Starting…</div><div style="position:absolute;left:0;right:0;top:60%;text-align:center"><button id="restart">Restart the helper</button></div></div>
<div id="error"></div>
<script nonce="${nonce}" src="${script}"></script>
</body>
</html>`;
}

module.exports = { register, VIEW_TYPE, currentEditor, onDidChange: changed.event, textOf };
