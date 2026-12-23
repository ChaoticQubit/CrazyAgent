import assert from "node:assert/strict";
import test from "node:test";

import { FRONTEND, recording, trusted, where } from "./frame-support.mjs";

const { createMount } = await import(new URL("mount.js", FRONTEND).href);
const { view } = await import(new URL("view.js", FRONTEND).href);

/** A page with a field below a list of lines. Inputs: the lines and the field's saved value. */
function listed(lines, saved) {
  const parts = [
    ...lines.map((line) => ({ kind: "text", text: line, tone: "normal" })),
    { kind: "field", id: "name", label: "Name", value: saved, multiline: false },
  ];
  return {
    root: 0,
    nodes: [
      { component: { kind: "stack", direction: "column", gap: 2 }, children: parts.map((_, at) => at + 1) },
      ...parts.map((component) => ({ component })),
    ],
  };
}

function typing(saved) {
  const doc = recording();
  const root = doc.createElement("div");
  doc.body.append(root);
  const mount = createMount(doc, root, { act() {}, retry() {} });
  mount.update(view(listed(["one"], saved), "p"));
  const input = () => where(root, (node) => node.tag === "input")[0];
  const type = (text) => {
    input().focus();
    Object.assign(input(), { value: text, selectionStart: 2, selectionEnd: 3 });
    input().setSelectionRange = (start, end) => Object.assign(input(), { selectionStart: start, selectionEnd: end });
    input().listeners.get("input")(trusted());
  };
  return { doc, mount, input, type };
}

test("a redraw that moves the field keeps the typed text, the focus and the caret", () => {
  const { doc, mount, input, type } = typing("");
  type("draft");
  const before = input();
  const made = doc.createElement;
  doc.createElement = (tag) => Object.assign(made(tag), {
    setSelectionRange(start, end) { Object.assign(this, { selectionStart: start, selectionEnd: end }); },
  });
  mount.update(view(listed(["new", "one"], ""), "p"));
  assert.notEqual(input(), before, "the field was built again");
  assert.equal(input().value, "draft");
  assert.equal(doc.activeElement, input());
  assert.deepEqual([input().selectionStart, input().selectionEnd], [2, 3]);
});

test("a change saved elsewhere does not replace the field the owner is typing in", () => {
  const { mount, input, type } = typing("old");
  type("mine");
  mount.update(view(listed(["one"], "theirs"), "p"));
  assert.equal(input().value, "mine");
});

test("a change saved elsewhere reaches a field the owner is not typing in", () => {
  const { doc, mount, input, type } = typing("old");
  type("mine");
  doc.activeElement = null;
  mount.update(view(listed(["one"], "theirs"), "p"));
  assert.equal(input().value, "theirs");
});
