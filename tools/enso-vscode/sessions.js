// @ts-check
// The inspection server: enso processes connect here and stream their
// engine's structure (protocol: docs/agents/enso-vscode.md, Rust types in
// crates/enso-protocol). No `vscode` import, so it's testable with plain
// Node (`npm test`).
"use strict";

const net = require("net");
const { EventEmitter } = require("events");

/** Lines longer than this are dropped (and the connection closed). */
const MAX_LINE = 64 * 1024 * 1024;

/**
 * One connected (or recently disconnected) enso process.
 */
class Session {
  /** @param {number} id @param {net.Socket} socket */
  constructor(id, socket) {
    this.id = id;
    this.socket = socket;
    /** @type {{app: string, pid: number, protocol: number} | null} */
    this.hello = null;
    /** The latest `engine` from a snapshot message (EngineGraph). @type {any} */
    this.graph = null;
    this.connected = true;
    this.remote = `${socket.remoteAddress}:${socket.remotePort}`;
  }

  /** The app's name (its process ID is in `details`, to keep lists calm). */
  get title() {
    return this.hello ? this.hello.app : `enso (${this.remote})`;
  }

  /** For tooltips: the process and where it connected from. */
  get details() {
    return this.hello ? `${this.hello.app}\nprocess ${this.hello.pid} · ${this.remote}` : this.remote;
  }

  /** Send a message to enso (e.g. `{type: "request_snapshot"}`). */
  send(message) {
    if (this.connected) {
      this.socket.write(JSON.stringify(message) + "\n");
    }
  }
}

/**
 * Listens for enso. Events:
 * - `changed` (session): connected, disconnected, or sent a new snapshot;
 * - `message` (session, message): every message, parsed;
 * - `warning` (text): a bad message (the connection stays up).
 */
class SessionServer extends EventEmitter {
  constructor() {
    super();
    /** @type {Map<number, Session>} */
    this.sessions = new Map();
    this.nextId = 1;
    /** @type {net.Server | null} */
    this.server = null;
  }

  /** Listen on host:port. Resolves once listening, rejects on error (e.g. port in use). */
  start(host, port) {
    return new Promise((resolve, reject) => {
      const server = net.createServer((socket) => this.accept(socket));
      server.once("error", reject);
      server.listen(port, host, () => {
        server.off("error", reject);
        server.on("error", (err) => this.emit("warning", `server error: ${err.message}`));
        this.server = server;
        resolve(undefined);
      });
    });
  }

  /** The port actually listened on (useful with port 0 in tests). */
  get port() {
    const address = this.server && this.server.address();
    return address && typeof address === "object" ? address.port : null;
  }

  stop() {
    for (const session of this.sessions.values()) {
      session.socket.destroy();
    }
    return new Promise((resolve) => (this.server ? this.server.close(() => resolve(undefined)) : resolve(undefined)));
  }

  /** Remove sessions that have disconnected. */
  clearDisconnected() {
    for (const [id, session] of this.sessions) {
      if (!session.connected) {
        this.sessions.delete(id);
      }
    }
    this.emit("changed", null);
  }

  /** @param {net.Socket} socket */
  accept(socket) {
    const session = new Session(this.nextId++, socket);
    this.sessions.set(session.id, session);
    socket.setEncoding("utf8");
    socket.setNoDelay(true);
    let buffer = "";
    socket.on("data", (chunk) => {
      buffer += chunk;
      let newline;
      while ((newline = buffer.indexOf("\n")) >= 0) {
        const line = buffer.slice(0, newline).trim();
        buffer = buffer.slice(newline + 1);
        if (line) {
          this.handle(session, line);
        }
      }
      if (buffer.length > MAX_LINE) {
        this.emit("warning", `${session.title}: message too long, disconnecting`);
        socket.destroy();
      }
    });
    socket.on("error", () => {}); // 'close' follows
    socket.on("close", () => {
      session.connected = false;
      this.emit("changed", session);
    });
    this.emit("changed", session);
  }

  /** @param {Session} session @param {string} line */
  handle(session, line) {
    let message;
    try {
      message = JSON.parse(line);
    } catch (err) {
      this.emit("warning", `${session.title}: unreadable message (${err})`);
      return;
    }
    if (message.type === "hello") {
      session.hello = { app: String(message.app), pid: Number(message.pid), protocol: Number(message.protocol) };
      // A restarted app replaces its disconnected predecessors.
      for (const [id, other] of this.sessions) {
        if (other !== session && !other.connected && other.hello && other.hello.app === session.hello.app) {
          this.sessions.delete(id);
        }
      }
      this.emit("changed", session);
    } else if (message.type === "snapshot") {
      session.graph = message.engine;
      this.emit("changed", session);
    }
    // Unknown types are ignored (forward compatibility), but still reported.
    this.emit("message", session, message);
  }
}

module.exports = { Session, SessionServer };
