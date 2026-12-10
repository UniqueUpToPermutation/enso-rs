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

const VIEW = "enso.scene";
const DRAG = "application/vnd.code.tree.enso.scene";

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
  });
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
  /** Apply `after` to the current editor, then select entity `select` (if any). */
  const apply = async (/** @type {string} */ after, /** @type {number | null} */ select) => {
    const editor = sceneEditor.currentEditor();
    if (!editor || !(await editor.edit(after))) return;
    refresh();
    if (select !== null) {
      editor.select(select);
      try {
        await view.reveal(element(select), { select: true, focus: true, expand: true });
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
      view.reveal(element(index), { select: true, focus: false, expand: true }).then(undefined, (err) => {
        log.appendLine(`scene panel: ${String(err)}`);
      });
    }),
    view.onDidChangeSelection((event) => {
      const editor = sceneEditor.currentEditor();
      if (!editor) return;
      if (event.selection.length) {
        editor.select(event.selection[0].index);
        return;
      }
      // Nothing selected: the selected item went away, as when its entity
      // is renamed (item ids include the name: from the Properties tab, the
      // text). While the entity is still there, it stays selected (its new
      // item selected again, not focused); deleting it deselects (`apply`).
      const kept = editor.selected;
      if (kept !== null && kept < list.length) {
        if (view.visible) {
          view.reveal(element(kept), { select: true, focus: false }).then(undefined, (err) => {
            log.appendLine(`scene panel: ${String(err)}`);
          });
        }
        return;
      }
      editor.select(null);
    }),
    vscode.commands.registerCommand("enso.sceneAddEntity", async () => {
      const now = text();
      if (now === undefined) return;
      const added = sceneText.addEntity(now, null);
      await apply(added.text, added.index);
    }),
    vscode.commands.registerCommand("enso.sceneAddChild", async (/** @type {Element | undefined} */ given) => {
      const now = text();
      const parent = target(given);
      if (now === undefined) return;
      const added = sceneText.addEntity(now, parent ? parent.index : null);
      await apply(added.text, added.index);
    }),
    vscode.commands.registerCommand("enso.sceneRename", async (/** @type {Element | undefined} */ given) => {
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
    vscode.commands.registerCommand("enso.sceneDelete", async (/** @type {Element | undefined} */ given) => {
      const now = text();
      const entity = target(given);
      if (now === undefined || !entity) return;
      const under = sceneText.subtree(list, entity.index).size - 1;
      if (under > 0) {
        const label = list[entity.index]?.name ?? `entity ${entity.index + 1}`;
        const yes = "Delete";
        const pick = await vscode.window.showWarningMessage(
          `Delete ${label} and the ${under} ${under === 1 ? "entity" : "entities"} under it?`,
          { modal: true },
          yes,
        );
        if (pick !== yes) return;
      }
      await apply(sceneText.deleteEntity(now, entity.index), null);
    }),
    // Copy, cut, paste, duplicate: the entity and everything under it, as
    // its text on the clipboard (sceneText.copyEntities); from the menu,
    // the panel's keys or the viewport's (sceneEditor.js).
    vscode.commands.registerCommand("enso.sceneCopy", async (/** @type {Element | undefined} */ given) => {
      const copied = copy(given);
      if (copied) await vscode.env.clipboard.writeText(copied.text);
    }),
    vscode.commands.registerCommand("enso.sceneCut", async (/** @type {Element | undefined} */ given) => {
      const copied = copy(given);
      if (!copied) return;
      await vscode.env.clipboard.writeText(copied.text);
      await apply(sceneText.deleteEntity(copied.scene, copied.index), null);
    }),
    vscode.commands.registerCommand("enso.scenePaste", async (/** @type {Element | undefined} */ given) => {
      await paste(await vscode.env.clipboard.readText(), chosen(given));
    }),
    vscode.commands.registerCommand("enso.sceneDuplicate", async (/** @type {Element | undefined} */ given) => {
      const copied = copy(given);
      // Beside the original, the clipboard untouched.
      if (copied) await paste(copied.text, null);
    }),
  );

  /** The entity a copy is of: the one given (a menu), else the editor's selection. */
  function chosen(/** @type {Element | undefined} */ given) {
    const editor = sceneEditor.currentEditor();
    return given ? given.index : editor ? editor.selected : null;
  }
  /** Entity `given`'s text (and the scene's, and its index), if there's one. */
  function copy(/** @type {Element | undefined} */ given) {
    const scene = text();
    const index = chosen(given);
    if (scene === undefined || index === null) return undefined;
    const copied = sceneText.copyEntities(scene, index);
    return copied === null ? undefined : { text: copied, scene, index };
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
    await apply(result.text, result.index);
  }
}

module.exports = { register };
