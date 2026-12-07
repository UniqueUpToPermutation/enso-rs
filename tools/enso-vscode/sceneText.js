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

/** A table header naming a key (not an array's line, `[1.0, 0.0],`). */
const TABLE = /^\s*\[\[?\s*[A-Za-z_"'][^\]]*\]\]?\s*(#.*)?$/;
/** A component's table header: `[entity.Name]` (or deeper). */
const COMPONENT = /^\s*\[\s*entity\s*\./;

/**
 * The lines of each `[[entity]]` of `lines`: `[start, end)`, start at its
 * header, up to the next header that isn't one of its components (another
 * entity, or a generator's table: a scene file holds its generators too).
 * @param {string[]} lines @returns {[number, number][]}
 */
function entityRanges(lines) {
  const starts = lines.map((line, i) => (ENTITY.test(line) ? i : -1)).filter((i) => i >= 0);
  return starts.map((start) => {
    let end = start + 1;
    while (end < lines.length && !(TABLE.test(lines[end]) && !COMPONENT.test(lines[end]))) end++;
    // Comments just above a generator's table are its own.
    if (end < lines.length && !ENTITY.test(lines[end])) {
      while (end > start + 1 && /^\s*(#.*)?$/.test(lines[end - 1])) end--;
    }
    return [start, end];
  });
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
    const next = setKey(lines, index, "Transform", key, value, replaces);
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
 * `key = value` in entity `index`'s `[entity.<table>]` (replacing the
 * line, an array running over several lines too, keeping its comment;
 * else first in the table; else the table added at the entity's end), any
 * `replaces` keys removed.
 * @param {string[]} lines @param {number} index @param {string} table @param {string} key
 * @param {string} value @param {string[]} replaces @returns {string[] | null}
 */
function setKey(lines, index, table, key, value, replaces) {
  lines = lines.slice();
  const range = entityRanges(lines)[index];
  if (!range) return null;
  const [start, end] = range;
  const line = `${key} = ${value}`;
  const found = tableRange(lines, range, table);
  if (!found) {
    // At the end of the entity, before the blank lines that part it from the next.
    let at = end;
    while (at > start + 1 && lines[at - 1].trim() === "") at--;
    lines.splice(at, 0, `[entity.${table}]`, line);
    return lines;
  }
  const tableStart = found[0] + 1;
  let tableEnd = found[1];
  /** The line holding `name =` in the table, and the last line of its value. */
  const find = (/** @type {string} */ name) => {
    for (let i = tableStart; i < tableEnd; i++) {
      if (keyOf(lines[i]) !== name) continue;
      return [i, i + valueLines(lines.slice(i, tableEnd)) - 1];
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
  const at = find(key);
  if (at) {
    const [i, last] = at;
    // The comment after the value (not a `#` in a string), kept.
    const written = lines.slice(i, last + 1).join("\n");
    const source = written.slice(written.indexOf("=") + 1);
    const comment = source.slice(stripComment(source).length).match(/\s*#.*$/);
    lines.splice(i, last - i + 1, line + (comment ? comment[0] : ""));
  } else {
    lines.splice(tableStart, 0, line);
  }
  return lines;
}

// ---- components ----------------------------------------------------------------------

/**
 * Entity `range`'s `[entity.<table>]`: `[header, end)`, the header's line
 * to the next table's (or the entity's end). Null if it has none.
 * @param {string[]} lines @param {[number, number]} range @param {string} table
 * @returns {[number, number] | null}
 */
function tableRange(lines, [start, end], table) {
  for (let i = start + 1; i < end; i++) {
    if (tableName(lines[i]) !== table) continue;
    let last = i + 1;
    while (last < end && !HEADER.test(lines[last])) last++;
    return [i, last];
  }
  return null;
}

/** `Transform` for a line `[entity.Transform]`, else null. @param {string} line */
function tableName(line) {
  const table = line.match(/^\s*\[\s*entity\s*\.\s*([A-Za-z_][A-Za-z0-9_]*)\s*\]\s*(#.*)?$/);
  return table ? table[1] : null;
}

/** The key of a line `key = ...` (bare or quoted), else null. @param {string} line */
function keyOf(line) {
  const bare = line.match(/^\s*([A-Za-z0-9_-]+)\s*=/);
  if (bare) return bare[1];
  const quoted = line.match(/^\s*"((?:[^"\\]|\\.)*)"\s*=/);
  return quoted ? quoted[1] : null;
}

/**
 * How many of `lines` the value starting on the first takes (an array or
 * inline table may run over several): to where its brackets close, outside
 * strings and comments. At least 1.
 * @param {string[]} lines
 */
function valueLines(lines) {
  let depth = 0;
  for (let n = 0; n < lines.length; n++) {
    const line = lines[n];
    let quote = "";
    for (let i = n === 0 ? line.indexOf("=") + 1 : 0; i < line.length; i++) {
      const c = line[i];
      if (quote) {
        if (c === "\\" && quote === '"') i++;
        else if (c === quote) quote = "";
      } else if (c === '"' || c === "'") quote = c;
      else if (c === "#") break;
      else if (c === "[" || c === "{") depth++;
      else if (c === "]" || c === "}") depth--;
    }
    if (depth <= 0) return n + 1;
  }
  return lines.length || 1;
}

/**
 * A TOML value from `source` (what follows `=`, comments allowed):
 * strings, numbers, booleans and arrays of them, as JSON values;
 * `undefined` for anything else (an inline table, a date, a multi-line
 * string: shown, not edited).
 * @param {string} source @returns {any}
 */
function parseValue(source) {
  let i = 0;
  const space = () => {
    for (;;) {
      while (i < source.length && /\s/.test(source[i])) i++;
      if (source[i] !== "#") return;
      while (i < source.length && source[i] !== "\n") i++;
    }
  };
  /** @returns {any} */
  const value = () => {
    space();
    const rest = source.slice(i);
    if (rest.startsWith('"'.repeat(3)) || rest.startsWith("'".repeat(3))) return undefined;
    if (source[i] === '"') {
      const m = rest.match(/^"((?:[^"\\\n]|\\.)*)"/);
      if (!m) return undefined;
      i += m[0].length;
      try {
        return JSON.parse(`"${m[1]}"`);
      } catch {
        return undefined;
      }
    }
    if (source[i] === "'") {
      const m = rest.match(/^'([^'\n]*)'/);
      if (!m) return undefined;
      i += m[0].length;
      return m[1];
    }
    if (source[i] === "[") {
      i++;
      const items = [];
      for (;;) {
        space();
        if (source[i] === "]") {
          i++;
          return items;
        }
        const item = value();
        if (item === undefined) return undefined;
        items.push(item);
        space();
        if (source[i] === ",") i++;
        else if (source[i] !== "]") return undefined;
      }
    }
    const word = rest.match(/^[^\s,\]#]+/);
    if (!word) return undefined;
    i += word[0].length;
    if (word[0] === "true") return true;
    if (word[0] === "false") return false;
    const digits = word[0].replace(/_/g, "");
    return /^[+-]?\d+(\.\d+)?([eE][+-]?\d+)?$/.test(digits) ? Number(digits) : undefined;
  };
  const result = value();
  space();
  return i >= source.length ? result : undefined;
}

/** A value's text without the comment after it (outside strings). @param {string} source */
function stripComment(source) {
  let quote = "";
  for (let i = 0; i < source.length; i++) {
    const c = source[i];
    if (quote) {
      if (c === "\\" && quote === '"') i++;
      else if (c === quote) quote = "";
    } else if (c === '"' || c === "'") quote = c;
    else if (c === "#") return source.slice(0, i).replace(/\s+$/, "");
  }
  return source;
}

/**
 * One of an entity's values, as the Properties view gets it: `value` a
 * JSON value (undefined: only the text editor edits it), `text` as written.
 * @typedef {{ key: string, value?: any, text: string }} Field
 */

/**
 * Entity `index` as the Properties view shows it: its name, parent and
 * components, each with its values as the file has them. Null if there is
 * no such entity.
 * @param {string} text @param {number} index
 * @returns {{ entity: number, name: string | null, parent: string | null,
 *   components: { name: string, fields: Field[] }[] } | null}
 */
function entityModel(text, index) {
  const lines = text.split("\n");
  const range = entityRanges(lines)[index];
  const entity = entities(text)[index];
  if (!range || !entity) return null;
  const components = entity.components.map((name) => {
    const found = tableRange(lines, range, name);
    /** @type {Field[]} */
    const fields = [];
    if (found) {
      for (let i = found[0] + 1; i < found[1]; ) {
        const key = keyOf(lines[i]);
        const count = key === null ? 1 : valueLines(lines.slice(i, found[1]));
        if (key !== null) {
          const written = lines.slice(i, i + count).join("\n");
          const source = written.slice(written.indexOf("=") + 1);
          // As written, without comments (an array's lines each keep their own place).
          const shown = source.split("\n").map(stripComment).join("\n").trim();
          fields.push({ key, value: parseValue(source), text: shown });
        }
        i += count;
      }
    }
    return { name, fields };
  });
  return { entity: index, name: entity.name, parent: entity.parent, components };
}

/**
 * A JSON value as TOML text, written the way `like` (the text it replaces)
 * was: numbers written with a decimal point stay floats (`1.0`), whole
 * numbers stay whole. Null for what TOML can't hold here.
 * @param {any} value @param {string} [like] @returns {string | null}
 */
function formatValue(value, like = "") {
  const floats = /[.eE]/.test(like.replace(/"[^"]*"|'[^']*'/g, ""));
  /** @returns {string | null} */
  const format = (/** @type {any} */ v) => {
    if (typeof v === "boolean") return String(v);
    if (typeof v === "string") return JSON.stringify(v);
    if (typeof v === "number") {
      if (!Number.isFinite(v)) return null;
      const n = number(v);
      return floats && !/[.e]/.test(n) ? `${n}.0` : n;
    }
    if (Array.isArray(v)) {
      const items = v.map(format);
      return items.includes(null) ? null : `[${items.join(", ")}]`;
    }
    return null;
  };
  return format(value);
}

/**
 * `text` with `key = value` (TOML text) in entity `index`'s component
 * `component` (the table added if it has none). Null if no such entity.
 * @param {string} text @param {number} index @param {string} component @param {string} key
 * @param {string} value @returns {string | null}
 */
function setComponentKey(text, index, component, key, value) {
  const lines = setKey(text.split("\n"), index, component, key, value, []);
  return lines ? lines.join("\n") : null;
}

/**
 * `text` with an empty `[entity.<component>]` added to entity `index`, at
 * its end. Null if no such entity, or it has one.
 * @param {string} text @param {number} index @param {string} component @returns {string | null}
 */
function addComponent(text, index, component) {
  if (!/^[A-Za-z_][A-Za-z0-9_]*$/.test(component)) return null;
  const lines = text.split("\n");
  const range = entityRanges(lines)[index];
  if (!range || tableRange(lines, range, component)) return null;
  let at = range[1];
  while (at > range[0] + 1 && lines[at - 1].trim() === "") at--;
  lines.splice(at, 0, `[entity.${component}]`);
  return lines.join("\n");
}

/**
 * `text` without entity `index`'s component `component` (its table: the
 * header to the next one). Null if it has none.
 * @param {string} text @param {number} index @param {string} component @returns {string | null}
 */
function removeComponent(text, index, component) {
  const lines = text.split("\n");
  const range = entityRanges(lines)[index];
  const found = range && tableRange(lines, range, component);
  if (!found) return null;
  let [from, to] = found;
  // Its blank lines at the end stay (they part this entity from the next).
  while (to > from + 1 && lines[to - 1].trim() === "") to--;
  lines.splice(from, to - from);
  return lines.join("\n");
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
  entityModel,
  parseValue,
  formatValue,
  setComponentKey,
  addComponent,
  removeComponent,
  entityRanges,
  entities,
  hierarchy,
  subtree,
  addEntity,
  deleteEntity,
  renameEntity,
  reparentEntity,
};
