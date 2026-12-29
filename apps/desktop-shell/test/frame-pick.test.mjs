import assert from "node:assert/strict";
import test from "node:test";

import { where, page, setup, place, GO, rendersOf, actsOf } from "./frame-support.mjs";

const PICK = {
  kind: "segmented", id: "mode", label: "Mode", selected: 0,
  choices: ["a", "b", "c"].map((value) => ({ value, label: value })),
  change: { id: "save", inputs: ["mode"] },
};

const acted = (worker) => worker.onmessage({ data: { type: "acted", call: actsOf(worker).at(-1).call } });

function drawn() {
  const env = setup({ places: place({}), hash: "#/home" });
  const worker = env.workers[0];
  worker.reply(page("A", [PICK, GO]));
  const radios = () => where(env.root, (node) => node.attrs.get("role") === "radio");
  return {
    ...env,
    worker,
    pick: (at) => radios()[at].click(),
    shown: () => radios().map((radio) => radio.attrs.get("aria-checked") === "true").indexOf(true),
    sent: () => actsOf(worker).map((message) => message.inputs.mode),
  };
}

test("picks made while a write runs are held, the last one is sent and no draw comes between", () => {
  const { worker, pick, shown, sent } = drawn();
  pick(1);
  pick(2);
  pick(0);
  pick(2);
  assert.deepEqual(sent(), ["b"]);
  assert.equal(shown(), 2, "the pick stays on screen");
  acted(worker);
  assert.deepEqual(sent(), ["b", "c"]);
  assert.equal(rendersOf(worker), 1, "no draw between the two writes");
  assert.equal(shown(), 2);
  acted(worker);
  assert.deepEqual(sent(), ["b", "c"]);
  assert.equal(rendersOf(worker), 2);
});

test("a pick just after the draw that follows a write is sent", () => {
  const { worker, pick, sent } = drawn();
  pick(1);
  acted(worker);
  worker.reply(page("A", [{ ...PICK, selected: 1 }, GO]));
  pick(2);
  assert.deepEqual(sent(), ["b", "c"]);
});

test("a draw already running when a pick is made is not shown over it", () => {
  const { worker, pick, shown, sent } = drawn();
  pick(1);
  acted(worker);
  assert.equal(rendersOf(worker), 2);
  pick(2);
  assert.equal(shown(), 2);
  worker.reply(page("A", [{ ...PICK, selected: 1 }, GO]));
  assert.equal(shown(), 2, "the older page is not drawn");
  assert.deepEqual(sent(), ["b", "c"]);
  acted(worker);
  assert.equal(rendersOf(worker), 3);
});

test("a control picked again while held sends after the others, so the newest values land last", () => {
  const second = { ...PICK, id: "when", change: { id: "save:when", inputs: ["mode", "when"] } };
  const first = { ...PICK, change: { id: "save:mode", inputs: ["mode", "when"] } };
  const env = setup({ places: place({}), hash: "#/home" });
  const worker = env.workers[0];
  worker.reply(page("A", [first, second]));
  const radios = () => where(env.root, (node) => node.attrs.get("role") === "radio");
  radios()[1].click();
  radios()[2].click();
  radios()[4].click();
  radios()[0].click();
  while (actsOf(worker).length < 3) acted(worker);
  assert.deepEqual(actsOf(worker).map(({ id, inputs }) => [id, inputs.mode, inputs.when]), [
    ["save:mode", "b", "a"], ["save:when", "c", "b"], ["save:mode", "a", "b"],
  ]);
});

const leave = (env, hash) => {
  env.location.hash = hash;
  env.target.emit("hashchange");
};

test("a pick held when the owner leaves the page is sent, and then the page's program ends", () => {
  const env = drawn();
  env.pick(1);
  env.pick(2);
  leave(env, "#/settings/theme");
  assert.equal(env.worker.ended, 0, "the running write is not cut off");
  acted(env.worker);
  assert.deepEqual(env.sent(), ["b", "c"]);
  assert.equal(env.worker.ended, 0);
  acted(env.worker);
  assert.equal(env.worker.ended, 1);
});

test("coming back while a held pick waits reuses the running page", () => {
  const env = drawn();
  env.pick(1);
  env.pick(2);
  leave(env, "#/settings/theme");
  leave(env, "#/home");
  acted(env.worker);
  acted(env.worker);
  assert.deepEqual(env.sent(), ["b", "c"]);
  assert.deepEqual([env.workers.length, env.worker.ended], [1, 0]);
});

test("a page that fails after the owner left is dropped, so coming back starts it again", () => {
  const env = drawn();
  env.pick(1);
  env.pick(2);
  leave(env, "#/settings/theme");
  env.worker.onerror();
  leave(env, "#/home");
  assert.equal(env.workers.length, 2);
});

test("a page that failed with a pick held starts again after the owner leaves and returns", () => {
  const env = drawn();
  env.pick(1);
  env.pick(2);
  env.worker.onerror();
  leave(env, "#/settings/theme");
  leave(env, "#/home");
  assert.equal(env.workers.length, 2);
});
