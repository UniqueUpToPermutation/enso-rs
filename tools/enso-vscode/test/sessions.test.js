// @ts-check
// `npm test` (Node's built-in runner; no dependencies). Plays enso's role
// with a plain socket against the real SessionServer.
"use strict";

const test = require("node:test");
const assert = require("node:assert");
const net = require("net");
const { once } = require("events");
const { SessionServer } = require("../sessions");

const hello = { type: "hello", protocol: 1, app: "enso", pid: 123 };
const snapshot = { type: "snapshot", engine: { revision: 1, workstreams: [], mail_links: [] } };

async function connect(server) {
  const socket = net.connect(server.port, "127.0.0.1");
  await once(socket, "connect");
  return socket;
}

/** Resolve when `server` emits `changed` and `check()` holds. */
function until(server, check) {
  return new Promise((resolve) => {
    const listener = () => {
      if (check()) {
        server.off("changed", listener);
        resolve(undefined);
      }
    };
    server.on("changed", listener);
    listener();
  });
}

test("hello and snapshots, split across packets, build a session", async () => {
  const server = new SessionServer();
  await server.start("127.0.0.1", 0);
  const socket = await connect(server);
  const lines = JSON.stringify(hello) + "\n" + JSON.stringify(snapshot) + "\n";
  socket.write(lines.slice(0, 10));
  socket.write(lines.slice(10) + "not json\n" + JSON.stringify({ type: "future_thing" }) + "\n");
  const session = () => [...server.sessions.values()][0];
  await until(server, () => session() && session().graph);
  assert.strictEqual(session().title, "enso");
  assert.match(session().details, /process 123/);
  assert.strictEqual(session().graph.revision, 1);

  // Messages to enso are JSON lines.
  const received = once(socket, "data");
  session().send({ type: "request_snapshot" });
  assert.strictEqual(String((await received)[0]), '{"type":"request_snapshot"}\n');

  socket.destroy();
  await until(server, () => !session().connected);
  await server.stop();
});

test("a restarted app replaces its disconnected session", async () => {
  const server = new SessionServer();
  await server.start("127.0.0.1", 0);
  const first = await connect(server);
  first.write(JSON.stringify(hello) + "\n");
  await until(server, () => [...server.sessions.values()].some((s) => s.hello));
  first.destroy();
  await until(server, () => [...server.sessions.values()].every((s) => !s.connected));

  const second = await connect(server);
  second.write(JSON.stringify({ ...hello, pid: 456 }) + "\n");
  await until(server, () => [...server.sessions.values()].some((s) => s.hello && s.hello.pid === 456));
  assert.deepStrictEqual(
    [...server.sessions.values()].map((s) => s.hello && s.hello.pid),
    [456],
  );
  second.destroy();
  await server.stop();
});

test("the port in use is reported, not thrown later", async () => {
  const a = new SessionServer();
  await a.start("127.0.0.1", 0);
  const b = new SessionServer();
  await assert.rejects(b.start("127.0.0.1", a.port), /EADDRINUSE/);
  await a.stop();
});
