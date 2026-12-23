import assert from "node:assert/strict";
import test from "node:test";

import { harness, rendered, hostCall, settled, offline } from "./support.mjs";

const FRONTEND = new URL("../frontend/", import.meta.url);
const runner = await import(new URL("plugin.js", FRONTEND).href);
const {
  ACTION_ID_BYTES_MAX, HOST_CALLS_PER_CALL_MAX, OFFLINE, PLUGIN_WALL_MS_MAX, openPlugin,
  HOST_WAIT_MS_MAX, readFromWorker, stoppedPage,
} = runner;

test("opening shows loading, posts a checked render as call 0 and arms the wall cap", () => {
  const { worker, shown, timers, started } = harness();
  assert.deepEqual(started, ["demo"]);
  assert.equal(shown[0].kind, "loading");
  assert.equal(worker.posted.length, 1);
  assert.deepEqual(worker.posted[0], {
    type: "render",
    call: 0,
    input: {
      client: "desktop",
      keys: [],
      arrows: { left: "←", right: "→", up: "↑", down: "↓" },
      modifier: "Cmd",
      page: "main",
      target: { kind: "none" },
    },
  });
  assert.equal(timers.length, 1);
  assert.equal(timers[0].ms, PLUGIN_WALL_MS_MAX);
  assert.equal(PLUGIN_WALL_MS_MAX, 2000);
});

test("a checked reply is drawn and clears the wall cap", () => {
  const { send, last, timers } = harness();
  send(rendered(0));
  assert.equal(last().kind, "drawn");
  assert.equal(last().reply.page.nodes[last().reply.page.root].component.title, "T");
  assert.equal(timers[0].live, false);
});

test("a reply that fails the checker stops the plugin with the checker's code", () => {
  const { send, last, worker } = harness();
  send(rendered(0, { page: { root: 0, nodes: [] }, kinds: [] }));
  assert.equal(last().kind, "stopped");
  assert.equal(last().stop.kind, "refused");
  assert.equal(last().stop.code, "ui_page_empty");
  assert.equal(worker.ended, 1);
});

test("one call runs at a time and numbers rise by one", () => {
  const { send, handle, worker } = harness();
  assert.equal(handle.render([]), false);
  assert.equal(handle.act("go", {}), false);
  send(rendered(0));
  assert.equal(handle.act("go", { a: "1" }), true);
  assert.deepEqual(worker.posted[1], { type: "act", call: 1, id: "go", inputs: { a: "1" } });
  assert.equal(handle.render([]), false);
  send({ type: "acted", call: 1 });
  assert.equal(handle.render([]), true);
  assert.equal(worker.posted[2].call, 2);
});

test("a misnumbered, late or unknown message stops the plugin", () => {
  for (const make of [
    () => rendered(7),
    () => ({ type: "acted", call: 0 }),
    () => ({ ...rendered(0), extra: 1 }),
    () => ({ type: "bogus" }),
    () => null,
    () => rendered(-1),
    () => rendered(1.5),
  ]) {
    const { send, last, worker } = harness();
    send(make());
    assert.equal(last().kind, "stopped");
    assert.equal(last().stop.code, "ui_plugin_message");
    assert.equal(worker.ended, 1);
  }
  const late = harness();
  late.send(rendered(0));
  late.send(rendered(0));
  assert.equal(late.last().kind, "stopped");
  assert.equal(late.last().stop.code, "ui_plugin_message");
});

test("an act answered as rendered, and a render answered as acted, stop the plugin", () => {
  const first = harness();
  first.send({ type: "acted", call: 0 });
  assert.equal(first.last().stop.code, "ui_plugin_message");
  const second = harness();
  second.send(rendered(0));
  second.handle.act("go", {});
  second.send(rendered(1));
  assert.equal(second.last().stop.code, "ui_plugin_message");
});

test("a failed message stops the plugin as threw", () => {
  const { send, last } = harness();
  send({ type: "failed", call: 0 });
  assert.deepEqual(last().stop, { kind: "threw" });
});

test("host calls are answered offline, and the 257th stops the plugin", () => {
  const { send, last, worker } = harness();
  assert.equal(HOST_CALLS_PER_CALL_MAX, 256);
  for (let id = 0; id < 256; id += 1) send(hostCall(id));
  assert.equal(worker.posted.length, 257);
  assert.deepEqual(worker.posted[1], { type: "host_reply", id: 0, reply: OFFLINE });
  assert.equal(last().kind, "loading");
  send(hostCall(256));
  assert.equal(last().kind, "stopped");
  assert.equal(last().stop.code, "ui_plugin_host_calls");
  assert.equal(worker.ended, 1);
});

test("the host call budget starts again with each call", () => {
  const { send, handle, last } = harness();
  for (let id = 0; id < 256; id += 1) send(hostCall(id));
  send(rendered(0));
  handle.render([]);
  for (let id = 0; id < 256; id += 1) send(hostCall(1000 + id, 1));
  assert.equal(last().kind, "drawn");
});

test("a host call with no call running stops the plugin", () => {
  const { send, last } = harness();
  send(rendered(0));
  send(hostCall(0));
  assert.equal(last().stop.code, "ui_plugin_host_calls");
});

test("the answer to a host call is told the phase from the running export", () => {
  const seen = [];
  const answer = (phase, call) => {
    seen.push([phase, call.capability]);
    return offline();
  };
  const { send, handle } = harness({ answer });
  send(hostCall(0));
  send(rendered(0));
  handle.act("go", {});
  send({ ...hostCall(1, 1), capability: "sys.act" });
  assert.deepEqual(seen, [["render", "sys.ping"], ["act", "sys.act"]]);
});

test("a worker message never sets the phase", () => {
  const seen = [];
  const { send } = harness({
    answer: (phase) => {
      seen.push(phase);
      return offline();
    },
  });
  send({ ...hostCall(0), phase: "act" });
  assert.deepEqual(seen, []);
});

test("a host call stamped with a call that is not running stops the plugin", () => {
  const seen = [];
  const { send, handle, last } = harness({ answer: () => (seen.push(1), offline()) });
  send(rendered(0));
  handle.act("go", {});
  send(hostCall(0, 0));
  assert.equal(last().stop.code, "ui_plugin_message");
  assert.deepEqual(seen, []);
});

test("a host call message has exactly its keys, so it names no plugin and carries no confirm", () => {
  for (const extra of [{ plugin: "other" }, { confirm: "x" }]) {
    const { send, last } = harness({ answer: offline });
    send({ ...hostCall(0), ...extra });
    assert.equal(last().stop.code, "ui_plugin_message");
  }
});

test("an answer is posted to the running call, and one that lands after it settled is dropped", async () => {
  const answers = [];
  const { send, worker } = harness({ answer: () => new Promise((resolve) => answers.push(resolve)) });
  send(hostCall(0));
  send(hostCall(1));
  answers[0]({ reply: { ok: 1 }, uncertain: false });
  await settled();
  assert.deepEqual(worker.posted.at(-1), { type: "host_reply", id: 0, reply: { ok: 1 } });
  send(rendered(0));
  answers[1]({ reply: { ok: 2 }, uncertain: false });
  await settled();
  assert.equal(worker.posted.filter((message) => message.type === "host_reply").length, 1);
});

test("an uncertain act is raised even when the plugin was stopped before its answer", async () => {
  const answers = [];
  let raised = 0;
  const { send, handle, timers, worker } = harness({
    answer: () => new Promise((resolve) => answers.push(resolve)),
    uncertain: () => (raised += 1),
  });
  send(rendered(0));
  handle.act("go", {});
  send(hostCall(0, 1));
  timers.at(-1).run();
  answers[0]({ reply: OFFLINE, uncertain: true });
  await settled();
  assert.equal(raised, 1);
  assert.equal(worker.posted.filter((message) => message.type === "host_reply").length, 0);
});

test("the wall cap stops a call that runs too long and ends the worker", () => {
  const { timers, last, worker, handle } = harness();
  timers[0].run();
  assert.deepEqual(last().stop, { kind: "time" });
  assert.equal(worker.ended, 1);
  assert.equal(handle.render([]), false);
});

test("an act after a stop is refused and posts nothing", () => {
  const { send, handle, worker } = harness();
  send({ type: "failed", call: 0 });
  const before = worker.posted.length;
  assert.equal(handle.act("go", {}), false);
  assert.equal(handle.render([]), false);
  assert.equal(worker.posted.length, before);
});

test("an action id that is empty or over the bound is refused", () => {
  const { send, handle, worker } = harness();
  send(rendered(0));
  assert.equal(ACTION_ID_BYTES_MAX, 192);
  assert.equal(handle.act("", {}), false);
  assert.equal(handle.act("é".repeat(97), {}), false);
  assert.equal(worker.posted.length, 1);
  assert.equal(handle.act("é".repeat(96), {}), true);
});

test("close ends the worker and refuses every later call", () => {
  const { handle, worker, timers, shown } = harness();
  handle.close();
  assert.equal(worker.ended, 1);
  assert.equal(timers[0].live, false);
  assert.equal(handle.render([]), false);
  assert.equal(worker.onmessage, null);
  assert.equal(shown.length, 1);
});

test("a worker error stops the plugin as threw and a message error as refused", () => {
  const first = harness();
  first.worker.onerror({});
  assert.deepEqual(first.last().stop, { kind: "threw" });
  const second = harness();
  second.worker.onmessageerror({});
  assert.deepEqual(second.last().stop, { kind: "refused", code: "ui_plugin_message" });
});

test("a refused render input stops the plugin before the worker sees a render", () => {
  const { last, worker } = harness({ modifier: "Alt" });
  assert.equal(last().stop.code, "ui_bad_modifier");
  assert.deepEqual(worker.posted, []);
  assert.equal(worker.ended, 1);
});

test("a plugin name that is not a bundle name starts no worker", () => {
  for (const name of ["", "../x", "a/b", "A", "a.b", "x".repeat(65), "keys help"]) {
    const { started, last, handle } = harness({ name });
    assert.deepEqual(started, [], name);
    assert.deepEqual(last().stop, { kind: "refused", code: "ui_plugin_worker_name" });
    assert.equal(handle.render([]), false);
  }
  assert.deepEqual(harness({ name: "keys-help" }).started, ["keys-help"]);
});

test("readFromWorker reads exact keys only", () => {
  assert.deepEqual(readFromWorker({ type: "acted", call: 3 }), { type: "acted", call: 3 });
  assert.deepEqual(readFromWorker(hostCall(2)), hostCall(2));
  assert.equal(readFromWorker({ type: "acted", call: 3, x: 1 }), null);
  assert.equal(readFromWorker({ type: "rendered", call: 3 }), null);
  assert.equal(readFromWorker({ ...hostCall(1), capability: "" }), null);
  assert.equal(readFromWorker({ ...hostCall(1), capability: "x".repeat(129) }), null);
  assert.equal(readFromWorker({ ...hostCall(1), input: [] }), null);
  assert.equal(readFromWorker({ ...hostCall(1), input: null }), null);
  assert.equal(readFromWorker({ ...hostCall(-1) }), null);
  assert.equal(readFromWorker([]), null);
  assert.equal(readFromWorker("rendered"), null);
});

test("the stopped page is a checked dialog holding one load error", () => {
  for (const stop of [{ kind: "time" }, { kind: "threw" }, { kind: "refused", code: "x" }]) {
    const page = stoppedPage("T", stop);
    assert.equal(page.nodes[page.root].component.kind, "dialog");
    assert.equal(page.nodes[page.nodes[page.root].children[0]].component.kind, "load_error");
  }
  const untitled = stoppedPage("a‮", { kind: "time" });
  assert.equal(untitled.nodes[untitled.root].component.title, "Plugin");
});

test("settled runs once after an act ends, with the plugin idle, and never after a failed act", () => {
  const seen = [];
  const { send, handle } = harness({ settled: () => seen.push(handle.render([])) });
  send(rendered(0));
  assert.equal(handle.act("go", {}), true);
  assert.deepEqual(seen, []);
  send({ type: "acted", call: 1 });
  assert.deepEqual(seen, [true]);
  send(rendered(2));
  assert.equal(handle.act("go", {}), true);
  send({ type: "failed", call: 3 });
  assert.deepEqual(seen, [true]);
});

test("a worker message that is not a plain object stops the plugin", () => {
  const Tagged = class { constructor(fields) { Object.assign(this, fields); } };
  for (const make of [
    () => new Tagged({ type: "acted", call: 0 }),
    () => new Tagged(rendered(0)),
    () => new Tagged(hostCall(0)),
    () => ({ ...hostCall(0), input: new Map() }),
    () => ({ ...hostCall(0), input: new Uint8Array(4) }),
    () => ({ ...hostCall(0), input: new Tagged({}) }),
  ]) {
    const { send, last, worker } = harness();
    send(make());
    assert.deepEqual(last().stop, { kind: "refused", code: "ui_plugin_message" });
    assert.equal(worker.ended, 1);
  }
  assert.equal(readFromWorker({ __proto__: null, type: "acted", call: 3 })?.call, 3);
});

/** A harness over a clock that moves only when told to, with host calls answered by hand.
 * Output: the harness, pending answers, the pass of time and the one live timer. */
function clocked() {
  let at = 0;
  const answers = [];
  const armed = new Map();
  let ids = 0;
  const built = harness({
    timers: {
      set: (run, ms) => (armed.set(++ids, { run, ms }), ids),
      clear: (id) => armed.delete(id),
      now: () => at,
    },
    answer: () => new Promise((resolve) => answers.push(resolve)),
  });
  const pass = (ms) => { at += ms; };
  const live = () => {
    assert.ok(armed.size <= 1, "one timer a call");
    return [...armed.values()][0];
  };
  const answer = async () => {
    answers.shift()({ reply: { ok: 1 }, uncertain: false });
    await settled();
  };
  return { ...built, answers, pass, live, answer };
}

test("time waiting for a host reply is not the plugin's running time", async () => {
  const { send, pass, live, answer, last, worker } = clocked();
  pass(500);
  send(hostCall(0));
  assert.equal(live().ms, HOST_WAIT_MS_MAX);
  pass(30_000);
  await answer();
  assert.equal(live().ms, PLUGIN_WALL_MS_MAX - 500);
  pass(100);
  send(rendered(0));
  assert.equal(last().kind, "drawn");
  assert.equal(worker.ended, 0);
});

test("a plugin that spins between host calls is stopped at its own 2 s in total", async () => {
  const { send, pass, live, answer, last } = clocked();
  for (let id = 0; id < 3; id += 1) {
    pass(600);
    send(hostCall(id));
    pass(10_000);
    await answer();
  }
  assert.equal(live().ms, PLUGIN_WALL_MS_MAX - 1800);
  live().run();
  assert.deepEqual(last().stop, { kind: "time" });
});

test("host calls one after another share one wait bound", async () => {
  const { send, pass, live, answer, last } = clocked();
  send(hostCall(0));
  pass(HOST_WAIT_MS_MAX - 1000);
  await answer();
  send(hostCall(1));
  assert.equal(live().ms, 1000);
  live().run();
  assert.deepEqual(last().stop, { kind: "time" });
});

test("endless host calls stop at the call budget even when each is answered at once", async () => {
  const { send, answer, last } = clocked();
  for (let id = 0; id < HOST_CALLS_PER_CALL_MAX; id += 1) {
    send(hostCall(id));
    await answer();
  }
  send(hostCall(HOST_CALLS_PER_CALL_MAX));
  assert.deepEqual(last().stop, { kind: "refused", code: "ui_plugin_host_calls" });
});
