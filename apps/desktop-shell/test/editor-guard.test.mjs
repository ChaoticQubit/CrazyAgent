import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import { test } from "node:test";
import { runInNewContext } from "node:vm";

const SOURCE = readFileSync(new URL("../src/editor_guard.js", import.meta.url), "utf8");

class HTMLTextAreaElement {}
class HTMLInputElement {}

/** Runs the guard over a stand-in window. Output: its listeners by event name. */
function guard() {
  const heard = {};
  runInNewContext(SOURCE, {
    HTMLTextAreaElement,
    HTMLInputElement,
    addEventListener(name, listener, capture) {
      assert.equal(capture, true, "the guard hears an event before the page does");
      heard[name] = listener;
    },
  });
  return heard;
}

function insert(data, more = {}) {
  const done = [];
  guard().beforeinput({ inputType: "insertText", data, cancelable: true, preventDefault: () => done.push("prevented"), stopImmediatePropagation: () => done.push("stopped"), ...more });
  return done;
}

function typed(Kind, value, caret, more = {}) {
  const field = Object.assign(new Kind(), { value, selectionStart: caret, at: null, setSelectionRange(from, to) { this.at = [from, to]; }, ...more });
  guard().input({ target: field });
  return [field.value, field.at];
}

test("an insert of control characters alone never happens", () => {
  for (const data of ["\u0000", "\u001c", "\u001d\u001e", "\u000b\u000c"]) {
    assert.deepEqual(insert(data), ["prevented", "stopped"], JSON.stringify(data));
  }
});

test("any other input is left to the page", () => {
  for (const data of ["a", "a\u001c", "\t", "\n", "\r", "é", "", null]) assert.deepEqual(insert(data), [], JSON.stringify(data));
  assert.deepEqual(insert("\u001c", { inputType: "deleteContentBackward" }), []);
  assert.deepEqual(insert("\u001c", { cancelable: false }), []);
});

test("a control character that got into a text field is taken out and the caret kept", () => {
  assert.deepEqual(typed(HTMLTextAreaElement, "ab\u001cc\u001dd", 4), ["abcd", [3, 3]]);
  assert.deepEqual(typed(HTMLInputElement, "a\u001cb", null, { type: "search" }), ["ab", [2, 2]]);
  assert.deepEqual(typed(HTMLTextAreaElement, "a\tb\r\n", 1), ["a\tb\r\n", null]);
});

test("a field that holds no text is left alone", () => {
  assert.deepEqual(typed(HTMLInputElement, "a\u001cb", 1, { type: "range" }), ["a\u001cb", null]);
  assert.deepEqual(typed(Object, "a\u001cb", 1), ["a\u001cb", null]);
});
