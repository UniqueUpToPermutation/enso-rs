// @ts-check
// `npm test`. The create test runs cargo (compiling enso's project tool
// on first use), so it only runs with ENSO_TEST_CREATE=1.
"use strict";

const test = require("node:test");
const assert = require("node:assert");
const fs = require("fs");
const os = require("os");
const path = require("path");
const projects = require("../projects");
const content = require("../content");

function scratch() {
  return fs.mkdtempSync(path.join(os.tmpdir(), "enso-projects-test-"));
}

function fakeProject(dir, name, modules) {
  fs.mkdirSync(path.join(dir, "config"), { recursive: true });
  fs.writeFileSync(path.join(dir, "enso.toml"), `# a comment\n[project]\nname = "${name}"\n`);
  fs.writeFileSync(
    path.join(dir, "config", "engine.toml"),
    `[engine]\nmodules = [${modules.map((m) => `"${m}"`).join(", ")}]\n`,
  );
}

test("lists projects in the folder and recents elsewhere", () => {
  const root = scratch();
  const folder = path.join(root, "projects");
  fakeProject(path.join(folder, "b"), "Beta", ["audio"]);
  fakeProject(path.join(folder, "a"), "Alpha", ["audio", "pulse"]);
  fs.mkdirSync(path.join(folder, "not-a-project"));
  fakeProject(path.join(root, "elsewhere"), "Elsewhere", []);
  const gone = path.join(root, "deleted");

  const list = projects.listProjects(folder, [path.join(root, "elsewhere"), gone, path.join(folder, "a")]);
  assert.deepStrictEqual(
    list.map((p) => [p.name, p.exists, p.modules]),
    [
      ["Alpha", true, ["audio", "pulse"]],
      ["Beta", true, ["audio"]],
      ["deleted", false, []],
      ["Elsewhere", true, []],
    ],
  );
  // A missing projects folder is just empty.
  assert.deepStrictEqual(projects.listProjects(path.join(root, "nope"), []), []);
  fs.rmSync(root, { recursive: true });
});

test("the default projects folder is under source/repos when that exists", () => {
  const home = scratch();
  assert.strictEqual(projects.defaultProjectsFolder(home), path.join(home, "enso-projects"));
  fs.mkdirSync(path.join(home, "source", "repos"), { recursive: true });
  assert.strictEqual(projects.defaultProjectsFolder(home), path.join(home, "source", "repos", "enso-projects"));
  fs.rmSync(home, { recursive: true });
});

test("folders differing only in case are one on Windows", () => {
  assert.strictEqual(projects.pathKey("c:\\Users\\me\\p", "win32"), projects.pathKey("C:\\Users\\me\\p\\", "win32"));
  assert.notStrictEqual(projects.pathKey("/home/me/P", "linux"), projects.pathKey("/home/me/p", "linux"));
});

test("a recent that differs from the folder's listing only in drive case is listed once", { skip: process.platform !== "win32" }, () => {
  const root = scratch();
  const folder = path.join(root, "projects");
  const dir = path.join(folder, "a");
  fakeProject(dir, "Alpha", []);
  // VS Code's workspace folders look like this: a lowercase drive letter.
  const fromVsCode = dir[0].toLowerCase() + dir.slice(1);
  const upper = dir[0].toUpperCase() + dir.slice(1);
  assert.deepStrictEqual(
    projects.listProjects(upper.slice(0, -2), [fromVsCode]).map((p) => p.name),
    ["Alpha"],
  );
  fs.rmSync(root, { recursive: true });
});

test("content is built through the .enso link, by a relative path", () => {
  const command = projects.buildContentCommand();
  assert.match(command, /--manifest-path \.enso\/Cargo\.toml/);
  assert.match(command, /-p enso-content --bin enso-content-builder$/);
  // A crate's content builds into the same place under target/.
  assert.match(
    projects.buildContentCommand("crates/app/content"),
    /enso-content-builder -- "crates\/app\/content" "target\/crates\/app\/content"$/,
  );
});

test("the enso source folder is its own enso: its content builds with its own Cargo.toml", () => {
  const enso = scratch();
  fs.mkdirSync(path.join(enso, "crates", "enso-engine"), { recursive: true });
  fs.writeFileSync(path.join(enso, "crates", "enso-engine", "Cargo.toml"), "");
  fs.mkdirSync(path.join(enso, "crates", "enso-asset", "content", "functions"), { recursive: true });
  fs.writeFileSync(path.join(enso, "crates", "enso-asset", "Cargo.toml"), "");
  assert.strictEqual(projects.ensoSourceOf(enso), enso);
  assert.strictEqual(projects.describe(enso).name, "enso");
  assert.strictEqual(projects.cargoManifest(enso), "Cargo.toml");
  assert.strictEqual(projects.cargoManifest(scratch()), ".enso/Cargo.toml");
  assert.deepStrictEqual(projects.contentFolders(enso), ["crates/enso-asset/content"]);
  assert.match(
    projects.buildContentCommand("crates/enso-asset/content", enso),
    /--manifest-path Cargo\.toml .* -- "crates\/enso-asset\/content" "target\/crates\/enso-asset\/content"$/,
  );
  assert.strictEqual(
    projects.outputFolder(enso, "crates/enso-asset/content"),
    path.join(enso, "target", "crates", "enso-asset", "content"),
  );
  assert.strictEqual(projects.outputFolder(enso, "content"), path.join(enso, "target", "content"));
  // A project of its own inside it (an example): built where its app builds it.
  const example = path.join(enso, "crates", "enso-examples", "projects", "lights");
  fs.mkdirSync(path.join(example, "content"), { recursive: true });
  fakeProject(example, "lights", []);
  const rel = "crates/enso-examples/projects/lights/content";
  assert.strictEqual(projects.outputRel(enso, rel), "crates/enso-examples/projects/lights/target/content");
  assert.strictEqual(projects.outputFolder(enso, rel), path.join(example, "target", "content"));
  assert.match(projects.buildContentCommand(rel, enso), /-- "crates\/enso-examples\/projects\/lights\/content" "crates\/enso-examples\/projects\/lights\/target\/content"$/);
  assert.deepStrictEqual(content.thumbnailsArgs(rel, enso).slice(-2), [rel, "crates/enso-examples/projects/lights/target/content"]);
});

test("a file is located in its project's innermost content folder", () => {
  const enso = scratch();
  fs.mkdirSync(path.join(enso, "crates", "enso-engine"), { recursive: true });
  fs.writeFileSync(path.join(enso, "crates", "enso-engine", "Cargo.toml"), "");
  const asset = path.join(enso, "crates", "enso-asset");
  fs.mkdirSync(path.join(asset, "content", "functions"), { recursive: true });
  fs.writeFileSync(path.join(asset, "Cargo.toml"), "");
  const example = path.join(enso, "crates", "enso-examples", "projects", "lights");
  fs.mkdirSync(path.join(example, "content", "materials"), { recursive: true });
  fs.writeFileSync(path.join(enso, "crates", "enso-examples", "Cargo.toml"), "");
  fakeProject(example, "lights", []);

  assert.deepStrictEqual(projects.locateContent(path.join(asset, "content", "functions", "rim.function.toml")), {
    dir: enso,
    rel: "crates/enso-asset/content",
    file: "functions/rim.function.toml",
  });
  // The example project is the nearer project, with its own content/.
  assert.deepStrictEqual(projects.locateContent(path.join(example, "content", "scenes", "main.gen.toml")), {
    dir: example,
    rel: "content",
    file: "scenes/main.gen.toml",
  });
  assert.strictEqual(projects.locateContent(path.join(asset, "src", "lib.rs")), null);
  // It uses the enso around it, without a link.
  assert.strictEqual(projects.ensoSourceOf(example), enso);
  assert.strictEqual(projects.cargoManifest(example), "../../../../Cargo.toml");
});

test("finds the project's content folder and those inside crates", () => {
  const dir = scratch();
  for (const d of [
    "content/ui",
    "crates/app/content/sub/content", // inside a content folder: not separate
    "crates/app/assets/content",
    "crates/app/target/content", // build output: skipped
    "crates/app/.hidden/content",
    "crates/plugins/fx/content", // a crate in a subfolder of crates/
    "crates/notacrate/content", // no Cargo.toml
    "src/content", // not in a crate
  ]) {
    fs.mkdirSync(path.join(dir, ...d.split("/")), { recursive: true });
  }
  fs.writeFileSync(path.join(dir, "crates", "app", "Cargo.toml"), "");
  fs.writeFileSync(path.join(dir, "crates", "plugins", "fx", "Cargo.toml"), "");
  assert.deepStrictEqual(projects.contentFolders(dir), [
    "content",
    "crates/app/assets/content",
    "crates/app/content",
    "crates/plugins/fx/content",
  ]);
  assert.deepStrictEqual(projects.contentFolders(path.join(dir, "nope")), []);
});

test("names and folders", () => {
  assert.strictEqual(projects.slug("My Show!"), "my-show");
  assert.strictEqual(projects.slug("  "), "enso-project");
  assert.strictEqual(projects.resolveFolder(""), projects.defaultProjectsFolder());
  assert.strictEqual(projects.resolveFolder("~/x"), path.join(os.homedir(), "x"));
  assert.strictEqual(projects.resolveFolder("/abs"), "/abs");
});

const source = path.resolve(__dirname, "..", "..", "..");

test("links a project to enso, never by a path in its files", () => {
  const root = scratch();
  const dir = path.join(root, "show");
  fakeProject(dir, "Show", []);
  assert.strictEqual(projects.ensoSourceOf(dir), null); // not linked yet
  projects.linkEnso(dir, source);
  assert.strictEqual(projects.ensoSourceOf(dir), fs.realpathSync(source));
  projects.linkEnso(dir, source); // relinking replaces the link
  assert.strictEqual(projects.ensoSourceOf(dir), fs.realpathSync(source));
  assert.throws(() => projects.linkEnso(dir, root), /isn't the enso source/);
  // A real folder in the way is never replaced.
  fs.unlinkSync(path.join(dir, projects.ENSO_LINK));
  fs.mkdirSync(path.join(dir, projects.ENSO_LINK));
  assert.throws(() => projects.linkEnso(dir, source), /real folder/);
  // Removing the project removes the link, not enso.
  fs.rmdirSync(path.join(dir, projects.ENSO_LINK));
  projects.linkEnso(dir, source);
  fs.rmSync(root, { recursive: true });
  assert.ok(projects.isEnsoSource(source));
});

test("creates a project with enso's tool", { skip: process.env.ENSO_TEST_CREATE !== "1" }, async () => {
  assert.ok(projects.isEnsoSource(source), `${source} should be the enso repository`);
  const root = scratch();
  const dir = path.join(root, "new-show");
  await projects.createProject({ source, dir, name: "New Show" });
  assert.ok(projects.isProject(dir));
  const described = projects.describe(dir);
  assert.strictEqual(described.name, "New Show");
  assert.deepStrictEqual(described.modules, ["audio", "pulse"]);
  // Linked to this enso; no file in it names this machine's folders.
  assert.strictEqual(projects.ensoSourceOf(dir), fs.realpathSync(source));
  assert.ok(fs.existsSync(path.join(dir, projects.WORKSPACE_FILE)));
  const walk = (d) =>
    fs.readdirSync(d, { withFileTypes: true }).flatMap((e) =>
      e.name === projects.ENSO_LINK ? [] : e.isDirectory() ? walk(path.join(d, e.name)) : [path.join(d, e.name)],
    );
  for (const file of walk(dir)) {
    const text = fs.readFileSync(file, "utf8");
    assert.ok(!text.includes(fs.realpathSync(source)), `${file} names the enso folder`);
    assert.ok(!text.includes(os.homedir()), `${file} names the home folder`);
  }
  // Not over an existing one: the tool's error comes through.
  await assert.rejects(projects.createProject({ source, dir, name: "Again" }), /isn't empty/);
  fs.rmSync(root, { recursive: true });
});

test("refuses a folder that isn't enso", async () => {
  await assert.rejects(projects.createProject({ source: os.tmpdir(), dir: "x", name: "x" }), /isn't the enso source/);
});
