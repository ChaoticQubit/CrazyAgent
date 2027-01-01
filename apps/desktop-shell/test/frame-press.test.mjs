import assert from "node:assert/strict";
import test from "node:test";

import { ACT_DWELL_MS, FRONTEND, GO, actsOf, place, rendersOf, setup, texts, where } from "./frame-support.mjs";

const { POINTER_MS_MAX } = await import(new URL("press.js", FRONTEND).href);

const FEED = ["runs"];
const go = (extra = {}) => ({ ...GO, ...extra });
const name = (value) => ({ kind: "field", id: "name", label: "Name", value, multiline: false });
const said = (text) => ({ kind: "text", text, tone: "normal" });
const SAVE = { kind: "button", label: "Save", action: { id: "save", inputs: ["name"] } };

/** A drawn page of parts in a column, a part being a component or one with its children. */
function reply(...parts) {
  const nodes = [{ component: { kind: "stack", direction: "column", gap: 2 }, children: [] }];
  const add = (part, parent) => {
    const [component, ...kids] = [part].flat();
    const at = nodes.push({ component }) - 1;
    nodes[parent].children = [...(nodes[parent].children ?? []), at];
    for (const kid of kids) add(kid, at);
  };
  for (const part of parts) add(part, 0);
  return { page: { root: 0, nodes }, kinds: FEED };
}

/** A frame with one drawn page, over timers that run only when told to. */
function drawn(first, options = {}) {
  const armed = [];
  const timers = {
    set: (run, ms) => armed.push({ run, ms, live: true }) - 1,
    clear: (at) => { if (armed[at]) armed[at].live = false; },
  };
  const fire = (ms) => {
    for (const timer of armed.filter((each) => each.live && each.ms === ms)) {
      timer.live = false;
      timer.run();
    }
  };
  /** Runs the timer armed first with this wait, if nobody cleared it. */
  const fireFirst = (ms) => {
    const timer = armed.find((each) => each.ms === ms);
    if (!timer.live) return;
    timer.live = false;
    timer.run();
  };
  const env = setup({ places: place({}), hash: "#/home", timers, ...options });
  const [worker] = env.workers;
  worker.reply(first);
  const button = (label) => where(env.root, (node) => node.tag === "button" && texts(node).join() === label)[0];
  const click = (label) => {
    const node = button(label);
    node.click({ isTrusted: true, target: node, preventDefault() {} });
  };
  const point = (type, node, extra = {}) => env.doc.emit(type, { target: node, button: 0, ctrlKey: false, ...extra });
  return {
    ...env, worker, fire, fireFirst, button, click, point,
    redraw: () => assert.equal(env.frame.feed(FEED), 1, "a redraw started"),
    settle: () => worker.onmessage({ data: { type: "acted", call: actsOf(worker).at(-1).call } }),
    sent: () => actsOf(worker).map(({ id, inputs }) => [id, inputs]),
    shows: (text) => texts(env.root).includes(text),
  };
}

test("a press made while the page draws is sent once, when the new page is up", () => {
  const { worker, click, redraw, sent, settle } = drawn(reply(go()));
  redraw();
  click("Go");
  assert.deepEqual(sent(), []);
  worker.reply(reply(said("a new line"), go()));
  assert.deepEqual(sent(), [["act:go", {}]]);
  settle();
  worker.reply(reply(go()));
  assert.equal(sent().length, 1);
});

test("a second press while the first one waits adds no act", () => {
  const { worker, click, redraw, sent, settle } = drawn(reply(go(), SAVE, name("a")));
  redraw();
  click("Go");
  click("Go");
  click("Save");
  worker.reply(reply(go(), SAVE, name("a")));
  settle();
  worker.reply(reply(go(), SAVE, name("a")));
  assert.deepEqual(sent(), [["act:go", {}]]);
});

const card = (action) => [{ kind: "card", action }, said("Open it")];
const open = { id: "open", inputs: [] };
const CHANGED = {
  "is gone": [SAVE, name("a"), [said("nothing")]],
  "has another label": [SAVE, name("a"), [{ ...SAVE, label: "Save and send" }, name("a")]],
  "sends other inputs": [SAVE, name("a"), [{ ...SAVE, action: { id: "save", inputs: [] } }, name("a")]],
  "sends another value": [SAVE, name("a"), [SAVE, name("b")]],
  "is under a new dialog": [SAVE, name("a"), [SAVE, name("a"), [{ kind: "dialog", title: "Sure?" }, go()]]],
  "is turned off": [card(open), said(""), [card(null)], "Open it"],
  "shows other words": [card(open), said(""), [[{ kind: "card", action: open }, said("Open that")]], "Open it"],
};
for (const [what, [control, beside, after, label = "Save"]] of Object.entries(CHANGED)) {
  test(`a waiting press is dropped when its control ${what}`, () => {
    const { worker, click, redraw, sent } = drawn(reply(control, beside));
    redraw();
    click(label);
    worker.reply(reply(...after));
    assert.deepEqual(sent(), []);
    redraw();
    worker.reply(reply(control, beside));
    assert.deepEqual(sent(), [], "nor later");
  });
}

test("a waiting press sends what the owner saw, also when they type on", () => {
  const { root, worker, click, redraw, sent } = drawn(reply(SAVE, name("a")));
  redraw();
  click("Save");
  const input = where(root, (node) => node.tag === "input")[0];
  input.value = "typed on";
  input.listeners.get("input")({ isTrusted: true });
  worker.reply(reply(SAVE, name("a")));
  assert.deepEqual(sent(), [["save", { name: "a" }]]);
});

test("a second press after the owner's own act is dropped until its page has been up a moment", () => {
  const { worker, click, sent, settle, fire } = drawn(reply(go()));
  click("Go");
  click("Go");
  settle();
  click("Go");
  worker.reply(reply(go()));
  click("Go");
  assert.equal(sent().length, 1);
  fire(ACT_DWELL_MS);
  click("Go");
  assert.equal(sent().length, 2);
});

test("the moment after an earlier act never ends the one after a later act", () => {
  const mode = {
    kind: "segmented", id: "mode", label: "Mode", selected: 0,
    choices: ["a", "b", "c"].map((value) => ({ value, label: value })), change: { id: "save", inputs: ["mode"] },
  };
  const { worker, click, sent, settle, fire, fireFirst } = drawn(reply(go(), mode));
  for (const pick of ["b", "c"]) {
    click(pick);
    settle();
    worker.reply(reply(go(), mode));
  }
  fireFirst(ACT_DWELL_MS);
  click("Go");
  assert.deepEqual(sent().map(([id]) => id), ["save", "save"]);
  fire(ACT_DWELL_MS);
  click("Go");
  assert.equal(sent().at(-1)[0], "act:go");
});

test("a menu item pressed while the page draws is sent once and the menu closes", () => {
  const menu = [{ kind: "menu", label: "More" }, go({ label: "Stop all" })];
  const { root, worker, click, redraw, sent } = drawn(reply(menu));
  const [details] = where(root, (node) => node.tag === "details");
  const [summary] = details.childNodes;
  details.listeners.get("click")({ isTrusted: true, target: summary, preventDefault() {} });
  redraw();
  click("Stop all");
  const item = where(root, (node) => node.attrs.get("role") === "menuitem")[0];
  details.listeners.get("click")({ isTrusted: true, target: item, preventDefault() {} });
  assert.equal(details.attrs.has("open"), false);
  worker.reply(reply(said("above"), menu));
  assert.deepEqual(sent(), [["act:go", {}]]);
});

test("a page is not drawn under a button being pressed, and the press counts once it is", () => {
  const { worker, button, click, point, fire, redraw, sent, shows } = drawn(reply(go()));
  const pressed = button("Go");
  redraw();
  point("pointerdown", pressed);
  worker.reply(reply(said("pushes it down"), go()));
  assert.equal(shows("pushes it down"), false);
  point("pointerup", pressed);
  click("Go");
  assert.deepEqual(sent(), []);
  fire(0);
  assert.equal(shows("pushes it down"), true);
  assert.deepEqual(sent(), [["act:go", {}]]);
});

test("a press whose control changed under the pointer is dropped", () => {
  const { worker, button, click, point, fire, redraw, sent, shows } = drawn(reply(go()));
  redraw();
  point("pointerdown", button("Go"));
  worker.reply(reply(go({ label: "Delete" })));
  point("pointerup", button("Go"));
  click("Go");
  fire(0);
  assert.equal(shows("Delete"), true);
  assert.deepEqual(sent(), []);
});

test("a pointer held on lets the page draw after a while, and that press no longer counts", () => {
  const { worker, button, click, point, fire, redraw, sent, shows } = drawn(reply(go()));
  redraw();
  point("pointerdown", button("Go"));
  worker.reply(reply(go(), said("two")));
  fire(POINTER_MS_MAX);
  assert.equal(shows("two"), true);
  redraw();
  worker.reply(reply(go(), said("three")));
  assert.equal(shows("three"), true, "a lost pointer up freezes nothing");
  point("pointerup", button("Go"));
  click("Go");
  fire(0);
  assert.deepEqual(sent(), []);
  click("Go");
  assert.equal(sent().length, 1);
});

test("a key press counts after a pointer whose release never came", () => {
  const { worker, button, click, point, fire, redraw, sent, doc } = drawn(reply(go()));
  point("pointerdown", button("Go"));
  fire(POINTER_MS_MAX);
  redraw();
  worker.reply(reply(go(), said("two")));
  doc.emit("keydown", { key: "Enter" });
  click("Go");
  assert.equal(sent().length, 1);
});

test("a release that comes as a mouse event only ends its press, and the next press counts", () => {
  const { worker, button, click, point, fire, sent, settle, shows } = drawn(reply(go()));
  point("pointerdown", button("Go"));
  point("mousedown", button("Go"));
  point("mouseup", button("Go"));
  click("Go");
  fire(0);
  settle();
  worker.reply(reply(go(), said("two")));
  assert.equal(shows("two"), true, "the act's page is not put off");
  fire(POINTER_MS_MAX);
  fire(ACT_DWELL_MS);
  point("mousedown", button("Go"));
  point("pointerup", button("Go"));
  point("mouseup", button("Go"));
  click("Go");
  assert.equal(sent().length, 2);
});

test("a page is not drawn under a button whose press comes as a mouse event only", () => {
  const { worker, button, click, point, fire, redraw, sent, shows } = drawn(reply(go()));
  redraw();
  point("mousedown", button("Go"));
  worker.reply(reply(said("two"), go()));
  assert.equal(shows("two"), false);
  point("pointerup", button("Go"));
  point("mouseup", button("Go"));
  click("Go");
  fire(0);
  assert.equal(shows("two"), true);
  assert.equal(sent().length, 1);
});

test("the second button's release does not end the press of the first", () => {
  const { worker, button, point, fire, redraw, shows } = drawn(reply(go()));
  redraw();
  point("pointerdown", button("Go"));
  worker.reply(reply(said("two"), go()));
  point("mouseup", button("Go"), { button: 2 });
  fire(0);
  assert.equal(shows("two"), false);
  point("mouseup", button("Go"));
  fire(0);
  assert.equal(shows("two"), true);
});

test("a page put off under the pointer does not come back over a plugin that stopped", () => {
  const { worker, button, point, fire, redraw, shows, frame } = drawn(reply(go()));
  redraw();
  point("pointerdown", button("Go"));
  worker.reply(reply(said("two"), go()));
  assert.equal(frame.feed(FEED), 1);
  worker.onerror();
  point("pointerup", button("Try again"));
  fire(0);
  assert.equal(shows("two"), false);
  assert.equal(shows("This plugin failed and was stopped."), true);
});

test("a pointer down elsewhere, or its second button, holds no page back", () => {
  const { root, worker, button, point, redraw, shows } = drawn(reply(go()));
  redraw();
  point("pointerdown", root);
  worker.reply(reply(said("one"), go()));
  assert.equal(shows("one"), true);
  redraw();
  point("pointerdown", button("Go"), { button: 2 });
  worker.reply(reply(said("two"), go()));
  assert.equal(shows("two"), true);
});

const PICK = {
  kind: "segmented", id: "mode", label: "Mode", selected: 0,
  choices: ["a", "b"].map((value) => ({ value, label: value })), change: { id: "pick", inputs: ["mode"] },
};

test("a draw put off under the pointer never shows over a pick made with that press", () => {
  const { root, worker, button, click, point, fire, redraw, sent, settle } = drawn(reply(PICK));
  const picked = () => where(root, (node) => node.attrs.get("aria-checked") === "true").map((node) => node.own);
  redraw();
  point("pointerdown", button("b"));
  worker.reply(reply(PICK));
  point("pointerup", button("b"));
  click("b");
  fire(0);
  assert.deepEqual(sent(), [["pick", { mode: "b" }]]);
  assert.deepEqual(picked(), ["b"]);
  settle();
  assert.equal(rendersOf(worker), 3);
});

test("a waiting press ends with its page: the owner left, or the plugin stopped", () => {
  const left = drawn(reply(go()));
  left.redraw();
  left.click("Go");
  left.location.hash = "#/settings/theme";
  left.target.emit("hashchange");
  assert.equal(left.worker.ended, 1);
  assert.deepEqual(left.sent(), []);
  const failed = drawn(reply(go()));
  failed.redraw();
  failed.click("Go");
  failed.worker.onerror();
  assert.equal(failed.shows("This plugin failed and was stopped."), true);
  where(failed.root, (node) => node.own === "Try again")[0].click();
  const again = failed.workers[1];
  again.reply(reply(go()));
  assert.deepEqual(actsOf(again), []);
});

/** A pick and then a press, both made while the page draws. The pick is sent first. */
function both(options) {
  const app = drawn(reply(PICK, go()), options);
  app.redraw();
  app.click("b");
  app.click("Go");
  app.worker.reply(reply(PICK, go()));
  assert.deepEqual(app.sent(), [["pick", { mode: "b" }]]);
  return app;
}

test("a press that waits behind a pick is sent on the page the pick led to", () => {
  const { worker, settle, sent } = both();
  settle();
  worker.reply(reply(PICK, go()));
  assert.deepEqual(sent().map(([id]) => id), ["pick", "act:go"]);
});

test("a press that waits behind a pick is dropped when the owner leaves and comes back", () => {
  const { worker, target, location, click, redraw, settle, sent } = drawn(reply(PICK, go()));
  redraw();
  click("b");
  click("Go");
  for (const hash of ["#/settings/theme", "#/home"]) {
    location.hash = hash;
    target.emit("hashchange");
  }
  worker.reply(reply(PICK, go()));
  settle();
  worker.reply(reply(PICK, go()));
  assert.deepEqual(sent().map(([id]) => id), ["pick"]);
});

test("a press that waits behind a pick is dropped when the pick got no answer", async () => {
  const refused = { reply: { refused: { kind: "failed", code: "x" } }, uncertain: true };
  const { worker, settle, sent } = both({ session: { answer: async () => refused, close: async () => undefined } });
  const { call } = actsOf(worker)[0];
  worker.onmessage({ data: { type: "host_call", id: 1, call, capability: "a.b", input: {} } });
  await new Promise((resolve) => setImmediate(resolve));
  settle();
  worker.reply(reply(PICK, go()));
  assert.equal(sent().length, 1);
});

test("a waiting press that asks for the owner's word opens one sheet", async () => {
  const ASK = { ticket: 1, kind: "confirm", plugin: "Alpha", capability: "a.b", action: "Do it", words: "Do it.", rows: [], detail: "" };
  const session = {
    answer: async () => ({ reply: { refused: {} }, uncertain: false, ask: ASK }),
    settle: async () => ({ reply: { ok: 1 }, uncertain: false }),
    close: async () => undefined,
  };
  const { root, worker, click, redraw, sent } = drawn(reply(go()), { session });
  redraw();
  click("Go");
  click("Go");
  worker.reply(reply(go()));
  const { call } = actsOf(worker)[0];
  worker.onmessage({ data: { type: "host_call", id: 1, call, capability: "a.b", input: {} } });
  await new Promise((resolve) => setImmediate(resolve));
  assert.equal(where(root, (node) => node.className.split(" ").includes("ask-panel")).length, 1);
  assert.equal(sent().length, 1);
});

test("a waiting press on a folder button opens the system's folder dialog once it is sent", async () => {
  const ASK = { ticket: 1, kind: "folder", plugin: "Alpha", capability: "a.b", action: "Choose a folder", words: "", rows: [], detail: "", review: false };
  const chosen = [];
  const session = {
    answer: async () => ({ reply: { refused: {} }, uncertain: false, ask: ASK }),
    choose: async (ticket) => { chosen.push(ticket); return { path: "/Users/o/projects" }; },
    settle: async () => ({ reply: { ok: 1 }, uncertain: false }),
    close: async () => undefined,
  };
  const { worker, click, redraw } = drawn(reply(go()), { session });
  redraw();
  click("Go");
  assert.deepEqual(chosen, []);
  worker.reply(reply(go()));
  const { call } = actsOf(worker)[0];
  worker.onmessage({ data: { type: "host_call", id: 1, call, capability: "a.b", input: {} } });
  await new Promise((resolve) => setImmediate(resolve));
  assert.deepEqual(chosen, [1]);
});
