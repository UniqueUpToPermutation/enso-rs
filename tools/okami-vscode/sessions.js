// @ts-check
// The inspection server: okami processes connect here and stream their
// engine's structure (protocol: docs/agents/okami-vscode.md, Rust types in
// crates/okami-protocol). The processes a panel starts (the material
// preview, the scene editor's helper) send the same lines on their stdout
// instead (`pipe`). No `vscode` import, so it's testable with plain Node
// (`npm test`).
"use strict";

const net = require("net");
const { EventEmitter } = require("events");

/** Lines longer than this are dropped (and the connection closed). */
const MAX_LINE = 64 * 1024 * 1024;

/**
 * How a session reaches its process: write a line to it, close it, and
 * where it is (for tooltips).
 * @typedef {{ write: (line: string) => void, close: () => void, remote: string }} Link
 */

/**
 * One connected (or recently disconnected) okami process.
 */
class Session {
  /** @param {number} id @param {Link} link */
  constructor(id, link) {
    this.id = id;
    this.link = link;
    /** @type {{app: string, pid: number, protocol: number} | null} */
    this.hello = null;
    /** The latest `engine` from a snapshot message (EngineGraph). @type {any} */
    this.graph = null;
    this.connected = true;
    this.remote = link.remote;
    /** A piped session's server (`SessionServer.pipe`); null for a socket's. @type {SessionServer | null} */
    this.owner = null;
  }

  /** The app's name (its process ID is in `details`, to keep lists calm). */
  get title() {
    return this.hello ? this.hello.app : `okami (${this.remote})`;
  }

  /** For tooltips: the process and where it connected from. */
  get details() {
    return this.hello ? `${this.hello.app}\nprocess ${this.hello.pid} · ${this.remote}` : this.remote;
  }

  /** Send a message to okami (e.g. `{type: "request_snapshot"}`). */
  send(message) {
    if (this.connected) {
      this.link.write(JSON.stringify(message) + "\n");
    }
  }
}

/**
 * Listens for okami. Events:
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
      session.link.close();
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

  /**
   * A session for a process a panel started, talking on its pipes: give
   * each line of its stdout that's the inspection protocol's (`hello`,
   * `snapshot`) to `line`; `write` writes to its stdin. It's asked for a
   * snapshot at once (such a process stays quiet until asked). `end` when
   * the process is gone: the session goes (it isn't kept as disconnected:
   * its panel starts a new one).
   * @param {(line: string) => void} write @param {string} [remote] shown in tooltips
   * @returns {{ session: Session, line: (line: string) => void, end: () => void }}
   */
  pipe(write, remote = "a panel's process") {
    const session = new Session(this.nextId++, { write, close: () => {}, remote });
    session.owner = this;
    this.sessions.set(session.id, session);
    this.emit("changed", session);
    session.send({ type: "request_snapshot" });
    return {
      session,
      line: (line) => session.connected && session.owner.handle(session, line),
      end: () => {
        if (!session.connected) return;
        session.connected = false;
        session.owner.sessions.delete(session.id);
        // The session itself, so its open graph says it's disconnected.
        session.owner.emit("changed", session);
      },
    };
  }

  /**
   * Take over `old`'s piped sessions (the server restarted: their
   * processes still run).
   * @param {SessionServer} old
   */
  adopt(old) {
    for (const [id, session] of old.sessions) {
      if (!session.owner || !session.connected) continue;
      old.sessions.delete(id);
      session.owner = this;
      this.sessions.set(session.id, session);
      this.nextId = Math.max(this.nextId, session.id + 1);
    }
    this.emit("changed", null);
  }

  /** @param {net.Socket} socket */
  accept(socket) {
    const remote = `${socket.remoteAddress}:${socket.remotePort}`;
    const session = new Session(this.nextId++, { write: (line) => socket.write(line), close: () => socket.destroy(), remote });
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
