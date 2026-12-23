import assert from "node:assert/strict";
import { readdirSync } from "node:fs";
import test from "node:test";

const FRONTEND = new URL("../frontend/", import.meta.url);
const T3 = new URL("../../../plugins/t3/", import.meta.url);
const { ACT_DWELL_MS, PULL_MS, createFrame } = await import(new URL("frame.js", FRONTEND).href);
const { PLACES, SLOTS, checkPlaces } = await import(new URL("places.js", FRONTEND).href);
const { keyHints, keyTable } = await import(new URL("keys.js", FRONTEND).href);

class Node {
  constructor(doc, tag) {
    Object.assign(this, { doc, tag, childNodes: [], parentNode: null, className: "", own: "", held: "" });
    this.attrs = new Map();
    this.listeners = new Map();
    this.style = { setProperty() {}, removeProperty() {} };
  }

  get nextSibling() {
    const at = this.parentNode === null ? -1 : this.parentNode.childNodes.indexOf(this);
    return at < 0 ? null : this.parentNode.childNodes[at + 1] ?? null;
  }

  get isConnected() {
    let node = this;
    while (node.parentNode !== null) node = node.parentNode;
    return node === this.doc.body;
  }

  get textContent() { return this.own; }

  set textContent(value) {
    for (const kid of this.childNodes) kid.parentNode = null;
    this.childNodes = [];
    this.own = value;
  }

  set innerHTML(value) { throw new Error(`innerHTML ${value}`); }

  setAttribute(name, value) {
    assert.notEqual(name, "style");
    this.attrs.set(name, value);
  }

  removeAttribute(name) { this.attrs.delete(name); }

  append(...nodes) { for (const node of nodes) this.insertBefore(node, null); }

  insertBefore(node, ref) {
    if (node.parentNode !== null) node.parentNode.removeChild(node);
    const at = ref === null ? this.childNodes.length : this.childNodes.indexOf(ref);
    assert.ok(at >= 0);
    this.childNodes.splice(at, 0, node);
    node.parentNode = this;
    return node;
  }

  removeChild(node) {
    const at = this.childNodes.indexOf(node);
    assert.ok(at >= 0);
    this.childNodes.splice(at, 1);
    node.parentNode = null;
    return node;
  }

  replaceChild(node, old) {
    if (node.parentNode !== null) node.parentNode.removeChild(node);
    const at = this.childNodes.indexOf(old);
    this.childNodes[at] = node;
    old.parentNode = null;
    node.parentNode = this;
    return old;
  }

  get value() { return this.held; }
  set value(next) { this.held = next; }
  focus() { this.doc.activeElement = this; }
  addEventListener(type, run) { this.listeners.set(type, run); }

  click(event = trusted()) {
    assert.ok(this.listeners.has("click"), `${this.tag} listens to click`);
    this.listeners.get("click")(event);
  }
}

const trusted = (extra = {}) => ({ isTrusted: true, preventDefault() {}, ...extra });

function recording() {
  const doc = {
    activeElement: null,
    createElement: (tag) => new Node(doc, tag),
    createElementNS: (ns, tag) => Object.assign(new Node(doc, tag), { ns }),
  };
  doc.body = doc.createElement("body");
  return doc;
}

function walk(node, found = []) {
  found.push(node);
  for (const kid of node.childNodes) walk(kid, found);
  return found;
}

const where = (node, test) => walk(node).filter(test);
const withClass = (node, name) => where(node, (item) => item.className.split(" ").includes(name));
const texts = (node) => walk(node).map((item) => item.own).filter((text) => text !== "");

function keyPress(key, extra = {}) {
  return { isTrusted: true, key, metaKey: false, ctrlKey: false, altKey: false, shiftKey: false,
    prevented: 0, preventDefault() { this.prevented += 1; }, ...extra };
}

const page = (title, extra = []) => ({
  page: {
    root: 0,
    nodes: [
      { component: { kind: "dialog", title }, children: [1, ...extra.map((_, at) => at + 2)] },
      { component: { kind: "text", text: `body of ${title}`, tone: "normal" } },
      ...extra.map((component) => ({ component })),
    ],
  },
  kinds: [],
});

const field = { kind: "field", id: "name", label: "Name", value: "", multiline: false };

function setup({ places = PLACES, hash = "", mac = true, storage = null, session, timers, onLink } = {}) {
  const doc = recording();
  const root = doc.createElement("div");
  doc.body.append(root);
  const workers = [];
  const control = { fail: null };
  const calls = { replaced: [], saved: [] };
  const target = {
    on: new Map(),
    addEventListener(type, run) { this.on.set(type, run); },
    emit(type, event) { this.on.get(type)(event); },
  };
  const location = { hash };
  const frame = createFrame({
    document: doc,
    root,
    target,
    location,
    history: { replaceState: (_state, _title, next) => calls.replaced.push(next) },
    storage: storage ?? { setItem: (name, value) => calls.saved.push([name, value]) },
    start: (name) => {
      if (control.fail === name) throw new Error(`start ${name}`);
      const worker = {
        name, posted: [], ended: 0, onmessage: null, onerror: null, onmessageerror: null,
        postMessage(message) { this.posted.push(structuredClone(message)); },
        terminate() { this.ended += 1; },
        reply(reply) {
          const render = this.posted.filter((message) => message.type === "render").at(-1);
          this.onmessage({ data: { type: "rendered", call: render.call, reply } });
        },
      };
      workers.push(worker);
      return worker;
    },
    timers: timers ?? { set: () => 1, clear() {} },
    onLink,
    modifier: mac ? "Cmd" : "Ctrl",
    places,
    session,
  });
  return { doc, root, workers, calls, target, location, frame, mac, control };
}

const row = (extra) => ({ route: "home", slot: "main", plugin: "alpha", page: "one", label: "One", target: null, ...extra });
const place = (...rows) => Object.freeze(rows.map((entry) => Object.freeze(row(entry))));

test("every table row names a bundled t3 plugin and passes the table check", () => {
  const bundled = readdirSync(T3, { withFileTypes: true }).filter((entry) => entry.isDirectory()).map((entry) => entry.name);
  assert.ok(PLACES.length >= 1);
  for (const entry of PLACES) {
    assert.ok(bundled.includes(entry.plugin), `${entry.plugin} is bundled`);
    assert.ok(SLOTS.includes(entry.slot));
  }
  assert.ok(PLACES.some((entry) => entry.plugin === "keys-help" && entry.slot === "overlay"));
  assert.ok(Object.isFrozen(PLACES) && PLACES.every((entry) => Object.isFrozen(entry)));
  assert.equal(checkPlaces(PLACES), PLACES);
});

test("the table check refuses a row that is not well formed", () => {
  const bad = [
    row({ slot: "side" }), row({ plugin: "Bad Name" }), row({ route: "nowhere" }), row({ label: "" }),
    row({ page: "" }), row({ target: "other" }), row({ extra: 1 }), row({ slot: "tabs", route: "*" }),
    row({ slot: "tabs", route: "home" }),
  ];
  for (const entry of bad) assert.throws(() => checkPlaces([Object.freeze(entry)]), /places invariant/u, JSON.stringify(entry));
  assert.throws(() => checkPlaces([row({}), row({})]), /places invariant/u);
  assert.throws(() => checkPlaces("rows"), /places invariant/u);
});

test("an unknown hash goes Home and the address is rewritten to the Home hash", () => {
  const places = place({}, { route: "project/overview", plugin: "beta", page: "two" });
  const { workers, calls } = setup({ places, hash: "#/nowhere" });
  assert.deepEqual(calls.replaced, ["#/home"]);
  assert.deepEqual(workers.map((worker) => worker.name), ["alpha"]);
  const good = setup({ places, hash: "#/home" });
  assert.deepEqual(good.calls.replaced, []);
});

test("the frame draws Home and Settings links, marks the current route and keeps links as hashes", () => {
  const { root } = setup({ places: place({}), hash: "#/home" });
  const links = where(root, (node) => node.tag === "a");
  assert.deepEqual(links.map((node) => node.own), ["Home", "Settings"]);
  assert.deepEqual(links.map((node) => node.attrs.get("href")), ["#/home", "#/settings/accounts"]);
  assert.equal(links[0].attrs.get("aria-current"), "page");
  assert.equal(links[1].attrs.has("aria-current"), false);
});

test("placed pages go to their slots in table order, one worker per plugin", () => {
  const places = place(
    { slot: "nav", route: "*", plugin: "side", page: "list" },
    { page: "one" }, { plugin: "beta", page: "two" }, { page: "three" },
  );
  const { root, workers } = setup({ places, hash: "#/home" });
  assert.deepEqual(workers.map((worker) => worker.name), ["side", "alpha", "beta"]);
  const main = where(root, (node) => node.tag === "main")[0];
  const nav = withClass(root, "frame-nav-pages")[0];
  assert.equal(main.childNodes.length, 3);
  assert.equal(nav.childNodes.length, 1);
  workers[1].reply(page("Alpha"));
  workers[2].reply(page("Beta"));
  assert.deepEqual(texts(main).filter((text) => text.startsWith("body")), ["body of Alpha", "body of Beta", "body of Alpha"]);
});

test("each placed page draws under its own DOM id scope", () => {
  const places = place({ page: "one" }, { page: "two" });
  const { root, workers } = setup({ places, hash: "#/home" });
  workers[0].reply(page("Same", [field]));
  const ids = where(root, (node) => node.tag === "input").map((node) => node.attrs.get("id"));
  assert.equal(ids.length, 2);
  assert.notEqual(ids[0], ids[1]);
  assert.ok(ids.every((id) => id.endsWith("name")));
});

test("a route change keeps shared pages, swaps the rest and ends a plugin nothing places", () => {
  const places = place(
    { slot: "nav", route: "*", plugin: "side", page: "list" },
    { route: "home", plugin: "alpha" },
    { route: "project/overview", plugin: "beta", page: "ov" },
    { slot: "tabs", route: "project/overview", plugin: "beta", page: "ov", label: "Overview" },
    { slot: "tabs", route: "project/ghost", plugin: "beta", page: "gh", label: "Ghost" },
  );
  const { root, workers, location, target } = setup({ places, hash: "#/home" });
  const navPage = withClass(root, "frame-nav-pages")[0].childNodes[0];
  assert.equal(withClass(root, "frame-tabs")[0].childNodes.length, 0);
  location.hash = "#/project/p1/overview";
  target.emit("hashchange", {});
  assert.equal(withClass(root, "frame-nav-pages")[0].childNodes[0], navPage);
  assert.equal(workers.find((worker) => worker.name === "alpha").ended, 1);
  assert.equal(workers.find((worker) => worker.name === "side").ended, 0);
  assert.deepEqual(workers.map((worker) => worker.name), ["side", "alpha", "beta"]);
  const tabs = withClass(root, "frame-tabs")[0].childNodes;
  assert.deepEqual(tabs.map((node) => node.own), ["Overview"]);
  assert.equal(tabs[0].attrs.get("href"), "#/project/p1/overview");
  assert.equal(tabs[0].attrs.get("aria-current"), "page");
});

test("Cmd+/ opens keys-help as an overlay with the frame's keys, Close, and focus moved in", () => {
  const { doc, root, workers, frame, target } = setup({ hash: "#/home" });
  const opener = doc.createElement("button");
  root.append(opener);
  opener.focus();
  const slash = keyPress("/", { metaKey: true });
  target.emit("keydown", slash);
  assert.equal(slash.prevented, 1);
  assert.deepEqual(workers.map((worker) => worker.name), ["keys-help"]);
  const render = workers[0].posted[0];
  assert.equal(render.type, "render");
  assert.deepEqual(render.input.keys, keyHints(keyTable(true), "Cmd"));
  assert.equal(render.input.modifier, "Cmd");
  workers[0].reply(page("Keyboard shortcuts"));
  const layer = withClass(root, "overlay-layer")[0];
  assert.ok(texts(layer).includes("body of Keyboard shortcuts"));
  const close = where(layer, (node) => node.tag === "button" && node.own === "Close")[0];
  assert.ok(close !== undefined);
  assert.equal(doc.activeElement, close);
  assert.equal(withClass(root, "frame")[0].attrs.has("inert"), true);
  target.emit("keydown", keyPress("/", { metaKey: true }));
  assert.equal(workers.length, 1);
  assert.equal(layer.childNodes.length, 1);
  assert.equal(typeof frame.feed, "function");
});

test("Ctrl+/ opens it off a Mac and Cmd+/ does not", () => {
  const { workers, target } = setup({ hash: "#/home", mac: false });
  target.emit("keydown", keyPress("/", { metaKey: true }));
  assert.equal(workers.length, 0);
  target.emit("keydown", keyPress("/", { ctrlKey: true }));
  assert.equal(workers.length, 1);
  assert.deepEqual(workers[0].posted[0].input.keys.map((hint) => hint.keys), ["Ctrl+/", "Esc"]);
});

test("Esc closes the top overlay, ends its worker and restores focus; a second Esc is not consumed", () => {
  const { doc, root, workers, target } = setup({ hash: "#/home" });
  const opener = doc.createElement("button");
  root.append(opener);
  opener.focus();
  target.emit("keydown", keyPress("/", { metaKey: true }));
  workers[0].reply(page("Keyboard shortcuts"));
  const esc = keyPress("Escape");
  target.emit("keydown", esc);
  assert.equal(esc.prevented, 1);
  assert.equal(workers[0].ended, 1);
  assert.equal(withClass(root, "overlay-layer")[0].childNodes.length, 0);
  assert.equal(doc.activeElement, opener);
  assert.equal(withClass(root, "frame")[0].attrs.has("inert"), false);
  const again = keyPress("Escape");
  target.emit("keydown", again);
  assert.equal(again.prevented, 0);
});

test("the Close button closes only on a trusted click, and an untrusted key does nothing", () => {
  const { root, workers, target } = setup({ hash: "#/home" });
  target.emit("keydown", keyPress("/", { metaKey: true, isTrusted: false }));
  assert.equal(workers.length, 0);
  target.emit("keydown", keyPress("/", { metaKey: true }));
  const layer = withClass(root, "overlay-layer")[0];
  const close = where(layer, (node) => node.own === "Close")[0];
  close.click(trusted({ isTrusted: false }));
  assert.equal(layer.childNodes.length, 1);
  target.emit("keydown", keyPress("Escape", { isTrusted: false }));
  assert.equal(layer.childNodes.length, 1);
  close.click();
  assert.equal(layer.childNodes.length, 0);
  assert.equal(workers[0].ended, 1);
});

test("a stacked overlay makes the lower one inert and Esc closes the top one first", () => {
  const places = place(
    { slot: "overlay", route: "*", plugin: "keys-help", page: "keys-help", label: "Keys" },
    { slot: "overlay", route: "*", plugin: "gamma", page: "sheet", label: "Sheet" },
  );
  const { root, workers, target, frame } = setup({ places, hash: "#/home" });
  assert.equal(frame.open("keys-help", "keys-help"), true);
  assert.equal(frame.open("gamma", "sheet"), true);
  const layer = withClass(root, "overlay-layer")[0];
  assert.equal(layer.childNodes.length, 2);
  assert.equal(layer.childNodes[0].attrs.has("inert"), true);
  assert.equal(layer.childNodes[1].attrs.has("inert"), false);
  target.emit("keydown", keyPress("Escape"));
  assert.equal(workers.find((worker) => worker.name === "gamma").ended, 1);
  assert.equal(workers.find((worker) => worker.name === "keys-help").ended, 0);
  assert.equal(layer.childNodes[0].attrs.has("inert"), false);
  assert.equal(frame.open("nobody", "none"), false);
});

test("feed redraws only the plugins whose pages named a kind, and a busy one redraws after it settles", () => {
  const places = place({ plugin: "alpha", page: "a" }, { plugin: "beta", page: "b" });
  const { workers, frame } = setup({ places, hash: "#/home" });
  const [alpha, beta] = workers;
  alpha.reply({ ...page("A"), kinds: ["runs", "agents"] });
  beta.reply({ ...page("B"), kinds: ["usage"] });
  const rendersOf = (worker) => worker.posted.filter((message) => message.type === "render").length;
  assert.deepEqual([rendersOf(alpha), rendersOf(beta)], [1, 1]);
  assert.equal(frame.feed(["usage"]), 1);
  assert.deepEqual([rendersOf(alpha), rendersOf(beta)], [1, 2]);
  assert.equal(frame.feed(["nothing", "else"]), 0);
  assert.deepEqual([rendersOf(alpha), rendersOf(beta)], [1, 2]);
  assert.equal(frame.feed(["usage"]), 0);
  assert.equal(rendersOf(beta), 2);
  beta.reply({ ...page("B2"), kinds: ["usage"] });
  assert.equal(rendersOf(beta), 3);
  assert.equal(frame.feed(["runs"]), 1);
  assert.equal(rendersOf(alpha), 2);
  assert.throws(() => frame.feed("runs"), /frame invariant/u);
  assert.throws(() => frame.feed([1]), /frame invariant/u);
});

test("a stopped plugin shows its load error and Try again starts a fresh worker", () => {
  const { root, workers } = setup({ places: place({}), hash: "#/home" });
  workers[0].onerror();
  assert.equal(workers[0].ended, 1);
  const again = where(root, (node) => node.own === "Try again")[0];
  assert.ok(again !== undefined);
  again.click();
  assert.equal(workers.length, 2);
  assert.equal(workers[1].name, "alpha");
  workers[1].reply(page("Back"));
  assert.ok(texts(root).includes("body of Back"));
});

test("S154: each project route writes the last project and nothing else does", () => {
  const places = place({ route: "project/overview", plugin: "beta" });
  const { calls, location, target } = setup({ places, hash: "#/home" });
  assert.deepEqual(calls.saved, []);
  location.hash = "#/project/p1/overview";
  target.emit("hashchange", {});
  location.hash = "#/project/p2/agents";
  target.emit("hashchange", {});
  location.hash = "#/settings/pools";
  target.emit("hashchange", {});
  location.hash = `#/project/${"x".repeat(257)}/overview`;
  target.emit("hashchange", {});
  assert.deepEqual(calls.saved, [["crazyagent.last-project", "p1"], ["crazyagent.last-project", "p2"]]);
});

test("S154: a storage that throws never breaks the route", () => {
  const storage = { setItem() { throw new Error("full"); } };
  const { root, location, target } = setup({ places: place({ route: "project/overview" }), hash: "#/home", storage });
  location.hash = "#/project/p1/overview";
  target.emit("hashchange", {});
  assert.ok(withClass(root, "frame-main")[0] !== undefined);
});

test("the frame names no markup writer and sets no style attribute", async () => {
  const { readFileSync } = await import("node:fs");
  for (const name of ["frame.js", "places.js", "route.js", "keys.js"]) {
    const text = readFileSync(new URL(name, FRONTEND), "utf8");
    for (const banned of ["innerHTML", "outerHTML", "insertAdjacentHTML", "setAttribute(\"style\"", "cssText", "document.write"]) {
      assert.ok(!text.includes(banned), `${name} uses ${banned}`);
    }
  }
});

const GO = { kind: "button", label: "Go", action: { id: "act:go", inputs: [] } };
const rendersOf = (worker) => worker.posted.filter((message) => message.type === "render").length;
const actsOf = (worker) => worker.posted.filter((message) => message.type === "act");

test("a feed that arrives during an act redraws once when the act settles, and a second submit is dropped", () => {
  const { root, workers, frame } = setup({ places: place({}), hash: "#/home" });
  const [alpha] = workers;
  alpha.reply({ ...page("A", [GO]), kinds: ["runs"] });
  const go = where(root, (node) => node.tag === "button" && node.own === "Go")[0];
  go.click();
  assert.equal(actsOf(alpha).length, 1);
  assert.equal(frame.feed(["runs"]), 0);
  go.click();
  assert.equal(actsOf(alpha).length, 1);
  alpha.onmessage({ data: { type: "acted", call: actsOf(alpha)[0].call } });
  assert.equal(rendersOf(alpha), 2);
  alpha.reply({ ...page("A2", [GO]), kinds: ["runs"] });
  assert.equal(rendersOf(alpha), 2);
  assert.equal(actsOf(alpha).length, 1);
});

test("an act that settles with nothing fed starts no render, and a failed act stops the plugin without one", () => {
  const { root, workers, frame } = setup({ places: place({}), hash: "#/home" });
  const [alpha] = workers;
  alpha.reply({ ...page("A", [GO]), kinds: ["runs"] });
  const go = () => where(root, (node) => node.tag === "button" && node.own === "Go")[0];
  go().click();
  alpha.onmessage({ data: { type: "acted", call: actsOf(alpha)[0].call } });
  assert.equal(rendersOf(alpha), 1);
  go().click();
  assert.equal(frame.feed(["runs"]), 0);
  alpha.onmessage({ data: { type: "failed", call: actsOf(alpha)[1].call } });
  assert.equal(rendersOf(alpha), 1);
  assert.equal(alpha.ended, 1);
  assert.ok(texts(root).some((text) => text.includes("stopped")));
});

test("an overlay that fails to open leaves no backdrop, no inert shell and no started plugin, and reports the error", () => {
  const places = place({ slot: "overlay", route: "*", plugin: "gamma", page: "sheet", label: "Sheet" });
  const { root, workers, frame, control } = setup({ places, hash: "#/home" });
  const layer = withClass(root, "overlay-layer")[0];
  control.fail = "gamma";
  assert.throws(() => frame.open("gamma", "sheet"), /start gamma/u);
  assert.equal(layer.childNodes.length, 0);
  assert.equal(withClass(root, "frame")[0].attrs.has("inert"), false);
  control.fail = null;
  assert.equal(frame.open("gamma", "sheet"), true);
  assert.equal(layer.childNodes.length, 1);
  assert.equal(workers.length, 1);
  assert.equal(frame.close(), true);
  assert.equal(layer.childNodes.length, 0);
});

test("focus goes to the main region when the opener is gone and when a focused nav link is rebuilt", () => {
  const { doc, root, workers, frame, target, location } = setup({ hash: "#/home" });
  const main = withClass(root, "frame-main")[0];
  assert.equal(main.attrs.get("tabindex"), "-1");
  const opener = doc.createElement("button");
  root.append(opener);
  opener.focus();
  frame.open("keys-help", "keys-help");
  workers[0].reply(page("Keys"));
  root.removeChild(opener);
  frame.close();
  assert.equal(doc.activeElement, main);
  doc.activeElement = null;
  location.hash = "#/settings/accounts";
  target.emit("hashchange", {});
  assert.equal(doc.activeElement, null);
  where(root, (node) => node.tag === "a" && node.own === "Home")[0].focus();
  location.hash = "#/home";
  target.emit("hashchange", {});
  assert.equal(doc.activeElement, main);
});

test("a plugin's session is closed on release, only its waiting calls on a stop, and a retry keeps it", () => {
  const closed = [];
  const session = { answer: async () => ({ reply: {}, uncertain: false }), close: (...args) => closed.push(args) };
  const { workers, frame, location } = setup({ places: place({}), hash: "#/home", session });
  workers[0].onmessage({ data: { type: "failed", call: 0 } });
  assert.deepEqual(closed, [["alpha", false]]);
  location.hash = "#/settings/accounts";
  frame.go(location.hash);
  assert.deepEqual(closed, [["alpha", false], ["alpha", true]]);
});

test("a plugin's host call is answered under its own name", async () => {
  const asked = [];
  const session = {
    answer: async (plugin, phase, call) => (asked.push([plugin, phase, call.capability]), { reply: { ok: 1 }, uncertain: false }),
    close() {},
  };
  const { workers } = setup({ places: place({}), hash: "#/home", session });
  workers[0].onmessage({ data: { type: "host_call", id: 0, call: 0, capability: "a.b", input: {} } });
  await new Promise((resolve) => setImmediate(resolve));
  assert.deepEqual(asked, [["alpha", "render", "a.b"]]);
  assert.deepEqual(workers[0].posted.at(-1), { type: "host_reply", id: 0, reply: { ok: 1 } });
});

function clock() {
  const armed = [];
  return {
    set: (run, ms) => armed.push({ run, ms, live: true }) - 1,
    clear: (at) => { if (armed[at]) armed[at].live = false; },
    fire(ms) {
      const due = armed.filter((timer) => timer.live && timer.ms === ms);
      for (const timer of due) timer.live = false;
      return Promise.all(due.map((timer) => timer.run()));
    },
    waiting: (ms) => armed.filter((timer) => timer.live && timer.ms === ms).length,
  };
}

function fed(pulls) {
  const timers = clock();
  const links = [];
  const watched = [];
  const session = {
    answer: async () => ({ reply: {}, uncertain: false }),
    close() {},
    pull: async (watches) => {
      watched.push(structuredClone(watches));
      return pulls.shift() ?? { link: { state: "connected" }, kinds: [], refused: [] };
    },
  };
  return { timers, links, watched, session, onLink: (link) => links.push(link.state) };
}

test("the feed pulls what placed plugins watch, one pull at a time, and draws what it names", async () => {
  let release;
  const env = fed([]);
  env.session.pull = (watches) => {
    env.watched.push(structuredClone(watches));
    return new Promise((resolve) => { release = resolve; });
  };
  const { workers } = setup({ places: place({}), hash: "#/home", ...env });
  workers[0].reply({ ...page("A"), kinds: ["wf.Ran"] });
  const pulling = env.timers.fire(PULL_MS);
  assert.equal(env.timers.waiting(PULL_MS), 0, "no second pull is armed while one runs");
  assert.equal(rendersOf(workers[0]), 1, "a render followed by a pull starts nothing by itself");
  release({ link: { state: "connected" }, kinds: ["wf.Ran"], refused: [] });
  await pulling;
  assert.deepEqual(env.watched, [[{ plugin: "alpha", kinds: ["wf.Ran"] }]]);
  assert.equal(rendersOf(workers[0]), 2);
  assert.deepEqual(env.links, ["connected"]);
  assert.equal(env.timers.waiting(PULL_MS), 1);
});

test("a plugin the host refuses to feed says so on its page, until a pull no longer names it", async () => {
  const refused = { link: { state: "connected" }, kinds: [], refused: [{ plugin: "alpha" }] };
  const env = fed([refused]);
  const { root, workers } = setup({ places: place({}), hash: "#/home", ...env });
  workers[0].reply({ ...page("A"), kinds: ["wf.Ran"] });
  const note = () => withClass(root, "frame-error")[0].textContent;
  await env.timers.fire(PULL_MS);
  assert.equal(note(), "This page will not update by itself.");
  await env.timers.fire(PULL_MS);
  assert.equal(note(), "");
});

test("an act just after the draw that follows the page's own act is dropped, and one after a feed draw is taken", async () => {
  const env = fed([]);
  const { root, workers, frame } = setup({ places: place({}), hash: "#/home", ...env });
  const [alpha] = workers;
  const go = () => where(root, (node) => node.tag === "button" && node.own === "Go")[0].click();
  const draw = () => alpha.reply({ ...page("A", [GO]), kinds: ["wf.Ran"] });
  draw();
  frame.feed(["wf.Ran"]);
  draw();
  go();
  assert.equal(actsOf(alpha).length, 1, "a feed draw arms nothing");
  alpha.onmessage({ data: { type: "acted", call: actsOf(alpha)[0].call } });
  frame.feed(["wf.Ran"]);
  draw();
  go();
  assert.equal(actsOf(alpha).length, 1);
  await env.timers.fire(ACT_DWELL_MS);
  go();
  assert.equal(actsOf(alpha).length, 2);
});
