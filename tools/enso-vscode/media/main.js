// @ts-check
// Runs in the webview: loads the WebAssembly app (crates/enso-webview:
// the graph viewer, the content browser, the Properties view or the
// material inspector, as <body data-app> says) and
// relays messages between it and the extension.
// Messages travel as JSON strings into Rust, and as objects to VS Code.

import init, { EnsoView } from "./webview/enso_webview.js";

// @ts-ignore: provided by VS Code inside webviews.
const vscode = acquireVsCodeApi();
/** @type {string[]} messages that arrive before the viewer is up */
const queue = [];
/** @type {EnsoView | null} */
let view = null;

/** The content folder this content browser shows (the extension's key for it): carried by drags out of it. */
let dragRoot = "";

window.addEventListener("message", (event) => {
  if (event.data && event.data.type === "drag_root") dragRoot = String(event.data.root || "");
  const json = JSON.stringify(event.data);
  if (view) {
    view.receive(json);
  } else {
    queue.push(json);
  }
});

function fail(message) {
  const box = document.getElementById("error");
  if (box) {
    box.style.display = "block";
    box.textContent = `The enso view failed: ${message}`;
  }
  vscode.postMessage({ type: "error", message: String(message) });
}

try {
  await init();
  const viewer = new EnsoView();
  const canvas = /** @type {HTMLCanvasElement} */ (document.getElementById("canvas"));
  const app = document.body.dataset.app || "graph";
  await viewer.start(canvas, (json) => vscode.postMessage(JSON.parse(json)), app);
  view = viewer;
  for (const json of queue.splice(0)) {
    viewer.receive(json);
  }
  vscode.postMessage({ type: "ready" });
  if (app === "content") {
    acceptDrops(viewer, canvas);
    offerDrags(viewer, canvas);
  }
  if (app === "properties") acceptAssetDrops(viewer, canvas);
  // eframe catches panics in the app; surface them.
  setInterval(() => {
    const panic = viewer.panic_message();
    if (panic) fail(panic);
  }, 2000);
} catch (err) {
  fail(err);
}

// ---- drag and drop into the content browser ----------------------------------------
//
// Handled here rather than by eframe, whose drop support reads single files
// only: folders need the browser's FileSystemEntry API. The Rust side says
// where a drop lands (`drop_target`: the folder tile under the pointer, or
// the folder shown) and highlights it while dragging (`drag_hover`). Drags
// from VS Code's Explorer carry file URIs, which the extension copies;
// drags from the OS are read here and sent as base64. VS Code only lets
// drops into a webview through while Shift is held.

/** A content browser's file, dragged out: JSON `{ root, path, kind }`. */
const ASSET_MIME = "application/x-enso-asset";

/** @param {HTMLCanvasElement} canvas @param {MouseEvent} e @returns {[number, number]} */
function canvasPoint(canvas, e) {
  const r = canvas.getBoundingClientRect();
  return [e.clientX - r.left, e.clientY - r.top];
}

/** Whether a drag carries a content browser's file. @param {DragEvent} e */
const isAssetDrag = (e) => !!e.dataTransfer && [...e.dataTransfer.types].includes(ASSET_MIME);

// ---- drags out of the content browser -------------------------------------------------
//
// A file tile can be dragged onto an asset field in the Properties view (a
// scene's entity). egui's own drags can't leave the canvas, so this is a
// native drag: while the pointer is down on a file tile (the app's
// `drag_source`), the canvas is draggable, and the drag carries the file.

/** @param {EnsoView} viewer @param {HTMLCanvasElement} canvas */
function offerDrags(viewer, canvas) {
  /** @type {string | undefined} */
  let source;
  /** Its kind, as its tile shows it (`mesh`, `material`, `scene`, …): for where it's dropped. */
  let kind = "";
  canvas.addEventListener(
    "pointerdown",
    (e) => {
      source = e.button === 0 ? viewer.drag_source(...canvasPoint(canvas, e)) : undefined;
      kind = (source !== undefined && viewer.drag_kind(...canvasPoint(canvas, e))) || "";
      canvas.draggable = source !== undefined;
    },
    true,
  );
  canvas.addEventListener("dragstart", (e) => {
    if (source === undefined || !e.dataTransfer) {
      e.preventDefault();
      return;
    }
    e.dataTransfer.setData(ASSET_MIME, JSON.stringify({ root: dragRoot, path: source, kind }));
    e.dataTransfer.setData("text/plain", source);
    e.dataTransfer.effectAllowed = "copy";
    // The file's name by the pointer, not a picture of the whole canvas.
    const label = document.createElement("div");
    label.textContent = source.split("/").pop() || source;
    label.style.cssText =
      "position:fixed;top:-100px;left:0;padding:3px 8px;border-radius:3px;font:12px sans-serif;" +
      "background:var(--vscode-editorWidget-background,#333);color:var(--vscode-foreground,#eee);" +
      "border:1px solid var(--vscode-focusBorder,#07f)";
    document.body.appendChild(label);
    e.dataTransfer.setDragImage(label, 10, 10);
    setTimeout(() => label.remove(), 0);
  });
  canvas.addEventListener("dragend", () => {
    canvas.draggable = false;
    source = undefined;
    // The drag took the pointer away from egui mid-press: let go, off the
    // canvas (no click), and say it left.
    const away = { bubbles: true, clientX: -10000, clientY: -10000, button: 0, buttons: 0 };
    canvas.dispatchEvent(new PointerEvent("pointerup", { ...away, pointerType: "mouse", isPrimary: true }));
    canvas.dispatchEvent(new MouseEvent("mouseleave", away));
  });
}

// ---- drops on the Properties view's asset fields --------------------------------------

/** @param {EnsoView} viewer @param {HTMLCanvasElement} canvas */
function acceptAssetDrops(viewer, canvas) {
  // Capture: before eframe's own canvas handlers (which would take it as a file drop).
  window.addEventListener(
    "dragover",
    (e) => {
      if (!isAssetDrag(e)) return;
      e.stopPropagation();
      const at = canvasPoint(canvas, e);
      viewer.drag_hover(...at);
      const onField = viewer.drop_target(...at) !== undefined;
      if (onField) e.preventDefault(); // allows the drop
      if (e.dataTransfer) e.dataTransfer.dropEffect = onField ? "copy" : "none";
    },
    true,
  );
  window.addEventListener(
    "dragleave",
    (e) => {
      if (!e.relatedTarget) viewer.drag_end();
    },
    true,
  );
  window.addEventListener(
    "drop",
    (e) => {
      if (!isAssetDrag(e) || !e.dataTransfer) return;
      e.preventDefault();
      e.stopPropagation();
      const zone = viewer.drop_target(...canvasPoint(canvas, e));
      viewer.drag_end();
      if (zone === undefined) return;
      try {
        const { root, path } = JSON.parse(e.dataTransfer.getData(ASSET_MIME));
        viewer.receive(JSON.stringify({ type: "asset_drop", zone, path: String(path), root: String(root) }));
      } catch (err) {
        vscode.postMessage({ type: "error", message: `drop: ${err}` });
      }
    },
    true,
  );
}

/** Dropped files from the OS are sent through postMessage: keep it sane. */
const MAX_DROP_BYTES = 512 * 1024 * 1024;

/** @param {EnsoView} viewer @param {HTMLCanvasElement} canvas */
function acceptDrops(viewer, canvas) {
  /** @param {DragEvent} e @returns {[number, number]} */
  const at = (e) => {
    const r = canvas.getBoundingClientRect();
    return [e.clientX - r.left, e.clientY - r.top];
  };
  // Capture: before eframe's own canvas handlers.
  window.addEventListener(
    "dragover",
    (e) => {
      e.preventDefault();
      e.stopPropagation();
      // Its own files dragged (to an asset field elsewhere) don't import here.
      if (isAssetDrag(e)) {
        if (e.dataTransfer) e.dataTransfer.dropEffect = "none";
        return;
      }
      if (e.dataTransfer) e.dataTransfer.dropEffect = "copy";
      viewer.drag_hover(...at(e));
    },
    true,
  );
  window.addEventListener(
    "dragleave",
    (e) => {
      // Leaving the page (not just moving between elements in it).
      if (!e.relatedTarget) viewer.drag_end();
    },
    true,
  );
  window.addEventListener(
    "drop",
    (e) => {
      e.preventDefault();
      e.stopPropagation();
      const target = viewer.drop_target(...at(e));
      viewer.drag_end();
      if (target === undefined || !e.dataTransfer || isAssetDrag(e)) return;
      // From VS Code's Explorer (or anything else that gives file URIs).
      const uriList = e.dataTransfer.getData("application/vnd.code.uri-list") || e.dataTransfer.getData("text/uri-list");
      const uris = uriList
        .split(/\r?\n/)
        .map((line) => line.trim())
        .filter((line) => line && !line.startsWith("#") && line.startsWith("file:"));
      if (uris.length) {
        vscode.postMessage({ type: "import", target, uris });
        return;
      }
      // From the OS: the entries must be taken now, while the event lasts.
      const entries = [...e.dataTransfer.items]
        .map((item) => (item.webkitGetAsEntry ? item.webkitGetAsEntry() : null))
        .filter((entry) => entry !== null);
      readEntries(/** @type {FileSystemEntry[]} */ (entries)).then(
        (files) => files.length && vscode.postMessage({ type: "import", target, files }),
        (err) => vscode.postMessage({ type: "error", message: `drop: ${err.message || err}` }),
      );
    },
    true,
  );
}

/**
 * Every file and folder under `entries`, as `{ path, data (base64) }` or
 * `{ path, dir: true }`, paths starting with the dropped item's name.
 * Hidden files are skipped.
 * @param {FileSystemEntry[]} entries
 */
async function readEntries(entries) {
  /** @type {{ path: string, data?: string, dir?: boolean }[]} */
  const out = [];
  let total = 0;
  /** @param {FileSystemEntry} entry @param {string} prefix */
  const visit = async (entry, prefix) => {
    if (entry.name.startsWith(".")) return;
    const path = prefix ? `${prefix}/${entry.name}` : entry.name;
    if (entry.isFile) {
      const file = await new Promise((resolve, reject) => /** @type {FileSystemFileEntry} */ (entry).file(resolve, reject));
      total += file.size;
      if (total > MAX_DROP_BYTES) throw new Error(`too much at once (over ${MAX_DROP_BYTES / 1024 / 1024} MB): copy it in a part at a time, or drag it from VS Code's Explorer`);
      out.push({ path, data: toBase64(new Uint8Array(await file.arrayBuffer())) });
    } else if (entry.isDirectory) {
      out.push({ path, dir: true });
      const reader = /** @type {FileSystemDirectoryEntry} */ (entry).createReader();
      // readEntries returns a batch at a time, until an empty one.
      for (;;) {
        const batch = await new Promise((resolve, reject) => reader.readEntries(resolve, reject));
        if (!batch.length) break;
        for (const child of batch) await visit(child, path);
      }
    }
  };
  for (const entry of entries) await visit(entry, "");
  return out;
}

/** @param {Uint8Array} bytes */
function toBase64(bytes) {
  let binary = "";
  // In chunks: String.fromCharCode takes only so many arguments.
  for (let i = 0; i < bytes.length; i += 0x8000) {
    binary += String.fromCharCode(...bytes.subarray(i, i + 0x8000));
  }
  return btoa(binary);
}
