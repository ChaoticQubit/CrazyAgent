import assert from "node:assert/strict";
import { test } from "node:test";

const { createEditorBox } = await import("../frontend/editor-box.js");

const settle = async () => {
  for (let turn = 0; turn < 8; turn += 1) await new Promise((done) => setImmediate(done));
};

function element(tag) {
  const attributes = {};
  return {
    tagName: tag.toUpperCase(),
    hidden: false,
    isConnected: true,
    style: {},
    kids: [],
    textContent: "",
    setAttribute(name, value) { attributes[name] = String(value); },
    removeAttribute(name) { delete attributes[name]; },
    getAttribute(name) { return attributes[name] ?? null; },
    append(...nodes) { this.kids.push(...nodes); },
    addEventListener() {},
    getBoundingClientRect: () => ({ left: 10, top: 100, width: 600, height: 400 }),
    contains: () => false,
  };
}

/** A tab that changes without a frame ever being given unless `frame` is called. `host` answers
 * each command. */
function rig(host = () => null) {
  const calls = [];
  const listeners = [];
  let observed = () => {};
  let frames = [];
  let box = null;
  let sheet = false;
  const window = {
    location: { hash: "#/project/p1/agents" },
    innerHeight: 800,
    MutationObserver: class {
      constructor(run) { observed = run; }
      observe() {}
    },
    requestAnimationFrame: (run) => frames.push(run),
    addEventListener: (name, run) => { if (name === "hashchange") listeners.push(run); },
    setInterval() {},
    setTimeout() {},
  };
  const screen = () => box.kids.find((node) => node.className === "editor-screen");
  const document = {
    hidden: false,
    body: element("body"),
    createElement: element,
    querySelector(selector) {
      if (selector.includes("aria-modal")) return sheet ? {} : null;
      return selector.includes("editor-box") ? box : null;
    },
    querySelectorAll: () => [],
    elementFromPoint: () => screen(),
  };
  createEditorBox({
    window,
    document,
    invoke: async (command, args) => {
      calls.push([command, args]);
      const answer = await host(command, args);
      if (answer !== null && answer !== undefined) return answer;
      if (command === "editor_place") return { lost: false, apart: false };
      return command === "editor_ask" ? { state: "ready" } : null;
    },
  });
  const tab = {
    calls,
    names: () => calls.map(([command]) => command.replace("editor_", "")),
    async frame() {
      const due = frames;
      frames = [];
      for (const run of due) run();
      await settle();
    },
    async hash(hash) {
      window.location.hash = hash;
      for (const run of listeners) run();
      await settle();
    },
    async draw() {
      box = element("section");
      box.setAttribute("data-run", "p1");
      observed();
      await settle();
    },
    async clear() {
      box.isConnected = false;
      box = null;
      observed();
      await settle();
    },
    async enter() {
      await tab.hash("#/project/p1/ide");
      await tab.draw();
    },
    async leave() {
      await tab.hash("#/project/p1/agents");
    },
    cover() { sheet = true; },
  };
  return tab;
}

/** A tab whose editor was shown once and then left, with the record emptied. */
async function loaded(host) {
  const tab = rig(host);
  await tab.enter();
  await tab.frame();
  await tab.leave();
  await tab.clear();
  await tab.frame();
  tab.calls.length = 0;
  return tab;
}

test("a return to a loaded editor's tab places it with no frame", async () => {
  const tab = await loaded();
  await tab.enter();
  assert.deepEqual(tab.names(), ["open", "place"]);
  assert.deepEqual(tab.calls.at(-1)[1], { project: "p1", rect: [10, 100, 600, 400], viewport: 800, covered: false });
});

test("leaving the tab hides the editor with no frame", async () => {
  const tab = await loaded();
  await tab.enter();
  tab.calls.length = 0;
  await tab.leave();
  assert.deepEqual(tab.names(), ["leave"]);
});

test("a tab left before the editor answers gets nothing placed over the next page", async () => {
  let finish;
  let held = false;
  const tab = await loaded((command) => (held && command === "editor_open" ? new Promise((done) => { finish = done; }) : null));
  held = true;
  await tab.enter();
  await tab.leave();
  finish(null);
  await settle();
  await tab.frame();
  assert.deepEqual(tab.names(), ["open", "leave"]);
});

test("a return under a sheet places the editor covered", async () => {
  const tab = await loaded();
  tab.cover();
  await tab.enter();
  assert.equal(tab.calls.at(-1)[1].covered, true);
});

test("a return the shell refuses places nothing", async () => {
  let refused = false;
  const tab = await loaded((command) => {
    if (refused && command === "editor_open") throw "editor_view_failed";
    return null;
  });
  refused = true;
  await tab.enter();
  await tab.frame();
  assert.ok(!tab.names().includes("place"));
});

test("a page drawn again on the same tab does not hide the editor before a frame", async () => {
  const tab = await loaded();
  await tab.enter();
  tab.calls.length = 0;
  await tab.clear();
  assert.deepEqual(tab.names(), []);
});
