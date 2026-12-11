// @ts-check
// The Scene panel (docs/design/scene-editor.md): the entities of the scene
// editor last active, as a tree (by `parent`), read from its document's
// text as it is (saved or not). Selecting one puts the gizmo on it. Its
// commands (add, add child, rename, delete) and dragging one onto another
// (reparent; onto the empty space below: to the top) are edits of the
// document, one Ctrl+Z each in the scene editor (sceneText.js makes them).
"use strict";

const vscode = require("vscode");
const sceneEditor = require("./sceneEditor");
const sceneText = require("./sceneText");

const VIEW = "okami.scene";
const DRAG = "application/vnd.code.tree.okami.scene";

/** A tree element: an entity, by its place in the file. @typedef {{ index: number }} Element */

/**
 * Register the Scene panel and its commands (at activation).
 * @param {vscode.ExtensionContext} context @param {vscode.OutputChannel} log
 */
function register(context, log) {
  const emitter = new vscode.EventEmitter();
  /** The current editor's entities, read once per change. */
  /** @type {sceneText.SceneEntity[]} */
  let list = [];
  let tree = sceneText.hierarchy(list);
  /** @type {Map<number, Element>} one element per index, so selection and reveal match */
  let elements = new Map();
  const element = (/** @type {number} */ index) => {
    let e = elements.get(index);
    if (!e) elements.set(index, (e = { index }));
    return e;
  };
  const read = () => {
    const editor = sceneEditor.currentEditor();
    list = editor ? sceneText.entities(sceneEditor.textOf(editor.document)) : [];
    tree = sceneText.hierarchy(list);
    elements = new Map();
  };

  /** @type {vscode.TreeDataProvider<Element>} */
  const provider = {
    onDidChangeTreeData: emitter.event,
    getChildren(parent) {
      const indices = parent ? tree.children.get(parent.index) || [] : tree.roots;
      return indices.map(element);
    },
    getParent(child) {
      const parent = list.find((e) => e.name !== null && e.name === list[child.index]?.parent);
      return parent && parent.index !== child.index ? element(parent.index) : undefined;
    },
    getTreeItem({ index }) {
      const entity = list[index];
      const label = entity?.name ?? `entity ${index + 1}`;
      const children = tree.children.get(index) || [];
      const item = new vscode.TreeItem(
        label,
        children.length ? vscode.TreeItemCollapsibleState.Expanded : vscode.TreeItemCollapsibleState.None,
      );
      // By place and name: a rename or a new order makes a new item.
      item.id = `${index}:${label}`;
      item.tooltip = entity?.name === null ? `entity ${index + 1} (no name)` : label;
      item.iconPath = new vscode.ThemeIcon(entity?.components.includes("Camera") ? "device-camera"
        : entity?.components.includes("Light") ? "lightbulb"
        : children.length ? "symbol-namespace" : "symbol-misc");
      item.contextValue = "sceneEntity";
      return item;
    },
  };

  /** @type {vscode.TreeDragAndDropController<Element>} */
  const dragAndDrop = {
    dragMimeTypes: [DRAG],
    dropMimeTypes: [DRAG],
    handleDrag(source, data) {
      data.set(DRAG, new vscode.DataTransferItem(source.map((e) => e.index)));
    },
    async handleDrop(target, data) {
      const item = data.get(DRAG);
      const editor = sceneEditor.currentEditor();
      if (!item || !editor) return;
      let text = sceneEditor.textOf(editor.document);
      for (const index of /** @type {number[]} */ (item.value)) {
        const after = sceneText.reparentEntity(text, index, target ? target.index : null);
        if (after === null) {
          vscode.window.showInformationMessage("An entity can't go under itself or one of its children.");
          return;
        }
        text = after;
      }
      await editor.edit(text);
    },
  };

  const view = vscode.window.createTreeView(VIEW, {
    treeDataProvider: provider,
    dragAndDropController: dragAndDrop,
    showCollapseAll: true,
    canSelectMany: true,
  });
  /**
   * The entity this panel last showed selected itself (a click in the
   * viewport, a new entity): the tree selects only that one then, which
   * isn't the editor choosing it alone (a Ctrl/Cmd-click kept the others).
   * @type {number | null}
   */
  let revealing = null;
  /** Show entity `index` selected (only it, in the tree). @param {number} index @param {boolean} focus */
  const show = (index, focus) => {
    revealing = index;
    // Revealing what's selected already changes nothing: don't wait on it.
    setTimeout(() => {
      if (revealing === index) revealing = null;
    }, 500);
    return view.reveal(element(index), { select: true, focus, expand: true });
  };
  read();
  const refresh = () => {
    read();
    emitter.fire(undefined);
    const editor = sceneEditor.currentEditor();
    view.description = editor ? editor.document.uri.path.split("/").pop() : undefined;
  };
  refresh();

  /** The entity a command is for: the one it was given (a menu), else the selection. */
  const target = (/** @type {Element | undefined} */ given) => given || view.selection[0];
  /** Apply `after` to the current editor, then select entity `select` (if any; with `also`, those too). */
  const apply = async (/** @type {string} */ after, /** @type {number | null} */ select, /** @type {number[]} */ also = []) => {
    const editor = sceneEditor.currentEditor();
    if (!editor || !(await editor.edit(after))) return;
    refresh();
    if (select !== null) {
      editor.selectMany([...also, select], select);
      try {
        await show(select, true);
      } catch (err) {
        log.appendLine(`scene panel: ${String(err)}`);
      }
    } else {
      editor.select(null);
    }
  };
  const text = () => {
    const editor = sceneEditor.currentEditor();
    return editor ? sceneEditor.textOf(editor.document) : undefined;
  };

  context.subscriptions.push(
    view,
    sceneEditor.onDidChange(refresh),
    // A click in the viewport picked an entity: shown selected here too.
    sceneEditor.onDidPick(({ editor, index }) => {
      if (editor !== sceneEditor.currentEditor() || index === null || !view.visible) return;
      show(index, false).then(undefined, (err) => {
        log.appendLine(`scene panel: ${String(err)}`);
      });
    }),
    view.onDidChangeSelection((event) => {
      const editor = sceneEditor.currentEditor();
      if (!editor) return;
      const shown = revealing;
      revealing = null;
      if (event.selection.length) {
        const indices = event.selection.map((e) => e.index);
        // Shown by this panel, not chosen: the editor's selection stands.
        if (indices.length === 1 && indices[0] === shown && editor.selection.includes(shown)) return;
        // The active one: the one just added, else the one that was.
        const added = indices.find((i) => !editor.selection.includes(i));
        const active = added !== undefined ? added : editor.selected !== null && indices.includes(editor.selected) ? editor.selected : indices[indices.length - 1];
        editor.selectMany(indices, active);
        return;
      }
      // Nothing selected: the selected item went away, as when its entity
      // is renamed (item ids include the name: from the Properties tab, the
      // text). While the entity is still there, it stays selected (its new
      // item selected again, not focused); deleting it deselects (`apply`).
      const kept = editor.selected;
      if (kept !== null && kept < list.length) {
        if (view.visible) {
          show(kept, false).then(undefined, (err) => {
            log.appendLine(`scene panel: ${String(err)}`);
          });
        }
        return;
      }
      editor.select(null);
    }),
    vscode.commands.registerCommand("okami.sceneAddEntity", async () => {
      const now = text();
      if (now === undefined) return;
      const added = sceneText.addEntity(now, null);
      await apply(added.text, added.index);
    }),
    vscode.commands.registerCommand("okami.sceneAddChild", async (/** @type {Element | undefined} */ given) => {
      const now = text();
      const parent = target(given);
      if (now === undefined) return;
      const added = sceneText.addEntity(now, parent ? parent.index : null);
      await apply(added.text, added.index);
    }),
    vscode.commands.registerCommand("okami.sceneRename", async (/** @type {Element | undefined} */ given) => {
      const now = text();
      const entity = target(given);
      if (now === undefined || !entity) return;
      const old = list[entity.index]?.name ?? "";
      const name = await vscode.window.showInputBox({
        title: "Rename entity",
        value: old,
        validateInput: (value) =>
          !value.trim() ? "A name can't be empty."
          : list.some((e) => e.index !== entity.index && e.name === value.trim()) ? "Another entity has this name."
          : undefined,
      });
      if (name === undefined || name.trim() === old) return;
      const latest = text();
      const after = latest === undefined ? null : sceneText.renameEntity(latest, entity.index, name);
      if (after !== null) await apply(after, entity.index);
    }),
    vscode.commands.registerCommand("okami.sceneDelete", async (/** @type {Element | undefined} */ given) => {
      const now = text();
      const indices = chosenAll(given);
      if (now === undefined || !indices.length) return;
      /** @type {Set<number>} */
      const gone = new Set();
      for (const i of indices) for (const n of sceneText.subtree(list, i)) gone.add(n);
      const under = gone.size - indices.length;
      if (under > 0) {
        const label = indices.length === 1 ? (list[indices[0]]?.name ?? `entity ${indices[0] + 1}`) : `these ${indices.length} entities`;
        const yes = "Delete";
        const pick = await vscode.window.showWarningMessage(
          `Delete ${label} and the ${under} ${under === 1 ? "entity" : "entities"} under ${indices.length === 1 ? "it" : "them"}?`,
          { modal: true },
          yes,
        );
        if (pick !== yes) return;
      }
      await apply(sceneText.deleteEntity(now, indices), null);
    }),
    // Copy, cut, paste, duplicate: the entity and everything under it, as
    // its text on the clipboard (sceneText.copyEntities); from the menu,
    // the panel's keys or the viewport's (sceneEditor.js).
    vscode.commands.registerCommand("okami.sceneCopy", async (/** @type {Element | undefined} */ given) => {
      const copied = copy(given);
      if (copied) await vscode.env.clipboard.writeText(copied.text);
    }),
    vscode.commands.registerCommand("okami.sceneCut", async (/** @type {Element | undefined} */ given) => {
      const copied = copy(given);
      if (!copied) return;
      await vscode.env.clipboard.writeText(copied.text);
      await apply(sceneText.deleteEntity(copied.scene, copied.indices), null);
    }),
    vscode.commands.registerCommand("okami.scenePaste", async (/** @type {Element | undefined} */ given) => {
      await paste(await vscode.env.clipboard.readText(), chosen(given));
    }),
    vscode.commands.registerCommand("okami.sceneDuplicate", async (/** @type {Element | undefined} */ given) => {
      const copied = copy(given);
      // Beside the original, the clipboard untouched.
      if (copied) await paste(copied.text, null);
    }),
  );

  /** The entity a paste goes beside: the one given (a menu), else the editor's active one. */
  function chosen(/** @type {Element | undefined} */ given) {
    const editor = sceneEditor.currentEditor();
    return given ? given.index : editor ? editor.selected : null;
  }
  /**
   * The entities a command is for: the editor's selection, or the one
   * given (a menu on an entity outside the selection: it alone).
   * @param {Element | undefined} given @returns {number[]}
   */
  function chosenAll(given) {
    const editor = sceneEditor.currentEditor();
    const selection = editor ? editor.selection : [];
    if (given && !selection.includes(given.index)) return [given.index];
    return [...selection];
  }
  /** The chosen entities' text (and the scene's, and their indices), if there are some. */
  function copy(/** @type {Element | undefined} */ given) {
    const scene = text();
    const indices = chosenAll(given);
    if (scene === undefined || !indices.length) return undefined;
    const copied = sceneText.copyEntities(scene, indices);
    return copied === null ? undefined : { text: copied, scene, indices };
  }
  /**
   * Paste `clip`: beside entity `beside` (under its parent), or with nothing
   * chosen, where the copy was (its parent, if this scene has it).
   * @param {string} clip @param {number | null} beside
   */
  async function paste(clip, beside) {
    const scene = text();
    if (scene === undefined) return;
    const all = sceneText.entities(scene);
    const parentName = beside === null ? undefined : all[beside]?.parent;
    const parent = parentName === undefined ? undefined : parentName === null ? null : all.find((e) => e.name === parentName)?.index ?? null;
    const result = sceneText.pasteEntities(scene, clip, parent);
    if ("error" in result) {
      vscode.window.showInformationMessage(result.error);
      return;
    }
    // Every top one pasted selected, the first the active one.
    await apply(result.text, result.index, result.tops);
  }
}

module.exports = { register };
