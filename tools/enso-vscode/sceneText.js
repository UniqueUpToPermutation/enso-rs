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
 * The text with entity `index`'s `[entity.Transform]` changed as a gizmo
 * drag said (`moved`): its `translation`, `rotation_degrees` or `scale`,
 * whichever is given; the table made if it has none. A rotation is written
 * in degrees (`rotation_degrees`, Euler X then Y then Z) and replaces a
 * quaternion `rotation`; an even scale is written as one number. Null if
 * there is no such entity.
 * @param {string} text @param {number} index
 * @param {{ translation?: number[], rotation_degrees?: number[], scale?: number[] }} change
 * @returns {string | null}
 */
function setTransform(text, index, change) {
  /** @type {[string, string, string[]][]} key, value, keys it replaces */
  const writes = [];
  const vector = (/** @type {number[]} */ v) => `[${v.map(number).join(", ")}]`;
  if (change.translation) writes.push(["translation", vector(change.translation), []]);
  if (change.rotation_degrees) writes.push(["rotation_degrees", vector(change.rotation_degrees), ["rotation"]]);
  if (change.scale) {
    const s = change.scale.map(number);
    writes.push(["scale", s.every((v) => v === s[0]) ? s[0] : `[${s.join(", ")}]`, []]);
  }
  let lines = text.split("\n");
  for (const [key, value, replaces] of writes) {
    const next = setKey(lines, index, key, value, replaces);
    if (!next) return null;
    lines = next;
  }
  return lines.join("\n");
}

/** {@link setTransform} for a translation alone. */
function setTranslation(/** @type {string} */ text, /** @type {number} */ index, /** @type {number[]} */ xyz) {
  return setTransform(text, index, { translation: xyz });
}

/**
 * `key = value` in entity `index`'s `[entity.Transform]` (replacing the
 * line, an array running over several lines too, keeping its comment;
 * else first in the table; else the table added at the entity's end), any
 * `replaces` keys removed.
 * @param {string[]} lines @param {number} index @param {string} key @param {string} value
 * @param {string[]} replaces @returns {string[] | null}
 */
function setKey(lines, index, key, value, replaces) {
  lines = lines.slice();
  const range = entityRanges(lines)[index];
  if (!range) return null;
  const [start, end] = range;
  const line = `${key} = ${value}`;
  const header = lines.slice(start + 1, end).findIndex((l) => /^\s*\[\s*entity\s*\.\s*Transform\s*\]/.test(l));
  if (header < 0) {
    // At the end of the entity, before the blank lines that part it from the next.
    let at = end;
    while (at > start + 1 && lines[at - 1].trim() === "") at--;
    lines.splice(at, 0, "[entity.Transform]", line);
    return lines;
  }
  const tableStart = start + 1 + header + 1;
  let tableEnd = tableStart;
  while (tableEnd < end && !HEADER.test(lines[tableEnd])) tableEnd++;
  /** The line holding `name =` in the table, and the last line of its value. */
  const find = (/** @type {string} */ name) => {
    const pattern = new RegExp(`^\\s*${name}\\s*=`);
    for (let i = tableStart; i < tableEnd; i++) {
      if (!pattern.test(lines[i])) continue;
      // An array may run over several lines: to the one that closes it.
      let last = i;
      if (/=\s*\[/.test(lines[i])) while (last < tableEnd - 1 && !lines[last].includes("]")) last++;
      return [i, last];
    }
    return null;
  };
  for (const old of replaces) {
    const found = find(old);
    if (found) {
      lines.splice(found[0], found[1] - found[0] + 1);
      tableEnd -= found[1] - found[0] + 1;
    }
  }
  const found = find(key);
  if (found) {
    const [i, last] = found;
    const rest = lines[last].includes("]") ? lines[last].slice(lines[last].indexOf("]") + 1) : lines[last];
    const comment = rest.match(/\s*#.*$/);
    lines.splice(i, last - i + 1, line + (comment ? comment[0] : ""));
  } else {
    lines.splice(tableStart, 0, line);
  }
  return lines;
}

// ---- entities -------------------------------------------------------------------------

/**
 * A string value on a line `key = "..."` (or `'...'`), else undefined.
 * @param {string} line @param {string} key @returns {string | undefined}
 */
function stringValue(line, key) {
  const basic = line.match(new RegExp(`^\\s*${key}\\s*=\\s*"((?:[^"\\\\]|\\\\.)*)"`));
  if (basic) {
    try {
      return JSON.parse(`"${basic[1]}"`);
    } catch {
      return basic[1];
    }
  }
  const literal = line.match(new RegExp(`^\\s*${key}\\s*=\\s*'([^']*)'`));
  return literal ? literal[1] : undefined;
}

/**
 * The lines of entity `range` before its first component table: where
 * `name` and `parent` are. `[start + 1, end)`.
 * @param {string[]} lines @param {[number, number]} range @returns {[number, number]}
 */
function headOf(lines, [start, end]) {
  let at = start + 1;
  while (at < end && !HEADER.test(lines[at])) at++;
  return [start + 1, at];
}

/**
 * @typedef {{ index: number, name: string | null, parent: string | null, components: string[] }} SceneEntity
 */

/**
 * The entities of a scene file, in file order: name, parent (by name),
 * component names (its `[entity.X]` tables).
 * @param {string} text @returns {SceneEntity[]}
 */
function entities(text) {
  const lines = text.split("\n");
  return entityRanges(lines).map((range, index) => {
    const [from, to] = headOf(lines, range);
    /** @type {string | null} */
    let name = null;
    /** @type {string | null} */
    let parent = null;
    for (let i = from; i < to; i++) {
      name = stringValue(lines[i], "name") ?? name;
      parent = stringValue(lines[i], "parent") ?? parent;
    }
    /** @type {string[]} */
    const components = [];
    for (let i = to; i < range[1]; i++) {
      const table = lines[i].match(/^\s*\[\s*entity\s*\.\s*([A-Za-z_][A-Za-z0-9_]*)\s*\]/);
      if (table && !components.includes(table[1])) components.push(table[1]);
    }
    return { index, name, parent, components };
  });
}

/**
 * Each entity's children (indices), and the roots: an entity whose parent
 * names no entity is a root (the file is wrong; the tree still shows it).
 * @param {SceneEntity[]} list @returns {{ roots: number[], children: Map<number, number[]> }}
 */
function hierarchy(list) {
  /** @type {Map<number, number[]>} */
  const children = new Map();
  /** @type {number[]} */
  const roots = [];
  for (const entity of list) {
    const parent = entity.parent === null ? undefined : list.find((e) => e.name === entity.parent);
    if (!parent || parent.index === entity.index) {
      roots.push(entity.index);
      continue;
    }
    const siblings = children.get(parent.index) || [];
    siblings.push(entity.index);
    children.set(parent.index, siblings);
  }
  return { roots, children };
}

/**
 * Entity `index` and every entity under it.
 * @param {SceneEntity[]} list @param {number} index @returns {Set<number>}
 */
function subtree(list, index) {
  const { children } = hierarchy(list);
  const found = new Set([index]);
  const stack = [index];
  while (stack.length) {
    for (const child of children.get(/** @type {number} */ (stack.pop())) || []) {
      if (!found.has(child)) {
        found.add(child);
        stack.push(child);
      }
    }
  }
  return found;
}

/**
 * A name no entity has: `base`, else `base 2`, `base 3`, ….
 * @param {SceneEntity[]} list @param {string} base
 */
function uniqueName(list, base) {
  const taken = new Set(list.map((e) => e.name));
  if (!taken.has(base)) return base;
  for (let n = 2; ; n++) if (!taken.has(`${base} ${n}`)) return `${base} ${n}`;
}

/** @param {string} key @param {string} value: a `key = "value"` line. */
const line = (key, value) => `${key} = ${JSON.stringify(value)}`;

/**
 * Set (or with `null` remove) the `key` line of entity `index`'s head.
 * @param {string[]} lines @param {number} index @param {"name" | "parent"} key @param {string | null} value
 */
function setHeadKey(lines, index, key, value) {
  const range = entityRanges(lines)[index];
  const [from, to] = headOf(lines, range);
  const at = lines.slice(from, to).findIndex((l) => new RegExp(`^\\s*${key}\\s*=`).test(l));
  if (at >= 0) {
    if (value === null) lines.splice(from + at, 1);
    else lines[from + at] = line(key, value);
  } else if (value !== null) {
    // `name` first under the header, `parent` after the name.
    const name = lines.slice(from, to).findIndex((l) => /^\s*name\s*=/.test(l));
    lines.splice(key === "parent" && name >= 0 ? from + name + 1 : from, 0, line(key, value));
  }
}

/**
 * `text` with a new entity at its end (a child of entity `parent`, or a
 * root): the text and the new entity's index. A parent without a name is
 * given one (parents are named).
 * @param {string} text @param {number | null} parent @param {string} [base]
 * @returns {{ text: string, index: number }}
 */
function addEntity(text, parent, base = "entity") {
  let list = entities(text);
  let lines = text.split("\n");
  /** @type {string | null} */
  let parentName = null;
  if (parent !== null && list[parent]) {
    parentName = list[parent].name;
    if (parentName === null) {
      parentName = uniqueName(list, "entity");
      setHeadKey(lines, parent, "name", parentName);
      list = entities(lines.join("\n"));
    }
  }
  while (lines.length && lines[lines.length - 1].trim() === "") lines.pop();
  const added = ["[[entity]]", line("name", uniqueName(list, base))];
  if (parentName !== null) added.push(line("parent", parentName));
  lines = [...lines, ...(lines.length ? [""] : []), ...added, ""];
  return { text: lines.join("\n"), index: list.length };
}

/**
 * `text` without entity `index` and everything under it.
 * @param {string} text @param {number} index
 */
function deleteEntity(text, index) {
  const list = entities(text);
  if (!list[index]) return text;
  const gone = subtree(list, index);
  const lines = text.split("\n");
  const ranges = entityRanges(lines);
  const keep = lines.filter((_, i) => !ranges.some(([start, end], n) => gone.has(n) && i >= start && i < end));
  return keep.join("\n");
}

/**
 * `text` with entity `index` named `name`, and the entities under it
 * pointing at the new name. `null` if the name is empty or another's.
 * @param {string} text @param {number} index @param {string} name
 * @returns {string | null}
 */
function renameEntity(text, index, name) {
  const list = entities(text);
  const entity = list[index];
  name = name.trim();
  if (!entity || !name || list.some((e) => e.index !== index && e.name === name)) return null;
  const lines = text.split("\n");
  setHeadKey(lines, index, "name", name);
  if (entity.name !== null) {
    for (const child of list.filter((e) => e.parent === entity.name)) setHeadKey(lines, child.index, "parent", name);
  }
  return lines.join("\n");
}

/**
 * `text` with entity `index` moved under entity `parent` (`null`: to the
 * top). `null` if that would put it under itself. A parent without a name
 * is given one.
 * @param {string} text @param {number} index @param {number | null} parent
 * @returns {string | null}
 */
function reparentEntity(text, index, parent) {
  let list = entities(text);
  if (!list[index] || (parent !== null && (!list[parent] || subtree(list, index).has(parent)))) return null;
  const lines = text.split("\n");
  /** @type {string | null} */
  let parentName = null;
  if (parent !== null) {
    parentName = list[parent].name;
    if (parentName === null) {
      parentName = uniqueName(list, "entity");
      setHeadKey(lines, parent, "name", parentName);
      list = entities(lines.join("\n"));
    }
  }
  setHeadKey(lines, index, "parent", parentName);
  return lines.join("\n");
}

module.exports = {
  helperRun,
  setTranslation,
  setTransform,
  entityRanges,
  entities,
  hierarchy,
  subtree,
  addEntity,
  deleteEntity,
  renameEntity,
  reparentEntity,
};
