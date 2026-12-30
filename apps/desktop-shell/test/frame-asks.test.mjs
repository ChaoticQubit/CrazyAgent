import assert from "node:assert/strict";
import test from "node:test";

import { tick } from "./frame-clock.mjs";
import { GO, actsOf, keyPress, page, place, rendersOf, setup, trusted, where, withClass } from "./frame-support.mjs";

const ASK = Object.freeze({
  ticket: 1, kind: "confirm", plugin: "alpha", capability: "projects.remove",
  action: "Remove a project", words: "It leaves the app.", rows: [], detail: "",
});
const FOLDER = Object.freeze({ ...ASK, ticket: 7, kind: "folder", review: false });
const asked = (ask) => ({ reply: { refused: {} }, uncertain: false, ask });

/** A frame whose one page has an act running that just made a host call. */
function calling({ answer, choose, ...options }) {
  const settled = [];
  const session = {
    answer,
    choose,
    settle: async (...args) => (settled.push(args), { reply: { ok: 1 }, uncertain: false }),
    close: async () => undefined,
  };
  const env = setup({ places: place({}), session, hash: "#/home", ...options });
  const [worker] = env.workers;
  worker.reply(page("Home", [GO]));
  where(env.root, (node) => node.tag === "button" && node.textContent === "Go")[0].click(trusted());
  worker.onmessage({
    data: { type: "host_call", id: 1, call: actsOf(worker)[0].call, capability: "projects.remove", input: {} },
  });
  const [shell] = where(env.root, (node) => node.className === "frame");
  const sheets = () => withClass(env.root, "ask-panel").length;
  const press = (key, more = { metaKey: true }) => {
    const event = keyPress(key, more);
    env.target.emit("keydown", event);
    return event;
  };
  const leave = (hash) => {
    env.location.hash = hash;
    env.target.emit("hashchange");
  };
  return { ...env, worker, settled, shell, sheets, press, leave };
}

test("a sheet closes and declines when its plugin stops", async () => {
  const env = calling({ answer: async () => asked(ASK) });
  await tick();
  assert.equal(env.sheets(), 1);
  env.worker.onerror();
  await tick();
  assert.equal(env.sheets(), 0);
  assert.deepEqual(env.settled, [[1, false, undefined]]);
});

test("a sheet closes and declines when its page is left", async () => {
  const env = calling({ answer: async () => asked(ASK) });
  await tick();
  env.leave("#/settings/theme");
  await tick();
  assert.equal(env.sheets(), 0);
  assert.equal(env.worker.ended, 1);
  assert.deepEqual(env.settled, [[1, false, undefined]]);
});

test("an answer that asks after its page is gone shows no sheet and is declined", async () => {
  let answer = null;
  const env = calling({ answer: () => new Promise((resolve) => { answer = resolve; }) });
  env.worker.onerror();
  env.leave("#/settings/theme");
  const posted = env.worker.posted.length;
  answer(asked(ASK));
  await tick();
  await tick();
  assert.equal(env.sheets(), 0);
  assert.deepEqual(env.settled, [[1, false, undefined]]);
  assert.equal(env.worker.posted.length, posted);
});

test("while a sheet is up no key leaves the page and the frame behind is inert", async () => {
  const env = calling({ answer: async () => asked(ASK) });
  await tick();
  assert.equal(env.press(",").prevented, 0);
  assert.equal(env.location.hash, "#/home");
  assert.equal(env.shell.getAttribute("inert"), "");
});

test("while a sheet is up an open overlay is inert too", async () => {
  const places = place({}, { route: "*", slot: "overlay", plugin: "beta" });
  let answer = null;
  const env = calling({ places, answer: () => new Promise((resolve) => { answer = resolve; }) });
  env.frame.open("beta", "one");
  const [backdrop] = withClass(env.root, "overlay-backdrop");
  assert.equal(backdrop.getAttribute("inert"), null);
  answer(asked(ASK));
  await tick();
  await tick();
  assert.equal(backdrop.getAttribute("inert"), "");
});

test("while the folder dialog is open the frame is inert and takes no keys", async () => {
  let pick = null;
  const env = calling({
    answer: async () => asked(FOLDER),
    choose: () => new Promise((resolve) => { pick = resolve; }),
  });
  await tick();
  assert.equal(env.sheets(), 0);
  assert.equal(env.shell.getAttribute("inert"), "");
  assert.equal(env.press(",").prevented, 0);
  pick({ cancelled: true });
  await tick();
  assert.equal(env.shell.getAttribute("inert"), null);
  assert.equal(env.press(",").prevented, 1);
});

test("the app's plugins are read again once an act settles", async () => {
  let reads = 0;
  const session = { answer: async () => ({}), close() {}, switches: async () => { reads += 1; return []; } };
  const env = setup({ places: place({}), session, hash: "#/home" });
  const [worker] = env.workers;
  worker.reply(page("Home", [GO]));
  where(env.root, (node) => node.tag === "button" && node.textContent === "Go")[0].click(trusted());
  await tick();
  const before = reads;
  worker.onmessage({ data: { type: "acted", call: actsOf(worker)[0].call } });
  await tick();
  assert.equal(reads, before + 1);
  assert.equal(rendersOf(worker), 2);
});
