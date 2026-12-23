import assert from "node:assert/strict";
import { spawnSync } from "node:child_process";
import { mkdirSync, mkdtempSync, readFileSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import test from "node:test";

const FRONTEND = new URL("../frontend/", import.meta.url);
const LOCKDOWN = new URL("../../desktop/src/plugins/lockdown.ts", import.meta.url);
const runner = await import(new URL("plugin.js", FRONTEND).href);
const {
  ACTION_ID_BYTES_MAX, HOST_CALLS_PER_CALL_MAX, OFFLINE, PLUGIN_WALL_MS_MAX, openPlugin,
  readFromWorker, stoppedPage,
} = runner;

const KEYS = { component: { kind: "key_list", title: "", rows: [{ keys: "a", meaning: "b" }] } };
const GOOD = {
  page: { root: 0, nodes: [{ component: { kind: "dialog", title: "T" }, children: [1] }, KEYS] },
  kinds: [],
};

function fakeWorker() {
  return {
    posted: [],
    ended: 0,
    onmessage: null,
    onerror: null,
    onmessageerror: null,
    postMessage(message) {
      this.posted.push(structuredClone(message));
    },
    terminate() {
      this.ended += 1;
    },
  };
}

function harness(extra = {}) {
  const worker = fakeWorker();
  const timers = [];
  const shown = [];
  const started = [];
  const opening = {
    title: "T",
    modifier: "Cmd",
    name: "demo",
    start: (name) => {
      started.push(name);
      return worker;
    },
    timers: {
      set: (run, ms) => timers.push({ run, ms, live: true }) - 1,
      clear: (handle) => {
        timers[handle].live = false;
      },
    },
    show: (state) => shown.push(state),
    ...extra,
  };
  const handle = openPlugin(opening, []);
  const send = (data) => worker.onmessage({ data });
  const last = () => shown[shown.length - 1];
  return { worker, timers, shown, started, handle, send, last };
}

const rendered = (call, reply = GOOD) => ({ type: "rendered", call, reply });
const hostCall = (id, call = 0) => ({ type: "host_call", id, call, capability: "sys.ping", input: {} });
const settled = () => new Promise((resolve) => setImmediate(resolve));
const offline = async () => ({ reply: OFFLINE, uncertain: false });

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

function lockdownList(text, name) {
  const match = new RegExp(`${name}\\s*=\\s*(?:Object\\.freeze\\()?\\[([^\\]]*)\\]`, "u").exec(text);
  assert.ok(match, `${name} is listed`);
  return [...match[1].matchAll(/"([^"]+)"/gu)].map((one) => one[1]);
}

const worker = readFileSync(new URL("plugin.worker.js", FRONTEND), "utf8");
const lockdown = readFileSync(LOCKDOWN, "utf8");

test("the worker lockdown lists equal lockdown.ts and name serviceWorker", () => {
  for (const name of ["REMOVED_GLOBALS", "REMOVED_NAVIGATOR"]) {
    const desktop = lockdownList(lockdown, name);
    assert.ok(desktop.length > 0, name);
    assert.deepEqual(lockdownList(worker, name), desktop, name);
  }
  assert.deepEqual(lockdownList(worker, "REMOVED_NAVIGATOR"), ["storage", "serviceWorker"]);
  assert.equal(lockdownList(worker, "REMOVED_GLOBALS").length, 13);
});

test("the worker never names the Tauri bridge, a Blob or a script loader", () => {
  assert.ok(!worker.includes("__TAURI"));
  assert.ok(!worker.includes("Blob") && !worker.includes("blob:"));
  assert.ok(!worker.includes("importScripts(") && !worker.includes("eval("));
  assert.ok(!worker.includes("innerHTML"));
  assert.ok(!/new Function/u.test(worker));
});

const DRIVER = `
const [, , dir, name, script] = process.argv;
const posted = [];
const labelKeys = [];
const remembered = {};
const globalsNames = JSON.parse(process.env.GLOBALS);
const navigatorNames = JSON.parse(process.env.NAVIGATOR);
for (const key of globalsNames) {
  Object.defineProperty(globalThis, key, { value: function standIn() {}, configurable: true, writable: true });
}
const proto = {};
for (const key of navigatorNames) {
  Object.defineProperty(proto, key, { get: () => ({ getDirectory() {} }), configurable: true });
}
Object.defineProperty(globalThis, "navigator", { value: Object.create(proto), configurable: true });
globalThis.self = globalThis;
globalThis.name = name;
let waiters = [];
globalThis.postMessage = (message) => {
  posted.push(structuredClone(message));
  labelKeys.push(Object.keys(message.reply?.page?.nodes?.[0]?.component?.labels ?? {}));
  const ready = waiters.filter((waiter) => posted.length >= waiter.count);
  waiters = waiters.filter((waiter) => posted.length < waiter.count);
  for (const waiter of ready) waiter.resolve();
};
const posts = (count) => new Promise((resolve) => {
  if (posted.length >= count) resolve();
  else waiters.push({ count, resolve });
});
await import(dir + "/plugin.worker.js");
const reachable = [
  ...globalsNames.filter((key) => key in globalThis),
  ...navigatorNames.filter((key) => key in globalThis.navigator).map((key) => "navigator." + key),
];
const steps = JSON.parse(script);
process.once("beforeExit", () => {
  console.log(JSON.stringify({ posted, labelKeys, reachable, marker: globalThis.__evaluated ?? null }));
});
(async () => {
  for (const step of steps) {
    if (step !== null && typeof step === "object" && "$wait" in step) await posts(step.$wait);
    else globalThis.onmessage({ data: step });
  }
})();
`;

function runWorker(name, files, steps, text = worker) {
  const dir = mkdtempSync(`${tmpdir()}/shell-worker-`);
  try {
    writeFileSync(`${dir}/plugin.worker.js`, text);
    mkdirSync(`${dir}/plugins`);
    for (const [file, text] of Object.entries(files)) writeFileSync(`${dir}/plugins/${file}`, text);
    writeFileSync(`${dir}/driver.mjs`, DRIVER);
    const output = spawnSync(
      process.execPath,
      [`${dir}/driver.mjs`, `file://${dir}`, name, JSON.stringify(steps)],
      {
        encoding: "utf8",
        env: {
          ...process.env,
          GLOBALS: JSON.stringify(lockdownList(lockdown, "REMOVED_GLOBALS")),
          NAVIGATOR: JSON.stringify(lockdownList(lockdown, "REMOVED_NAVIGATOR")),
        },
      },
    );
    assert.equal(output.status, 0, output.stderr);
    return JSON.parse(output.stdout);
  } finally {
    rmSync(dir, { recursive: true, force: true });
  }
}

const INDEX = 'export const PLUGINS = ["demo"];\n';
const DEMO = `
globalThis.__evaluated = true;
export function render(host, input) { return { echoed: input.modifier }; }
export async function act(host, input) {
  if (input.id === "throw") throw new Error("no");
  if (input.id === "call") { const reply = await host.call("sys.ping", {}); return reply; }
  return null;
}
`;
const render = (call) => ({ type: "render", call, input: { modifier: "Cmd" } });

test("the worker removes every listed global and navigator member before a plugin runs", () => {
  const out = runWorker("demo", { "index.js": INDEX, "demo.js": DEMO }, [render(0)]);
  assert.deepEqual(out.reachable, []);
  assert.equal(out.marker, true);
});

test("the worker serves render and act and answers a throw as failed", () => {
  const out = runWorker("demo", { "index.js": INDEX, "demo.js": DEMO }, [
    render(0),
    { $wait: 1 },
    { type: "act", call: 1, id: "go", inputs: {} },
    { $wait: 2 },
    { type: "act", call: 2, id: "throw", inputs: {} },
  ]);
  assert.deepEqual(out.posted, [
    { type: "rendered", call: 0, reply: { echoed: "Cmd" } },
    { type: "acted", call: 1 },
    { type: "failed", call: 2 },
  ]);
});

test("the worker forwards a host call and resumes with the page's reply", () => {
  const out = runWorker("demo", { "index.js": INDEX, "demo.js": DEMO }, [
    { type: "act", call: 0, id: "call", inputs: {} },
    { $wait: 1 },
    { type: "host_reply", id: 0, reply: { ok: true } },
  ]);
  assert.deepEqual(out.posted, [
    { type: "host_call", id: 0, call: 0, capability: "sys.ping", input: {} },
    { type: "acted", call: 0 },
  ]);
});

test("a render's host used after its call settled is never sent", () => {
  const demo = `
let kept;
export function render(host) { kept = host; host.call("sys.first", {}); return 1; }
export async function act() { return kept.call("sys.late", {}); }
`;
  const out = runWorker("demo", { "index.js": INDEX, "demo.js": demo }, [
    render(0),
    { $wait: 2 },
    { type: "act", call: 1, id: "go", inputs: {} },
  ]);
  assert.deepEqual(out.posted.map((message) => [message.type, message.capability ?? null]), [
    ["host_call", "sys.first"], ["rendered", null], ["acted", null],
  ]);
});

test("settling a call answers its waiting host calls with sdk_call_ended and frees their places", () => {
  const demo = `
let first;
export function render(host) {
  first = [];
  for (let i = 0; i < 256; i += 1) first.push(host.call("sys.ping", {}));
  return 1;
}
export async function act(host) {
  const ended = await first[0];
  if (ended.refused.code !== "sdk_call_ended") throw new Error("not ended");
  host.call("sys.next", {});
  return null;
}
`;
  const out = runWorker("demo", { "index.js": INDEX, "demo.js": demo }, [
    render(0),
    { $wait: 257 },
    { type: "act", call: 1, id: "go", inputs: {} },
  ]);
  assert.deepEqual(out.posted.slice(257).map((message) => message.type), ["host_call", "acted"]);
});

test("the worker ignores messages that are not a render, an act or a host reply", () => {
  const out = runWorker("demo", { "index.js": INDEX, "demo.js": DEMO }, [
    null,
    7,
    { type: "bogus", call: 0 },
    { type: "render", call: "0", input: {} },
    { type: "act", call: 0, id: 5, inputs: {} },
    { type: "act", call: 0, id: "x" },
    { type: "host_reply", id: "0", reply: {} },
  ]);
  assert.deepEqual(out.posted, []);
});

test("a name that is not in index.js is refused and its module never evaluates", () => {
  const files = { "index.js": INDEX, "demo.js": DEMO, "other.js": DEMO };
  const out = runWorker("other", files, [render(0)]);
  assert.deepEqual(out.posted, [{ type: "failed", call: 0 }]);
  assert.equal(out.marker, null);
});

test("a name that is not a bundle name is refused before any import", () => {
  for (const name of ["../index", "a/b", "", "Demo", "demo.js"]) {
    const files = { "index.js": INDEX, "demo.js": DEMO };
    const out = runWorker(name, files, [render(0)]);
    assert.deepEqual(out.posted, [{ type: "failed", call: 0 }], name);
    assert.equal(out.marker, null, name);
  }
});

test("a missing index or a module without render fails every call", () => {
  const none = runWorker("demo", { "demo.js": DEMO }, [render(0)]);
  assert.deepEqual(none.posted, [{ type: "failed", call: 0 }]);
  const bare = runWorker("demo", { "index.js": INDEX, "demo.js": "export const x = 1;" }, [render(0)]);
  assert.deepEqual(bare.posted, [{ type: "failed", call: 0 }]);
});

test("a plugin with no act fails an act call", () => {
  const out = runWorker("demo", { "index.js": INDEX, "demo.js": "export function render() { return 1; }" }, [
    { type: "act", call: 0, id: "go", inputs: {} },
  ]);
  assert.deepEqual(out.posted, [{ type: "failed", call: 0 }]);
});

test("the 257th host call waiting inside the worker is refused", () => {
  const many = `
export async function render(host) {
  const waiting = [];
  for (let i = 0; i < 257; i += 1) waiting.push(host.call("sys.ping", {}).then(() => "ok", (e) => e.name));
  const first = await Promise.race(waiting.slice(256));
  return { first };
}`;
  const out = runWorker("demo", { "index.js": INDEX, "demo.js": many }, [render(0)]);
  assert.equal(out.posted.filter((message) => message.type === "host_call").length, 256);
  assert.deepEqual(out.posted.at(-1), { type: "rendered", call: 0, reply: { first: "RangeError" } });
});

test("a render that resolves after chained awaits and a dynamic import is posted before the run ends", () => {
  const files = {
    "index.js": INDEX,
    "demo.js": `
export async function render() {
  for (let i = 0; i < 5; i += 1) await Promise.resolve();
  const second = await import("./second.js");
  for (let i = 0; i < 5; i += 1) await new Promise((resolve) => queueMicrotask(resolve));
  return { late: second.value };
}`,
    "second.js": "export const value = 42;",
  };
  const out = runWorker("demo", files, [render(0)]);
  assert.deepEqual(out.posted, [{ type: "rendered", call: 0, reply: { late: 42 } }]);
});

test("a worker that drops a lockdown name leaves it reachable, so the rows above would fail", () => {
  const files = { "index.js": INDEX, "demo.js": DEMO };
  const noService = worker.replace('"serviceWorker"', "");
  assert.notEqual(noService, worker);
  assert.deepEqual(runWorker("demo", files, [render(0)], noService).reachable, ["navigator.serviceWorker"]);
  const noFetch = worker.replace('"fetch", ', "");
  assert.notEqual(noFetch, worker);
  assert.deepEqual(runWorker("demo", files, [render(0)], noFetch).reachable, ["fetch"]);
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

const tabsReply = (labels) => {
  const text = { component: { kind: "text", text: "x", tone: "normal" } };
  return {
    page: { root: 0, nodes: [{ component: { kind: "tabs", id: "t", labels, selected: 0 }, children: [1, 2, 3] }, text, text, text] },
    kinds: [],
  };
};
const TABS = `
const tabs = ${tabsReply};
export function render(host, input) { return input.what === "exec" ? tabs(/(a)(b)/.exec("ab")) : input.what === "big" ? { page: 1n } : undefined; }
`;
const renderWhat = (what) => ({ type: "render", call: 0, input: { what } });

test("a render returning an exec array with named keys is posted in its JSON form and drawn", () => {
  const out = runWorker("demo", { "index.js": INDEX, "demo.js": TABS }, [renderWhat("exec")]);
  assert.equal(out.posted[0].type, "rendered");
  assert.deepEqual(out.labelKeys[0], ["0", "1", "2"]);
  const { send, last } = harness();
  send(out.posted[0]);
  assert.equal(last().kind, "drawn");
});

test("the same exec array posted raw by a hostile worker is refused as ui_malformed", () => {
  const { send, last } = harness();
  send(rendered(0, tabsReply(/(a)(b)/.exec("ab"))));
  assert.equal(last().kind, "stopped");
  assert.deepEqual(last().stop, { kind: "refused", code: "ui_malformed" });
});

test("a render returning undefined is posted as undefined and a BigInt posts failed", () => {
  const none = runWorker("demo", { "index.js": INDEX, "demo.js": TABS }, [renderWhat("none")]);
  assert.deepEqual(none.posted, [{ type: "rendered", call: 0 }]);
  const { send, last } = harness();
  send({ ...none.posted[0], reply: undefined });
  assert.deepEqual(last().stop, { kind: "refused", code: "ui_malformed" });
  const big = runWorker("demo", { "index.js": INDEX, "demo.js": TABS }, [renderWhat("big")]);
  assert.deepEqual(big.posted, [{ type: "failed", call: 0 }]);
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
