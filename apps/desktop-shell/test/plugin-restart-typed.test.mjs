import assert from "node:assert/strict";
import test from "node:test";

import { FRONTEND, actsOf, place, setup, trusted, where } from "./frame-support.mjs";
import { hostCall, settled } from "./support.mjs";

const { PLUGIN_RESTART_WAITS_MS, PLUGIN_WALL_MS_MAX } = await import(new URL("plugin.js", FRONTEND).href);

/** A page holding one form per entry, or only its heading. Inputs: rows of field id, submit
 * action id and starting value. Output: the reply. */
function forms(...rows) {
  const nodes = [{ component: { kind: "stack", direction: "column", gap: 2 }, children: rows.map((_, at) => 1 + at * 2) }];
  rows.forEach(([id, action, value = ""], at) => {
    nodes.push({
      component: { kind: "form", id: `f${at}`, label: "Send", submit: { id: action, inputs: [id] } },
      children: [2 + at * 2],
    });
    nodes.push({ component: { kind: "field", id, label: "Words", value, multiline: false } });
  });
  return { page: { root: 0, nodes }, kinds: ["runs"] };
}

/** A frame over one page whose worker the test drives. Input: the first reply. */
function world(first, answer = { reply: { ok: 1 }, uncertain: false }) {
  const armed = [];
  const timers = {
    set: (run, ms) => armed.push({ run, ms, live: true }) - 1,
    clear: (id) => { if (armed[id]) armed[id].live = false; },
  };
  const fire = (ms) => {
    for (const timer of armed.filter((each) => each.live && each.ms === ms)) {
      timer.live = false;
      timer.run();
    }
  };
  const session = { answer: () => Promise.resolve(answer), close() {} };
  const { root, workers, frame } = setup({ places: place({}), hash: "#/home", timers, session });
  const worker = () => workers.at(-1);
  const boxes = () => where(root, (node) => node.tag === "input");
  const type = (value) => {
    const box = boxes()[0];
    box.value = value;
    box.listeners.get("input")(trusted({ target: box }));
  };
  const restart = () => {
    fire(PLUGIN_WALL_MS_MAX);
    fire(PLUGIN_RESTART_WAITS_MS[0]);
  };
  const slowDraw = () => {
    frame.feed(["runs"]);
    restart();
  };
  const submit = () => where(root, (node) => node.tag === "form")[0].listeners.get("submit")(trusted());
  const act = async () => {
    submit();
    const call = actsOf(worker()).at(-1).call;
    worker().onmessage({ data: hostCall(0, call) });
    await settled();
    worker().onmessage({ data: { type: "acted", call } });
  };
  const values = () => boxes().map((box) => box.value);
  worker().reply(first);
  return { worker, type, slowDraw, restart, act, values, frame };
}

test("typed text is in its box after a restart that counts the field from 0 again", () => {
  const at = world(forms(["task.turn5", "start"]));
  at.type("a long task");
  at.slowDraw();
  at.worker().reply(forms(["task.turn0", "start"]));
  assert.deepEqual(at.values(), ["a long task"]);
});

test("text typed for one agent is not shown for another, and comes back to its own", () => {
  const at = world(forms(["message.a.turn1", "send:a"]));
  at.type("for a");
  at.slowDraw();
  at.worker().reply(forms(["message.b.turn0", "send:b"]));
  assert.deepEqual(at.values(), [""]);
  at.frame.feed(["runs"]);
  at.worker().reply(forms(["message.a.turn0", "send:a"]));
  assert.deepEqual(at.values(), ["for a"]);
});

test("a form that is closed after a restart has its text back when it is opened again", () => {
  const at = world(forms(["name", "new:create"]));
  at.type("Shop");
  at.slowDraw();
  at.worker().reply(forms());
  at.frame.feed(["runs"]);
  at.worker().reply(forms(["name", "new:create"]));
  assert.deepEqual(at.values(), ["Shop"]);
});

test("text is not put into a field that now starts from other stored words", () => {
  const at = world(forms(["name.turn3", "add", "first item"]));
  at.type("first item, edited");
  at.slowDraw();
  at.worker().reply(forms(["name.turn0", "add"]));
  assert.deepEqual(at.values(), [""]);
});

test("what was sent does not come back when the draw after it is stopped", async () => {
  for (const next of ["task.turn0", "task.turn5"]) {
    const at = world(forms(["task.turn5", "start"]));
    at.type("sent words");
    await at.act();
    at.restart();
    at.worker().reply(forms([next, "start"]));
    assert.deepEqual(at.values(), [""], next);
  }
});

test("what was refused stays in its box when the draw after it is stopped", async () => {
  const refused = { reply: { refused: { kind: "rejected", code: "agents_no_account" } }, uncertain: false };
  const at = world(forms(["task.turn5", "start"]), refused);
  at.type("refused words");
  await at.act();
  at.restart();
  at.worker().reply(forms(["task.turn0", "start"]));
  assert.deepEqual(at.values(), ["refused words"]);
});

test("with no restart a renamed field starts empty, as the page asks", () => {
  const at = world(forms(["task.turn0", "start"]));
  at.type("old words");
  at.frame.feed(["runs"]);
  at.worker().reply(forms(["task.turn1", "start"]));
  assert.deepEqual(at.values(), [""]);
});
