import assert from "node:assert/strict";
import test from "node:test";
import { FRONTEND, GO, actsOf, page, place, rendersOf, setup, where } from "./frame-support.mjs";

const { KEPT_MAX, KEEP_KEY, createKeep } = await import(new URL("keep.js", FRONTEND).href);

const reply = (extra = {}) => ({ ...page("A", [GO]), kinds: ["runs"], ...extra });
const press = (root) => where(root, (node) => node.tag === "button" && node.own === "Go")[0].click();
const acted = (worker) => worker.onmessage({ data: { type: "acted", call: actsOf(worker).at(-1).call } });
const open = (options) => {
  const found = setup({ places: place({ route: "*" }), hash: "#/home", ...options });
  return { ...found, alpha: found.workers[0] };
};
const leave = ({ location, target }, hash) => {
  location.hash = hash;
  target.emit("hashchange", {});
};

test("go is obeyed once, after the owner's press on that page", () => {
  const app = open();
  const { root, alpha, location, frame } = app;
  alpha.reply(reply());
  press(root);
  acted(alpha);
  alpha.reply(reply({ go: "go:project:changes:p1" }));
  assert.equal(location.hash, "#/project/p1/changes");
  location.hash = "#/home";
  assert.equal(frame.feed(["runs"]), 1);
  alpha.reply(reply({ go: "go:metrics" }));
  assert.equal(location.hash, "#/home");
});

test("go is ignored on a first draw, on a feed redraw and when it names no route", () => {
  const app = open();
  const { root, alpha, location, frame } = app;
  alpha.reply(reply({ go: "go:settings:pools" }));
  assert.equal(location.hash, "#/home");
  assert.equal(frame.feed(["runs"]), 1);
  alpha.reply(reply({ go: "go:settings:pools" }));
  assert.equal(location.hash, "#/home");
  press(root);
  acted(alpha);
  alpha.reply(reply({ go: "go:nowhere" }));
  assert.equal(location.hash, "#/home");
});

test("go is dropped when the owner went elsewhere before the page answered", () => {
  const app = open();
  const { root, alpha, location } = app;
  alpha.reply(reply());
  press(root);
  leave(app, "#/metrics");
  acted(alpha);
  alpha.reply(reply({ go: "go:settings:pools" }));
  assert.equal(location.hash, "#/metrics");
});

test("go is dropped when the press got no answer from the host", async () => {
  const session = { answer: async () => ({ uncertain: true, reply: { refused: { kind: "failed", code: "x" } } }), close() {} };
  const app = open({ session });
  const { root, alpha, location, frame } = app;
  alpha.reply(reply());
  press(root);
  const { call } = actsOf(alpha)[0];
  alpha.onmessage({ data: { type: "host_call", id: 0, call, capability: "a.b", input: {} } });
  await new Promise((resolve) => setImmediate(resolve));
  acted(alpha);
  assert.equal(frame.feed(["runs"]), 1);
  alpha.reply(reply({ go: "go:settings:pools" }));
  assert.equal(location.hash, "#/home");
});

const tabbed = place(
  { route: "project/overview", target: "id" },
  { route: "project/context", target: "id", plugin: "beta" },
  { route: "project/agents", target: "id", page: "two" },
);
const inputOf = (worker) => worker.posted.find((message) => message.type === "render").input;
const latest = (workers, name) => workers.filter((worker) => worker.name === name).at(-1);

test("keep comes back after leaving, only to the same plugin, page and project", () => {
  const app = setup({ places: tabbed, hash: "#/project/p1/overview" });
  const { workers } = app;
  assert.equal(Object.hasOwn(inputOf(workers[0]), "keep"), false);
  workers[0].reply(reply({ keep: "row 3" }));
  for (const [hash, name] of [["#/project/p1/context", "beta"], ["#/project/p1/agents", "alpha"], ["#/project/p2/overview", "alpha"]]) {
    leave(app, hash);
    assert.equal(Object.hasOwn(inputOf(latest(workers, name)), "keep"), false, hash);
  }
  leave(app, "#/project/p1/overview");
  assert.equal(inputOf(latest(workers, "alpha")).keep, "row 3");
});

test("a reply without keep leaves what is stored, and an empty one forgets it", () => {
  const app = open();
  const { alpha, frame } = app;
  alpha.reply(reply({ keep: "one" }));
  const again = () => {
    assert.equal(frame.feed(["runs"]), 1);
    return alpha.posted.at(-1).input;
  };
  assert.equal(again().keep, "one");
  alpha.reply(reply());
  assert.equal(again().keep, "one");
  alpha.reply(reply({ keep: "" }));
  assert.equal(Object.hasOwn(again(), "keep"), false);
  assert.equal(rendersOf(alpha), 4);
});

const stored = () => {
  const held = new Map();
  return { held, getItem: (name) => held.get(name) ?? null, setItem: (name, value) => held.set(name, value) };
};

test("keep is still there for the next start of the app", () => {
  const storage = stored();
  open({ storage }).alpha.reply(reply({ keep: "row 3" }));
  assert.equal(inputOf(open({ storage }).alpha).keep, "row 3");
});

test("a stored value the page contract refuses is left out and the page still draws", () => {
  const storage = stored();
  storage.held.set(KEEP_KEY, JSON.stringify([["alpha|one|", "\u00e9".repeat(600)]]));
  const { alpha } = open({ storage });
  assert.equal(Object.hasOwn(inputOf(alpha), "keep"), false);
});

test("at most 64 pages are remembered, the longest unchanged forgotten first", () => {
  const storage = stored();
  const keep = createKeep(storage);
  for (let at = 0; at < KEPT_MAX; at += 1) keep.write(`p${at}`, `v${at}`);
  keep.write("p0", "again");
  keep.write("new", "v");
  assert.equal(KEPT_MAX, 64);
  assert.equal(keep.read("p1"), undefined);
  assert.equal(keep.read("p0"), "again");
  assert.equal(createKeep(storage).read("new"), "v");
  assert.equal(JSON.parse(storage.held.get(KEEP_KEY)).length, KEPT_MAX);
});

test("broken or unwritable storage keeps the memory of this run and never throws", () => {
  for (const text of ["{", "5", "[5]", JSON.stringify([["a", 1]]), "null"]) {
    const storage = stored();
    storage.held.set(KEEP_KEY, text);
    assert.equal(createKeep(storage).read("a"), undefined, text);
  }
  const keep = createKeep({ setItem: () => { throw new Error("full"); } });
  keep.write("a", "b");
  assert.equal(keep.read("a"), "b");
});
