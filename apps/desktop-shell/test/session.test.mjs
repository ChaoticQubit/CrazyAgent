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
  assert.deepEqual(invoked, [["host_call", { plugin: "usage", phase: "act", capability: "a.b", input: { x: 1 }, page: 0 }]]);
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
  assert.deepEqual(invoked, [["shell_status"], ["session_close", { plugin: "usage", release: false, page: 0 }]]);
});

const { createLinkBar } = await import(new URL("../frontend/session.js", import.meta.url).href);

function drawing() {
  const element = (tag) => ({
    tag, id: "", className: "", textContent: "", parentNode: null, childNodes: [], on: null,
    setAttribute() {},
    addEventListener(_type, run) { this.on = run; },
    append(node) { node.parentNode = this; this.childNodes.push(node); },
    insertBefore(node, ref) {
      node.parentNode = this;
      this.childNodes.splice(ref === null ? this.childNodes.length : this.childNodes.indexOf(ref), 0, node);
    },
    removeChild(node) { this.childNodes.splice(this.childNodes.indexOf(node), 1); node.parentNode = null; },
  });
  const root = element("div");
  return { doc: { createElement: element }, root };
}

test("each link state draws its line, and a state with no engine offers to start one", () => {
  const { doc, root } = drawing();
  const bar = createLinkBar(doc, root, async () => ({}), () => {});
  const rows = [
    ["starting", null, ["Connecting to the app's background service."]],
    ["connected", null, []],
    ["host_failed", "why", ["The engine is not running. It did not start.", "why", "Start the engine"]],
    ["host_stopped", null, ["The engine is not running. It stopped.", "Start the engine"]],
    ["host_silent", null, ["The engine is not answering. It may have stopped.", "Start the engine", "Check again"]],
    ["host_restarting", null, ["The engine is restarting."]],
    ["host_leaving", null, ["The old engine is still finishing. A new one starts as soon as it has ended."]],
    ["host_starting", null, ["Starting the engine."]],
    ["refused", null, ["The background service did not let this window in. Quit CrazyAgent and open it again."]],
    ["wire_mismatch", null, ["This window and its background service are from different builds. Quit CrazyAgent and open it again."]],
  ];
  for (const [state, failure, lines] of rows) {
    bar.update({ state, failure });
    assert.deepEqual(root.childNodes.map((node) => node.textContent), lines, state);
  }
});

test("Check again checks once per trusted click, one at a time, and never on an untrusted one", async () => {
  const { doc, root } = drawing();
  let checks = 0;
  let release;
  const bar = createLinkBar(doc, root, () => {
    checks += 1;
    return new Promise((resolve) => { release = resolve; });
  });
  bar.update({ state: "host_silent", failure: null });
  const again = root.childNodes.find((node) => node.id === "host-recheck");
  again.on({ isTrusted: false });
  assert.equal(checks, 0);
  again.on({ isTrusted: true });
  again.on({ isTrusted: true });
  assert.equal(checks, 1);
  release({ state: "connected", failure: null });
  await new Promise((resolve) => setImmediate(resolve));
  assert.deepEqual(root.childNodes, []);
});

test("Start the engine starts it on a trusted click alone and says so at once", () => {
  const { doc, root } = drawing();
  let starts = 0;
  const bar = createLinkBar(doc, root, async () => ({}), () => { starts += 1; });
  bar.update({ state: "host_stopped", failure: null });
  const begin = root.childNodes.find((node) => node.id === "host-start");
  begin.on({ isTrusted: false });
  assert.equal(starts, 0);
  begin.on({ isTrusted: true });
  assert.equal(starts, 1);
  assert.deepEqual(root.childNodes.map((node) => node.textContent), ["Starting the engine."]);
});

test("a release numbers the plugin's next page, and a cancel does not", async () => {
  const { invoked, session } = recorded();
  await session.close("usage", false);
  await session.close("usage", true);
  await session.answer("usage", "act", { capability: "a.b", input: {} });
  await session.answer("other", "act", { capability: "a.b", input: {} });
  assert.deepEqual(invoked.map(([, sent]) => sent.page), [0, 0, 1, 0]);
});
