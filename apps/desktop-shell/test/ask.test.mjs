import assert from "node:assert/strict";
import test from "node:test";
import { FRONTEND, GO, keyPress, page, place, recording, setup, texts, trusted, where } from "./frame-support.mjs";

const { ARM_MS, ASK_MS_MAX, createAsk, shown } = await import(new URL("ask.js", FRONTEND).href);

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
  assert.deepEqual(armed.map((timer) => timer.ms), [ASK_MS_MAX, ARM_MS]);
});

test("only a trusted press after the sheet has been up for a moment confirms", async () => {
  const { ask, button, armed, root } = sheetOver();
  const answer = ask.open(ASK, "one");
  button("Confirm").click();
  armed.find((timer) => timer.ms === ARM_MS).run();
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

test("a key is typed into a masked field, sent once by Enter or the button and cleared", async () => {
  const { doc, root, ask, armed } = sheetOver();
  const answer = ask.open({
    ...ASK, kind: "secret", plugin: "models-ui", asker: "model-access",
    capability: "model.add", hosts: ["openrouter.ai"],
  }, "one");
  const [field] = where(root, (node) => node.tag === "input");
  assert.equal(field.attrs.get("type"), "password");
  assert.equal(field.attrs.get("autocomplete"), "off");
  assert.equal(doc.activeElement, field);
  const drawn = texts(root).join("\n");
  assert.ok(drawn.includes("model-access asks for a key"), drawn);
  assert.ok(drawn.includes("can only be sent to openrouter.ai"), drawn);
  const enter = () => field.listeners.get("keydown")(keyPress("Enter"));
  field.value = "sk-canary";
  enter();
  assert.equal(ask.active(), true);
  armed.find((timer) => timer.ms === ARM_MS).run();
  enter();
  assert.deepEqual(await answer, { approve: true, key: "sk-canary" });
  assert.equal(field.value, "");
  assert.ok(!texts(root).join("").includes("sk-canary"));
});

test("a folder is confirmed only after the dialog named it", async () => {
  const { root, ask, armed, button } = sheetOver();
  const picks = [{ cancelled: true }, { path: "/Users/o/projects" }];
  const answer = ask.open({ ...ASK, kind: "folder", detail: "" }, "one", async () => picks.shift());
  armed.find((timer) => timer.ms === ARM_MS).run();
  button("Choose folder").click();
  await tick();
  assert.equal(ask.active(), true);
  button("Choose folder").click();
  await tick();
  assert.ok(texts(root).includes("/Users/o/projects"));
  button("Confirm").click();
  assert.deepEqual(await answer, { approve: true });
});

test("direction and control characters are written out", () => {
  assert.equal(shown("a‮b\u0007c\nd"), "a\\u{202e}b\\u{7}c\nd");
});

const { HOST_WAIT_MS_MAX, OWNER_ASKS_PER_CALL_MAX, PLUGIN_WALL_MS_MAX } = await import(new URL("plugin.js", FRONTEND).href);

const tick = () => new Promise((resolve) => setImmediate(resolve));

/** A frame whose one plugin has an act running, over timers that only run when told to. */
function acting(answer) {
  const live = new Map();
  let ids = 0;
  const timers = {
    set: (run, ms) => (live.set(++ids, { run, ms }), ids),
    clear: (timer) => live.delete(timer),
    now: () => 0,
  };
  const settled = [];
  const session = {
    answer,
    settle: async (...args) => (settled.push(args), { reply: { ok: 1 }, uncertain: false }),
    close: async () => undefined,
  };
  const built = setup({ places: place({}), session, timers, hash: "#/home" });
  const [worker] = built.workers;
  worker.reply(page("Home", [GO]));
  where(built.root, (node) => node.tag === "button" && node.textContent === "Go")[0].click(trusted());
  const act = worker.posted.at(-1);
  const hostCall = (id) => worker.onmessage({
    data: { type: "host_call", id, call: act.call, capability: "projects.remove", input: {} },
  });
  const fire = (ms) => {
    for (const [id, timer] of [...live]) {
      if (timer.ms === ms && live.delete(id)) timer.run();
    }
  };
  const caps = () => [...live.values()].filter((timer) => timer.ms === PLUGIN_WALL_MS_MAX).length;
  const [shell] = where(built.root, (node) => node.className === "frame");
  const confirm = () => where(built.root, (node) => node.tag === "button" && node.textContent === "Confirm")[0];
  return { ...built, worker, hostCall, fire, caps, settled, shell, confirm };
}

const asking = async () => ({ reply: { refused: {} }, uncertain: false, ask: ASK });

test("a slow owner does not stop the page, and the cap starts again when the sheet closes", async () => {
  const { worker, hostCall, fire, caps, settled, shell, confirm, frame } = acting(asking);
  assert.equal(caps(), 1);
  hostCall(7);
  await tick();
  assert.equal(caps(), 0);
  fire(PLUGIN_WALL_MS_MAX);
  assert.equal(worker.ended, 0);
  assert.equal(shell.attrs.has("inert"), true);
  assert.equal(frame.key(keyPress("Escape")), false);
  fire(ARM_MS);
  confirm().click(trusted());
  await tick();
  assert.equal(caps(), 1);
  assert.deepEqual(settled, [[1, true, undefined]]);
  assert.deepEqual(worker.posted.at(-1), { type: "host_reply", id: 7, reply: { ok: 1 } });
  assert.equal(shell.attrs.has("inert"), false);
});

test("a plugin that only spins is stopped at its cap, and one waiting on the host at the wait bound", async () => {
  const spinning = acting(() => new Promise(() => {}));
  assert.equal(spinning.caps(), 1);
  spinning.fire(PLUGIN_WALL_MS_MAX);
  assert.equal(spinning.worker.ended, 1);
  const { worker, hostCall, fire, caps } = acting(() => new Promise(() => {}));
  hostCall(7);
  await tick();
  assert.equal(caps(), 0);
  fire(HOST_WAIT_MS_MAX);
  assert.equal(worker.ended, 1);
});

test("a prompt left open is cancelled at its own bound", async () => {
  const { hostCall, fire, caps, settled, confirm } = acting(asking);
  hostCall(7);
  await tick();
  fire(ASK_MS_MAX);
  await tick();
  assert.equal(caps(), 1);
  assert.deepEqual(settled, [[1, false, undefined]]);
  assert.equal(confirm(), undefined);
});

test("a call gets a fixed number of prompts, then its asks are declined with the clock running", async () => {
  const { hostCall, fire, settled, confirm, caps } = acting(asking);
  for (let id = 0; id < OWNER_ASKS_PER_CALL_MAX; id += 1) {
    hostCall(id);
    await tick();
    fire(ASK_MS_MAX);
    await tick();
  }
  hostCall(99);
  await tick();
  assert.equal(confirm(), undefined);
  assert.equal(caps(), 1);
  assert.equal(settled.length, OWNER_ASKS_PER_CALL_MAX + 1);
});

test("one of two open prompts closing leaves the clock stopped", async () => {
  const { hostCall, fire, caps, confirm } = acting(asking);
  hostCall(1);
  hostCall(2);
  await tick();
  fire(ARM_MS);
  confirm().click(trusted());
  await tick();
  assert.equal(caps(), 0);
});
