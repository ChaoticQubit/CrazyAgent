import assert from "node:assert/strict";
import test from "node:test";
import { blockWebMenu } from "../frontend/context-menu.js";

function clicked(target) {
  const listeners = {};
  blockWebMenu({ addEventListener: (type, run) => { listeners[type] = run; } });
  let cancelled = false;
  listeners.contextmenu({ target, preventDefault: () => { cancelled = true; } });
  return cancelled;
}

test("a right-click outside editable text is cancelled", () => {
  for (const target of [
    { tagName: "DIV" },
    { tagName: "BUTTON" },
    { tagName: "INPUT", type: "checkbox" },
    { tagName: "INPUT", type: "submit" },
    { tagName: "SELECT" },
    null,
  ]) {
    assert.equal(clicked(target), true, JSON.stringify(target));
  }
});

test("a right-click in editable text keeps the system menu", () => {
  for (const target of [
    { tagName: "TEXTAREA" },
    { tagName: "INPUT", type: "text" },
    { tagName: "INPUT", type: "password" },
    { tagName: "INPUT", type: "search" },
    { tagName: "DIV", isContentEditable: true },
  ]) {
    assert.equal(clicked(target), false, JSON.stringify(target));
  }
});
