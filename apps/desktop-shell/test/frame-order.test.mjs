import assert from "node:assert/strict";
import test from "node:test";

import { clock, tick } from "./frame-clock.mjs";
import {
  GO, actsOf, keyPress, page, place, rendersOf, setup, texts, trusted, where, withClass,
} from "./frame-support.mjs";

const PICK = {
  kind: "segmented", id: "mode", label: "Mode", selected: 0,
  choices: ["a", "b"].map((value) => ({ value, label: value })),
  change: { id: "save", inputs: ["mode"] },
};
const byText = (root, label) => where(root, (node) => node.tag === "button" && texts(node).join() === label)[0];
const acted = (worker) => worker.onmessage({ data: { type: "acted", call: actsOf(worker).at(-1).call } });
const drawn = (title, kinds = [], extra = [GO]) => ({ ...page(title, extra), kinds });
const main = (root) => withClass(root, "frame-main")[0];
const move = (env, hash) => {
  env.location.hash = hash;
  env.target.emit("hashchange");
};

function fed(pulls = []) {
  const timers = clock();
  const watched = [];
  const session = {
    answer: async () => ({ reply: {}, uncertain: false }),
    close() {},
    pull: async (watches) => {
      watched.push(structuredClone(watches));
      const next = pulls.shift() ?? { link: { state: "connected" }, kinds: [], refused: [] };
      if (next instanceof Error) throw next;
      return next;
    },
  };
  return { timers, watched, session };
}

test("a page added above a page that stays is put before it", () => {
  const places = place({ route: "settings/theme", plugin: "alpha" }, { route: "*", plugin: "beta" });
  const env = setup({ places, hash: "#/home" });
  move(env, "#/settings/theme");
  const names = main(env.root).childNodes.map((node) => node.getAttribute("data-plugin")).filter(Boolean);
  assert.deepEqual(names.slice(0, 2), ["alpha", "beta"]);
});

test("a press that waited is sent before the draw a feed asked for meanwhile", () => {
  const env = setup({ places: place({}), hash: "#/home" });
  const [worker] = env.workers;
  worker.reply(drawn("A", ["runs"]));
  env.frame.feed(["runs"]);
  byText(env.root, "Go").click(trusted());
  env.frame.feed(["runs"]);
  worker.reply(drawn("B", ["runs"]));
  assert.equal(actsOf(worker).length, 1);
  assert.equal(rendersOf(worker), 2);
});

test("what a draw asks to keep is stored before a waiting press is sent and before its go is followed", () => {
  const seen = [];
  let env = null;
  const storage = {
    getItem: () => null,
    setItem: (name) => {
      if (name === "crazyagent.keep") seen.push([env.location.hash, env.workers[0].posted.length]);
    },
  };
  env = setup({ places: place({}), hash: "#/home", storage });
  const [worker] = env.workers;
  worker.reply(drawn("A", ["runs"]));
  env.frame.feed(["runs"]);
  byText(env.root, "Go").click(trusted());
  const before = worker.posted.length;
  worker.reply({ ...drawn("B", ["runs"]), keep: "one" });
  assert.deepEqual(seen, [["#/home", before]]);
  acted(worker);
  worker.reply({ ...drawn("C"), keep: "two", go: "go:settings:theme" });
  assert.equal(seen[1][0], "#/home");
  assert.equal(env.location.hash, "#/settings/theme");
});

test("a new route starts the page at the top, and the same route leaves it where it was", () => {
  const env = setup({ places: place({}), hash: "#/home" });
  main(env.root).scrollTop = 40;
  env.frame.go("#/home");
  assert.equal(main(env.root).scrollTop, 40);
  env.frame.go("#/settings/theme");
  assert.equal(main(env.root).scrollTop, 0);
});

test("opening an overlay that is already open moves the focus to its Close button and starts nothing", () => {
  const env = setup({ hash: "#/home" });
  assert.equal(env.frame.open("keys-help", "keys-help"), true);
  const close = byText(env.root, "Close");
  env.doc.activeElement = null;
  assert.equal(env.frame.open("keys-help", "keys-help"), true);
  assert.equal(env.doc.activeElement, close);
  assert.equal(env.workers.length, 1);
});

test("closing an overlay whose opener is gone focuses the Close button of the one below", () => {
  const places = place({ route: "*", slot: "overlay", plugin: "alpha" }, { route: "*", slot: "overlay", plugin: "beta" });
  const env = setup({ places, hash: "#/home" });
  env.frame.open("alpha", "one");
  const lower = byText(env.root, "Close");
  env.doc.activeElement = env.doc.createElement("button");
  env.frame.open("beta", "one");
  env.frame.close();
  assert.equal(env.doc.activeElement, lower);
});

test("an overlay the table does not place here does not open", () => {
  const env = setup({ hash: "#/home" });
  assert.equal(env.frame.open("nobody", "keys-help"), false);
  assert.equal(env.frame.open("keys-help", "nothing"), false);
  assert.equal(withClass(env.root, "overlay-backdrop").length, 0);
  assert.equal(env.workers.length, 0);
});

test("a go action closes every overlay before the address changes", () => {
  const env = setup({ places: place({ route: "*", slot: "overlay" }), hash: "#/home" });
  env.frame.open("alpha", "one");
  env.workers[0].reply(page("Over", [{ ...GO, action: { id: "go:settings:theme", inputs: [] } }]));
  byText(env.root, "Go").click(trusted());
  assert.equal(withClass(env.root, "overlay-backdrop").length, 0);
  assert.equal(env.location.hash, "#/settings/theme");
});

test("a project id too long to store is not written as the last project", () => {
  const env = setup({ hash: "#/home" });
  env.frame.go(`#/project/${"p".repeat(300)}/overview`);
  assert.deepEqual(env.calls.saved, []);
});

test("a page that joins a running plugin shows its last draw and its notice at once", () => {
  const env = setup({ places: place({}), hash: "#/home", session: { answer: async () => ({}), close() {} } });
  const [worker] = env.workers;
  worker.reply(drawn("A", [], [PICK]));
  const radios = () => where(env.root, (node) => node.attrs.get("role") === "radio");
  radios()[1].click();
  radios()[0].click();
  move(env, "#/settings/theme");
  move(env, "#/home");
  assert.ok(texts(env.root).includes("body of A"));
  assert.equal(env.workers.length, 1);
});

test("news of a kind a drawn page does not name is not remembered for its next draw", () => {
  const env = setup({ places: place({}), hash: "#/home" });
  const [worker] = env.workers;
  worker.reply(drawn("A", ["a"]));
  assert.equal(env.frame.feed(["b"]), 0);
  assert.equal(env.frame.feed(["a"]), 1);
  worker.reply(drawn("B", ["b"]));
  assert.equal(rendersOf(worker), 2);
});

test("a feed pulls every half second, and one the shell refused is followed by the next", async () => {
  const env = fed([new Error("refused")]);
  setup({ places: place({}), hash: "#/home", ...env });
  assert.equal(env.timers.waiting(500), 1);
  await env.timers.fire(500);
  assert.equal(env.timers.waiting(500), 1);
});

test("presses are dropped for 300 ms after the draw that follows the page's own act", () => {
  const timers = clock();
  const env = setup({ places: place({}), hash: "#/home", timers });
  const [worker] = env.workers;
  worker.reply(drawn("A"));
  byText(env.root, "Go").click(trusted());
  acted(worker);
  worker.reply(drawn("B"));
  assert.equal(timers.waiting(300), 1);
});

test("a frozen page still says so after it draws again", async () => {
  const env = fed([{ link: { state: "connected" }, kinds: [], refused: [{ plugin: "alpha" }] }]);
  const built = setup({ places: place({}), hash: "#/home", ...env });
  built.workers[0].reply(drawn("A", ["runs"]));
  await env.timers.fire(500);
  built.frame.feed(["runs"]);
  built.workers[0].reply(drawn("B", ["runs"]));
  assert.ok(texts(built.root).includes("This page will not update by itself."));
});

test("two pages of one plugin are pulled as one watch of the kinds both name", async () => {
  const env = fed();
  const built = setup({ places: place({}, { slot: "head", page: "two" }), hash: "#/home", ...env });
  const [first, second] = built.workers;
  first.reply(drawn("A", ["a"]));
  second.reply(drawn("B", ["b"]));
  await env.timers.fire(500);
  assert.deepEqual(env.watched.at(-1).map(({ plugin, kinds }) => [plugin, [...kinds].sort()]), [["alpha", ["a", "b"]]]);
});

test("a page the owner left is no longer watched", async () => {
  const env = fed();
  const built = setup({ places: place({}), hash: "#/home", ...env });
  built.workers[0].reply(drawn("A", ["a"]));
  move(built, "#/settings/theme");
  await env.timers.fire(500);
  assert.deepEqual(env.watched.at(-1), []);
});

test("an untrusted pointer holds no draw back", () => {
  const env = setup({ places: place({}), hash: "#/home" });
  const [worker] = env.workers;
  worker.reply(drawn("A", ["runs"]));
  env.frame.feed(["runs"]);
  env.doc.emit("pointerdown", { isTrusted: false, button: 0, ctrlKey: false, target: byText(env.root, "Go") });
  worker.reply(drawn("B", ["runs"]));
  assert.ok(texts(env.root).includes("body of B"));
});

test("a page whose draw cannot be shown says so and the frame goes on", () => {
  const env = setup({ places: place({}), hash: "#/home" });
  env.doc.createElement = () => { throw new Error("broken"); };
  env.workers[0].reply(drawn("A"));
  assert.ok(texts(env.root).includes("page error broken"));
});

test("a keydown while a plugin's own dialog is up runs only what closes it or goes elsewhere on top", () => {
  const env = setup({ hash: "#/home" });
  env.doc.querySelector = (selector) => (selector === ".page-overlay" ? {} : null);
  const press = (key, more = { metaKey: true }) => {
    const event = keyPress(key, more);
    env.target.emit("keydown", event);
    return event;
  };
  assert.equal(press(",").prevented, 0);
  assert.equal(env.location.hash, "#/home");
  assert.equal(press("/").prevented, 1);
});

test("a New project press is forgotten once the owner goes elsewhere", () => {
  const env = setup({ places: place({ plugin: "projects-ui", page: "projects" }), hash: "#/home" });
  env.target.emit("keydown", keyPress("n", { metaKey: true }));
  move(env, "#/settings/theme");
  move(env, "#/home");
  env.workers.at(-1).reply(page("Projects"));
  assert.equal(actsOf(env.workers.at(-1)).length, 0);
});

test("a second view of a plugin shows the notice its first one raised", async () => {
  const session = { answer: async () => ({ reply: {}, uncertain: true }), close: async () => {} };
  const places = place({}, { route: "*", slot: "overlay" });
  const env = setup({ places, hash: "#/home", session });
  const [worker] = env.workers;
  worker.reply(drawn("A"));
  byText(env.root, "Go").click(trusted());
  const call = actsOf(worker)[0].call;
  worker.onmessage({ data: { type: "host_call", id: 1, call, capability: "projects.remove", input: {} } });
  await tick();
  assert.equal(withClass(env.root, "frame-notice").length, 1);
  env.frame.open("alpha", "one");
  assert.equal(withClass(env.root, "frame-notice").length, 2);
});

test("a page started again says it is frozen only once a pull refuses it again", async () => {
  const env = fed([{ link: { state: "connected" }, kinds: [], refused: [{ plugin: "alpha" }] }]);
  const built = setup({ places: place({}), hash: "#/home", ...env });
  built.workers[0].reply(drawn("A", ["runs"]));
  await env.timers.fire(500);
  built.workers[0].onerror();
  byText(built.root, "Try again").click(trusted());
  built.workers[1].reply(drawn("B", ["runs"]));
  assert.ok(!texts(built.root).includes("This page will not update by itself."));
});
