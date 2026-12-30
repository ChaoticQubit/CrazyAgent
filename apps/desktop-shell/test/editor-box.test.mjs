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
  const editor = createEditorBox({ window, document, invoke });
  const app = {
    editor,
    calls,
    frame,
    hash: () => window.location.hash,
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
    async second() { intervals.get(1000)?.(); await frame(); },
    text: () => (box === null ? "" : box.node.textContent),
    progress: () => all(box.node).find((node) => node.tagName === "PROGRESS" && !node.hidden),
    retry: () => app.button("editor-status"),
    seats: () => all(box.node).find((node) => node.className === "editor-seats"),
    button(place) {
      const held = all(box.node).find((node) => node.className === place);
      return held === undefined || held.hidden ? undefined : all(held).find((node) => node.tagName === "BUTTON" && !node.hidden);
    },
    named: (label) => all(box.node).filter((node) => node.className !== "editor-seats")
      .find((node) => node.tagName === "BUTTON" && node.textContent === label && !node.hidden),
    away: () => all(box.node).find((node) => node.className === "editor-away" && !node.hidden)?.textContent ?? "",
    async tap(label, trusted = true) { app.named(label).press(trusted); await settle(); await frame(); },
    notice: () => all(box.node).find((node) => node.className === "editor-bar")?.textContent ?? "",
  };
  return app;
}

const IN_TAB = { lost: false, apart: false };
const LOST = { lost: true, apart: false };

/** A host whose `editor_ask` state is taken from a list, the last one repeated. */
function states(list, extra = {}) {
  let at = 0;
  return async (command, args) => {
    if (Object.hasOwn(extra, command)) return extra[command](args);
    if (command === "editor_place") return IN_TAB;
    if (command !== "editor_ask") return null;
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

test("a view that is gone is opened again, with word that unsaved text may be gone", async () => {
  const answers = [];
  const app = rig(states([READY], { editor_place: () => {
    const answer = answers.shift() ?? IN_TAB;
    if (typeof answer === "string") throw answer;
    return answer;
  } }));
  const opens = () => app.names().filter((name) => name === "open").length;
  await app.show();
  await app.frame();
  assert.doesNotMatch(app.notice(), /not saved/u);
  answers.push("editor_view_missing", LOST);
  await app.second();
  await app.frame();
  await app.frame();
  assert.equal(opens(), 2);
  assert.match(app.notice(), /not saved/u);
  await app.second();
  assert.match(app.notice(), /not saved/u, "it stays until the owner leaves the tab");
  assert.equal(opens(), 2);
});

test("an editor whose page stopped twice says so and offers one more try", async () => {
  let crashed = true;
  const app = rig(states([READY], { editor_place: () => { if (crashed) throw "editor_view_crashed"; return LOST; } }));
  await app.show();
  await app.frame();
  assert.match(app.text(), /stopped working/u);
  crashed = false;
  app.retry().press();
  await settle();
  await app.frame();
  assert.equal(app.names().at(-1), "place");
  assert.equal(app.retry(), undefined);
});

test("the owner closes the editor, and it stays closed until it is opened", async () => {
  let keep = true;
  const app = rig(states([READY], { editor_ask: ({ action }) => (action === "close" ? { running: keep } : READY) }));
  await app.show();
  await app.frame();
  const close = app.named("Close editor");
  assert.equal(close.textContent, "Close editor");
  close.press(false);
  await settle();
  assert.ok(!app.names().includes("close"), "a press made by a script does nothing");
  close.press();
  await settle();
  await app.frame();
  assert.ok(app.button("editor-bar"), "an editor the owner kept is still there");
  keep = false;
  close.press();
  await settle();
  await app.second();
  assert.match(app.text(), /The editor is closed\./u);
  assert.equal(app.button("editor-bar"), undefined);
  const before = app.names().length;
  await app.second();
  assert.equal(app.names().length, before, "a closed editor asks nothing");
  assert.equal(app.retry().textContent, "Open the editor");
  app.retry().press();
  await settle();
  await app.frame();
  assert.ok(app.names().slice(before).includes("open"));
  assert.equal(app.names().at(-1), "place");
});

test("a place that was under way does not open the editor that is being closed", async () => {
  let refuse;
  let closed;
  let slow = false;
  const app = rig(states([READY], {
    editor_ask: ({ action }) => (action === "close" ? new Promise((done) => { closed = done; }) : READY),
    editor_place: () => (slow ? new Promise((_, no) => { refuse = no; }) : IN_TAB),
  }));
  await app.show();
  await app.frame();
  slow = true;
  await app.second();
  app.named("Close editor").press();
  await settle();
  refuse("editor_view_missing");
  await settle();
  closed({ running: false });
  await settle();
  await app.frame();
  assert.equal(app.names().filter((name) => name === "open").length, 1);
  assert.match(app.text(), /The editor is closed\./u);
});

test("an editor is opened only after the last one was left", async () => {
  let left;
  const app = rig(states([READY], { editor_leave: () => new Promise((done) => { left = done; }) }));
  await app.show("p1");
  await app.frame();
  await app.show("p2");
  await app.frame();
  const opened = () => app.calls.filter(([command]) => command === "editor_open").map(([, args]) => args.project);
  assert.deepEqual(opened(), ["p1"]);
  left(null);
  await settle();
  assert.deepEqual(opened(), ["p1", "p2"]);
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

/** A host whose editor is in its tab or in a window of its own, as the page asks. */
function movable(refused = () => null) {
  const at = { apart: false };
  const host = states([READY], {
    editor_place: () => ({ lost: false, apart: at.apart }),
    editor_window: ({ apart }) => {
      if (refused() !== null) throw refused();
      at.apart = apart;
      return null;
    },
  });
  return { at, host };
}

test("the editor moves to its own window, and the tab says so and offers it back", async () => {
  const { host } = movable();
  const app = rig(host);
  await app.show();
  await app.frame();
  assert.equal(app.away(), "");
  await app.tap("Open in its own window", false);
  assert.ok(!app.names().includes("window"), "a press made by a script does nothing");
  await app.tap("Open in its own window");
  assert.deepEqual(app.calls.find(([command]) => command === "editor_window")[1], { project: "p1", apart: true });
  assert.match(app.away(), /The editor is in its own window\./u);
  assert.equal(app.named("Open in its own window"), undefined);
  assert.ok(app.named("Close editor"), "it can still be closed from here");
  await app.tap("Bring it forward");
  assert.deepEqual(app.calls.filter(([command]) => command === "editor_window").map(([, { apart }]) => apart), [true, true]);
  await app.tap("Show it here");
  assert.equal(app.away(), "");
  assert.ok(app.named("Open in its own window"));
  assert.equal(app.names().filter((name) => name === "open").length, 1, "nothing is opened again");
});

test("the box stays told of while the editor is away, so that it can return to it", async () => {
  const { at, host } = movable();
  const app = rig(host);
  await app.show();
  await app.frame();
  await app.tap("Open in its own window");
  const places = () => app.calls.filter(([command]) => command === "editor_place");
  const before = places().length;
  await app.sheet(true);
  assert.equal(places().at(-1)[1].covered, true);
  await app.sheet(false);
  await app.second();
  assert.ok(places().length >= before + 2);
  assert.deepEqual(places().at(-1)[1], { project: "p1", rect: [10, 100, 600, 400], viewport: 800, covered: false });
  at.apart = false;
  await app.second();
  assert.equal(app.away(), "", "a window the owner closed is noticed");
});

test("a window that cannot open says so and leaves the editor in the tab", async () => {
  let code = "editor_apart_failed";
  const { host } = movable(() => code);
  const app = rig(host);
  await app.show();
  await app.frame();
  await app.tap("Open in its own window");
  assert.match(app.notice(), /could not open in its own window/u);
  assert.equal(app.away(), "");
  code = null;
  await app.tap("Open in its own window");
  assert.doesNotMatch(app.notice(), /could not/u);
  code = "editor_apart_hidden";
  await app.tap("Bring it forward");
  assert.match(app.notice(), /could not be brought forward/u);
  assert.notEqual(app.away(), "");
});

test("an editor that is closed or fails while it is away leaves no word of a window", async () => {
  const { host } = movable();
  const app = rig(async (command, args) => (args?.action === "close" ? { running: false } : host(command, args)));
  await app.show();
  await app.frame();
  await app.tap("Open in its own window");
  await app.tap("Close editor");
  assert.match(app.text(), /The editor is closed\./u);
  assert.equal(app.away(), "");
});

test("an editor that was open shows on the way back with no question first", async () => {
  let finish = null;
  let slow = false;
  const app = rig(states([READY], { editor_open: () => (slow ? new Promise((done) => { finish = done; }) : null) }));
  await app.show();
  await app.frame();
  await app.leave();
  const before = app.names().length;
  await app.show();
  assert.deepEqual(app.names().slice(before), ["open", "place"]);
  assert.equal(app.progress(), undefined);
  await app.leave();
  slow = true;
  await app.show();
  assert.doesNotMatch(app.text(), /Starting the editor/u, "a short wait says nothing");
  await app.wait();
  assert.match(app.text(), /Starting the editor/u, "a long one does");
  finish(null);
  await settle();
  assert.equal(app.names().at(-1), "place");
  assert.equal(app.progress(), undefined);
});

test("a full house names the open editors and closes the one the owner picks", async () => {
  let full = true;
  let kept = true;
  const app = rig(states([READY], {
    editor_open: () => { if (full) throw "editor_servers_full"; return null; },
    editor_ask: ({ project, action }) => {
      if (action === "seats") return { open: [{ project: "p2", name: "Beta" }, { project: "p3", name: "Gamma" }] };
      if (action !== "close") return READY;
      full = kept;
      return { running: kept && project !== "" };
    },
  }));
  await app.show();
  await app.frame();
  assert.match(app.text(), /Close one of them to open this one\./u);
  const seats = () => all(app.seats()).filter((node) => node.tagName === "BUTTON");
  assert.deepEqual(seats().map((node) => node.textContent), ["Close Beta", "Close Gamma"]);
  const closes = () => app.calls.filter(([, args]) => args?.action === "close").map(([, args]) => args.project);
  seats()[0].press(false);
  await settle();
  assert.deepEqual(closes(), [], "a press made by a script does nothing");
  seats()[0].press();
  await settle();
  assert.equal(seats().length, 2, "an editor the owner kept is still named");
  kept = false;
  seats()[1].press();
  await settle();
  await app.frame();
  assert.deepEqual(closes(), ["p2", "p3"]);
  assert.equal(app.names().at(-1), "place");
  assert.equal(app.seats().hidden, true);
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
    "host/src/editor.rs", "host/src/editor/build.rs", "host/src/editor/serve.rs", "host/src/editor/bridge/asks.rs", "host/src/editor/bridge/files.rs", "host/src/editor/builtin.rs", "host/src/editor/server.rs",
    "host/src/editor/hide.rs", "host/src/editor/lock.rs", "host/src/editor/workspace.rs",
    "desktop-shell/src/editor_commands.rs", "desktop-shell/src/editor_commands/view.rs", "desktop-shell/src/editor_commands/keeper.rs", "desktop-shell/src/editor_view.rs",
  ];
  const unused = new Set(["editor_build_state_unwritten", "editor_build_state", "editor_menu_unset"]);
  const codes = new Set(sources.flatMap((path) => [...read(path).matchAll(/["`](editor_[a-z_]+)["`]/gu)].map((match) => match[1]))
    .filter((code) => !unused.has(code) && !/^editor_(ask|open|place|leave|window$|proxy_)/u.test(code)));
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

test("a caller is told when the editor is open, and at once when it already is", async () => {
  const app = rig(states([READY]));
  const first = app.editor.until("p1");
  await app.show();
  assert.deepEqual(await first, { open: true });
  assert.deepEqual(await app.editor.until("p1"), { open: true });
});

test("a caller is told why the editor did not open, or that the owner left", async () => {
  const failed = rig(states([READY], { editor_open: () => { throw "editor_server_start_failed"; } }));
  const why = failed.editor.until("p1");
  await failed.show();
  assert.deepEqual(await why, { code: "editor_server_start_failed" });
  const left = rig(states([{ state: "downloading", bytes: 1, total: 2 }]));
  const gone = left.editor.until("p1");
  await left.show();
  await left.leave();
  assert.deepEqual(await gone, { left: true });
  const replaced = rig(states([READY]));
  const older = replaced.editor.until("p2");
  const newer = replaced.editor.until("p1");
  assert.deepEqual(await older, { left: true });
  await replaced.show();
  assert.deepEqual(await newer, { open: true });
});

test("words about a waiting run stand on the tab while it starts and after it opens", async () => {
  const app = rig(states([READY]));
  let pressed = 0;
  app.editor.tell("p1", "It runs once the editor is open.");
  await app.show();
  assert.match(app.text(), /It runs once the editor is open\./u);
  app.editor.tell("p1", "The command was not run.", { label: "Run it elsewhere", run: () => { pressed += 1; } });
  app.button("editor-asked").press();
  app.button("editor-asked").press(false);
  assert.equal(pressed, 1);
  app.editor.tell("p2", "for another project");
  assert.doesNotMatch(app.text(), /another project/u);
  await app.leave();
  await app.show();
  assert.doesNotMatch(app.text(), /was not run/u);
});

test("the editor's button for the Changes page opens that project's page, once", async () => {
  let wanted = false;
  const app = rig(states([READY], {
    editor_ask: ({ action }) => {
      if (action !== "page") return READY;
      const told = { changes: wanted, project: "p2" };
      wanted = false;
      return told;
    },
  }));
  await app.show();
  await app.second();
  assert.equal(app.hash(), "#/project/p1/ide");
  wanted = true;
  await app.second();
  assert.equal(app.hash(), "#/project/p1/changes");
});

test("a host that cannot say whether the page is asked for changes nothing", async () => {
  const app = rig(states([READY], {
    editor_ask: ({ action }) => {
      if (action === "page") throw "editor_not_open";
      return READY;
    },
  }));
  await app.show();
  await app.second();
  await app.second();
  assert.equal(app.hash(), "#/project/p1/ide");
  assert.ok(app.names().filter((name) => name === "page").length >= 2);
  assert.ok(app.named("Close editor"), "the editor still shows");
});
