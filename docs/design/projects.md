# Projects with okami as a submodule

**Status:** built (2026-12-11). Replaces the `.okami` link of
[engine.md](engine.md) §1 (2026-11-29).

## Owner's decisions (2026-12-11)

1. **A project is a git repository with okami as a submodule at
   `.okami`.** It builds against exactly the okami commit it records, so
   an engine change can't break a game until the game takes it, and a
   clone elsewhere builds the same engine.
2. **The engine is edited in place**, in the project's `.okami` (option 2
   of three: the link with no pinning, a submodule edited in place, a
   pinned git dependency with a local `[patch]`). Edits show at once, as
   with the link; the cost is a commit in `.okami` before the project's.
   Git does the rest: `submodule.recurse = true` (pull, checkout and
   switch update `.okami`) and `push.recurseSubmodules = on-demand`
   (pushing the project pushes okami's new commits first), set in every
   new project's `.git/config`.
3. **One project per window.** Opening a project opens it in this window
   (`vscode.openFolder`), in place of what's open. The window's project is
   its first folder that is an okami project, or okami's own repository,
   which counts as one project (its content folders: the engine's and the
   example projects').
4. **Submodule only.** The `.okami` link (a git-ignored symlink to a
   checkout), `okami-project link`, the extension's linking and the
   template's `okami.code-workspace` are gone. A project without a
   checked-out submodule is told to fetch one.
5. **A new project's okami is GitHub's `main`**: whatever `git submodule
   add https://github.com/UniqueUpToPermutation/okami-rs.git .okami`
   checks out. `okami-project new --repository <url or folder>` takes
   another (the tests pass this checkout).

## What a new project is

```
my-show/
├── .git/              branch main; submodule.recurse, push.recurseSubmodules
├── .gitmodules        [submodule ".okami"] path = .okami, url = <okami>
├── .gitignore         /target
├── .okami/            okami, a submodule (a commit the project records)
├── okami.toml, Cargo.toml (exclude = [".okami"]), Cargo.lock (okami's)
├── config/, content/, crates/app/
```

`okami-project new` writes the template, runs `git init
--initial-branch=main`, `git submodule add <repository> .okami` (with
`-c protocol.file.allow=always`, so a local folder works too: git refuses
file URLs for submodules by default since 2.38.1), sets the two settings,
copies the submodule's `Cargo.lock` and stages everything (`git add
--all`). It doesn't commit: the first commit is the owner's. Any git
failure is a `CreateError::Git` naming the command.

Cargo is unchanged: okami's crates by `path = ".okami/crates/..."`, and
`exclude = [".okami"]` so Cargo finds okami's own workspace above them.
A project's `target/` compiles okami again, apart from okami's own.

## The extension

- **Projects view:** the window's project, and inside it (owner: the
  engine "underneath the project it's a part of") its Project Settings,
  content folders, then **okami** (the project's `.okami`: the engine's
  content folders) or, if it isn't checked out, a warning item that runs
  *okami: Fetch okami*. okami's own repository shows itself only. No
  project open: a welcome with New Project, Open Project… and the page.
- ***okami: Fetch okami*** runs, in a terminal in the project: `git init`
  if it isn't a repository, `git submodule update --init` (recorded, not
  checked out: a clone without `--recurse-submodules`) or `git submodule
  add <GitHub's okami> .okami` (none), and the two settings. An old
  `.okami` link is removed first (`fs.unlinkSync`: the link, never what it
  points at). `projects.okamiState(dir)`: `ready`, `notCheckedOut`
  (`.gitmodules` names `.okami`), `missing` (a link counts as missing).
- **Projects page:** each project's card has **Open** (this window), or
  for the window's own a badge, Run, Build Content and, if needed, Fetch
  okami; Reveal; Forget.
- **Creating** runs okami's project tool from an okami source folder: the
  open project's `.okami` (or okami itself), else `okami.sourceFolder`,
  else it asks. The new project gets GitHub's okami whichever folder that
  is. When it's made, *Open* opens it here.

## Later

- `okami-project new --okami-commit <rev>` (pin to this checkout's commit,
  once pushed).
- A status-bar hint when `.okami` has commits the project hasn't recorded
  yet.
