// @ts-check
// Assets dragged out of a content browser (media/main.js `offerDrags`)
// reach the webviews that take drops through here: Chromium won't deliver a
// native drag between webviews (each is its own site), so the browser sends
// `asset_drag` messages (`phase`: move, drop, end; the pointer's screen
// position) and they're passed to every visible target, which works out
// whether it's under the pointer (media/screenPoints.js).
"use strict";

/** @typedef {{ post: (message: any) => unknown, visible: () => boolean }} Target */

/** @type {Set<Target>} */
const targets = new Set();

/** Take drags in `target` until the returned handle is disposed. @param {Target} target */
function addTarget(target) {
  targets.add(target);
  return { dispose: () => targets.delete(target) };
}

/** Pass a content browser's `asset_drag` on. @param {any} message */
function relay(message) {
  for (const target of targets) {
    if (target.visible()) target.post(message);
  }
}

module.exports = { addTarget, relay };
