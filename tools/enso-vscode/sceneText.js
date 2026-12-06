// @ts-check
// The scene editor's file side (docs/design/scene-editor.md), with no
// `vscode` import so `npm test` covers it: how to run a project's helper
// (its own program in editor mode, crates/enso-editor), and edits to a
// scene file's text (`.scene.toml`: `[[entity]]` tables, components as
// `[entity.Name]` subtables).
"use strict";

const path = require("path");
const projects = require("./projects");

/**
 * How to run the scene editor's helper for project `dir`: its app (`cargo
 * run -p app`), or for an example project inside the enso source
 * (`crates/enso-examples/projects/<name>`) that example. Run in `dir`, with
 * `ENSO_EDITOR` set (sceneEditor.js).
 * @param {string} dir
 * @returns {{ command: string, args: string[], cwd: string }}
 */
function helperRun(dir) {
  const enso = projects.enclosingEnso(dir);
  if (enso) {
    const rel = path.relative(enso, path.resolve(dir)).split(path.sep);
    if (rel.length === 4 && rel[0] === "crates" && rel[1] === "enso-examples" && rel[2] === "projects") {
      const manifest = path.relative(dir, path.join(enso, "Cargo.toml")).split(path.sep).join("/");
      return {
        command: "cargo",
        args: ["run", "--quiet", "--manifest-path", manifest, "-p", "enso-examples", "--example", rel[3]],
        cwd: dir,
      };
    }
  }
  return { command: "cargo", args: ["run", "--quiet", "-p", "app"], cwd: dir };
}

/** `[[entity]]`, with spaces or a comment after. */
const ENTITY = /^\s*\[\[\s*entity\s*\]\]\s*(#.*)?$/;
/** Any table header: `[...]` or `[[...]]`. */
const HEADER = /^\s*\[/;

/**
 * The lines of each `[[entity]]` of `lines`: `[start, end)`, start at its
 * header.
 * @param {string[]} lines @returns {[number, number][]}
 */
function entityRanges(lines) {
  const starts = lines.map((line, i) => (ENTITY.test(line) ? i : -1)).filter((i) => i >= 0);
  return starts.map((start, n) => [start, n + 1 < starts.length ? starts[n + 1] : lines.length]);
}

/**
 * A number as a scene file writes it: up to 4 decimals, no trailing zeros.
 * @param {number} x
 */
function number(x) {
  const s = String(Number(x.toFixed(4)));
  return s === "-0" ? "0" : s;
}

/**
 * `text` with entity `index`'s (the index of its `[[entity]]`)
 * `Transform.translation` set to `xyz`: the line replaced, or added to its
 * `[entity.Transform]`, or that table added at the entity's end. `null` if
 * the file has no such entity.
 * @param {string} text @param {number} index @param {number[]} xyz
 * @returns {string | null}
 */
function setTranslation(text, index, xyz) {
  const lines = text.split("\n");
  const range = entityRanges(lines)[index];
  if (!range) return null;
  const [start, end] = range;
  const value = `translation = [${xyz.map(number).join(", ")}]`;
  const header = lines.slice(start + 1, end).findIndex((line) => /^\s*\[\s*entity\s*\.\s*Transform\s*\]/.test(line));
  if (header < 0) {
    // At the end of the entity, before the blank lines that part it from the next.
    let at = end;
    while (at > start + 1 && lines[at - 1].trim() === "") at--;
    lines.splice(at, 0, "[entity.Transform]", value);
    return lines.join("\n");
  }
  const tableStart = start + 1 + header + 1;
  let tableEnd = tableStart;
  while (tableEnd < end && !HEADER.test(lines[tableEnd])) tableEnd++;
  for (let i = tableStart; i < tableEnd; i++) {
    if (!/^\s*translation\s*=/.test(lines[i])) continue;
    // The array may run over several lines: to the one that closes it.
    let last = i;
    while (last < tableEnd - 1 && !lines[last].includes("]")) last++;
    const comment = lines[last].slice(lines[last].indexOf("]") + 1).match(/\s*#.*$/);
    lines.splice(i, last - i + 1, value + (comment ? comment[0] : ""));
    return lines.join("\n");
  }
  lines.splice(tableStart, 0, value);
  return lines.join("\n");
}

module.exports = { helperRun, setTranslation, entityRanges };
