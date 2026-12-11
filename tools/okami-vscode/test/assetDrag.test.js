// @ts-check
// Assets dragged out of a content browser: relayed to visible targets
// (assetDrag.js), placed by each in its own coordinates (media/screenPoints.js).
"use strict";
const test = require("node:test");
const assert = require("node:assert");
const fs = require("fs");
const path = require("path");
const vm = require("vm");
const assetDrag = require("../assetDrag");

test("a drag goes to the visible targets only, until one is disposed", () => {
  /** @type {any[]} */
  const shown = [];
  /** @type {any[]} */
  const hidden = [];
  const a = assetDrag.addTarget({ post: (m) => shown.push(m), visible: () => true });
  const b = assetDrag.addTarget({ post: (m) => hidden.push(m), visible: () => false });
  assetDrag.relay({ type: "asset_drag", phase: "move", x: 1, y: 2 });
  assert.deepStrictEqual(shown.map((m) => m.phase), ["move"]);
  assert.strictEqual(hidden.length, 0);
  a.dispose();
  b.dispose();
  assetDrag.relay({ type: "asset_drag", phase: "drop", x: 1, y: 2 });
  assert.strictEqual(shown.length, 1);
});

/** media/screenPoints.js in a fake window: its listeners, by type. */
function screenPoints() {
  /** @type {Record<string, (e: any) => void>} */
  const listeners = {};
  const window = { addEventListener: (/** @type {string} */ type, /** @type {any} */ f) => (listeners[type] = f) };
  const source = fs.readFileSync(path.join(__dirname, "..", "media", "screenPoints.js"), "utf8").replace("export class", "class");
  const ScreenPoints = vm.runInNewContext(`${source}\nScreenPoints`, { window, Math });
  return { points: new ScreenPoints(), move: (/** @type {any} */ e) => listeners.pointermove({ isTrusted: true, ...e }) };
}

test("a screen position becomes the webview's own, once the pointer has passed over it", () => {
  const { points, move } = screenPoints();
  assert.strictEqual(points.toClient(500, 400), undefined, "nothing known yet");
  // The webview sits at (300, 200) on screen.
  move({ clientX: 10, clientY: 20, screenX: 310, screenY: 220 });
  assert.deepStrictEqual([...(points.toClient(500, 400) || [])], [200, 200]);
});

test("the zoom is learnt from two far points", () => {
  const { points, move } = screenPoints();
  // Zoomed 1.25: a CSS pixel is 1.25 screen pixels; the webview at (100, 50).
  move({ clientX: 0, clientY: 0, screenX: 100, screenY: 50 });
  move({ clientX: 200, clientY: 80, screenX: 350, screenY: 150 });
  const [x, y] = /** @type {[number, number]} */ (points.toClient(350, 150));
  assert.ok(Math.abs(x - 200) < 1e-9 && Math.abs(y - 80) < 1e-9, `${x}, ${y}`);
});
