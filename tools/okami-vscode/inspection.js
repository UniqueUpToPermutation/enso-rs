// @ts-check
// This window's inspection server, for the panels that start okami
// processes (the material preview, the scene editor's helper): each such
// process shows under Workstreams through its own pipes (`pipe`), not a
// socket. extension.js sets the server (again when it restarts). No
// `vscode` import, so it's testable with plain Node (`npm test`).
"use strict";

/** @type {import("./sessions").SessionServer | null} */
let current = null;

/** The server sessions go to from now on. @param {import("./sessions").SessionServer} server */
function setServer(server) {
  current = server;
}

/**
 * A session for a process started here (see `SessionServer.pipe`), or
 * null with no server.
 * @param {(line: string) => void} write @param {string} [remote]
 */
function pipe(write, remote) {
  return current ? current.pipe(write, remote) : null;
}

module.exports = { setServer, pipe };
