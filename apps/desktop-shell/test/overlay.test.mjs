import assert from "node:assert/strict";
import test from "node:test";

import { FRONTEND, recording, trusted, where } from "./frame-support.mjs";

const { createMount } = await import(new URL("mount.js", FRONTEND).href);
const { view } = await import(new URL("view.js", FRONTEND).href);
const { checkReply } = await import(new URL("sdk/ui.js", FRONTEND).href);

function page(...components) {
  const nodes = [{ component: { kind: "stack", direction: "column", gap: 2 }, children: [] }];
  const add = (component, parent) => {
    const { children, ...own } = component;
    nodes[parent].children = [...(nodes[parent].children ?? []), nodes.length];
    const at = nodes.push({ component: own }) - 1;
    for (const child of children ?? []) add(child, at);
  };
  for (const component of components) add(component, 0);
  const verdict = checkReply({ page: { root: 0, nodes }, kinds: [] });
  assert.ok(verdict.ok, JSON.stringify(verdict));
  return view(verdict.reply.page, "p");
}

const button = (label, id) => ({ kind: "button", label, action: { id, inputs: [] } });
const opener = button("Delete", "delete");
const ask = (close, ...children) => ({
  kind: "dialog", title: "Delete x?", ...(close === null ? {} : { close }), children,
});
const confirm = ask("keep", button("Cancel", "keep"), button("Delete it", "confirm"));

function setup(frameClass = null) {
  const doc = recording();
  const made = doc.createElement;
  doc.createElement = (tag) => Object.assign(made(tag), { tagName: tag.toUpperCase() });
  doc.addEventListener = () => {};
  let root = doc.createElement("div");
  doc.body.append(root);
  if (frameClass !== null) {
    const panel = doc.createElement("div");
    panel.className = frameClass;
    doc.body.append(panel);
    panel.append(root);
  }
  const acts = [];
  const mount = createMount(doc, root, { retry() {}, act: (id, inputs) => { acts.push([id, inputs]); return true; } });
  const found = (match) => where(root, match);
  const byText = (text) => found((node) => node.tag === "button" && node.textContent === text)[0];
  const backdrop = () => found((node) => node.className.includes("page-overlay"))[0];
  const panel = () => found((node) => node.getAttribute("role") === "dialog")[0];
  const send = (type, extra = {}) => {
    const seen = { stopped: false, prevented: false };
    const event = trusted({
      target: backdrop(), stopPropagation: () => { seen.stopped = true; },
      preventDefault: () => { seen.prevented = true; }, ...extra,
    });
    backdrop().listeners.get(type)(event);
    return seen;
  };
  return { doc, mount, acts, byText, backdrop, panel, send };
}

test("a dialog draws over the page as a modal and takes the focus itself", () => {
  const { doc, mount, byText, panel } = setup();
  mount.update(page(opener));
  byText("Delete").focus();
  mount.update(page(opener, confirm));
  assert.equal(panel().getAttribute("aria-modal"), "true");
  assert.equal(doc.activeElement, panel());
});

test("a field that asks for the focus gets it when its dialog opens", () => {
  const { doc, mount, byText } = setup();
  mount.update(page(opener));
  byText("Delete").focus();
  mount.update(page(opener, ask(null, { kind: "field", id: "name", label: "Name", value: "", multiline: false, focus: true })));
  assert.equal(doc.activeElement.tag, "input");
});

test("closing gives the focus back to the control that opened it", () => {
  const { doc, mount, byText } = setup();
  mount.update(page(opener));
  byText("Delete").focus();
  mount.update(page(opener, confirm));
  mount.update(page(opener));
  assert.equal(doc.activeElement, byText("Delete"));
});

test("a redraw while open neither moves the focus nor clears what was typed", () => {
  const { doc, mount, panel } = setup();
  const typed = { kind: "field", id: "name", label: "Name", value: "", multiline: false };
  const draw = (words) => mount.update(page({ kind: "text", text: words, tone: "normal" }, ask("keep", typed, button("Cancel", "keep"))));
  draw("one");
  const [input] = where(panel(), (node) => node.tag === "input");
  input.focus();
  input.value = "abc";
  input.listeners.get("input")(trusted({ target: input }));
  draw("two");
  assert.equal(doc.activeElement, input);
  assert.equal(input.value, "abc");
});

test("Esc and a press on the backdrop run what the dialog's close button runs", () => {
  const { mount, acts, send, byText } = setup();
  mount.update(page(confirm));
  assert.deepEqual(send("keydown", { key: "Escape" }), { stopped: true, prevented: true });
  send("mousedown");
  send("click");
  assert.deepEqual(acts, [["keep", {}], ["keep", {}]]);
  send("mousedown", { target: byText("Delete it") });
  send("click");
  send("mousedown");
  send("click", { target: byText("Delete it") });
  assert.equal(acts.length, 2);
});

test("a dialog with no close action stays until its own button is pressed", () => {
  const { mount, acts, send } = setup();
  mount.update(page(ask(null, button("OK", "ok"))));
  send("keydown", { key: "Escape" });
  send("mousedown");
  send("click");
  assert.deepEqual(acts, []);
});

test("Tab goes round the dialog's controls and every key stays in it", () => {
  const { doc, mount, byText, send } = setup();
  mount.update(page(opener, confirm));
  const press = (shiftKey) => send("keydown", { key: "Tab", shiftKey });
  press(false);
  assert.equal(doc.activeElement, byText("Cancel"));
  press(false);
  assert.equal(doc.activeElement, byText("Delete it"));
  press(false);
  assert.equal(doc.activeElement, byText("Cancel"));
  press(true);
  assert.equal(doc.activeElement, byText("Delete it"));
  assert.equal(send("keydown", { key: "[", metaKey: true }).stopped, true);
});

test("a dialog inside the frame's own overlay leaves its keys and focus to the frame", () => {
  const { doc, mount, send } = setup("overlay-panel");
  const close = doc.createElement("button");
  doc.body.append(close);
  close.focus();
  mount.update(page(confirm));
  assert.equal(doc.activeElement, close);
  assert.deepEqual(send("keydown", { key: "Escape" }), { stopped: false, prevented: false });
});

test("a drawer replaced by its confirm gets the focus back on the button that asked", () => {
  const { doc, mount, byText } = setup();
  const drawer = { kind: "drawer", title: "Account", close: "close", children: [button("Close", "close"), button("Delete account", "remove")] };
  mount.update(page(opener));
  byText("Delete").focus();
  mount.update(page(opener, drawer));
  byText("Delete account").focus();
  mount.update(page(opener, confirm));
  mount.update(page(opener, drawer));
  assert.equal(doc.activeElement, byText("Delete account"));
  mount.update(page(opener));
  assert.equal(doc.activeElement, byText("Delete"));
});
