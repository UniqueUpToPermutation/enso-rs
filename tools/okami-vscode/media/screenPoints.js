// @ts-check
// Shared by the webviews that take assets dragged out of the content browser
// (media/main.js: the Properties view; media/sceneView.js: the scene editor).

/**
 * Turns a screen position into this webview's (CSS pixels), learnt from the
 * pointer passing over it: a webview can't see where it sits on screen, but
 * a pointer event has both. The zoom is learnt too, from two far points.
 */
export class ScreenPoints {
  constructor() {
    this.dx = 0;
    this.dy = 0;
    this.scale = 1;
    this.known = false;
    /** @type {{cx: number, sx: number} | undefined} */
    this.last = undefined;
    for (const type of ["pointermove", "pointerdown", "pointerover", "wheel"]) {
      window.addEventListener(type, (e) => this.learn(/** @type {MouseEvent} */ (e)), { capture: true, passive: true });
    }
  }
  /** @param {MouseEvent} e */
  learn(e) {
    if (!e.isTrusted) return;
    if (this.last && Math.abs(e.clientX - this.last.cx) > 40) {
      const scale = (e.screenX - this.last.sx) / (e.clientX - this.last.cx);
      if (scale > 0.2 && scale < 5) this.scale = Math.round(scale * 100) / 100;
    }
    this.last = { cx: e.clientX, sx: e.screenX };
    this.dx = e.screenX - e.clientX * this.scale;
    this.dy = e.screenY - e.clientY * this.scale;
    this.known = true;
  }
  /** @param {number} x @param {number} y @returns {[number, number] | undefined} */
  toClient(x, y) {
    return this.known ? [(x - this.dx) / this.scale, (y - this.dy) / this.scale] : undefined;
  }
}
