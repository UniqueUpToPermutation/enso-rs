// @ts-check
// A project's live settings described without a scene open: its app run
// with `OKAMI_DESCRIBE=settings` (okami-editor's `describe`) prints them
// as one line, `{ type: "settings", settings }`, and exits. Project
// Settings asks this when no scene editor has described them yet.
//
// `OKAMI_EDITOR` is set too: an app built before the describe mode
// existed starts as the scene editor's helper instead (never as the
// game), whose first line, `ready`, carries the same list; it's stopped
// once said.
"use strict";

const { spawn } = require("child_process");
const { Lines } = require("./materialPreview");

/** Building the project first can take this long, at worst. */
const TIMEOUT_MS = 10 * 60 * 1000;
/** stderr lines kept, to say why it failed. */
const STDERR_LINES = 20;

/**
 * The settings sections the program `run` describes.
 * @param {{ command: string, args: string[], cwd: string }} run how the project's app is run (sceneText.helperRun)
 * @param {{ log?: (line: string) => void, timeoutMs?: number }} [options]
 * @returns {Promise<any[]>}
 */
function describeSettings(run, { log = () => {}, timeoutMs = TIMEOUT_MS } = {}) {
  return new Promise((resolve, reject) => {
    const env = { ...process.env, OKAMI_DESCRIBE: "settings", OKAMI_EDITOR: "(project settings)" };
    // It talks to VS Code on its pipes only, as the helper does.
    delete env.OKAMI_VSCODE;
    const child = spawn(run.command, run.args, { cwd: run.cwd, env, stdio: ["pipe", "pipe", "pipe"] });
    let done = false;
    /** @type {string[]} */
    const stderr = [];
    const out = new Lines();
    const err = new Lines();
    const stop = () => {
      child.stdin.end();
      if (child.exitCode === null && child.signalCode === null) child.kill();
    };
    const timer = setTimeout(() => {
      finish(new Error(`no answer in ${Math.round(timeoutMs / 1000)} s`));
      stop();
    }, timeoutMs);
    timer.unref();
    /** @param {Error | null} error @param {any[]} [settings] */
    const finish = (error, settings) => {
      if (done) return;
      done = true;
      clearTimeout(timer);
      if (error) reject(error);
      else resolve(settings || []);
    };
    child.stdin.on("error", () => {});
    child.stdout.setEncoding("utf8");
    child.stderr.setEncoding("utf8");
    child.stdout.on("data", (/** @type {string} */ chunk) => {
      for (const line of out.push(chunk)) {
        let event;
        try {
          event = JSON.parse(line);
        } catch {
          log(line);
          continue;
        }
        if (event && (event.type === "settings" || event.type === "ready")) {
          finish(null, Array.isArray(event.settings) ? event.settings : []);
          // A helper (an older app) would run on: it's done its part.
          if (event.type === "ready") stop();
        }
      }
    });
    child.stderr.on("data", (/** @type {string} */ chunk) => {
      for (const line of err.push(chunk)) {
        log(line);
        stderr.push(line);
        if (stderr.length > STDERR_LINES) stderr.shift();
      }
    });
    child.on("error", (e) => finish(new Error(`couldn't run ${run.command}: ${e.message}`)));
    child.on("close", (code, signal) => {
      const errors = stderr.filter((line) => /^error/.test(line.trim()));
      const why = (errors.length ? errors : stderr.slice(-3)).join("\n") || `it stopped (${signal || `exit code ${code}`}) without describing them`;
      finish(new Error(why));
    });
  });
}

module.exports = { describeSettings };
