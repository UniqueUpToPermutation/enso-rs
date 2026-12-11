// @ts-check
// okami projects in VS Code: the projects page (a webview), the Projects
// sidebar view, and the commands behind them (new, open, run).
"use strict";

const vscode = require("vscode");
const crypto = require("crypto");
const fs = require("fs");
const path = require("path");
const projects = require("./projects");
const content = require("./content");
const undoHub = require("./undoHub");

const RECENTS = "okami.recentProjects";

/** @type {vscode.WebviewPanel | null} */
let page = null;
/** @type {vscode.ExtensionContext} */
let context;
/** @type {vscode.OutputChannel} */
let log;
let busy = false;
let lastError = null;
const changed = new vscode.EventEmitter();

/** @param {vscode.ExtensionContext} ctx @param {vscode.OutputChannel} output */
function register(ctx, output) {
  context = ctx;
  log = output;
  rememberOpenProject();
  addOkamiToWorkspace(workspaceProjects());
  const tree = new ProjectTree();
  ctx.subscriptions.push(
    vscode.window.createTreeView("okami.projects", {
      treeDataProvider: tree,
      // Drop files or folders (from the Explorer or the OS) on a content
      // folder to copy them in. Unlike the content browser (a webview,
      // where VS Code opens dropped files unless Shift is held), a tree
      // takes drops directly.
      dragAndDropController: {
        dropMimeTypes: ["text/uri-list"],
        dragMimeTypes: [],
        async handleDrop(target, dataTransfer) {
          if (!target || !["contentFolder", "contentSubfolder", "contentFile"].includes(target.contextValue)) {
            vscode.window.showInformationMessage("okami: drop onto a content folder (or a folder in one) to copy things into it.");
            return;
          }
          const item = dataTransfer.get("text/uri-list");
          const text = item ? await item.asString() : "";
          const sources = text
            .split(/\r?\n/)
            .map((line) => line.trim())
            .filter((line) => line && !line.startsWith("#"))
            .map((line) => vscode.Uri.parse(line))
            .filter((uri) => uri.scheme === "file")
            .map((uri) => uri.fsPath);
          if (sources.length) {
            await contentPanel().importInto(target.project.path, target.content, sources, log, target.folder || "");
            refresh();
          }
        },
      },
    }),
    vscode.commands.registerCommand("okami.showProjects", () => showPage()),
    vscode.commands.registerCommand("okami.newProject", () => newProjectWizard()),
    vscode.commands.registerCommand("okami.openProject", (item) => openProject(item && item.project.path, false)),
    vscode.commands.registerCommand("okami.openProjectInNewWindow", (item) => openProject(item && item.project.path, true)),
    vscode.commands.registerCommand("okami.removeProjectFromWorkspace", (item) => item && removeFromWorkspace(item.project.path)),
    vscode.commands.registerCommand("okami.runProject", (item) => runProject(item && item.project.path)),
    vscode.commands.registerCommand("okami.buildContent", (item) => buildContent(item && item.project.path, item && item.content)),
    // Clicking a content folder in the Projects view (not in the palette).
    vscode.commands.registerCommand("okami.openContent", (item) => {
      if (item) contentPanel().showContent(ctx, item.project.path, log, item.content, item.folder || "", item.file);
    }),
    vscode.commands.registerCommand("okami.contentNewFolder", (item) => newContentFolder(item)),
    vscode.commands.registerCommand("okami.contentRename", (item) => renameContentFolder(item)),
    vscode.commands.registerCommand("okami.contentDelete", (item) => deleteContentFolder(item)),
    contentPanel().onDidChangeFiles(() => refresh()),
    vscode.commands.registerCommand("okami.linkProject", async (item) => {
      const dir = (item && item.project.path) || (await pickProject("Link which okami project to okami on this machine?"));
      if (!dir) return;
      const source = await okamiSource({ ask: true });
      if (!source) return;
      try {
        projects.linkOkami(dir, source);
        vscode.window.showInformationMessage(`okami: ${projects.describe(dir).name} is linked to ${source}.`);
        refresh();
      } catch (err) {
        vscode.window.showErrorMessage(`okami: couldn't link: ${err.message}`);
      }
    }),
    vscode.workspace.onDidChangeWorkspaceFolders((e) => {
      rememberOpenProject();
      // Only when a project arrives: removing okami on purpose sticks.
      addOkamiToWorkspace(e.added.map((f) => f.uri.fsPath).filter((dir) => projects.isProject(dir)));
      refresh();
    }),
    vscode.workspace.onDidChangeConfiguration((e) => {
      if (e.affectsConfiguration("okami.projectsFolder")) refresh();
    }),
    changed.event(() => tree.refresh()),
    // Content folders and the folders in them come and go: keep the tree
    // current (a little after the last change: they come in bursts). Only
    // sees the workspace's folders; the browsers' own changes are
    // reported by contentPanel.onDidChangeFiles.
    (() => {
      /** @type {NodeJS.Timeout | undefined} */
      let timer;
      const later = () => {
        clearTimeout(timer);
        timer = setTimeout(() => tree.refresh(), 200);
      };
      const watchers = ["**/content", "**/content/**"].map((glob) => {
        const watcher = vscode.workspace.createFileSystemWatcher(glob, false, true, false);
        watcher.onDidCreate(later);
        watcher.onDidDelete(later);
        return watcher;
      });
      return { dispose: () => watchers.forEach((w) => w.dispose()) };
    })(),
  );
}

function settings() {
  const c = vscode.workspace.getConfiguration("okami");
  return { folder: projects.resolveFolder(c.get("projectsFolder", "")), source: c.get("sourceFolder", "") };
}

function recents() {
  return context.globalState.get(RECENTS, []);
}

async function remember(dir) {
  const key = projects.pathKey(dir);
  const list = [path.resolve(dir), ...recents().filter((p) => projects.pathKey(p) !== key)].slice(0, 30);
  await context.globalState.update(RECENTS, list);
}

async function forget(dir) {
  const key = projects.pathKey(dir);
  await context.globalState.update(RECENTS, recents().filter((p) => projects.pathKey(p) !== key));
  refresh();
}

/** Folders of this workspace that are okami projects. */
function workspaceProjects() {
  return (vscode.workspace.workspaceFolders || []).map((f) => f.uri.fsPath).filter((dir) => projects.isProject(dir));
}

/** The workspace folder at `dir`, if it is one. */
function workspaceFolder(dir) {
  const key = projects.pathKey(dir);
  return (vscode.workspace.workspaceFolders || []).find((f) => projects.pathKey(f.uri.fsPath) === key);
}

/**
 * Link `dir` (a project) to this machine's okami if its `.okami` link is
 * missing or broken (a fresh clone, another machine, a moved checkout).
 * Silent when okami can be found; otherwise offers to choose it. Returns
 * the okami folder, or null.
 * @param {string} dir
 */
async function ensureLinked(dir, { ask = false } = {}) {
  const linked = projects.okamiSourceOf(dir);
  if (linked) return linked;
  const source = await okamiSource({ ask });
  if (!source) {
    const choice = await vscode.window.showWarningMessage(
      `okami: ${projects.describe(dir).name} isn't linked to an okami source folder on this machine, so it can't build.`,
      "Choose okami Folder…",
    );
    return choice ? ensureLinked(dir, { ask: true }) : null;
  }
  try {
    projects.linkOkami(dir, source);
    log.appendLine(`linked ${dir}/${projects.OKAMI_LINK} → ${source}`);
    return projects.okamiSourceOf(dir);
  } catch (err) {
    vscode.window.showErrorMessage(`okami: couldn't link ${dir} to okami: ${err.message}`);
    return null;
  }
}

/** A path with links resolved, for comparing folders. */
function real(dir) {
  try {
    return fs.realpathSync(dir);
  } catch {
    return path.resolve(dir);
  }
}

/** Whether two folders are the same, links resolved and case aside. */
function realKey(dir) {
  return projects.pathKey(real(dir));
}

/**
 * Make sure the okami each of `dirs` (projects) is linked to is a folder of
 * this workspace too, so okami's code, tasks and docs are at hand next to
 * the project. Links unlinked projects first. Appended after the existing
 * folders (changing the first folder would restart every extension).
 * Setting: `okami.addSourceToWorkspace`.
 * @param {string[]} dirs
 */
async function addOkamiToWorkspace(dirs) {
  /** @type {Map<string, string>} key → folder */
  const sources = new Map();
  for (const dir of dirs) {
    const source = await ensureLinked(dir);
    if (source) sources.set(realKey(source), real(source));
  }
  if (!vscode.workspace.getConfiguration("okami").get("addSourceToWorkspace", true)) return;
  const present = new Set((vscode.workspace.workspaceFolders || []).map((f) => realKey(f.uri.fsPath)));
  const missing = [...sources].filter(([key]) => !present.has(key)).map(([, source]) => source);
  if (missing.length === 0) return;
  const count = (vscode.workspace.workspaceFolders || []).length;
  const folders = missing.map((source) => ({ uri: vscode.Uri.file(source), name: "okami" }));
  if (vscode.workspace.updateWorkspaceFolders(count, 0, ...folders)) {
    log.appendLine(`added okami to the workspace: ${missing.join(", ")}`);
  }
}

/** The project's `okami.code-workspace` (itself + `.okami`), if it has one. */
function workspaceFile(dir) {
  const file = path.join(dir, projects.WORKSPACE_FILE);
  return fs.existsSync(file) ? file : null;
}

/** Projects in the workspace join the recents. */
function rememberOpenProject() {
  for (const dir of workspaceProjects()) remember(dir);
}

function allProjects() {
  const recent = new Set(recents().map((p) => projects.pathKey(p)));
  return projects.listProjects(settings().folder, recents()).map((p) => ({
    ...p,
    path: path.resolve(p.path),
    recent: recent.has(projects.pathKey(p.path)),
    inWorkspace: Boolean(workspaceFolder(p.path)),
  }));
}

/**
 * The okami source folder new projects link against: the setting, else an
 * open workspace folder that is okami, else ask (and save the answer).
 */
async function okamiSource({ ask = true } = {}) {
  const configured = settings().source;
  if (configured && projects.isOkamiSource(configured)) return configured;
  const open = (vscode.workspace.workspaceFolders || []).find((f) => projects.isOkamiSource(f.uri.fsPath));
  if (open) return open.uri.fsPath;
  if (!ask) return null;
  const pick = await vscode.window.showOpenDialog({
    canSelectFolders: true,
    canSelectFiles: false,
    openLabel: "Use this okami source folder",
    title: "Where is the okami source (the repository with crates/okami-engine)?",
  });
  if (!pick || !pick.length) return null;
  const dir = pick[0].fsPath;
  if (!projects.isOkamiSource(dir)) {
    vscode.window.showErrorMessage(`${dir} isn't the okami source folder (no crates/okami-engine).`);
    return null;
  }
  await vscode.workspace.getConfiguration("okami").update("sourceFolder", dir, vscode.ConfigurationTarget.Global);
  return dir;
}

/** Create a project; returns its folder, or null (errors are shown). */
async function create(name, location) {
  if (!name) return null;
  const source = await okamiSource();
  if (!source) return null;
  busy = true;
  lastError = null;
  refresh();
  try {
    return await vscode.window.withProgress(
      { location: vscode.ProgressLocation.Notification, title: `Creating okami project "${name}"…` },
      async (progress) => {
        log.appendLine(`creating ${name} in ${location} (okami: ${source})`);
        progress.report({ message: "the first time, this compiles the project tool" });
        const dir = await projects.createProject({ source, dir: location, name, onOutput: (t) => log.append(t) });
        await remember(dir);
        log.appendLine(`created ${dir}`);
        return dir;
      },
    );
  } catch (err) {
    lastError = err.message;
    log.appendLine(`couldn't create the project: ${err.message}`);
    vscode.window.showErrorMessage(`okami: couldn't create the project: ${err.message}`);
    return null;
  } finally {
    busy = false;
    refresh();
  }
}

async function afterCreate(dir) {
  const choice = await vscode.window.showInformationMessage(
    `Created the okami project in ${dir}.`,
    "Add to Workspace",
    "Open in New Window",
  );
  if (choice) openProject(dir, choice === "Open in New Window");
}

/** Command-palette flow: name → location → create. */
async function newProjectWizard() {
  const name = await vscode.window.showInputBox({
    title: "New okami project",
    prompt: "Project name",
    value: "My Show",
    validateInput: (v) => (!v.trim() ? "A name, please" : /["\\\n]/.test(v) ? "No quotes or backslashes" : null),
  });
  if (!name) return;
  const location = await vscode.window.showInputBox({
    title: "New okami project",
    prompt: "Folder to create (must not exist yet, or be empty)",
    value: path.join(settings().folder, projects.slug(name)),
  });
  if (!location) return;
  const dir = await create(name.trim(), location.trim());
  if (dir) afterCreate(dir);
}

/** Ask for a project when a command wasn't given one. */
async function pickProject(placeHolder, candidates = allProjects().filter((p) => p.exists)) {
  if (candidates.length === 1) return candidates[0].path;
  const pick = await vscode.window.showQuickPick(
    candidates.map((p) => ({ label: p.name, description: p.path, path: p.path })),
    { placeHolder },
  );
  return pick ? pick.path : null;
}

/**
 * Open a project: by default as a folder of the current workspace (so the
 * okami tools, the inspection server and the profile the extension is
 * installed in stay with you); revealed if it's already there. Or in a
 * new window.
 */
async function openProject(dir, newWindow) {
  dir = dir || (await pickProject(newWindow ? "Open which okami project in a new window?" : "Add which okami project to the workspace?"));
  if (!dir) return;
  await remember(dir);
  const manifest = vscode.Uri.file(path.join(dir, projects.MANIFEST));
  if (newWindow) {
    // The workspace file (the project + its .okami link) brings okami along
    // even where this extension isn't installed (another profile).
    await ensureLinked(dir, { ask: true });
    const file = workspaceFile(dir);
    await vscode.commands.executeCommand("vscode.openFolder", vscode.Uri.file(file || dir), { forceNewWindow: true });
  } else if (workspaceFolder(dir)) {
    await vscode.commands.executeCommand("revealInExplorer", manifest);
  } else {
    const count = (vscode.workspace.workspaceFolders || []).length;
    // Appended, so the first folder (and with it this extension's host)
    // stays as it is. A single-folder window becomes an untitled
    // multi-root workspace: "Save Workspace As…" keeps it.
    const ok = vscode.workspace.updateWorkspaceFolders(count, 0, { uri: vscode.Uri.file(dir), name: projects.describe(dir).name });
    if (!ok) {
      vscode.window.showErrorMessage(`okami: couldn't add ${dir} to the workspace.`);
      return;
    }
    await vscode.commands.executeCommand("revealInExplorer", manifest);
  }
}

async function removeFromWorkspace(dir) {
  const folder = workspaceFolder(dir);
  if (folder) vscode.workspace.updateWorkspaceFolders(folder.index, 1);
}

/** `dir`, or a project of the workspace the user picks (`verb`: "Run"). */
async function projectOrPick(dir, verb) {
  if (dir) return dir;
  const here = workspaceProjects();
  if (here.length === 0) {
    vscode.window.showInformationMessage(
      `Add an okami project to the workspace (or pick one on the projects page) to ${verb.toLowerCase()} it.`,
    );
    return undefined;
  }
  return pickProject(`${verb} which okami project?`, here.map((p) => projects.describe(p)));
}

/** Run `command` in a terminal named after the project, in its folder. */
/**
 * Run `commands` in a new terminal in `dir`, one after another (each a
 * line of its own: the shell runs the next when the last is done, in
 * every shell VS Code opens).
 * @param {string} dir @param {string} what @param {...string} commands
 */
function inTerminal(dir, what, ...commands) {
  const terminal = vscode.window.createTerminal({ name: `okami: ${projects.describe(dir).name}${what}`, cwd: dir });
  terminal.show();
  for (const command of commands) terminal.sendText(command);
}

async function runProject(dir) {
  dir = await projectOrPick(dir, "Run");
  if (dir) inTerminal(dir, "", "cargo run -p app");
}

/**
 * Compile one of the project's content folders (`rel`; default its own
 * content/) into target/<rel> (only what changed). Needs the `.okami` link;
 * offers to make it if it's missing.
 * @param {string} [dir] @param {string} [rel]
 */
async function buildContent(dir, rel = projects.CONTENT_DIR) {
  dir = await projectOrPick(dir, "Build content of");
  if (!dir) return;
  if (!projects.okamiSourceOf(dir)) {
    const link = "Link to okami…";
    const pick = await vscode.window.showWarningMessage(
      `${projects.describe(dir).name} isn't linked to okami on this machine, so its content can't be built yet.`,
      link,
    );
    if (pick === link) await vscode.commands.executeCommand("okami.linkProject", { project: { path: dir } });
    return;
  }
  const what = rel === projects.CONTENT_DIR ? " (content)" : ` (${rel})`;
  // The content browser draws its thumbnails once it's built.
  inTerminal(dir, what, projects.buildContentCommand(rel, dir));
}

// ---- the page -----------------------------------------------------------------------

async function refresh() {
  changed.fire(undefined);
  if (!page) return;
  page.webview.postMessage({
    type: "state",
    projects: allProjects(),
    projectsFolder: settings().folder,
    source: await okamiSource({ ask: false }),
    busy,
    error: lastError,
  });
}

function showPage() {
  if (page) {
    page.reveal();
    return;
  }
  const media = vscode.Uri.joinPath(context.extensionUri, "media");
  page = vscode.window.createWebviewPanel("okami.projects", "okami projects", vscode.ViewColumn.Active, {
    enableScripts: true,
    localResourceRoots: [media],
  });
  page.iconPath = vscode.Uri.joinPath(media, "icon.svg");
  page.onDidDispose(() => (page = null));
  page.webview.onDidReceiveMessage(async (m) => {
    switch (m.type) {
      case "ready":
      case "refresh":
        return refresh();
      case "create": {
        const dir = await create(m.name, m.location);
        if (dir) afterCreate(dir);
        return;
      }
      case "browse": {
        const pick = await vscode.window.showOpenDialog({
          canSelectFolders: true,
          canSelectFiles: false,
          openLabel: "Create the project in here",
          defaultUri: vscode.Uri.file(fs.existsSync(settings().folder) ? settings().folder : require("os").homedir()),
        });
        if (pick && pick.length && page) {
          const name = m.location ? path.basename(m.location) : "new-project";
          page.webview.postMessage({ type: "location", location: path.join(pick[0].fsPath, name) });
        }
        return;
      }
      case "changeFolder": {
        const pick = await vscode.window.showOpenDialog({ canSelectFolders: true, canSelectFiles: false, openLabel: "Keep projects here" });
        if (pick && pick.length) {
          await vscode.workspace.getConfiguration("okami").update("projectsFolder", pick[0].fsPath, vscode.ConfigurationTarget.Global);
        }
        return refresh();
      }
      case "addExisting": {
        const pick = await vscode.window.showOpenDialog({ canSelectFolders: true, canSelectFiles: false, openLabel: "Add okami project" });
        if (pick && pick.length) {
          if (projects.isProject(pick[0].fsPath)) await remember(pick[0].fsPath);
          else vscode.window.showWarningMessage(`${pick[0].fsPath} isn't an okami project (no ${projects.MANIFEST}).`);
        }
        return refresh();
      }
      case "open":
        return openProject(m.path, false);
      case "remove":
        return removeFromWorkspace(m.path);
      case "openNew":
        return openProject(m.path, true);
      case "run":
        return runProject(m.path);
      case "buildContent":
        return buildContent(m.path);
      case "reveal":
        return vscode.commands.executeCommand("revealFileInOS", vscode.Uri.file(path.join(m.path, projects.MANIFEST)));
      case "forget":
        return forget(m.path);
      case "link":
        return vscode.commands.executeCommand("okami.linkProject", { project: { path: m.path } });
    }
  });
  page.webview.html = html(page.webview, media);
}

/** @param {vscode.Webview} webview @param {vscode.Uri} media */
function html(webview, media) {
  const nonce = crypto.randomBytes(16).toString("base64");
  const script = webview.asWebviewUri(vscode.Uri.joinPath(media, "projects.js"));
  const csp = `default-src 'none'; script-src 'nonce-${nonce}'; style-src 'unsafe-inline'; img-src ${webview.cspSource}`;
  return `<!doctype html>
<html lang="en">
<head>
<meta charset="utf-8">
<meta http-equiv="Content-Security-Policy" content="${csp}">
<meta name="viewport" content="width=device-width, initial-scale=1">
<style>
  body { font-family: var(--vscode-font-family); color: var(--vscode-foreground); padding: 16px 28px; max-width: 900px; }
  h1 { font-weight: 400; font-size: 1.9em; margin: 0.4em 0 0.2em; }
  h2 { font-weight: 500; font-size: 1.15em; margin: 1.6em 0 0.6em; }
  .muted, .path, .modules, #source { color: var(--vscode-descriptionForeground); }
  form { display: grid; grid-template-columns: 7em 1fr auto; gap: 8px 10px; align-items: center;
         padding: 14px; border: 1px solid var(--vscode-widget-border, transparent);
         background: var(--vscode-editorWidget-background); border-radius: 6px; }
  input { font: inherit; padding: 5px 7px; color: var(--vscode-input-foreground); background: var(--vscode-input-background);
          border: 1px solid var(--vscode-input-border, transparent); border-radius: 3px; }
  input:focus { outline: 1px solid var(--vscode-focusBorder); }
  button { font: inherit; padding: 4px 12px; border: none; border-radius: 3px; cursor: pointer; }
  button.primary, #create { color: var(--vscode-button-foreground); background: var(--vscode-button-background); }
  button.primary:hover, #create:hover { background: var(--vscode-button-hoverBackground); }
  button.secondary { color: var(--vscode-button-secondaryForeground); background: var(--vscode-button-secondaryBackground); }
  button.secondary:hover { background: var(--vscode-button-secondaryHoverBackground); }
  button.link { background: none; color: var(--vscode-textLink-foreground); padding: 0 4px; }
  button[disabled] { opacity: 0.5; cursor: default; }
  .row { grid-column: 2 / 4; display: flex; gap: 12px; align-items: center; }
  #error, .warning { color: var(--vscode-errorForeground); }
  .project { padding: 12px 14px; margin-bottom: 8px; border-radius: 6px;
             border: 1px solid var(--vscode-widget-border, var(--vscode-editorWidget-background));
             background: var(--vscode-editorWidget-background); }
  .project.current { border-color: var(--vscode-focusBorder); }
  .project.missing { opacity: 0.6; }
  .title { font-size: 1.1em; font-weight: 600; display: flex; gap: 8px; align-items: center; }
  .badge { font-size: 0.75em; font-weight: 400; padding: 1px 6px; border-radius: 8px;
           background: var(--vscode-badge-background); color: var(--vscode-badge-foreground); }
  .path { font-family: var(--vscode-editor-font-family); font-size: 0.9em; margin: 2px 0; word-break: break-all; }
  .actions { display: flex; flex-wrap: wrap; gap: 6px; margin-top: 8px; }
  .heading { display: flex; justify-content: space-between; align-items: baseline; }
</style>
</head>
<body>
  <h1>okami projects</h1>
  <p class="muted">A project holds <code>config/</code> (which modules the engine creates),
     <code>content/</code> (textures, sounds) and <code>crates/</code> (its own code).</p>

  <h2>New project</h2>
  <form id="form">
    <label for="name">Name</label>
    <input id="name" placeholder="My Show" autofocus>
    <span></span>
    <label for="location">Folder</label>
    <input id="location">
    <button type="button" id="browse" class="secondary">Browse…</button>
    <div class="row">
      <button type="submit" id="create">Create project</button>
      <span id="busy" class="muted" style="display:none">creating…</span>
      <span id="error"></span>
    </div>
    <div class="row"><span id="source"></span></div>
  </form>

  <div class="heading">
    <h2>Projects</h2>
    <span>
      <button class="link" id="add">Add existing…</button>
      <button class="link" id="refresh">Refresh</button>
    </span>
  </div>
  <p class="muted">In <span id="folder"></span> <button class="link" id="changeFolder">change…</button>, and recently opened.</p>
  <div id="projects"></div>
  <script nonce="${nonce}" src="${script}"></script>
</body>
</html>`;
}

// ---- the sidebar view ----------------------------------------------------------------

class ProjectTree {
  constructor() {
    this.emitter = new vscode.EventEmitter();
    this.onDidChangeTreeData = this.emitter.event;
  }

  refresh() {
    this.emitter.fire(undefined);
  }

  getTreeItem(item) {
    return item;
  }

  /** @param {any} [parent] */
  getChildren(parent) {
    if (parent && parent.content !== undefined) {
      // In a content folder (or a folder in it): its folders, then its
      // files. Click a folder to browse it, a file to select it there.
      const dir = itemDir(parent);
      const folders = content.subfolders(dir).map((name) => {
        const folder = parent.folder ? `${parent.folder}/${name}` : name;
        const item = new vscode.TreeItem(name, collapsibleIf(path.join(dir, name)));
        item.iconPath = vscode.ThemeIcon.Folder;
        item.resourceUri = vscode.Uri.file(path.join(dir, name));
        item.tooltip = `${parent.content}/${folder}\nClick to browse it; drop files here to copy them in.`;
        item.contextValue = "contentSubfolder";
        item.id = `${parent.project.path}::${parent.content}::${folder}`;
        const arg = { project: parent.project, content: parent.content, folder };
        item.command = { command: "okami.openContent", title: "Browse Content", arguments: [arg] };
        return Object.assign(item, arg);
      });
      const files = content.contentFiles(dir).map((name) => {
        const file = parent.folder ? `${parent.folder}/${name}` : name;
        const item = new vscode.TreeItem(name, vscode.TreeItemCollapsibleState.None);
        // The file icon theme's icon for it (png, ttf, ...).
        item.iconPath = vscode.ThemeIcon.File;
        item.resourceUri = vscode.Uri.file(path.join(dir, name));
        item.tooltip = `${parent.content}/${file}\nClick to select it in the content browser.`;
        item.contextValue = "contentFile";
        item.id = `${parent.project.path}::${parent.content}::${file}`;
        // `folder` is where it is: drops on a file go next to it.
        const arg = { project: parent.project, content: parent.content, folder: parent.folder, file };
        item.command = { command: "okami.openContent", title: "Show in Content Browser", arguments: [arg] };
        // Materials and functions: their own icons, and a click opens
        // the inspector (as in the Explorer, where it's their editor).
        const graph = /\.(material|function)\.toml$/i.exec(name);
        if (graph) {
          const kind = graph[1].toLowerCase();
          item.iconPath = vscode.Uri.joinPath(context.extensionUri, "media", "icons", `${kind}.svg`);
          item.tooltip = `${parent.content}/${file}\nClick to inspect it.`;
          const command = kind === "material" ? "okami.inspectMaterial" : "okami.inspectFunction";
          item.command = { command, title: "Inspect", arguments: [arg] };
        }
        return Object.assign(item, arg);
      });
      return [...folders, ...files];
    }
    if (parent) {
      // A project's settings (its live ones, in Properties), then its
      // content folders: click to browse, inline Build and New Folder;
      // their folders below (collapsed to start with).
      /** @type {vscode.TreeItem[]} */
      const settings = [];
      if (!parent.project.engine) {
        const item = new vscode.TreeItem("Project Settings", vscode.TreeItemCollapsibleState.None);
        item.iconPath = new vscode.ThemeIcon("settings-gear");
        item.tooltip = `${parent.project.path}/config/engine.toml\nIts settings that show at once (shadows, ...), in Properties.`;
        item.contextValue = "projectSettings";
        item.id = `${parent.project.path}::settings`;
        item.command = { command: "okami.projectSettings", title: "Project Settings", arguments: [{ project: parent.project }] };
        settings.push(Object.assign(item, { project: parent.project }));
      }
      const folders = projects.contentFolders(parent.project.path).map((rel) => {
        const item = new vscode.TreeItem(rel, collapsibleIf(path.join(parent.project.path, ...rel.split("/"))));
        item.iconPath = new vscode.ThemeIcon("file-media");
        item.tooltip = `${parent.project.path}/${rel}\nClick to browse it; drop files here to copy them in. Build compiles it into target/${rel}.`;
        item.contextValue = "contentFolder";
        item.id = `${parent.project.path}::${rel}`;
        const arg = { project: parent.project, content: rel, folder: "" };
        item.command = { command: "okami.openContent", title: "Browse Content", arguments: [arg] };
        return Object.assign(item, arg);
      });
      return [...settings, ...folders];
    }
    return this.topLevel();
  }

  /** The okami engine (its own content: `engine:` functions, the example projects), then the projects. */
  async topLevel() {
    const source = await okamiSource({ ask: false });
    /** @type {vscode.TreeItem[]} */
    const engine = [];
    if (source) {
      const project = { ...projects.describe(source), path: path.resolve(source), engine: true };
      const item = new vscode.TreeItem("okami", vscode.TreeItemCollapsibleState.Collapsed);
      item.id = `engine::${project.path}`;
      item.description = "engine";
      item.tooltip = `${project.path}\nThe okami source folder: its content folders (the engine's own, \`engine:\` functions; the example projects').`;
      item.iconPath = new vscode.ThemeIcon("library");
      item.contextValue = "engine";
      engine.push(Object.assign(item, { project }));
    }
    const listed = allProjects()
      .filter((p) => p.exists)
      .map((project) => {
        const inWorkspace = project.inWorkspace;
        // Expanded: its Project Settings and content folders.
        const item = new vscode.TreeItem(project.name, vscode.TreeItemCollapsibleState.Expanded);
        item.id = project.path;
        item.description = inWorkspace ? "in workspace" : project.modules.join(" · ");
        item.tooltip = `${project.path}\nmodules: ${project.modules.join(", ") || "none"}\nClick to ${inWorkspace ? "show it in the Explorer" : "add it to the workspace"}.`;
        item.iconPath = new vscode.ThemeIcon(inWorkspace ? "folder-active" : "folder-library");
        item.contextValue = inWorkspace ? "project.inWorkspace" : "project";
        item.command = { command: "okami.openProject", title: "Open", arguments: [{ project }] };
        return Object.assign(item, { project });
      });
    return [...engine, ...listed];
  }
}

/** Collapsed if `dir` has folders or content files in it, else a leaf. @param {string} dir */
function collapsibleIf(dir) {
  return content.subfolders(dir).length || content.contentFiles(dir).length
    ? vscode.TreeItemCollapsibleState.Collapsed
    : vscode.TreeItemCollapsibleState.None;
}

// ---- content folders in the Projects view: new, rename, delete -----------------------
//
// Done in the folder's content browser when it's open (it shows them at
// once), else here directly; undoable either way (the shared history). Items carry { project, content, folder,
// file? }: `content` is the content folder (relative to the project),
// `folder` the folder in it ("" for the content folder itself; a file's
// own folder for a file), `file` a file's path in the content folder.

/** The folder an item is, or (a file) is in. @param {any} item */
function itemDir(item) {
  return path.join(item.project.path, ...item.content.split("/"), ...(item.folder ? item.folder.split("/") : []));
}

/** A folder's or file's path in its content folder. @param {any} item */
function itemRel(item) {
  return item.file || item.folder;
}

/** Its absolute path. @param {any} item */
function itemPath(item) {
  return path.join(item.project.path, ...item.content.split("/"), ...itemRel(item).split("/"));
}

/** What renaming or deleting a file takes along: its own settings file. @param {string} full */
function withSettings(full) {
  const own = `${full}.toml`;
  return fs.existsSync(own) ? [full, own] : [full];
}

/** @param {any} item */
async function newContentFolder(item) {
  if (!item) return;
  const dir = itemDir(item);
  const name = await vscode.window.showInputBox({
    title: `New folder in ${item.content}${item.folder ? `/${item.folder}` : ""}`,
    placeHolder: "Folder name",
    validateInput: (n) => content.nameProblem(dir, n),
  });
  if (!name) return;
  if (!contentPanel().tellBrowser(item.project.path, item.content, { type: "tree_new_folder", parent: item.folder, name: name.trim() })) {
    const folder = item.folder ? `${item.folder}/${name.trim()}` : name.trim();
    await direct(item, "make the folder", (steps) => steps.newFolder(folder));
  }
  refresh();
}

/** @param {any} item */
async function renameContentFolder(item) {
  if (!item || !itemRel(item)) return;
  const rel = itemRel(item);
  const full = itemPath(item);
  const old = path.basename(full);
  const parentDir = path.dirname(full);
  const stem = item.file && old.lastIndexOf(".") > 0 ? old.lastIndexOf(".") : old.length;
  const name = await vscode.window.showInputBox({
    title: `Rename ${item.content}/${rel}`,
    value: old,
    // Select the name without its extension, as file managers do.
    valueSelection: [0, stem],
    validateInput: (n) =>
      content.nameProblem(parentDir, n, old) ||
      (item.file && fs.existsSync(`${full}.toml`) ? content.nameProblem(parentDir, `${n.trim()}.toml`, `${old}.toml`) : null),
  });
  if (!name || name.trim() === old) return;
  const message = { type: "tree_rename", path: rel, name: name.trim() };
  if (!contentPanel().tellBrowser(item.project.path, item.content, message)) {
    // A file's settings file is renamed with it.
    const to = rel.includes("/") ? `${rel.slice(0, rel.lastIndexOf("/"))}/${name.trim()}` : name.trim();
    /** @type {[string, string][]} */
    const pairs = withSettings(full).map((from) => {
      const suffix = from.slice(full.length);
      return [rel + suffix, to + suffix];
    });
    await direct(item, "rename", (steps) => steps.rename(pairs));
  }
  refresh();
}

/** @param {any} item */
async function deleteContentFolder(item) {
  if (!item || !itemRel(item)) return;
  const rel = itemRel(item);
  if (!contentPanel().tellBrowser(item.project.path, item.content, { type: "tree_delete", path: rel })) {
    // To the trash, with a file's settings file; undoable (okami: Undo).
    const full = itemPath(item);
    const paths = withSettings(full).map((p) => rel + p.slice(full.length));
    await direct(item, "delete", (steps) => steps.trash(paths));
  }
  refresh();
}

/**
 * Do a change in an item's content folder here (its browser isn't open)
 * and record it in the shared undo history.
 * @param {any} item @param {string} what
 * @param {(steps: ReturnType<typeof undoHub.stepsFor>) => Promise<import("./undo").Step>} make
 */
async function direct(item, what, make) {
  try {
    undoHub.push(await make(undoHub.stepsFor(path.join(item.project.path, ...item.content.split("/")))));
  } catch (err) {
    vscode.window.showErrorMessage(`okami: couldn't ${what}: ${/** @type {Error} */ (err).message}`);
  }
}

/** Loaded when first needed (it pulls in the webview code). */
function contentPanel() {
  return require("./contentPanel");
}

module.exports = { register };
