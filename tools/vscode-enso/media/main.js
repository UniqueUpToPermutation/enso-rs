// @ts-check
// Runs in the webview: loads the WebAssembly graph viewer
// (crates/enso-inspector) and relays messages between it and the extension.
// Messages travel as JSON strings into Rust, and as objects to VS Code.

import init, { WebInspector } from "./inspector/enso_inspector.js";

// @ts-ignore: provided by VS Code inside webviews.
const vscode = acquireVsCodeApi();
/** @type {string[]} messages that arrive before the viewer is up */
const queue = [];
/** @type {WebInspector | null} */
let inspector = null;

window.addEventListener("message", (event) => {
  const json = JSON.stringify(event.data);
  if (inspector) {
    inspector.receive(json);
  } else {
    queue.push(json);
  }
});

function fail(message) {
  const box = document.getElementById("error");
  if (box) {
    box.style.display = "block";
    box.textContent = `The graph viewer failed: ${message}`;
  }
  vscode.postMessage({ type: "error", message: String(message) });
}

try {
  await init();
  const viewer = new WebInspector();
  const canvas = /** @type {HTMLCanvasElement} */ (document.getElementById("canvas"));
  await viewer.start(canvas, (json) => vscode.postMessage(JSON.parse(json)));
  inspector = viewer;
  for (const json of queue.splice(0)) {
    viewer.receive(json);
  }
  vscode.postMessage({ type: "ready" });
  // eframe catches panics in the app; surface them.
  setInterval(() => {
    const panic = viewer.panic_message();
    if (panic) fail(panic);
  }, 2000);
} catch (err) {
  fail(err);
}
