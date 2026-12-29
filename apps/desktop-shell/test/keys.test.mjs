import assert from "node:assert/strict";
import test from "node:test";

const FRONTEND = new URL("../frontend/", import.meta.url);
const { dispatch, keyHints, keyTable, shortcutKey } = await import(new URL("keys.js", FRONTEND).href);
const { checkInput } = await import(new URL("sdk/ui.js", FRONTEND).href);

function press(key, extra = {}) {
  return {
    isTrusted: true, key, metaKey: false, ctrlKey: false, altKey: false, shiftKey: false,
    prevented: 0, preventDefault() { this.prevented += 1; }, ...extra,
  };
}

test("the shortcut key is Cmd alone on a Mac and Ctrl alone elsewhere, never with Alt", () => {
  assert.ok(shortcutKey(press("/", { metaKey: true }), true));
  assert.ok(!shortcutKey(press("/", { ctrlKey: true }), true));
  assert.ok(!shortcutKey(press("/", { metaKey: true, ctrlKey: true }), true));
  assert.ok(shortcutKey(press("/", { ctrlKey: true }), false));
  assert.ok(!shortcutKey(press("/", { metaKey: true }), false));
  assert.ok(!shortcutKey(press("/", { metaKey: true, altKey: true }), true));
  assert.ok(!shortcutKey(press("/"), true));
});

test("the table lists its keys and its hints name this platform's key", () => {
  const table = keyTable(true);
  assert.deepEqual(table.map((entry) => entry.keys), ["Cmd+K", "Cmd+/", "Cmd+N", "Cmd+,", "Cmd+[  Cmd+]", "Cmd+1  Cmd+2  ...", "Esc"]);
  assert.ok(Object.isFrozen(table));
  assert.deepEqual(keyHints(table, "Cmd").filter((hint) => hint.keys === "Cmd+/" || hint.keys === "Esc"), [
    { keys: "Cmd+/", meaning: "Keyboard shortcuts" },
    { keys: "Esc", meaning: "Close a dialog or panel" },
  ]);
  assert.deepEqual(keyHints(keyTable(false), "Ctrl").map((hint) => hint.keys), ["Ctrl+K", "Ctrl+/", "Ctrl+N", "Ctrl+,", "Ctrl+[  Ctrl+]", "Ctrl+1  Ctrl+2  ...", "Esc"]);
  const input = { client: "desktop", keys: keyHints(table, "Cmd"), arrows: { left: "l", right: "r", up: "u", down: "d" }, modifier: "Cmd", page: "main", target: { kind: "none" } };
  assert.equal(checkInput(input), null);
});

test("a trusted shortcut runs its action once and is consumed when handled", () => {
  const ran = [];
  const table = keyTable(true);
  const slash = press("/", { metaKey: true });
  assert.equal(dispatch(table, slash, (action) => { ran.push(action); return true; }), true);
  assert.deepEqual(ran, ["keys-help"]);
  assert.equal(slash.prevented, 1);
  const esc = press("Escape");
  assert.equal(dispatch(table, esc, (action) => { ran.push(action); return true; }), true);
  assert.deepEqual(ran, ["keys-help", "close"]);
  assert.equal(esc.prevented, 1);
});

test("an action that reports not handled leaves the key alone", () => {
  const esc = press("Escape");
  assert.equal(dispatch(keyTable(true), esc, () => false), false);
  assert.equal(esc.prevented, 0);
});

test("an untrusted, modified or unrelated key runs nothing", () => {
  const table = keyTable(true);
  const ran = [];
  const run = (action) => { ran.push(action); return true; };
  for (const event of [
    press("/", { metaKey: true, isTrusted: false }), press("Escape", { isTrusted: undefined }),
    press("Escape", { metaKey: true }), press("Escape", { shiftKey: true }),
    press("/", { ctrlKey: true }), press("/"), press("j", { metaKey: true }),
  ]) {
    assert.equal(dispatch(table, event, run), false);
    assert.equal(event.prevented, 0);
  }
  assert.deepEqual(ran, []);
});
