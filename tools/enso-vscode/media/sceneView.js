// @ts-check
// The scene editor's page (sceneEditor.js makes it): the helper's frames in
// an image filling the tab; the tab's size, and what the pointer does over
// it, sent back as the helper's commands (crates/enso-protocol/src/scene.rs).
// Plain script, no WebAssembly: the tree and the properties are VS Code's
// own views.
"use strict";

// @ts-ignore: given by VS Code to webviews
const vscode = acquireVsCodeApi();
const view = /** @type {HTMLImageElement} */ (document.getElementById("view"));
const viewport = /** @type {HTMLElement} */ (document.getElementById("viewport"));
const status = /** @type {HTMLElement} */ (document.getElementById("status"));
const error = /** @type {HTMLElement} */ (document.getElementById("error"));
const restart = /** @type {HTMLButtonElement} */ (document.getElementById("restart"));
const home = /** @type {HTMLButtonElement} */ (document.getElementById("home"));

/** @param {any} command */
const send = (command) => vscode.postMessage({ type: "command", command });

/** The last frame's size, in its pixels. */
let frame = { width: 0, height: 0 };

/** @param {string} text @param {boolean} [stopped] */
function showStatus(text, stopped = false) {
  status.textContent = text;
  status.style.display = text ? "block" : "none";
  restart.style.display = stopped ? "inline-block" : "none";
}

window.addEventListener("message", (e) => {
  const message = e.data;
  if (!message || message.type !== "event" || !message.event) return;
  const event = message.event;
  switch (event.type) {
    case "starting":
      showStatus("Starting the scene editor's helper (the project's program: the first time, cargo builds it)…");
      error.style.display = "none";
      return;
    case "ready":
      showStatus("Loading the scene…");
      sendSize(true);
      setMode(mode);
      return;
    case "frame":
      frame = { width: event.width, height: event.height };
      view.src = `data:image/jpeg;base64,${event.jpeg}`;
      if (status.textContent && restart.style.display === "none") showStatus("");
      // Taken: the next may come (at most two are on their way).
      send({ type: "frame" });
      return;
    case "loaded":
      error.style.display = "none";
      return;
    case "error":
      error.textContent = event.message;
      error.style.display = "block";
      return;
    case "stopped":
      showStatus(event.message ? `The helper stopped:\n${event.message}` : "The helper stopped.", true);
      return;
  }
});

// ---- size -----------------------------------------------------------------------------

/** @type {number | undefined} */
let resizeTimer;
/** @type {string} */
let lastSize = "";
/** The viewport's size in device pixels, to the helper (`force`: even if unchanged). */
function sendSize(force = false) {
  const scale = window.devicePixelRatio || 1;
  const width = Math.max(1, Math.round(viewport.clientWidth * scale));
  const height = Math.max(1, Math.round(viewport.clientHeight * scale));
  const size = `${width}x${height}`;
  if (!force && size === lastSize) return;
  lastSize = size;
  send({ type: "resize", width, height });
}
new ResizeObserver(() => {
  clearTimeout(resizeTimer);
  resizeTimer = setTimeout(() => sendSize(), 80);
}).observe(viewport);

// ---- the pointer ----------------------------------------------------------------------

/** @param {MouseEvent} e: where, in the frame's pixels. */
function at(e) {
  const rect = view.getBoundingClientRect();
  const width = rect.width || 1;
  const height = rect.height || 1;
  return { x: ((e.clientX - rect.left) / width) * frame.width, y: ((e.clientY - rect.top) / height) * frame.height };
}

const BUTTONS = ["left", "middle", "right"];
/** @param {string} kind @param {PointerEvent | MouseEvent} e @param {object} [more] */
function pointer(kind, e, more = {}) {
  const { x, y } = at(e);
  send({ type: "pointer", kind, x, y, button: BUTTONS[e.button] || "left", shift: e.shiftKey, ...more });
}

/** A move waiting for the next animation frame (moves come faster than frames). */
/** @type {PointerEvent | undefined} */
let pendingMove;
viewport.addEventListener("pointerdown", (e) => {
  viewport.setPointerCapture(e.pointerId);
  pointer("down", e);
});
viewport.addEventListener("pointermove", (e) => {
  if (!pendingMove) {
    requestAnimationFrame(() => {
      if (pendingMove) pointer("move", pendingMove);
      pendingMove = undefined;
    });
  }
  pendingMove = e;
});
viewport.addEventListener("pointerup", (e) => {
  if (pendingMove) pointer("move", pendingMove);
  pendingMove = undefined;
  pointer("up", e);
});
viewport.addEventListener("pointerleave", (e) => {
  if (!viewport.hasPointerCapture(e.pointerId)) pointer("leave", e);
});
viewport.addEventListener(
  "wheel",
  (e) => {
    e.preventDefault();
    // In lines: pixels (most mice and trackpads) as about 100 a line.
    const lines = e.deltaMode === 1 ? e.deltaY : e.deltaY / 100;
    pointer("wheel", e, { delta: lines });
  },
  { passive: false },
);
viewport.addEventListener("contextmenu", (e) => e.preventDefault());
view.addEventListener("dragstart", (e) => e.preventDefault());

// ---- the gizmo's mode -----------------------------------------------------------------

const MODES = ["translate", "rotate", "scale"];
/** What the gizmo does: kept across the page's reloads. */
let mode = (vscode.getState() || {}).mode || "translate";
/** @param {string} next */
function setMode(next) {
  if (!MODES.includes(next)) return;
  mode = next;
  vscode.setState({ ...(vscode.getState() || {}), mode });
  for (const button of document.querySelectorAll("#modes button")) {
    button.classList.toggle("on", /** @type {HTMLElement} */ (button).dataset.mode === mode);
  }
  send({ type: "gizmo", mode });
}
for (const button of document.querySelectorAll("#modes button")) {
  button.addEventListener("click", () => setMode(/** @type {HTMLElement} */ (button).dataset.mode || ""));
}
// W, E, R as in most 3D editors (with no modifier: Ctrl/Cmd ones are VS Code's).
const KEYS = /** @type {Record<string, string>} */ ({ w: "translate", e: "rotate", r: "scale" });
window.addEventListener("keydown", (e) => {
  if (e.ctrlKey || e.metaKey || e.altKey || e.repeat) return;
  const next = KEYS[e.key.toLowerCase()];
  if (next) {
    e.preventDefault();
    setMode(next);
  }
});
setMode(mode);

home.addEventListener("click", () => send({ type: "home" }));
restart.addEventListener("click", () => vscode.postMessage({ type: "restart" }));

vscode.postMessage({ type: "ready" });
