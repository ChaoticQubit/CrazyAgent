import assert from "node:assert/strict";
import { rmSync, writeFileSync } from "node:fs";
import { createRequire } from "node:module";
import test from "node:test";

import { KEY, SESSION, host, secrets } from "./host.mjs";

const { connectHost } = createRequire(import.meta.url)("../out/session.js");

function open(env, held = secrets()) {
  const told = [];
  return { call: connectHost(env, held, () => told.push("lost")), held, told };
}

test("the key is traded once and every later call carries the session", async (t) => {
  const peer = await host(t);
  const { call, held, told } = open(peer.env);
  assert.deepEqual(await call("ide.agents", {}), { kind: "ok", data: [] });
  assert.deepEqual(peer.calls, [
    { hello: "CAI1\0", token: KEY, name: "ide.session", args: {} },
    { hello: "CAI1\0", token: SESSION, name: "ide.agents", args: {} },
  ]);
  assert.deepEqual([...held.held.values()], [SESSION]);
  assert.deepEqual(told, []);
});

test("a reloaded window ends the terminals of the one before, then goes on with the session it kept", async (t) => {
  const peer = await host(t);
  const held = secrets();
  await open(peer.env, held).call("ide.agents", {});
  rmSync(peer.key);
  peer.calls.length = 0;
  await open(peer.env, held).call("ide.agents", {});
  assert.deepEqual(peer.calls.map((heard) => [heard.name, heard.token]), [["ide.terminal_close_all", SESSION], ["ide.agents", SESSION]]);
});

test("a key that is there is traded even over a session kept from an earlier start", async (t) => {
  const peer = await host(t);
  const held = secrets();
  await open(peer.env, held).call("ide.agents", {});
  held.held.set([...held.held.keys()][0], "2c".repeat(32));
  writeFileSync(peer.key, KEY);
  peer.calls.length = 0;
  await open(peer.env, held).call("ide.agents", {});
  assert.deepEqual(peer.calls.map((heard) => heard.name), ["ide.session", "ide.agents"]);
  assert.equal(peer.calls[1].token, SESSION);
});

test("a key that is gone with no session kept tells the owner once and sends nothing", async (t) => {
  const peer = await host(t);
  rmSync(peer.key);
  const { call, told } = open(peer.env);
  await assert.rejects(call("ide.agents", {}), { message: "host_closed" });
  await assert.rejects(call("ide.agents", {}), { message: "host_closed" });
  assert.deepEqual(told, ["lost"]);
  assert.deepEqual(peer.calls, []);
});

test("a key already used tells the owner once", async (t) => {
  const peer = await host(t, () => ({ kind: "rejected", code: "ide_session_taken" }));
  const { call, told } = open(peer.env);
  await assert.rejects(call("ide.agents", {}), { message: "host_closed" });
  assert.deepEqual(told, ["lost"]);
});

test("a session the host ended tells the owner once", async (t) => {
  const peer = await host(t, (heard) =>
    heard.name === "ide.session" ? undefined : { kind: "rejected", code: "ide_capability_refused" });
  const { call, told } = open(peer.env);
  const reply = await call("ide.agents", {});
  await call("ide.agents", {});
  assert.equal(reply.code, "ide_capability_refused");
  assert.deepEqual(told, ["lost"]);
});

test("a call the host took and never answered differs from one it never got", async (t) => {
  const peer = await host(t, (heard) => (heard.name === "ide.session" ? undefined : "hang up"));
  await assert.rejects(open(peer.env).call("ide.agent_message", {}), { message: "host_unanswered" });
  const held = secrets();
  held.held.set("crazyagent.session", SESSION);
  const gone = { ...peer.env, CRAZYAGENT_IDE_SOCKET: `${peer.env.CRAZYAGENT_IDE_SOCKET}x`, CRAZYAGENT_IDE_CAPABILITY_FILE: "/nowhere" };
  await assert.rejects(open(gone, held).call("ide.agents", {}), { message: "host_unreachable" });
});

test("an editor CrazyAgent did not start has no connection", () => {
  assert.equal(open({}).call, undefined);
});
