import assert from "node:assert/strict";
import { spawnSync } from "node:child_process";
import { mkdirSync, mkdtempSync, readFileSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import test from "node:test";

import { harness, rendered, settled } from "./support.mjs";

const FRONTEND = new URL("../frontend/", import.meta.url);
const LOCKDOWN = new URL("../../desktop/src/plugins/lockdown.ts", import.meta.url);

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

test("a render returning undefined is posted as undefined and a BigInt posts failed", () => {
  const none = runWorker("demo", { "index.js": INDEX, "demo.js": TABS }, [renderWhat("none")]);
  assert.deepEqual(none.posted, [{ type: "rendered", call: 0 }]);
  const { send, last } = harness();
  send({ ...none.posted[0], reply: undefined });
  assert.deepEqual(last().stop, { kind: "refused", code: "ui_malformed" });
  const big = runWorker("demo", { "index.js": INDEX, "demo.js": TABS }, [renderWhat("big")]);
  assert.deepEqual(big.posted, [{ type: "failed", call: 0 }]);
});

test("the worker never names the Tauri bridge, a Blob or a script loader", () => {
  assert.ok(!worker.includes("__TAURI"));
  assert.ok(!worker.includes("Blob") && !worker.includes("blob:"));
  assert.ok(!worker.includes("importScripts(") && !worker.includes("eval("));
  assert.ok(!worker.includes("innerHTML"));
  assert.ok(!/new Function/u.test(worker));
});

test("the same exec array posted raw by a hostile worker is refused as ui_malformed", () => {
  const { send, last } = harness();
  send(rendered(0, tabsReply(/(a)(b)/.exec("ab"))));
  assert.equal(last().kind, "stopped");
  assert.deepEqual(last().stop, { kind: "refused", code: "ui_malformed" });
});
