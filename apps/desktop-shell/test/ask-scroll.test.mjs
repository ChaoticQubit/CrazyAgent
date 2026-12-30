import assert from "node:assert/strict";
import test from "node:test";
import { FRONTEND, keyPress, recording, texts, trusted, where } from "./frame-support.mjs";

const { ARM_MS, createAsk } = await import(new URL("ask.js", FRONTEND).href);
const { LINE_PX } = await import(new URL("ask-seen.js", FRONTEND).href);

const BELOW = "There is more below. Scroll to the end, then you can confirm.";
const ABOVE = "You have not seen all of this. Scroll up to the part you skipped, then you can confirm.";
const LOW = "Make the window taller.";
const VIEW = 400;
const ASK = Object.freeze({
  ticket: 1, kind: "confirm", plugin: "packs-ui", action: "Import skills", words: "Copy the skills shown.",
  rows: [["Skill", "tidy"]], detail: "",
});

/** A sheet whose body is as tall as the test says, armed. Inputs: the ask, the height of what
 * the body holds and of its view. */
function sheetOf({ ask = ASK, all = 2000, view = VIEW, from = { screen: "Skills" } } = {}) {
  const doc = recording();
  const watches = [];
  doc.defaultView = { ResizeObserver: class {
    constructor(run) { Object.assign(this, { run, seen: [] }); watches.push(this); }
    observe(node) { this.seen.push(node); }
    disconnect() {}
  } };
  const root = doc.createElement("div");
  doc.body.append(root);
  const armed = [];
  const sheet = createAsk({
    document: doc, root, timers: { set: (run, ms) => armed.push({ run, ms }), clear() {} }, changed: () => {},
  });
  const answers = [];
  sheet.open(ask, "one", null, from).then((answer) => answers.push(answer));
  const [body] = where(root, (node) => node.className === "ask-body");
  const [cancel, go] = where(root, (node) => node.className === "ask-bar")[0].childNodes;
  const [hint] = where(root, (node) => node.className === "ask-more");
  const [panel] = where(root, (node) => node.attrs.get("role") === "dialog");
  const [backdrop] = where(root, (node) => node.className.includes("ask-backdrop"));
  const sized = (sizes) => {
    Object.assign(body, sizes);
    watches.at(-1).run();
  };
  sized({ scrollHeight: all, clientHeight: view, clientWidth: 480, scrollTop: 0 });
  const scroll = (top, node = body) => {
    node.scrollTop = Math.max(0, Math.min(top, node.scrollHeight - node.clientHeight));
    node.listeners.get("scroll")();
  };
  const key = (name, extra) => {
    const event = keyPress(name, extra);
    const before = body.scrollTop;
    panel.listeners.get("keydown")(event);
    backdrop.listeners.get("keydown")(event);
    if (body.scrollTop !== before) body.listeners.get("scroll")();
    return event;
  };
  const press = () => {
    panel.listeners.get("pointerdown")(trusted());
    go.listeners.get("click")(trusted());
  };
  const arm = () => armed.find((timer) => timer.ms === ARM_MS).run();
  return { doc, root, body, cancel, go, hint, answers, sized, scroll, key, press, arm, watch: () => watches.at(-1) };
}

const tick = () => new Promise((resolve) => setImmediate(resolve));
const waits = ({ go, hint }) => [go.attrs.get("aria-disabled") ?? null, hint.hidden ? null : hint.textContent];

test("a sheet with more below says so, and Confirm does nothing until the end was shown", async () => {
  const sheet = sheetOf();
  sheet.arm();
  assert.deepEqual(waits(sheet), ["true", BELOW]);
  assert.equal(sheet.go.attrs.has("disabled"), false, "the keyboard still reaches it, to hear why");
  assert.equal(sheet.go.attrs.get("aria-describedby"), "ask-more");
  assert.deepEqual([sheet.hint.attrs.get("id"), sheet.hint.attrs.get("role")], ["ask-more", "status"]);
  sheet.press();
  await tick();
  assert.deepEqual(sheet.answers, []);
  assert.equal(sheet.hint.textContent, `Nothing is confirmed yet. ${BELOW}`);
  assert.equal(sheet.doc.activeElement, sheet.go, "keys still reach the sheet after a press by mouse");
  for (let top = 0; top < 1600; top += 300) sheet.scroll(top);
  assert.equal(sheet.go.attrs.get("aria-disabled"), "true", "one line is still below");
  sheet.scroll(1600);
  assert.deepEqual(waits(sheet), [null, null]);
  assert.equal(sheet.go.attrs.has("aria-describedby"), false);
  sheet.press();
  await tick();
  assert.deepEqual(sheet.answers, [{ approve: true }]);
});

test("a sheet that fits says nothing and confirms after the first moment", async () => {
  const sheet = sheetOf({ all: VIEW });
  assert.equal(sheet.go.attrs.has("disabled"), true);
  sheet.press();
  sheet.arm();
  assert.deepEqual(waits(sheet), [null, null]);
  sheet.press();
  await tick();
  assert.deepEqual(sheet.answers, [{ approve: true }]);
});

test("a jump to the end leaves the middle unseen and says to scroll up", () => {
  const sheet = sheetOf();
  sheet.arm();
  sheet.scroll(1600);
  assert.deepEqual(waits(sheet), ["true", ABOVE]);
  for (let top = 1600; top > 0; top -= 300) sheet.scroll(top);
  assert.deepEqual(waits(sheet), [null, null], "read upwards is read too");
});

test("another width forgets what was seen, another height of the window does not", () => {
  const sheet = sheetOf();
  sheet.arm();
  for (let top = 0; top <= 1600; top += 200) sheet.scroll(top);
  sheet.sized({ clientHeight: 200 });
  assert.deepEqual(waits(sheet), [null, null]);
  sheet.sized({ clientWidth: 300, scrollHeight: 2600 });
  assert.deepEqual(waits(sheet), ["true", ABOVE]);
});

test("larger text of the same width forgets what was seen", () => {
  const sheet = sheetOf();
  sheet.arm();
  for (let top = 0; top <= 1600; top += 200) sheet.scroll(top);
  sheet.sized({ scrollHeight: 3000 });
  assert.equal(sheet.go.attrs.get("aria-disabled"), "true");
});

test("a part opened at the end leaves only itself unseen", () => {
  const sheet = sheetOf({ ask: { ...ASK, detail: "{}" } });
  const parts = [[0, 40], [48, 1900], [1956, 44]].map(([offsetTop, offsetHeight]) => ({ offsetTop, offsetHeight }));
  Object.assign(sheet.body, { children: parts, offsetTop: 0 });
  sheet.arm();
  sheet.watch().run();
  for (let top = 0; top <= 1600; top += 200) sheet.scroll(top);
  assert.deepEqual(waits(sheet), [null, null]);
  parts[2].offsetHeight = 844;
  sheet.sized({ scrollHeight: 2800 });
  assert.deepEqual(waits(sheet), ["true", BELOW]);
  sheet.key("End");
  sheet.key("End");
  sheet.key("End");
  assert.deepEqual(waits(sheet), [null, null]);
});

test("a view too low for a line counts nothing and asks for a taller window", () => {
  const sheet = sheetOf({ view: LINE_PX });
  sheet.arm();
  for (let top = 0; top < 2000; top += 10) sheet.scroll(top);
  assert.deepEqual(waits(sheet), ["true", LOW]);
});

test("Page Down, Space, the arrows and End scroll from Cancel or the text and skip no line", () => {
  for (const [name, at] of [["PageDown", "cancel"], ["ArrowDown", "cancel"], ["End", "cancel"], [" ", "body"]]) {
    const sheet = sheetOf();
    sheet.arm();
    sheet[at].focus();
    let steps = 0;
    while (sheet.go.attrs.get("aria-disabled") === "true") {
      const before = sheet.body.scrollTop;
      assert.equal(sheet.key(name).prevented, 1, name);
      const step = sheet.body.scrollTop - before;
      assert.ok(step > 0 && step <= VIEW - LINE_PX, `${name} moved ${step}`);
      steps += 1;
      assert.ok(steps < 100, name);
    }
    assert.equal(sheet.body.scrollTop, 1600, name);
    assert.equal(sheet.doc.activeElement, sheet[at], name);
  }
});

/** Turns the wheel over the body. Output: whether the sheet took the step over. */
function wheel(sheet, deltaY, extra = {}) {
  let taken = false;
  sheet.body.listeners.get("wheel")({ deltaY, preventDefault: () => { taken = true; }, ...extra });
  if (!taken && extra.ctrlKey !== true) sheet.scroll(sheet.body.scrollTop + deltaY);
  else sheet.scroll(sheet.body.scrollTop);
  return taken;
}

test("a wheel step longer than a low view stops at the next line, both ways, and reads it all", () => {
  const sheet = sheetOf({ view: 45 });
  sheet.arm();
  for (let turns = 0; sheet.go.attrs.get("aria-disabled") === "true"; turns += 1) {
    const before = sheet.body.scrollTop;
    assert.equal(wheel(sheet, 100), before + 45 - LINE_PX < 1955);
    assert.equal(sheet.body.scrollTop, Math.min(before + 45 - LINE_PX, 1955));
    assert.ok(turns < 100);
  }
  assert.equal(sheet.body.scrollTop, 1955);
  assert.equal(wheel(sheet, -100), true);
  assert.equal(sheet.body.scrollTop, 1930);
  assert.equal(wheel(sheet, 100, { ctrlKey: true }), false, "a pinch is not a scroll");
});

test("a wheel step a view can hold is left to the browser", () => {
  const sheet = sheetOf();
  sheet.arm();
  assert.equal(wheel(sheet, 100), false);
  assert.equal(sheet.body.scrollTop, 100);
  assert.equal(wheel(sheet, 9999), true);
  assert.equal(sheet.body.scrollTop, 100 + VIEW - LINE_PX);
  sheet.scroll(1600);
  assert.equal(wheel(sheet, 50), false, "at the end there is nothing to skip");
});

test("a window too low to read in says so until it has another size", () => {
  const sheet = sheetOf({ view: LINE_PX });
  const [backdrop] = where(sheet.root, (node) => node.className.includes("ask-backdrop"));
  sheet.arm();
  assert.deepEqual(waits(sheet), ["true", LOW]);
  sheet.sized({ clientHeight: 60 });
  assert.deepEqual(waits(sheet), ["true", LOW], "the shorter line made that room");
  backdrop.clientHeight = 500;
  sheet.sized({ clientHeight: 60 });
  assert.deepEqual(waits(sheet), ["true", BELOW]);
});

test("two steps before the page is drawn go no further than one", () => {
  const sheet = sheetOf();
  sheet.arm();
  const [backdrop] = where(sheet.root, (node) => node.className.includes("ask-backdrop"));
  const down = () => backdrop.listeners.get("keydown")(keyPress("PageDown"));
  down();
  down();
  assert.equal(sheet.body.scrollTop, VIEW - LINE_PX);
});

test("Home, Page Up and Shift with Space go back, and Space on a button is left to the button", () => {
  const sheet = sheetOf();
  sheet.arm();
  sheet.scroll(300);
  sheet.scroll(600);
  sheet.key("PageUp");
  assert.equal(sheet.body.scrollTop, 220);
  sheet.body.focus();
  sheet.scroll(600);
  sheet.key(" ", { shiftKey: true });
  assert.equal(sheet.body.scrollTop, 220);
  sheet.key("Home");
  assert.equal(sheet.body.scrollTop, 0);
  for (const node of ["cancel", "go"]) {
    sheet[node].focus();
    assert.equal(sheet.key(" ").prevented, 0, node);
  }
  assert.equal(sheet.key("ArrowDown", { metaKey: true }).prevented, 0);
  assert.equal(sheet.body.scrollTop, 0);
});

test("a press that began before the end was shown confirms nothing", async () => {
  const sheet = sheetOf();
  sheet.arm();
  const [panel] = where(sheet.root, (node) => node.attrs.get("role") === "dialog");
  panel.listeners.get("pointerdown")(trusted());
  for (let top = 0; top <= 1600; top += 200) sheet.scroll(top);
  sheet.go.listeners.get("click")(trusted());
  await tick();
  assert.deepEqual(sheet.answers, []);
  sheet.press();
  await tick();
  assert.deepEqual(sheet.answers, [{ approve: true }]);
});

test("a press that began too early confirms nothing even when its end finds the sheet fits", async () => {
  const sheet = sheetOf();
  sheet.arm();
  const [panel] = where(sheet.root, (node) => node.attrs.get("role") === "dialog");
  panel.listeners.get("pointerdown")(trusted());
  Object.assign(sheet.body, { scrollHeight: VIEW });
  sheet.go.listeners.get("click")(trusted());
  await tick();
  assert.deepEqual(sheet.answers, []);
});

test("Enter in the key field saves no key before the end was shown, and its arrows stay its own", async () => {
  const sheet = sheetOf({ ask: { ...ASK, kind: "secret", hosts: ["openrouter.ai"] } });
  sheet.arm();
  const [field] = where(sheet.root, (node) => node.tag === "input");
  const [panel] = where(sheet.root, (node) => node.attrs.get("role") === "dialog");
  const enter = () => [panel, field].forEach((node) => node.listeners.get("keydown")(keyPress("Enter")));
  field.value = "sk-canary";
  enter();
  await tick();
  assert.deepEqual([sheet.answers, field.value], [[], "sk-canary"]);
  assert.equal(sheet.hint.textContent, `Nothing is confirmed yet. ${BELOW}`);
  field.focus();
  assert.equal(sheet.key("ArrowDown").prevented, 0);
  assert.equal(sheet.key("PageDown").prevented, 1);
  for (let top = sheet.body.scrollTop; top <= 1600; top += 200) sheet.scroll(top);
  sheet.scroll(1600);
  enter();
  await tick();
  assert.deepEqual(sheet.answers, [{ approve: true, key: "sk-canary" }]);
});

test("a long value that scrolls in place is read to its end too, by name", () => {
  const push = { kind: "push", action: "Replace the remote branch?", verb: "Replace", words: "Nothing else is sent.", detail: "",
    rows: [["Address", "x".repeat(2000), "long"]] };
  const sheet = sheetOf({ ask: push, all: VIEW, from: { screen: "IDE" } });
  const [long] = where(sheet.root, (node) => node.className === "ask-value ask-long");
  Object.assign(long, { scrollHeight: 300, clientHeight: 46, clientWidth: 400 });
  sheet.arm();
  assert.deepEqual(waits(sheet), ["true", "There is more in Address. Scroll to its end, then you can confirm."]);
  assert.ok(sheet.watch().seen.includes(long));
  const [backdrop] = where(sheet.root, (node) => node.className.includes("ask-backdrop"));
  for (let steps = 0; steps < 20; steps += 1) {
    const before = long.scrollTop;
    backdrop.listeners.get("keydown")(keyPress("PageDown"));
    if (long.scrollTop !== before) long.listeners.get("scroll")();
  }
  assert.deepEqual(waits(sheet), [null, null]);
  assert.ok(texts(sheet.root).includes("Replace"));
});
