// @ts-check
// The enso VS Code extension.
// - Projects (projectsPage.js, projects.js): a page listing enso projects
//   and creating new ones; a Projects view; open/run commands.
// - Inspection: listens for running enso engines (sessions.js), lists their
//   workstreams and block trees in a sidebar, and shows each one's compute
//   graph in a webview running the Rust graph viewer (crates/enso-webview,
//   compiled to WebAssembly by `cargo xtask webview`).
"use strict";

const vscode = require("vscode");
const crypto = require("crypto");
const fs = require("fs");
const path = require("path");
const { SessionServer } = require("./sessions");

/** @type {SessionServer} */
let server;
/** @type {Map<number, vscode.WebviewPanel>} session id → its graph panel */
const panels = new Map();
/** Session ids whose panel has loaded and can receive messages. */
const ready = new Set();
/** Session ids whose graph has been opened automatically once. */
const autoOpened = new Set();
/** @type {vscode.OutputChannel} */
let log;
/** @type {vscode.StatusBarItem} */
let status;
/** @type {SessionTree} */
let tree;

/** @param {vscode.ExtensionContext} context */
async function activate(context) {
  log = vscode.window.createOutputChannel("enso");
  status = vscode.window.createStatusBarItem(vscode.StatusBarAlignment.Left, 50);
  status.command = "enso.showGraph";
  tree = new SessionTree();
  require("./projectsPage").register(context, log);
  context.subscriptions.push(
    log,
    status,
    vscode.window.registerTreeDataProvider("enso.sessions", tree),
    vscode.commands.registerCommand("enso.showGraph", (item) => showGraph(context, item && item.session)),
    vscode.commands.registerCommand("enso.selectBlock", (session, blockId) => selectBlock(context, session, blockId)),
    vscode.commands.registerCommand("enso.clearDisconnected", () => server.clearDisconnected()),
    vscode.commands.registerCommand("enso.restartServer", () => restart()),
    vscode.workspace.onDidChangeConfiguration((e) => {
      if (e.affectsConfiguration("enso.port") || e.affectsConfiguration("enso.host")) {
        restart();
      }
    }),
    { dispose: () => server && server.stop() },
  );

  server = new SessionServer();
  server.on("warning", (text) => log.appendLine(`warning: ${text}`));
  server.on("changed", (session) => onChanged(context, session));
  server.on("message", (session, message) => {
    // The webview speaks the same protocol: forward hello and snapshots.
    if (message.type === "hello" || message.type === "snapshot") {
      post(session.id, message);
    }
  });
  await listen();
}

function config() {
  const c = vscode.workspace.getConfiguration("enso");
  return { host: c.get("host", "127.0.0.1"), port: c.get("port", 7878), open: c.get("openGraphOnConnect", true) };
}

async function listen() {
  const { host, port } = config();
  try {
    await server.start(host, port);
    log.appendLine(`listening on ${host}:${port}`);
  } catch (err) {
    const message = `enso: can't listen on ${host}:${port} (${err.message}). Is another VS Code window already listening? Change "enso.port" to use another port.`;
    log.appendLine(message);
    vscode.window.showWarningMessage(message);
  }
  updateStatus();
}

async function restart() {
  await server.stop();
  const old = server;
  server = new SessionServer();
  for (const event of ["warning", "changed", "message"]) {
    for (const listener of old.listeners(event)) {
      server.on(event, /** @type {any} */ (listener));
    }
  }
  tree.refresh();
  await listen();
}

/** @param {vscode.ExtensionContext} context @param {import("./sessions").Session | null} session */
function onChanged(context, session) {
  tree.refresh();
  updateStatus();
  if (!session) {
    return;
  }
  if (!session.connected) {
    log.appendLine(`${session.title} disconnected`);
    post(session.id, { type: "disconnected" });
  } else if (session.graph && config().open && !autoOpened.has(session.id)) {
    autoOpened.add(session.id);
    log.appendLine(`${session.title} connected`);
    showGraph(context, session, true);
  }
}

function updateStatus() {
  const all = [...server.sessions.values()];
  const live = all.filter((s) => s.connected).length;
  if (!server.server) {
    status.text = "$(warning) enso";
    status.tooltip = "The enso inspection server isn't running (see the enso output channel)";
  } else {
    status.text = live ? `$(type-hierarchy) enso: ${live}` : "$(type-hierarchy) enso";
    status.tooltip = live ? "Show the compute graph" : `Waiting for enso on ${config().host}:${config().port}`;
  }
  status.show();
}

/** Send a message to a session's webview, if it's open and loaded. */
function post(sessionId, message) {
  const panel = panels.get(sessionId);
  if (panel && ready.has(sessionId)) {
    panel.webview.postMessage(message);
  }
}

/**
 * Open (or reveal) the graph of `session`; without one, of the only
 * session, or ask.
 * @param {vscode.ExtensionContext} context
 * @param {import("./sessions").Session} [session]
 * @param {boolean} [background] don't take focus
 */
async function showGraph(context, session, background = false) {
  if (!session) {
    const all = [...server.sessions.values()];
    if (all.length === 0) {
      vscode.window.showInformationMessage(`No enso is connected (listening on ${config().host}:${config().port}).`);
      return;
    }
    if (all.length === 1) {
      session = all[0];
    } else {
      const pick = await vscode.window.showQuickPick(
        all.map((s) => ({ label: s.title, description: s.connected ? "connected" : "disconnected", session: s })),
        { placeHolder: "Which enso?" },
      );
      if (!pick) {
        return;
      }
      session = pick.session;
    }
  }
  const existing = panels.get(session.id);
  if (existing) {
    existing.reveal(undefined, background);
    return existing;
  }
  const media = vscode.Uri.joinPath(context.extensionUri, "media");
  const panel = vscode.window.createWebviewPanel(
    "enso.graph",
    `enso graph · ${session.title}`,
    { viewColumn: vscode.ViewColumn.Active, preserveFocus: background },
    {
      enableScripts: true,
      // Keep the WebAssembly app (and its pan/zoom/selection) alive when the tab is hidden.
      retainContextWhenHidden: true,
      localResourceRoots: [media],
    },
  );
  panel.iconPath = vscode.Uri.joinPath(media, "icon.svg");
  panels.set(session.id, panel);
  const id = session.id;
  panel.onDidDispose(() => {
    panels.delete(id);
    ready.delete(id);
  });
  panel.webview.onDidReceiveMessage((message) => {
    const current = server.sessions.get(id);
    if (message.type === "ready") {
      ready.add(id);
      // Catch the view up: who it is and the latest graph.
      if (current && current.hello) post(id, { type: "hello", ...current.hello });
      if (current && current.graph) post(id, { type: "snapshot", engine: current.graph });
      if (current && !current.connected) post(id, { type: "disconnected" });
      if (panel.pendingSelect) post(id, { type: "select", block: panel.pendingSelect });
    } else if (message.type === "error") {
      log.appendLine(`graph view: ${message.message}`);
    } else if (current) {
      // Protocol messages for enso (request_snapshot, ...).
      current.send(message);
    }
  });
  panel.webview.html = html(panel.webview, media);
  return panel;
}

/** Reveal a block in the graph (clicked in the tree). */
async function selectBlock(context, session, blockId) {
  const panel = /** @type {any} */ (await showGraph(context, session, true));
  if (!panel) return;
  if (ready.has(session.id)) {
    post(session.id, { type: "select", block: blockId });
  } else {
    panel.pendingSelect = blockId;
  }
}

/** @param {vscode.Webview} webview @param {vscode.Uri} media */
function html(webview, media) {
  const built = fs.existsSync(path.join(media.fsPath, "webview", "enso_webview_bg.wasm"));
  const nonce = crypto.randomBytes(16).toString("base64");
  const main = webview.asWebviewUri(vscode.Uri.joinPath(media, "main.js"));
  // 'wasm-unsafe-eval' lets the page compile WebAssembly; nothing else is
  // loosened. connect-src lets the generated loader fetch the .wasm file.
  const csp = [
    "default-src 'none'",
    `script-src 'nonce-${nonce}' ${webview.cspSource} 'wasm-unsafe-eval'`,
    `connect-src ${webview.cspSource}`,
    `style-src 'unsafe-inline'`,
    `img-src ${webview.cspSource} data:`,
  ].join("; ");
  const body = built
    ? `<canvas id="canvas"></canvas><div id="error"></div>
       <script type="module" nonce="${nonce}" src="${main}"></script>`
    : `<div id="error" style="display:block">The graph viewer isn't built yet. In the enso repository, run
       <pre>cargo xtask webview</pre> then close and reopen this tab.</div>`;
  return `<!doctype html>
<html lang="en">
<head>
<meta charset="utf-8">
<meta http-equiv="Content-Security-Policy" content="${csp}">
<meta name="viewport" content="width=device-width, initial-scale=1">
<style>
  html, body { margin: 0; padding: 0; width: 100%; height: 100%; overflow: hidden; background: #1b1b1b; }
  canvas { position: absolute; inset: 0; width: 100%; height: 100%; outline: none; }
  #error { display: none; position: absolute; inset: 0; padding: 2em; color: var(--vscode-foreground);
           font-family: var(--vscode-font-family); background: var(--vscode-editor-background); }
</style>
</head>
<body>${body}</body>
</html>`;
}

// ---- the sidebar tree ----------------------------------------------------------------

class SessionTree {
  constructor() {
    this.emitter = new vscode.EventEmitter();
    this.onDidChangeTreeData = this.emitter.event;
  }

  refresh() {
    this.emitter.fire(undefined);
  }

  /** @param {any} item */
  getTreeItem(item) {
    return item;
  }

  /** @param {any} [parent] */
  getChildren(parent) {
    if (!parent) {
      return [...server.sessions.values()].map((session) => {
        const item = new vscode.TreeItem(session.title, vscode.TreeItemCollapsibleState.Expanded);
        item.description = session.connected ? "connected" : "disconnected";
        item.iconPath = new vscode.ThemeIcon(session.connected ? "vm-running" : "debug-disconnect");
        item.tooltip = session.details;
        item.contextValue = "session";
        item.command = { command: "enso.showGraph", title: "Show graph", arguments: [{ session }] };
        return Object.assign(item, { session, kind: "session" });
      });
    }
    const graph = parent.session.graph;
    if (!graph) {
      return [];
    }
    if (parent.kind === "session") {
      return graph.workstreams.map((ws) => {
        // A workstream is shown as its root block, which carries its name.
        const root = ws.blocks.find((b) => b.id === ws.root);
        const item = new vscode.TreeItem(ws.label, vscode.TreeItemCollapsibleState.Collapsed);
        const type = root ? `${shortType(root.type_name)} · ` : "";
        item.description = `${type}${ws.realtime ? "real-time · " : ""}${ws.blocks.length} blocks`;
        item.iconPath = new vscode.ThemeIcon(ws.realtime ? "pulse" : "server-process");
        item.id = `${parent.session.id}/${ws.id}/${graph.revision}`;
        if (root) {
          item.command = { command: "enso.selectBlock", title: "Show in graph", arguments: [parent.session, root.id] };
        }
        return Object.assign(item, { session: parent.session, ws, block: root, kind: "workstream" });
      });
    }
    const blocks = new Map(parent.ws.blocks.map((b) => [b.id, b]));
    return (parent.block ? parent.block.children : [])
      .map((id) => blocks.get(id))
      .filter(Boolean)
      .map((block) => {
        const collapsible = block.children.length
          ? vscode.TreeItemCollapsibleState.Collapsed
          : vscode.TreeItemCollapsibleState.None;
        const item = new vscode.TreeItem(block.label || "(root)", collapsible);
        item.description = shortType(block.type_name);
        item.tooltip = `${block.path}\n${block.type_name}\nruns #${block.order}\n${block.id}`;
        item.iconPath = new vscode.ThemeIcon(block.children.length ? "symbol-namespace" : "symbol-class");
        item.command = { command: "enso.selectBlock", title: "Show in graph", arguments: [parent.session, block.id] };
        return Object.assign(item, { session: parent.session, ws: parent.ws, block, kind: "block" });
      });
  }
}

/** `a::b::Gain<c::D>` → `Gain<D>` (as enso_ui::short_type does). */
function shortType(name) {
  return name.replace(/[A-Za-z0-9_]+(::[A-Za-z0-9_]+)+/g, (p) => p.slice(p.lastIndexOf("::") + 2));
}

function deactivate() {
  return server && server.stop();
}

module.exports = { activate, deactivate };
