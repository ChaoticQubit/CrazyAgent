import assert from "node:assert/strict";
import test from "node:test";
import { FRONTEND, GO, keyPress, page, place, recording, setup, texts, trusted, where } from "./frame-support.mjs";

const { ARM_MS, createAsk, shown } = await import(new URL("ask.js", FRONTEND).href);

const ASK = Object.freeze({
  ticket: 1, kind: "confirm", plugin: "projects-ui", capability: "projects.remove",
  words: "Remove a project from CrazyAgent", detail: "{\n  \"project\": \"one\"\n}",
});

function sheetOver() {
  const doc = recording();
  const root = doc.createElement("div");
  doc.body.append(root);
  const armed = [];
  let changes = 0;
  const ask = createAsk({
    document: doc, root,
    timers: { set: (run, ms) => armed.push({ run, ms }), clear() {} },
    changed: () => { changes += 1; },
  });
  const button = (label) => where(root, (node) => node.tag === "button" && node.textContent === label)[0];
  const press = (key, extra) => where(root, (node) => node.listeners.has("keydown"))[0]
    .listeners.get("keydown")(keyPress(key, extra));
  return { doc, root, ask, armed, button, press, changes: () => changes };
}

test("the sheet names the plugin, the words and the real input, and focus starts on Cancel", () => {
  const { doc, root, ask, button, armed } = sheetOver();
  ask.open(ASK, "one");
  const drawn = texts(root).join("\n");
  for (const part of ["projects-ui asks you to confirm", ASK.words, ASK.capability, ASK.detail]) {
    assert.ok(drawn.includes(part), part);
  }
  const [dialog] = where(root, (node) => node.attrs.get("role") === "dialog");
  assert.equal(dialog.attrs.get("aria-modal"), "true");
  assert.equal(dialog.attrs.get("aria-labelledby"), "ask-title");
  assert.equal(doc.activeElement, button("Cancel"));
  assert.equal(armed[0].ms, ARM_MS);
});

test("only a trusted press after the sheet has been up for a moment confirms", async () => {
  const { ask, button, armed, root } = sheetOver();
  const answer = ask.open(ASK, "one");
  button("Confirm").click();
  armed[0].run();
  button("Confirm").click({ isTrusted: false });
  assert.equal(ask.active(), true);
  button("Confirm").click();
  assert.deepEqual(await answer, { approve: true });
  assert.equal(root.childNodes.length, 0);
});

test("Escape declines, Tab stays inside and a dropped asker is declined", async () => {
  const { doc, ask, button, press } = sheetOver();
  const first = ask.open(ASK, "one");
  const second = ask.open({ ...ASK, ticket: 2 }, "two");
  button("Confirm").focus();
  press("Tab");
  assert.equal(doc.activeElement.tag, "pre");
  press("Tab", { shiftKey: true });
  assert.equal(doc.activeElement, button("Confirm"));
  press("Escape");
  assert.deepEqual(await first, { approve: false });
  assert.equal(ask.active(), true);
  ask.drop("two");
  assert.deepEqual(await second, { approve: false });
  assert.equal(ask.active(), false);
});

test("direction and control characters are written out", () => {
  assert.equal(shown("a‮b\u0007c\nd"), "a\\u{202e}b\\u{7}c\nd");
});

test("an ask holds the call's clock, blocks the app and gives the plugin only the reply", async () => {
  const settled = [];
  const cleared = [];
  const armed = [];
  const timers = { set: (run, ms) => armed.push({ run, ms }), clear: (timer) => cleared.push(timer) };
  const session = {
    answer: async () => ({ reply: { refused: {} }, uncertain: false, ask: ASK }),
    settle: async (...args) => (settled.push(args), { reply: { ok: 1 }, uncertain: false }),
    close: async () => undefined,
  };
  const places = place({});
  const { root, workers, target, frame } = setup({ places, session, timers, hash: "#/home" });
  const [worker] = workers;
  worker.reply(page("Home", [GO]));
  where(root, (node) => node.tag === "button" && node.textContent === "Go")[0].click(trusted());
  const act = worker.posted.at(-1);
  const clock = armed.length;
  worker.onmessage({ data: { type: "host_call", id: 7, call: act.call, capability: "projects.remove", input: {} } });
  await new Promise((resolve) => setImmediate(resolve));
  assert.ok(cleared.includes(clock), "the act's clock is stopped");
  const [shell] = where(root, (node) => node.className === "frame");
  assert.equal(shell.attrs.has("inert"), true);
  assert.equal(frame.key(keyPress("Escape")), false);
  assert.equal(target.on.has("keydown"), true);
  armed.findLast((timer) => timer.ms === ARM_MS).run();
  where(root, (node) => node.tag === "button" && node.textContent === "Confirm")[0].click(trusted());
  await new Promise((resolve) => setImmediate(resolve));
  assert.deepEqual(settled, [[1, true]]);
  assert.deepEqual(worker.posted.at(-1), { type: "host_reply", id: 7, reply: { ok: 1 } });
  assert.equal(shell.attrs.has("inert"), false);
});
