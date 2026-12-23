import assert from "node:assert/strict";
import test from "node:test";

const { createSession } = await import(new URL("../frontend/session.js", import.meta.url).href);

function recorded(answer = async () => "out") {
  const invoked = [];
  const session = createSession((...args) => (invoked.push(args), answer()));
  return { invoked, session };
}

test("a host call invokes host_call with exactly the plugin, phase, capability and input", async () => {
  const { invoked, session } = recorded();
  const call = { type: "host_call", id: 3, call: 1, capability: "a.b", input: { x: 1 } };
  assert.equal(await session.answer("usage", "act", call), "out");
  assert.deepEqual(invoked, [["host_call", { plugin: "usage", phase: "act", capability: "a.b", input: { x: 1 } }]]);
});

test("a command the shell refused is an offline reply, never a rejection or an uncertain act", async () => {
  const { session } = recorded(async () => Promise.reject(new Error("phase_unknown")));
  const answer = await session.answer("usage", "act", { capability: "a.b", input: {} });
  assert.equal(answer.reply.refused.code, "sdk_transport_failed");
  assert.equal(answer.uncertain, false);
  assert.equal(await session.close("usage", true), undefined);
});

test("status and close name their commands", async () => {
  const { invoked, session } = recorded();
  await session.status();
  await session.close("usage", false);
  assert.deepEqual(invoked, [["shell_status"], ["session_close", { plugin: "usage", release: false }]]);
});
