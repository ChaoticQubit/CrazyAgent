import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import { test } from "node:test";

const { createEditorBox } = await import("../frontend/editor-box.js");
const { failure } = await import("../frontend/editor-words.js");

const settle = async () => {
  for (let turn = 0; turn < 8; turn += 1) await new Promise((done) => setImmediate(done));
};

function element(tag) {
  const listeners = {};
  const attributes = {};
  return {
    tagName: tag.toUpperCase(),
    className: "",
    hidden: false,
    isConnected: true,
    style: {},
    kids: [],
    text: "",
    get textContent() { return this.text + this.kids.map((kid) => kid.textContent).join(""); },
    set textContent(value) { this.text = value; this.kids = []; },
    setAttribute(name, value) { attributes[name] = String(value); },
    removeAttribute(name) { delete attributes[name]; },
    getAttribute(name) { return attributes[name] ?? null; },
    append(...nodes) { this.kids.push(...nodes); },
    addEventListener(name, run) { listeners[name] = run; },
    press(trusted = true) { listeners.click({ isTrusted: trusted }); },
    getBoundingClientRect: () => ({ left: 10, top: 100, width: 600, height: 400 }),
    contains: () => false,
  };
}

const all = (node) => [node, ...node.kids.flatMap(all)];

/** A window and a document with at most one editor box. `host` answers each command. */
function rig(host) {
  const calls = [];
  const intervals = new Map();
  let timeouts = [];
  let frames = [];
  let box = null;
  let sheet = false;
  const window = {
    location: { hash: "#/project/p1/ide" },
    innerHeight: 800,
    MutationObserver: class { observe() {} },
    requestAnimationFrame: (run) => frames.push(run),
    addEventListener() {},
    setInterval: (run, ms) => intervals.set(ms, run),
    setTimeout: (run) => timeouts.push(run),
  };
  const screen = () => all(box.node).find((node) => node.className === "editor-screen");
  const document = {
    hidden: false,
    body: element("body"),
    createElement: element,
    querySelector(selector) {
      if (selector.includes("aria-modal")) return sheet ? {} : null;
      if (box === null || !selector.includes(`[data-plugin="${box.plugin}"]`)) return null;
      return box.node;
    },
    querySelectorAll: () => [],
    elementFromPoint: () => screen(),
  };
  const invoke = async (command, args) => {
    calls.push([command, args]);
    return host(command, args);
  };
  const frame = async () => {
    intervals.get(250)();
    const due = frames;
    frames = [];
    for (const run of due) run();
    await settle();
  };
  createEditorBox({ window, document, invoke });
  return {
    calls,
    frame,
    names: () => calls.map(([command, args]) => args?.action ?? command.replace("editor_", "")),
    async show(project = "p1", plugin = "ide-ui") {
      const node = element("section");
      node.setAttribute("data-run", project);
      box = { node, plugin };
      window.location.hash = `#/project/${project}/ide`;
      await frame();
    },
    async leave() {
      if (box !== null) box.node.isConnected = false;
      box = null;
      window.location.hash = "#/project/p1/agents";
      await frame();
    },
    async sheet(open) { sheet = open; await frame(); },
    async wait() {
      const due = timeouts;
      timeouts = [];
      for (const run of due) run();
      await settle();
      await frame();
    },
    async minute() { intervals.get(60_000)(); await settle(); await frame(); },
    text: () => (box === null ? "" : box.node.textContent),
    progress: () => all(box.node).find((node) => node.tagName === "PROGRESS" && !node.hidden),
    retry: () => all(box.node).find((node) => node.tagName === "BUTTON" && !node.hidden),
  };
}

/** A host whose `editor_ask` state is taken from a list, the last one repeated. */
function states(list, extra = {}) {
  let at = 0;
  return async (command, args) => {
    if (Object.hasOwn(extra, command)) return extra[command](args);
    if (command !== "editor_ask") return null;
    if (args.action === "touch") return { running: true };
    const next = list[Math.min(at, list.length - 1)];
    at += 1;
    return next;
  };
}

const READY = { state: "ready", version: "1", running: false };

test("a ready editor opens and is placed with no press", async () => {
  const app = rig(states([READY]));
  await app.show();
  await app.frame();
  assert.deepEqual(app.names().slice(0, 3), ["state", "open", "place"]);
  assert.deepEqual(app.calls.at(-1)[1], { project: "p1", rect: [10, 100, 600, 400], viewport: 800, covered: false });
  assert.equal(app.retry(), undefined);
});

test("a missing build is downloaded by itself, with its progress shown", async () => {
  const megabyte = 1024 * 1024;
  const app = rig(states([
    { state: "missing" },
    { state: "downloading", bytes: 40 * megabyte, total: 96 * megabyte },
    { state: "verifying" },
    READY,
  ]));
  await app.show();
  assert.match(app.text(), /Downloading the editor: 40 of 96 MB\./u);
  assert.equal(app.progress().getAttribute("value"), String(40 * megabyte));
  await app.wait();
  assert.match(app.text(), /Checking the download\./u);
  assert.equal(app.progress().getAttribute("value"), null);
  await app.wait();
  await app.frame();
  assert.deepEqual(app.names().slice(0, 4), ["state", "fetch", "state", "state"]);
  assert.ok(app.names().includes("open"));
  assert.equal(app.names().filter((name) => name === "fetch").length, 1);
});

test("a slow start shows that it is starting", async () => {
  const app = rig(states([READY], { editor_open: () => new Promise(() => {}) }));
  await app.show();
  await app.frame();
  assert.match(app.text(), /Starting the editor\./u);
  assert.equal(app.progress().getAttribute("value"), null);
  assert.equal(app.names().filter((name) => name === "open").length, 1);
});

test("the editor hides under a sheet and returns after it", async () => {
  const app = rig(states([READY]));
  await app.show();
  await app.sheet(true);
  assert.equal(app.calls.at(-1)[1].covered, true);
  await app.sheet(false);
  assert.equal(app.calls.at(-1)[1].covered, false);
  const sent = app.calls.length;
  await app.frame();
  assert.equal(app.calls.length, sent, "an unmoved box sends nothing");
});

test("leaving the tab hides the editor, and a late start is not placed", async () => {
  let finish;
  const app = rig(states([READY], { editor_open: () => new Promise((done) => { finish = done; }) }));
  await app.show();
  await app.leave();
  finish(null);
  await settle();
  await app.frame();
  assert.equal(app.names().at(-1), "leave");
  assert.ok(!app.names().includes("place"));
});

test("an editor that has stopped is opened again, never shown from the old view", async () => {
  let running = false;
  const app = rig(states([READY], {
    editor_ask: (args) => (args.action === "touch" ? { running } : READY),
  }));
  await app.show();
  await app.frame();
  const before = app.names().filter((name) => name === "open").length;
  await app.minute();
  await app.frame();
  assert.equal(app.names().filter((name) => name === "open").length, before + 1);
  running = true;
  await app.minute();
  assert.equal(app.names().filter((name) => name === "open").length, before + 1);
});

test("a failed download says so and waits for the owner", async () => {
  const app = rig(states([{ state: "failed", code: "editor_build_download_failed" }, { state: "downloading", bytes: 0, total: 9 }]));
  await app.show();
  assert.match(app.text(), /The editor could not be downloaded/u);
  assert.ok(!app.names().includes("fetch"), "a failed download is retried by the owner");
  app.retry().press(false);
  await settle();
  assert.ok(!app.names().includes("fetch"), "a press made by a script does nothing");
  app.retry().press();
  await settle();
  await app.frame();
  assert.equal(app.names().filter((name) => name === "fetch").length, 0);
  assert.match(app.text(), /Downloading the editor/u);
});

test("a failed download is fetched again when it still stands as failed", async () => {
  const failed = { state: "failed", code: "editor_build_storage" };
  const app = rig(states([failed, failed, failed, READY]));
  await app.show();
  app.retry().press();
  await settle();
  await app.wait();
  assert.equal(app.names().filter((name) => name === "fetch").length, 1);
});

test("a refused start says why, without the code, with one way on", async () => {
  let refuse = true;
  const app = rig(states([READY], {
    editor_open: () => { if (refuse) throw "editor_server_exited"; return null; },
  }));
  await app.show();
  await app.frame();
  assert.match(app.text(), /stopped while it was starting/u);
  assert.doesNotMatch(app.text(), /editor_/u);
  refuse = false;
  app.retry().press();
  await settle();
  await app.frame();
  assert.equal(app.names().at(-1), "place");
  assert.equal(app.retry(), undefined);
});

test("an unknown refusal gets a plain sentence, never the code", () => {
  const { line, retry } = failure("fs_home_unset");
  assert.doesNotMatch(line, /fs_home|_/u);
  assert.equal(retry, true);
});

test("a box another plugin draws is left alone", async () => {
  const app = rig(states([READY]));
  await app.show("p1", "evil-ui");
  assert.deepEqual(app.calls, []);
});

test("every refusal the tab can get has its own sentence", () => {
  const read = (path) => readFileSync(new URL(`../../${path}`, import.meta.url), "utf8");
  const sources = [
    "host/src/editor.rs", "host/src/editor/build.rs", "host/src/editor/serve.rs", "host/src/editor/builtin.rs", "host/src/editor/server.rs",
    "host/src/editor/hide.rs", "host/src/editor/lock.rs", "host/src/editor/workspace.rs",
    "desktop-shell/src/editor_commands.rs", "desktop-shell/src/editor_commands/view.rs", "desktop-shell/src/editor_view.rs",
  ];
  const unused = new Set(["editor_build_state_unwritten", "editor_build_state", "editor_menu_unset"]);
  const codes = new Set(sources.flatMap((path) => [...read(path).matchAll(/["`](editor_[a-z_]+)["`]/gu)].map((match) => match[1]))
    .filter((code) => !unused.has(code) && !/^editor_(ask|open|place|leave|proxy_)/u.test(code)));
  assert.ok(codes.size > 25, `${codes.size} codes found`);
  const fallback = failure("no_such_code").line;
  const lines = new Map();
  for (const code of [...codes, "project_unknown", "project_folder_missing", "host_connect_failed", "host_unanswered", "exchange_timed_out"]) {
    const { line } = failure(code);
    assert.notEqual(line, fallback, code);
    assert.ok(!lines.has(line), `${code} says what ${lines.get(line)} says`);
    lines.set(line, code);
  }
});
