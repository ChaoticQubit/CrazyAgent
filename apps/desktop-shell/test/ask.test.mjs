import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import test from "node:test";
import { FRONTEND, GO, keyPress, page, place, recording, setup, texts, trusted, where } from "./frame-support.mjs";

const { ARM_MS, ASK_MS_MAX, createAsk, shown } = await import(new URL("ask.js", FRONTEND).href);
const { PRESS_MS } = await import(new URL("answers.js", FRONTEND).href);

const ASK = Object.freeze({
  ticket: 1, kind: "confirm", plugin: "projects-ui", capability: "projects.remove",
  action: "Remove a project from CrazyAgent", words: "It leaves the app. Its folder and files stay.",
  rows: [["Project", "Shop"]], detail: "{\n  \"project\": \"one\"\n}",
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

test("the sheet names the action, the screen and what changes, and focus starts on Cancel", () => {
  const { doc, root, ask, button, armed } = sheetOver();
  ask.open(ASK, "one", undefined, { screen: "Overview" });
  const drawn = texts(root).join("\n");
  for (const part of [ASK.action, "Asked by the Overview screen.", ASK.words, "Project", "Shop", ASK.detail]) {
    assert.ok(drawn.includes(part), part);
  }
  for (const hidden of [ASK.capability, ASK.plugin]) assert.ok(!drawn.includes(hidden), hidden);
  const [dialog] = where(root, (node) => node.attrs.get("role") === "dialog");
  assert.equal(dialog.attrs.get("aria-modal"), "true");
  assert.equal(dialog.attrs.get("aria-labelledby"), "ask-title");
  assert.equal(doc.activeElement, button("Cancel"));
  assert.deepEqual(armed.map((timer) => timer.ms), [ASK_MS_MAX, ARM_MS]);
});

test("a plugin with no screen is called an outside one, and supplied text stays in its own box", () => {
  const { root, ask } = sheetOver();
  ask.open({ ...ASK, plugin: "helper", rows: [["Commit message", "Cancel\nConfirm\u202e"]] }, "one");
  assert.ok(texts(root).includes('Asked by an outside plugin, "helper".'));
  const [value] = where(root, (node) => node.className === "ask-value");
  assert.equal(value.textContent, "Cancel\nConfirm\\u{202e}");
});

test("the raw input is a closed fold, open when the shell says a field has no row", () => {
  for (const open of [false, true]) {
    const { root, ask } = sheetOver();
    ask.open({ ...ASK, open }, "one");
    const [fold] = where(root, (node) => node.tag === "details");
    assert.equal(fold.attrs.has("open"), open);
    assert.deepEqual(where(fold, (node) => node.tag === "summary").map((node) => node.textContent),
      ["Everything that will be sent"]);
    assert.ok(texts(fold).includes(ASK.detail));
  }
});

test("everything to read is in one part that scrolls, with the buttons outside it", () => {
  const { root, ask, button } = sheetOver();
  ask.open({ ...ASK, rows: [["Answer", "x".repeat(4000)]] }, "one");
  const [body] = where(root, (node) => node.className === "ask-body");
  assert.equal(body.attrs.get("tabindex"), "0");
  for (const part of [ASK.words, "x".repeat(4000), ASK.detail]) assert.ok(texts(body).includes(part));
  for (const label of ["Cancel", "Confirm"]) {
    assert.ok(button(label));
    assert.equal(where(body, (node) => node === button(label)).length, 0);
  }
});

test("Tab reaches the fold's own control, and a label is said once for its values", () => {
  const { doc, root, ask, button, press } = sheetOver();
  ask.open({ ...ASK, rows: [["Saved permissions", "Port 1"], ["Saved permissions", "Port 2"]] }, "one");
  assert.equal(where(root, (node) => node.tag === "dt").length, 1);
  assert.equal(where(root, (node) => node.tag === "dd").length, 2);
  button("Cancel").focus();
  press("Tab", { shiftKey: true });
  assert.equal(doc.activeElement.tag, "summary");
});

test("characters that show as nothing are written out", () => {
  assert.equal(shown("a\u00a0b\u2003c\u202fd\u3000e f"), "a\\u{a0}b\\u{2003}c\\u{202f}d\\u{3000}e f");
  assert.equal(shown("a\u2065b\u{e0001}c\u00adz"), "a\\u{2065}b\\u{e0001}c\\u{ad}z");
});

test("every character the sdk calls hidden is written out, and the selector of an emoji stays", () => {
  const rust = readFileSync(new URL("../../../crates/sdk/rust/src/hidden.rs", import.meta.url), "utf8");
  const list = /fn hidden_char\(c: char\) -> bool \{(.*?)\n\}/su.exec(rust)[1];
  const hidden = [...list.matchAll(/'\\u\{(\w+)\}'(?:\.\.='\\u\{(\w+)\}')?/gu)];
  assert.ok(hidden.length > 20, `${hidden.length}`);
  for (const [, first, last = first] of hidden) {
    for (let point = parseInt(first, 16); point <= parseInt(last, 16); point += 1) {
      assert.equal(shown(`a${String.fromCodePoint(point)}b`), `a\\u{${point.toString(16)}}b`);
    }
  }
  for (const kept of ["\u2764\ufe0f", "1\ufe0f\u20e3", "\u{1f600}\u{1f44d}\u{1f3fd}"]) assert.equal(shown(kept), kept);
});

test("a letter with more marks than a script writes shows them as codes, others stay", () => {
  for (const mark of ["\u0320", "\u064e", "\u094d", "\u093e", "\u20dd"]) {
    assert.equal(shown(`x${mark.repeat(9)}y`), `x${`\\u{${mark.codePointAt(0).toString(16)}}`.repeat(9)}y`);
    assert.equal(shown(`x${mark.repeat(8)}y`), `x${mark.repeat(8)}y`);
  }
  for (const kept of ["cafe\u0301", "\u0915\u094d\u0937\u093f", "\ud55c\uae00", "\u0628\u0651\u064e", "\u0f67\u0f90\u0fb5\u0fa8\u0fb3\u0fba\u0fbc\u0fbb\u0f82"]) {
    assert.equal(shown(kept), kept);
  }
});

test("the sdk's marks are those of the page", () => {
  const rust = readFileSync(new URL("../../../crates/sdk/rust/src/marks.rs", import.meta.url), "utf8");
  assert.match(rust, /MARKS_MAX: usize = 8;/u);
  const edges = [.../const MARKS: \[u32; \d+\] = \[(.*?)\];/su.exec(rust)[1].matchAll(/0x(\w+)/gu)].map(([, code]) => parseInt(code, 16));
  const wrong = [];
  for (let point = 0, at = 0; point <= 0x10ffff; point += 1) {
    while (at < edges.length && edges[at + 1] < point) at += 2;
    const mark = at < edges.length && point >= edges[at];
    if (point >= 0xd800 && point <= 0xdfff) continue;
    const text = String.fromCodePoint(point);
    if (mark !== /\p{M}/u.test(text) && !(mark && /\p{Cn}/u.test(text))) wrong.push(point.toString(16));
  }
  assert.deepEqual(wrong, []);
});

test("no column of a sheet grows with what it holds", () => {
  const css = readFileSync(new URL("page.css", FRONTEND), "utf8");
  const rules = [...css.matchAll(/([^{}]+)\{([^{}]*)\}/gu)].map(([, names, body]) => [names, body]);
  const has = (name, text) => rules.some(([names, body]) => names.split(",").some((each) => each.trim() === name) && body.includes(text));
  for (const name of [".ask-body", ".ask-pinned", ".ask-rows"]) {
    assert.ok(has(name, "display: grid") && has(name, "grid-template-columns: minmax(0, 1fr)"), name);
  }
  const columns = rules.filter(([names]) => names.includes(".ask-")).flatMap(([, body]) => body.match(/grid-template-columns:[^;]*/gu) ?? []);
  assert.ok(columns.every((each) => /^grid-template-columns: (?:fit-content\(40%\) )?minmax\(0, 1fr\)$/u.test(each)), `${columns}`);
  for (const name of [".ask-value", ".ask-detail", ".ask-words"]) assert.ok(has(name, "white-space: break-spaces"), name);
  assert.ok(has(".ask-panel > .ask-pinned", "flex-shrink: 9999;"), "the title and the buttons stay before what scrolls");
  assert.ok(has(".ask-pinned + .ask-body", "flex-shrink: 99999999;"), "the words give way before what must be in view whole");
  for (const name of [".ask-value", ".ask-detail"]) assert.ok(has(name, "font: 12px/17px var(--mono)"), name);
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
  assert.equal(doc.activeElement.className, "ask-body");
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
    action: "Save a key you type", rows: [["Built-in plugin", "model-access"]], detail: "",
  }, "one", undefined, { screen: "Accounts" });
  const [field] = where(root, (node) => node.tag === "input");
  assert.equal(field.attrs.get("type"), "password");
  assert.equal(field.attrs.get("autocomplete"), "off");
  assert.equal(doc.activeElement, field);
  const drawn = texts(root).join("\n");
  for (const part of ["Save a key you type", "Asked by the Accounts screen.", "model-access"]) {
    assert.ok(drawn.includes(part), drawn);
  }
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
  const clock = { now: 0 };
  const timers = {
    set: (run, ms) => (live.set(++ids, { run, ms }), ids),
    clear: (timer) => live.delete(timer),
    now: () => clock.now,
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
  return { ...built, worker, hostCall, fire, caps, settled, shell, confirm, session, clock };
}

const asking = async () => ({ reply: { refused: {} }, uncertain: false, ask: ASK });

const FOLDER = Object.freeze({
  ...ASK, ticket: 7, kind: "folder", capability: "owner.set_projects_folder",
  action: "Choose your projects folder", rows: [], detail: "", review: false,
});

/** A frame whose act asks for a folder, over a dialog that answers as told. */
function picking(ask, ...picks) {
  const built = acting(async () => ({ reply: { refused: {} }, uncertain: false, ask }));
  const chosen = [];
  built.session.choose = async (ticket) => (chosen.push(ticket), picks.shift());
  const sheets = () => where(built.root, (node) => node.className.includes("ask-panel")).length;
  return { ...built, chosen, sheets };
}

test("one press opens the folder dialog with no sheet, and its pick is the approval", async () => {
  const { hostCall, chosen, sheets, settled, caps } = picking(FOLDER, { path: "/Users/o/projects" });
  hostCall(1);
  await tick();
  assert.deepEqual(chosen, [7]);
  assert.equal(sheets(), 0);
  assert.deepEqual(settled, [[7, true, undefined]]);
  assert.equal(caps(), 1);
});

test("a cancelled dialog sends a refusal and shows nothing", async () => {
  const { hostCall, sheets, settled } = picking(FOLDER, { cancelled: true });
  hostCall(1);
  await tick();
  assert.equal(sheets(), 0);
  assert.deepEqual(settled, [[7, false, undefined]]);
});

test("one press opens one dialog", async () => {
  const { hostCall, chosen, settled } = picking(FOLDER, { path: "/a" }, { path: "/b" });
  hostCall(1);
  await tick();
  hostCall(2);
  await tick();
  assert.deepEqual(chosen, [7]);
  assert.deepEqual(settled.map((call) => call[1]), [true, false]);
});

test("a folder asked for long after the press opens nothing", async () => {
  const { hostCall, chosen, sheets, settled, clock } = picking(FOLDER, { path: "/a" });
  clock.now += PRESS_MS + 1;
  hostCall(1);
  await tick();
  assert.deepEqual([chosen, sheets(), settled], [[], 0, [[7, false, undefined]]]);
});

test("an act the frame started itself opens no dialog", async () => {
  const live = [];
  const session = {
    answer: async () => ({ reply: { refused: {} }, uncertain: false, ask: FOLDER }),
    choose: async () => live.push("dialog"),
    settle: async (...args) => (live.push(args), { reply: { ok: 1 }, uncertain: false }),
    close: async () => undefined,
  };
  const places = place({ plugin: "projects-ui", page: "projects" });
  const { frame, workers } = setup({ places, session, hash: "#/home" });
  const [worker] = workers;
  worker.reply(page("Home", [GO]));
  frame.key(keyPress("n", { metaKey: true }));
  const act = worker.posted.at(-1);
  assert.equal(act.id, "new:open");
  worker.onmessage({ data: { type: "host_call", id: 1, call: act.call, capability: "owner.x", input: {} } });
  await tick();
  assert.deepEqual(live, [[7, false, undefined]]);
});

test("a move shows the picked folder for a second look before anything moves", async () => {
  const move = { ...FOLDER, capability: "projects.move_home", action: "Move your projects folder", review: true };
  const { hostCall, chosen, fire, confirm, settled, root } = picking(move, { path: "/Users/o/new" });
  hostCall(1);
  await tick();
  assert.deepEqual([chosen, settled], [[7], []]);
  assert.ok(texts(root).includes("/Users/o/new"));
  fire(ARM_MS);
  confirm().click(trusted());
  await tick();
  assert.deepEqual(settled, [[7, true, undefined]]);
});

test("a pick made after the owner left the screen writes nothing", async () => {
  let answer = null;
  const built = picking(FOLDER, new Promise((resolve) => { answer = resolve; }));
  built.hostCall(1);
  await tick();
  built.location.hash = "#/metrics";
  built.target.emit("hashchange");
  answer({ path: "/a" });
  await tick();
  assert.deepEqual(built.settled, [[7, false, undefined]]);
});

test("a dialog that does not open is said on a sheet", async () => {
  const { hostCall, sheets, root, settled } = picking(FOLDER, { failed: "folder_dialog_failed" });
  hostCall(1);
  await tick();
  assert.equal(sheets(), 1);
  assert.ok(texts(root).includes("The folder window did not open. Try again."));
  assert.ok(!texts(root).join(" ").includes("folder_dialog_failed"));
  assert.deepEqual(settled, []);
});

const UNREADABLE = "The name of that folder, or of a folder it is in, is not readable text. Rename it in your file manager, then pick it again.";

test("a picked folder whose name cannot be read is said as that, on the sheet and on another pick", async () => {
  const first = picking(FOLDER, { failed: "folder_name_unreadable" });
  first.hostCall(1);
  await tick();
  assert.ok(texts(first.root).includes(UNREADABLE));
  assert.ok(!texts(first.root).join(" ").includes("folder_name_unreadable"));
  const again = picking(FOLDER, { failed: "folder_dialog_failed" }, { failed: "folder_name_unreadable" });
  again.hostCall(1);
  await tick();
  again.fire(ARM_MS);
  where(again.root, (node) => node.tag === "button" && node.className.includes("primary"))[0].click(trusted());
  await tick();
  assert.deepEqual(again.chosen, [7, 7]);
  assert.ok(texts(again.root).includes(UNREADABLE));
  assert.deepEqual(again.settled, []);
});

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

test("a sheet shows a long run of blanks short, so no words are pushed out of sight", () => {
  const { root, ask } = sheetOver();
  ask.open({ ...ASK, rows: [["Answer", `yes${" ".repeat(400)}and delete`]] }, "one");
  const [body] = where(root, (node) => node.className === "ask-body");
  assert.ok(texts(body).includes("yes [blank space] and delete"), JSON.stringify(texts(body)));
});
