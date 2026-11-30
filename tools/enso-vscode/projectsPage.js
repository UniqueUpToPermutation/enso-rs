// @ts-check
// enso projects in VS Code: the projects page (a webview), the Projects
// sidebar view, and the commands behind them (new, open, run).
"use strict";

const vscode = require("vscode");
const crypto = require("crypto");
const fs = require("fs");
const path = require("path");
const projects = require("./projects");

const RECENTS = "enso.recentProjects";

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
  addEnsoToWorkspace(workspaceProjects());
  const tree = new ProjectTree();
  ctx.subscriptions.push(
    vscode.window.registerTreeDataProvider("enso.projects", tree),
    vscode.commands.registerCommand("enso.showProjects", () => showPage()),
    vscode.commands.registerCommand("enso.newProject", () => newProjectWizard()),
    vscode.commands.registerCommand("enso.openProject", (item) => openProject(item && item.project.path, false)),
    vscode.commands.registerCommand("enso.openProjectInNewWindow", (item) => openProject(item && item.project.path, true)),
    vscode.commands.registerCommand("enso.removeProjectFromWorkspace", (item) => item && removeFromWorkspace(item.project.path)),
    vscode.commands.registerCommand("enso.runProject", (item) => runProject(item && item.project.path)),
    vscode.commands.registerCommand("enso.buildContent", (item) => buildContent(item && item.project.path)),
    vscode.commands.registerCommand("enso.linkProject", async (item) => {
      const dir = (item && item.project.path) || (await pickProject("Link which enso project to enso on this machine?"));
      if (!dir) return;
      const source = await ensoSource({ ask: true });
      if (!source) return;
      try {
        projects.linkEnso(dir, source);
        vscode.window.showInformationMessage(`enso: ${projects.describe(dir).name} is linked to ${source}.`);
        refresh();
      } catch (err) {
        vscode.window.showErrorMessage(`enso: couldn't link: ${err.message}`);
      }
    }),
    vscode.workspace.onDidChangeWorkspaceFolders((e) => {
      rememberOpenProject();
      // Only when a project arrives: removing enso on purpose sticks.
      addEnsoToWorkspace(e.added.map((f) => f.uri.fsPath).filter((dir) => projects.isProject(dir)));
      refresh();
    }),
    vscode.workspace.onDidChangeConfiguration((e) => {
      if (e.affectsConfiguration("enso.projectsFolder")) refresh();
    }),
    changed.event(() => tree.refresh()),
  );
}

function settings() {
  const c = vscode.workspace.getConfiguration("enso");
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

/** Folders of this workspace that are enso projects. */
function workspaceProjects() {
  return (vscode.workspace.workspaceFolders || []).map((f) => f.uri.fsPath).filter((dir) => projects.isProject(dir));
}

/** The workspace folder at `dir`, if it is one. */
function workspaceFolder(dir) {
  const key = projects.pathKey(dir);
  return (vscode.workspace.workspaceFolders || []).find((f) => projects.pathKey(f.uri.fsPath) === key);
}

/**
 * Link `dir` (a project) to this machine's enso if its `.enso` link is
 * missing or broken (a fresh clone, another machine, a moved checkout).
 * Silent when enso can be found; otherwise offers to choose it. Returns
 * the enso folder, or null.
 * @param {string} dir
 */
async function ensureLinked(dir, { ask = false } = {}) {
  const linked = projects.ensoSourceOf(dir);
  if (linked) return linked;
  const source = await ensoSource({ ask });
  if (!source) {
    const choice = await vscode.window.showWarningMessage(
      `enso: ${projects.describe(dir).name} isn't linked to an enso source folder on this machine, so it can't build.`,
      "Choose enso Folder…",
    );
    return choice ? ensureLinked(dir, { ask: true }) : null;
  }
  try {
    projects.linkEnso(dir, source);
    log.appendLine(`linked ${dir}/${projects.ENSO_LINK} → ${source}`);
    return projects.ensoSourceOf(dir);
  } catch (err) {
    vscode.window.showErrorMessage(`enso: couldn't link ${dir} to enso: ${err.message}`);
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
 * Make sure the enso each of `dirs` (projects) is linked to is a folder of
 * this workspace too, so enso's code, tasks and docs are at hand next to
 * the project. Links unlinked projects first. Appended after the existing
 * folders (changing the first folder would restart every extension).
 * Setting: `enso.addSourceToWorkspace`.
 * @param {string[]} dirs
 */
async function addEnsoToWorkspace(dirs) {
  /** @type {Map<string, string>} key → folder */
  const sources = new Map();
  for (const dir of dirs) {
    const source = await ensureLinked(dir);
    if (source) sources.set(realKey(source), real(source));
  }
  if (!vscode.workspace.getConfiguration("enso").get("addSourceToWorkspace", true)) return;
  const present = new Set((vscode.workspace.workspaceFolders || []).map((f) => realKey(f.uri.fsPath)));
  const missing = [...sources].filter(([key]) => !present.has(key)).map(([, source]) => source);
  if (missing.length === 0) return;
  const count = (vscode.workspace.workspaceFolders || []).length;
  const folders = missing.map((source) => ({ uri: vscode.Uri.file(source), name: "enso" }));
  if (vscode.workspace.updateWorkspaceFolders(count, 0, ...folders)) {
    log.appendLine(`added enso to the workspace: ${missing.join(", ")}`);
  }
}

/** The project's `enso.code-workspace` (itself + `.enso`), if it has one. */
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
 * The enso source folder new projects link against: the setting, else an
 * open workspace folder that is enso, else ask (and save the answer).
 */
async function ensoSource({ ask = true } = {}) {
  const configured = settings().source;
  if (configured && projects.isEnsoSource(configured)) return configured;
  const open = (vscode.workspace.workspaceFolders || []).find((f) => projects.isEnsoSource(f.uri.fsPath));
  if (open) return open.uri.fsPath;
  if (!ask) return null;
  const pick = await vscode.window.showOpenDialog({
    canSelectFolders: true,
    canSelectFiles: false,
    openLabel: "Use this enso source folder",
    title: "Where is the enso source (the repository with crates/enso-engine)?",
  });
  if (!pick || !pick.length) return null;
  const dir = pick[0].fsPath;
  if (!projects.isEnsoSource(dir)) {
    vscode.window.showErrorMessage(`${dir} isn't the enso source folder (no crates/enso-engine).`);
    return null;
  }
  await vscode.workspace.getConfiguration("enso").update("sourceFolder", dir, vscode.ConfigurationTarget.Global);
  return dir;
}

/** Create a project; returns its folder, or null (errors are shown). */
async function create(name, location) {
  if (!name) return null;
  const source = await ensoSource();
  if (!source) return null;
  busy = true;
  lastError = null;
  refresh();
  try {
    return await vscode.window.withProgress(
      { location: vscode.ProgressLocation.Notification, title: `Creating enso project "${name}"…` },
      async (progress) => {
        log.appendLine(`creating ${name} in ${location} (enso: ${source})`);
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
    vscode.window.showErrorMessage(`enso: couldn't create the project: ${err.message}`);
    return null;
  } finally {
    busy = false;
    refresh();
  }
}

async function afterCreate(dir) {
  const choice = await vscode.window.showInformationMessage(
    `Created the enso project in ${dir}.`,
    "Add to Workspace",
    "Open in New Window",
  );
  if (choice) openProject(dir, choice === "Open in New Window");
}

/** Command-palette flow: name → location → create. */
async function newProjectWizard() {
  const name = await vscode.window.showInputBox({
    title: "New enso project",
    prompt: "Project name",
    value: "My Show",
    validateInput: (v) => (!v.trim() ? "A name, please" : /["\\\n]/.test(v) ? "No quotes or backslashes" : null),
  });
  if (!name) return;
  const location = await vscode.window.showInputBox({
    title: "New enso project",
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
 * enso tools, the inspection server and the profile the extension is
 * installed in stay with you); revealed if it's already there. Or in a
 * new window.
 */
async function openProject(dir, newWindow) {
  dir = dir || (await pickProject(newWindow ? "Open which enso project in a new window?" : "Add which enso project to the workspace?"));
  if (!dir) return;
  await remember(dir);
  const manifest = vscode.Uri.file(path.join(dir, projects.MANIFEST));
  if (newWindow) {
    // The workspace file (the project + its .enso link) brings enso along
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
      vscode.window.showErrorMessage(`enso: couldn't add ${dir} to the workspace.`);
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
      `Add an enso project to the workspace (or pick one on the projects page) to ${verb.toLowerCase()} it.`,
    );
    return undefined;
  }
  return pickProject(`${verb} which enso project?`, here.map((p) => projects.describe(p)));
}

/** Run `command` in a terminal named after the project, in its folder. */
function inTerminal(dir, what, command) {
  const terminal = vscode.window.createTerminal({ name: `enso: ${projects.describe(dir).name}${what}`, cwd: dir });
  terminal.show();
  terminal.sendText(command);
}

async function runProject(dir) {
  dir = await projectOrPick(dir, "Run");
  if (dir) inTerminal(dir, "", "cargo run -p app");
}

/**
 * Compile the project's content/ into target/content/ (only what changed).
 * Needs the `.enso` link; offers to make it if it's missing.
 */
async function buildContent(dir) {
  dir = await projectOrPick(dir, "Build content of");
  if (!dir) return;
  if (!projects.ensoSourceOf(dir)) {
    const link = "Link to enso…";
    const pick = await vscode.window.showWarningMessage(
      `${projects.describe(dir).name} isn't linked to enso on this machine, so its content can't be built yet.`,
      link,
    );
    if (pick === link) await vscode.commands.executeCommand("enso.linkProject", { project: { path: dir } });
    return;
  }
  inTerminal(dir, " (content)", projects.buildContentCommand());
}

// ---- the page -----------------------------------------------------------------------

async function refresh() {
  changed.fire(undefined);
  if (!page) return;
  page.webview.postMessage({
    type: "state",
    projects: allProjects(),
    projectsFolder: settings().folder,
    source: await ensoSource({ ask: false }),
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
  page = vscode.window.createWebviewPanel("enso.projects", "enso projects", vscode.ViewColumn.Active, {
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
          await vscode.workspace.getConfiguration("enso").update("projectsFolder", pick[0].fsPath, vscode.ConfigurationTarget.Global);
        }
        return refresh();
      }
      case "addExisting": {
        const pick = await vscode.window.showOpenDialog({ canSelectFolders: true, canSelectFiles: false, openLabel: "Add enso project" });
        if (pick && pick.length) {
          if (projects.isProject(pick[0].fsPath)) await remember(pick[0].fsPath);
          else vscode.window.showWarningMessage(`${pick[0].fsPath} isn't an enso project (no ${projects.MANIFEST}).`);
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
        return vscode.commands.executeCommand("enso.linkProject", { project: { path: m.path } });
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
  <h1>enso projects</h1>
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

  getChildren() {
    return allProjects()
      .filter((p) => p.exists)
      .map((project) => {
        const inWorkspace = project.inWorkspace;
        const item = new vscode.TreeItem(project.name, vscode.TreeItemCollapsibleState.None);
        item.description = inWorkspace ? "in workspace" : project.modules.join(" · ");
        item.tooltip = `${project.path}\nmodules: ${project.modules.join(", ") || "none"}\nClick to ${inWorkspace ? "show it in the Explorer" : "add it to the workspace"}.`;
        item.iconPath = new vscode.ThemeIcon(inWorkspace ? "folder-active" : "folder-library");
        item.contextValue = inWorkspace ? "project.inWorkspace" : "project";
        item.command = { command: "enso.openProject", title: "Open", arguments: [{ project }] };
        return Object.assign(item, { project });
      });
  }
}

module.exports = { register };
