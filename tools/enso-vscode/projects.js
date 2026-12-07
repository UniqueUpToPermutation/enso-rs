// @ts-check
// enso projects on disk: finding them, describing them, creating them.
// No `vscode` import, so it's testable with plain Node (`npm test`).
//
// A project is a folder with an `enso.toml` (layout: crates/enso-engine/
// src/project.rs). Creating one runs enso's own tool (`enso-project new`,
// in crates/enso-engine) so the template lives in one place, in Rust.
"use strict";

const fs = require("fs");
const os = require("os");
const path = require("path");
const { spawn } = require("child_process");

const MANIFEST = "enso.toml";
const ENGINE_CONFIG = path.join("config", "engine.toml");

/**
 * The default place for projects: ~/source/repos/enso-projects when
 * ~/source/repos exists (Visual Studio's repos folder), else ~/enso-projects.
 */
function defaultProjectsFolder(home = os.homedir()) {
  const repos = path.join(home, "source", "repos");
  try {
    if (fs.statSync(repos).isDirectory()) return path.join(repos, "enso-projects");
  } catch {}
  return path.join(home, "enso-projects");
}

/** `~/x` → home + x; empty → the default folder. */
function resolveFolder(folder) {
  if (!folder || !folder.trim()) return defaultProjectsFolder();
  const f = folder.trim();
  return f === "~" || f.startsWith("~/") || f.startsWith("~\\") ? path.join(os.homedir(), f.slice(1)) : f;
}

/**
 * A key for comparing folders: resolved, and on Windows case-folded, since
 * its paths are case-insensitive and VS Code hands out `c:\…` where Node
 * (os.homedir, dialogs) gives `C:\…`.
 * @param {string} dir
 */
function pathKey(dir, platform = process.platform) {
  const resolved = (platform === "win32" ? path.win32 : path).resolve(dir);
  return platform === "win32" ? resolved.toLowerCase() : resolved;
}

function isProject(dir) {
  try {
    return fs.statSync(path.join(dir, MANIFEST)).isFile();
  } catch {
    return false;
  }
}

/**
 * What the page shows about a project. Display only: the files are read
 * loosely (a TOML parser isn't worth a dependency here); the engine is
 * what checks them properly.
 * @param {string} dir
 */
function describe(dir) {
  const read = (file) => {
    try {
      return fs.readFileSync(path.join(dir, file), "utf8");
    } catch {
      return null;
    }
  };
  const manifest = read(MANIFEST);
  const engine = read(ENGINE_CONFIG) || "";
  const name = manifest && /^\s*name\s*=\s*"([^"]*)"/m.exec(manifest);
  const list = /^\s*modules\s*=\s*\[([^\]]*)\]/m.exec(engine);
  const modules = list ? [...list[1].matchAll(/"([^"]*)"/g)].map((m) => m[1]) : [];
  let modified = 0;
  try {
    modified = fs.statSync(path.join(dir, MANIFEST)).mtimeMs;
  } catch {}
  return {
    path: dir,
    name: name ? name[1] : isEnsoSource(dir) ? "enso" : path.basename(dir),
    modules,
    exists: manifest !== null,
    /** Its `.enso` link leads to an enso source folder on this machine. */
    linked: manifest !== null && ensoSourceOf(dir) !== null,
    modified,
  };
}

/**
 * Projects directly inside `folder`, plus `recents` (paths) elsewhere.
 * Missing recents are listed with `exists: false` so they can be removed.
 * @param {string} folder @param {string[]} recents
 */
function listProjects(folder, recents = []) {
  const found = new Map();
  let entries = [];
  try {
    entries = fs.readdirSync(folder, { withFileTypes: true });
  } catch {}
  for (const entry of entries) {
    const dir = path.join(folder, entry.name);
    if (entry.isDirectory() && isProject(dir)) found.set(pathKey(dir), describe(dir));
  }
  for (const recent of recents) {
    const key = pathKey(recent);
    if (!found.has(key)) found.set(key, describe(recent));
  }
  return [...found.values()].sort((a, b) => a.name.localeCompare(b.name));
}

/** A folder name from a project name: "My Show!" → "my-show". */
function slug(name) {
  return (
    name
      .toLowerCase()
      .replace(/[^a-z0-9]+/g, "-")
      .replace(/^-+|-+$/g, "") || "enso-project"
  );
}

/** Whether `dir` is the enso source folder (it has the engine crate). */
function isEnsoSource(dir) {
  try {
    return fs.statSync(path.join(dir, "crates", "enso-engine", "Cargo.toml")).isFile();
  } catch {
    return false;
  }
}

/**
 * Create a project by running `enso-project new` from the enso source
 * folder. Resolves when done; rejects with the tool's error output.
 * `onOutput` gets cargo's progress (first use compiles the tool).
 * @param {{source: string, dir: string, name: string, cargo?: string, onOutput?: (text: string) => void}} o
 */
function createProject({ source, dir, name, cargo = "cargo", onOutput = () => {} }) {
  return new Promise((resolve, reject) => {
    if (!isEnsoSource(source)) {
      reject(new Error(`${source} isn't the enso source folder (no crates/enso-engine)`));
      return;
    }
    const args = ["run", "-q", "-p", "enso-engine", "--bin", "enso-project", "--", "new", dir, "--name", name, "--enso", source];
    const child = spawn(cargo, args, { cwd: source, shell: false });
    let errors = "";
    child.stdout.on("data", (d) => onOutput(String(d)));
    child.stderr.on("data", (d) => {
      errors += d;
      onOutput(String(d));
    });
    child.on("error", (err) => reject(new Error(`couldn't run cargo: ${err.message}`)));
    child.on("close", (code) => {
      if (code === 0 && isProject(dir)) resolve(dir);
      else {
        const line = errors.split("\n").reverse().find((l) => l.startsWith("error"));
        reject(new Error(line ? line.replace(/^error:\s*/, "") : `enso-project exited with ${code}`));
      }
    });
  });
}

/** The link inside a project to this machine's enso source folder. */
const ENSO_LINK = ".enso";

/**
 * The enso source folder a project is linked to (its `.enso` link,
 * resolved), or null if the link is missing or leads elsewhere. Projects
 * never name enso's location in their files; the link is per machine.
 * The enso source folder itself (the Projects view's *enso* entry) is its
 * own, and a project inside it (the example projects) uses it without a
 * link.
 * @param {string} dir
 */
function ensoSourceOf(dir) {
  if (isEnsoSource(dir)) return dir;
  try {
    const source = fs.realpathSync(path.join(dir, ENSO_LINK));
    if (isEnsoSource(source)) return source;
  } catch {}
  return enclosingEnso(dir);
}

/**
 * The enso source folder `dir` is inside, if any.
 * @param {string} dir
 */
function enclosingEnso(dir) {
  for (let up = path.dirname(path.resolve(dir)); up !== path.dirname(up); up = path.dirname(up)) {
    if (isEnsoSource(up)) return up;
  }
  return null;
}

/**
 * Where a file of some content folder belongs: the project around it (the
 * nearest folder up that is a project, or the enso source folder), the
 * content folder holding it (`rel`, as `contentFolders` lists it: the
 * innermost) and its path in there (`file`, `/` separated). Null if it
 * isn't in a content folder. For a file opened from VS Code's Explorer.
 * @param {string} full an absolute path
 * @returns {{ dir: string, rel: string, file: string } | null}
 */
function locateContent(full) {
  const target = path.resolve(full);
  for (let dir = path.dirname(target); dir !== path.dirname(dir); dir = path.dirname(dir)) {
    if (!isProject(dir) && !isEnsoSource(dir)) continue;
    const inside = contentFolders(dir)
      .filter((rel) => target.startsWith(path.join(dir, ...rel.split("/")) + path.sep))
      .sort((a, b) => b.length - a.length);
    if (!inside.length) return null;
    const rel = inside[0];
    const file = path.relative(path.join(dir, ...rel.split("/")), target).split(path.sep).join("/");
    return { dir, rel, file };
  }
  return null;
}

/**
 * Point a project's `.enso` link at `source` (an enso source folder),
 * replacing an old link but never a real folder. A junction on Windows
 * (no special rights needed), a symlink elsewhere.
 * @param {string} dir @param {string} source
 */
function linkEnso(dir, source) {
  if (!isEnsoSource(source)) throw new Error(`${source} isn't the enso source folder (no crates/enso-engine)`);
  if (!isProject(dir)) throw new Error(`${dir} isn't an enso project (no ${MANIFEST})`);
  const link = path.join(dir, ENSO_LINK);
  let existing = null;
  try {
    existing = fs.lstatSync(link);
  } catch {}
  if (existing) {
    if (!existing.isSymbolicLink()) throw new Error(`${link} is a real folder, not a link; move it away first`);
    fs.unlinkSync(link);
  }
  fs.symlinkSync(fs.realpathSync(source), link, "junction");
}

/** The workspace file a project opens with in a window of its own. */
const WORKSPACE_FILE = "enso.code-workspace";

/**
 * The command that compiles one of a project's content folders (`rel`,
 * relative to the project, `/` separated) into `target/<rel>`
 * (enso-content-builder), run in the project folder: `content` →
 * `target/content` (the builder's default, so no folders are passed),
 * `crates/foo/content` → `target/crates/foo/content`. Through the `.enso`
 * link: inside a project, enso-content is a dependency, not a workspace
 * member, so `cargo run -p` can't reach it; enso's own manifest can, and
 * the builder finds the project from the current folder.
 * @param {string} [rel]
 */
function buildContentCommand(rel = CONTENT_DIR, dir = "") {
  const base = `cargo run --manifest-path ${cargoManifest(dir)} -p enso-content --bin enso-content-builder`;
  // Double quotes work in every shell VS Code opens (bash, zsh, PowerShell, cmd).
  return rel === CONTENT_DIR ? base : `${base} -- "${rel}" "${outputRel(dir, rel)}"`;
}

/**
 * The Cargo.toml (relative to `dir`) that builds the enso `dir` uses: its
 * `.enso` link's, or, in the enso source folder itself, its own (from a
 * project inside it without a link: `../../…/Cargo.toml`).
 * @param {string} [dir]
 */
function cargoManifest(dir) {
  if (!dir) return `${ENSO_LINK}/Cargo.toml`;
  if (isEnsoSource(dir)) return "Cargo.toml";
  if (fs.existsSync(path.join(dir, ENSO_LINK))) return `${ENSO_LINK}/Cargo.toml`;
  // A project inside the enso source folder: its Cargo.toml, relative.
  const around = enclosingEnso(dir);
  return around ? path.relative(dir, path.join(around, "Cargo.toml")).split(path.sep).join("/") : `${ENSO_LINK}/Cargo.toml`;
}

/**
 * Where content folder `rel` of project `dir` is built to, relative to
 * `dir` and `/` separated: `target/content` for the project's own; for
 * one directly in a project of its own inside this one (`enso.toml` beside
 * it, as enso's example projects are inside the enso source folder) that
 * project's `target/content`, where its app, its scene editor and its
 * tests build it too; `target/<rel>` for others.
 * @param {string} dir @param {string} rel
 */
function outputRel(dir, rel) {
  if (rel === CONTENT_DIR) return `target/${CONTENT_DIR}`;
  const parts = rel.split("/");
  const owner = parts.slice(0, -1).join("/");
  if (parts[parts.length - 1] === CONTENT_DIR && owner && isProject(path.join(dir, ...owner.split("/")))) {
    return `${owner}/target/${CONTENT_DIR}`;
  }
  return `target/${rel}`;
}

/**
 * Where content folder `rel` of project `dir` is built to (`outputRel`),
 * as `buildContentCommand` builds it.
 * @param {string} dir @param {string} rel
 */
function outputFolder(dir, rel) {
  return path.join(dir, ...outputRel(dir, rel).split("/"));
}

/** The name of content folders: the project's own, and any inside a crate. */
const CONTENT_DIR = "content";
/** Folders never searched for content (build output, dependencies). */
const SKIP_DIRS = new Set(["target", "node_modules"]);

/**
 * A project's content folders, relative and `/` separated: its own
 * `content/` first, then every folder named `content` inside a crate (a
 * folder under `crates/` with a Cargo.toml), sorted. Hidden folders,
 * `target` and `node_modules` aren't searched, nor are content folders
 * themselves.
 * @param {string} dir the project
 * @returns {string[]}
 */
function contentFolders(dir) {
  const isDir = (p) => {
    try {
      return fs.statSync(p).isDirectory();
    } catch {
      return false;
    }
  };
  const list = (p) => {
    try {
      return fs
        .readdirSync(p, { withFileTypes: true })
        .filter((e) => e.isDirectory() && !e.name.startsWith(".") && !SKIP_DIRS.has(e.name))
        .map((e) => e.name)
        .sort();
    } catch {
      return [];
    }
  };
  /** @type {string[]} */
  const found = [];
  if (isDir(path.join(dir, CONTENT_DIR))) found.push(CONTENT_DIR);
  /** @type {string[]} */
  const inCrates = [];
  /** Inside a crate: every `content` folder, at any depth (not inside one). */
  const search = (rel, depth) => {
    for (const name of list(path.join(dir, ...rel.split("/")))) {
      const child = `${rel}/${name}`;
      if (name === CONTENT_DIR) inCrates.push(child);
      else if (depth < 6) search(child, depth + 1);
    }
  };
  /** Crates can sit in subfolders of crates/ (crates/plugins/foo). */
  const crates = (rel, depth) => {
    for (const name of list(path.join(dir, ...rel.split("/")))) {
      const child = `${rel}/${name}`;
      if (fs.existsSync(path.join(dir, ...child.split("/"), "Cargo.toml"))) search(child, 0);
      else if (depth < 2) crates(child, depth + 1);
    }
  };
  crates("crates", 0);
  return found.concat(inCrates.sort());
}

module.exports = {
  WORKSPACE_FILE,
  buildContentCommand,
  cargoManifest,
  outputFolder,
  outputRel,
  contentFolders,
  CONTENT_DIR,
  ENSO_LINK,
  ensoSourceOf,
  enclosingEnso,
  locateContent,
  linkEnso,
  MANIFEST,
  defaultProjectsFolder,
  resolveFolder,
  pathKey,
  isProject,
  describe,
  listProjects,
  slug,
  isEnsoSource,
  createProject,
};
