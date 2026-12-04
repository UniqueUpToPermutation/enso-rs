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

window.addEventListener("message", (event) => {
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
  if (app === "content") acceptDrops(viewer, canvas);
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
      if (target === undefined || !e.dataTransfer) return;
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
