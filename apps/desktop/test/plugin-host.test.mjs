import "./load-source.mjs";
import assert from "node:assert/strict";
import test from "node:test";
import { readFileSync } from "node:fs";

const host = await import("../src/plugins/host.ts");
const protocol = await import("../src/plugins/protocol.ts");

const URL_OK = "tauri://localhost/assets/keys-help.plugin-worker-AbC12_-9.js";

/** The one stand-in in these rows: node has no Web Worker, so a recorded object takes its
 * place. It keeps what the host sent and lets a row post messages as the worker would.
 * Output: the stand-in. */
function standIn() {
  return {
    sent: [],
    ended: false,
    onmessage: null,
    onerror: null,
    onmessageerror: null,
    postMessage(message) { this.sent.push(structuredClone(message)); },
    terminate() { this.ended = true; },
    emit(data) { this.onmessage?.({ data }); },
  };
}

/** Timers a row fires by hand. Output: the timers and the armed runs. */
function handTimers() {
  const armed = new Map();
  let next = 0;
  return {
    armed,
    set(run, ms) { next += 1; armed.set(next, { run, ms }); return next; },
    clear(handle) { armed.delete(handle); },
  };
}

/** Opens a plugin on a stand-in worker. Input: options. Output: the stand-in, the timers,
 * the shown states and the handle. */
function opened({ url = URL_OK, title = "Keys", dev = false, route } = {}) {
  const worker = standIn();
  const timers = handTimers();
  const shown = [];
  const handle = host.openPlugin(
    {
      title, url, start: () => worker, timers, dev, modifier: "Cmd",
      show: (state) => shown.push(state),
    },
    [{ keys: "Enter", meaning: "Open" }],
    route,
  );
  return { worker, timers, shown, handle };
}

const PAGE = {
  root: 0,
  nodes: [
    { component: { kind: "dialog", title: "Keys" }, children: [1] },
    { component: { kind: "heading", text: "Seven keys" } },
  ],
};

const last = (shown) => shown[shown.length - 1];
const loadError = (state) => state.page.nodes[1].component;

test("a render reply that passes checkReply is drawn", () => {
  const { worker, shown, timers } = opened();
  assert.deepEqual(worker.sent[0], {
    type: "render",
    call: 0,
    input: {
      client: "desktop",
      keys: [{ keys: "Enter", meaning: "Open" }],
      arrows: { left: "←", right: "→", up: "↑", down: "↓" },
      modifier: "Cmd",
      page: "main",
      target: { kind: "none" },
    },
  });
  assert.equal(shown[0].kind, "loading");
  worker.emit({ type: "rendered", call: 0, reply: { page: PAGE, kinds: [] } });
  assert.equal(last(shown).kind, "drawn");
  assert.equal(last(shown).reply.page.nodes[1].component.text, "Seven keys");
  assert.equal(timers.armed.size, 0);
  assert.equal(worker.ended, false);
});

test("every worker message is checked: a reply with a terminal control stops the plugin", () => {
  const { worker, shown } = opened();
  const bad = structuredClone(PAGE);
  bad.nodes[1].component.text = "\u001b]52;c;aGk=\u0007";
  worker.emit({ type: "rendered", call: 0, reply: { page: bad, kinds: [] } });
  assert.equal(last(shown).kind, "stopped");
  assert.deepEqual(last(shown).stop, { kind: "refused", code: "ui_text_control" });
  assert.equal(loadError(last(shown)).kind, "load_error");
  assert.equal(worker.ended, true);
});

test("every worker message is checked: an unknown or out-of-turn message stops the plugin", () => {
  for (const data of [
    "rendered",
    { type: "rendered", call: 0, reply: { page: PAGE, kinds: [] }, extra: 1 },
    { type: "rendered", call: 7, reply: { page: PAGE, kinds: [] } },
    { type: "acted", call: 0 },
    { type: "host_call", id: -1, capability: "projects.cards", input: {} },
    {
      type: "host_call",
      id: 0,
      capability: "x".repeat(protocol.CAPABILITY_BYTES_MAX + 1),
      input: {},
    },
    { type: "nope" },
  ]) {
    const { worker, shown } = opened();
    worker.emit(data);
    assert.equal(last(shown).kind, "stopped", JSON.stringify(data).slice(0, 80));
    assert.deepEqual(last(shown).stop, { kind: "refused", code: "ui_plugin_message" });
    assert.equal(worker.ended, true);
  }
});

test("a worker message holding a typed array or a map where an object is expected is refused", () => {
  const big = new Uint8Array(50_000_000);
  for (const data of [
    big,
    new Map(),
    Object.assign(Object.create(Uint8Array.prototype), { type: "acted", call: 0 }),
    { type: "host_call", id: 0, capability: "projects.cards", input: big },
  ]) {
    const start = performance.now();
    assert.equal(protocol.readFromWorker(data), null);
    assert.ok(performance.now() - start < 250, "a message check does not walk the object");
  }
});

test("a reply that repeats one node past the reply byte cap stops the plugin as too large", () => {
  const cells = Array.from({ length: 8 }, () => "a".repeat(8192));
  const columns = Array.from({ length: 8 }, () => ({ label: "c" }));
  const rows = Array.from({ length: 64 }, () => ({ cells }));
  const table = { component: { kind: "table", columns, rows } };
  const { worker, shown } = opened();
  worker.emit({
    type: "rendered", call: 0,
    reply: { page: { root: 0, nodes: Array.from({ length: 2048 }, () => table) }, kinds: [] },
  });
  assert.equal(last(shown).kind, "stopped");
  assert.deepEqual(last(shown).stop, { kind: "refused", code: "ui_reply_too_large" });
  assert.equal(worker.ended, true);
});

test("a host call with no engine session is answered with a transport failure", () => {
  const { worker, shown } = opened();
  worker.emit({ type: "host_call", id: 3, capability: "projects.cards", input: {} });
  assert.deepEqual(worker.sent[1], {
    type: "host_reply", id: 3, reply: { refused: { kind: "failed", code: "sdk_transport_failed" } },
  });
  assert.equal(last(shown).kind, "loading");
});

test("host calls past the per-call budget stop the plugin", () => {
  const { worker, shown } = opened();
  for (let id = 0; id <= host.HOST_CALLS_PER_CALL_MAX; id += 1) {
    worker.emit({ type: "host_call", id, capability: "projects.cards", input: {} });
  }
  assert.equal(worker.sent.length, 1 + host.HOST_CALLS_PER_CALL_MAX);
  assert.deepEqual(last(shown).stop, { kind: "refused", code: "ui_plugin_host_calls" });
});

test("a render past the wall-clock cap is stopped and its worker ended", () => {
  const { worker, shown, timers } = opened();
  const [[, { run, ms }]] = [...timers.armed];
  assert.equal(ms, host.PLUGIN_WALL_MS_MAX);
  run();
  assert.deepEqual(last(shown).stop, { kind: "time" });
  assert.equal(worker.ended, true);
  worker.emit({ type: "rendered", call: 0, reply: { page: PAGE, kinds: [] } });
  assert.equal(last(shown).kind, "stopped");
});

test("a stopped plugin runs nothing more", () => {
  const { worker, handle } = opened();
  worker.onerror?.({});
  const sent = worker.sent.length;
  assert.equal(handle.render([]), false);
  assert.equal(handle.act("go", {}), false);
  assert.equal(worker.sent.length, sent);
});

test("one call at a time, and an act after a drawn render", () => {
  const { worker, shown, handle } = opened();
  assert.equal(handle.render([]), false);
  worker.emit({ type: "rendered", call: 0, reply: { page: PAGE, kinds: [] } });
  assert.equal(handle.act("go", { name: "a" }), true);
  assert.deepEqual(worker.sent[1], { type: "act", call: 1, id: "go", inputs: { name: "a" } });
  worker.emit({ type: "acted", call: 1 });
  assert.equal(last(shown).kind, "drawn");
  assert.equal(handle.render([]), true);
});

test("a worker URL that is not a built plugin worker is refused before any worker starts", () => {
  for (const url of [
    "tauri://localhost/assets/index-AbC12345.js",
    "blob:tauri://localhost/1234",
    "data:text/javascript,1",
    "https://example.com/keys-help.plugin-worker-AbC12345.js/x",
    "tauri://localhost/src/plugins/keys-help.plugin-worker.ts",
  ]) {
    let started = false;
    const shown = [];
    host.openPlugin({
      title: "Keys", url, dev: false, timers: handTimers(), modifier: "Ctrl",
      show: (state) => shown.push(state),
      start: () => { started = true; return standIn(); },
    }, []);
    assert.equal(started, false, url);
    assert.deepEqual(shown[0].stop, { kind: "refused", code: "ui_plugin_worker_name" });
  }
  const dev = "http://127.0.0.1:1420/src/plugins/keys-help.plugin-worker.ts"
    + "?worker_file&type=module";
  assert.ok(host.isPluginWorker(dev, true));
  assert.equal(host.isPluginWorker(dev, false), false);
  assert.ok(host.isPluginWorker(`${URL_OK}?v=2#x`, false));
});

test("a plugin title that cannot be drawn opens under the host title", () => {
  for (const title of ["‮gnp.exe", "a\u001b]52;c;aGk=\u0007", ""]) {
    const { shown } = opened({ title });
    assert.equal(shown[0].page.nodes[0].component.title, host.PLUGIN_TITLE_FALLBACK);
  }
});

test("the host and Rust worker matchers agree on every shared case", () => {
  const shared = JSON.parse(readFileSync(new URL("./plugin-worker-names.json", import.meta.url)));
  assert.ok(shared.cases.length >= 20);
  for (const { path, worker } of shared.cases) {
    assert.equal(host.isPluginWorkerPath(path), worker, path);
  }
});

const RELEASE_ROW = "a release build carries none of the e2e probe or control workers";

test(RELEASE_ROW, { timeout: 120_000 }, async () => {
  const { spawnSync } = await import("node:child_process");
  const { mkdtempSync, readdirSync, rmSync } = await import("node:fs");
  const { tmpdir } = await import("node:os");
  const { join } = await import("node:path");
  const { fileURLToPath } = await import("node:url");
  const out = mkdtempSync(join(tmpdir(), "release-dist-"));
  try {
    const vite = fileURLToPath(new URL("../node_modules/vite/bin/vite.js", import.meta.url));
    const built = spawnSync(process.execPath,
      [vite, "build", "--configLoader", "runner", "--outDir", out, "--emptyOutDir"],
      { cwd: fileURLToPath(new URL("..", import.meta.url)), encoding: "utf8" });
    assert.equal(built.status, 0, built.stderr);
    const files = readdirSync(out, { recursive: true }).map(String);
    assert.ok(files.some((name) => name.endsWith(".js")), "the release build wrote its scripts");
    for (const name of files) {
      assert.doesNotMatch(name, /control\.worker|csp-probe|probe\.plugin-worker|e2e-probes/, name);
      if (!name.endsWith(".js") && !name.endsWith(".html")) continue;
      const text = readFileSync(join(out, name), "utf8");
      assert.doesNotMatch(text, /__crazyagentPluginProbes|control\.worker|csp-probe/, name);
    }
  } finally {
    rmSync(out, { recursive: true, force: true });
  }
});

test("a render input the ui check refuses stops the plugin before the worker sees it", () => {
  const { worker, shown, handle } = opened();
  worker.emit({ type: "rendered", call: 0, reply: { page: PAGE, kinds: [] } });
  const sent = worker.sent.length;
  assert.equal(handle.render([{ keys: "q", meaning: "Quit \u202e" }]), false);
  assert.equal(worker.sent.length, sent);
  assert.deepEqual(last(shown).stop, { kind: "refused", code: "ui_text_bidi" });
  assert.equal(worker.ended, true);
});

test("the dev server serves a plugin worker source with the app's worker policy only", async () => {
  const csp = await import("../src/plugins/worker-csp.ts");
  const rust = readFileSync(new URL("../src-tauri/src/app_window.rs", import.meta.url), "utf8");
  const declared = /PLUGIN_WORKER_CSP: &str =\s*"([^"]+)";/u.exec(rust);
  assert.ok(declared, "the Rust policy is declared");
  assert.equal(csp.PLUGIN_WORKER_CSP, declared[1]);
  const served = (url) => {
    const headers = new Map();
    let passed = 0;
    csp.workerCspMiddleware({ url }, { setHeader: (name, value) => headers.set(name, value) },
      () => { passed += 1; });
    assert.equal(passed, 1, url);
    return headers.get("Content-Security-Policy");
  };
  assert.equal(served("/src/plugins/keys-help.plugin-worker.ts?worker_file&type=module"),
    csp.PLUGIN_WORKER_CSP);
  assert.equal(served("/assets/keys-help.plugin-worker-AbC12_-9.js"), csp.PLUGIN_WORKER_CSP);
  assert.equal(served("/src/main.tsx"), undefined);
  assert.equal(served(undefined), undefined);
});

test("a render hands the plugin the route it was opened with, and a later render may change it", () => {
  const first = { page: "project", target: { kind: "project", id: "p-1" } };
  const { worker, handle } = opened({ route: first });
  assert.equal(worker.sent[0].input.page, "project");
  assert.deepEqual(worker.sent[0].input.target, { kind: "project", id: "p-1" });
  worker.emit({ type: "rendered", call: 0, reply: { page: PAGE, kinds: [] } });
  const next = { page: "run", target: { kind: "run", id: "run:7" } };
  assert.equal(handle.render([], next), true);
  assert.equal(worker.sent[1].input.page, "run");
  assert.deepEqual(worker.sent[1].input.target, { kind: "run", id: "run:7" });
});

test("a route that is not a route id and target stops the plugin before its worker sees it", () => {
  for (const route of [
    { page: "Main", target: { kind: "none" } },
    { page: "main", target: { kind: "project", id: "" } },
    { page: "main", target: { kind: "agent", id: "x" } },
  ]) {
    const { worker, shown } = opened({ route });
    assert.equal(worker.sent.length, 0);
    assert.equal(last(shown).kind, "stopped");
    assert.equal(last(shown).stop.kind, "refused");
  }
});

const runtime = await import("../src/plugins/runtime.ts");

/** A reply with a tabs node whose labels are the given array. Input: the labels. */
function tabsReply(labels) {
  const text = { component: { kind: "text", text: "x", tone: "normal" } };
  return {
    page: {
      root: 0,
      nodes: [
        { component: { kind: "tabs", id: "t", labels, selected: 0 }, children: [1, 2, 3] },
        text,
        text,
        text,
      ],
    },
    kinds: [],
  };
}

/** Serves a plugin whose render returns the given value and returns what the worker posts
 * for one render. Input: the value. Output: the posted message. */
async function postedFor(value) {
  let seen;
  const posted = new Promise((resolve) => { seen = resolve; });
  const scope = { postMessage: (message) => seen(message), onmessage: null };
  runtime.serve({ render: () => value }, scope);
  scope.onmessage({ data: { type: "render", call: 0, input: {} } });
  return posted;
}

for (const [name, labels] of [
  ["exec", /(a)(b)/.exec("ab")],
  ["match without g", "ab".match(/(a)(b)/)],
]) {
  test(`a render returning ${name} labels is posted in its JSON form and drawn`, async () => {
    const reply = tabsReply(labels);
    assert.ok(Object.keys(labels).length > labels.length);
    const posted = await postedFor(reply);
    assert.equal(posted.type, "rendered");
    assert.equal(Object.keys(posted.reply.page.nodes[0].component.labels).length, 3);
    const { worker, shown } = opened();
    worker.emit(posted);
    assert.equal(last(shown).kind, "drawn");
  });

  test(`the same ${name} labels posted raw by a hostile worker are refused as ui_malformed`, () => {
    const { worker, shown } = opened();
    worker.emit({ type: "rendered", call: 0, reply: tabsReply(labels) });
    assert.equal(last(shown).kind, "stopped");
    assert.deepEqual(last(shown).stop, { kind: "refused", code: "ui_malformed" });
  });
}

test("a render whose node holds an undefined key is posted without it and drawn", async () => {
  const reply = structuredClone(PAGE);
  reply.nodes[1].extra = undefined;
  const posted = await postedFor({ page: reply, kinds: [] });
  assert.equal(Object.hasOwn(posted.reply.page.nodes[1], "extra"), false);
  const { worker, shown } = opened();
  worker.emit(posted);
  assert.equal(last(shown).kind, "drawn");
});

test("a render returning undefined is posted as undefined and refused as ui_malformed", async () => {
  const posted = await postedFor(undefined);
  assert.equal(posted.type, "rendered");
  assert.equal(posted.reply, undefined);
  const { worker, shown } = opened();
  worker.emit(posted);
  assert.deepEqual(last(shown).stop, { kind: "refused", code: "ui_malformed" });
});

test("a render returning a BigInt or a cycle posts failed and stops the plugin as threw", async () => {
  const cycle = { page: null, kinds: [] };
  cycle.page = cycle;
  for (const value of [{ page: 1n, kinds: [] }, cycle]) {
    const posted = await postedFor(value);
    assert.deepEqual(posted, { type: "failed", call: 0 });
    const { worker, shown } = opened();
    worker.emit(posted);
    assert.deepEqual(last(shown).stop, { kind: "threw" });
  }
});
