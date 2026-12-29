import assert from "node:assert/strict";
import test from "node:test";

const FRONTEND = new URL("../frontend/", import.meta.url);
const { createMount } = await import(new URL("mount.js", FRONTEND).href);
const { view } = await import(new URL("view.js", FRONTEND).href);
const { checkReply } = await import(new URL("sdk/ui.js", FRONTEND).href);

let focused = null;

class Node {
  constructor(tag) {
    Object.assign(this, { tag, childNodes: [], parentNode: null, className: "", own: "", held: "" });
    this.attrs = new Map();
    this.listeners = new Map();
    this.style = { setProperty() {}, removeProperty() {} };
  }

  get nextSibling() {
    const at = this.parentNode === null ? -1 : this.parentNode.childNodes.indexOf(this);
    return at < 0 ? null : this.parentNode.childNodes[at + 1] ?? null;
  }

  get textContent() { return this.own; }

  set textContent(value) {
    for (const kid of this.childNodes) kid.parentNode = null;
    this.childNodes = [];
    this.own = value;
  }

  get value() { return this.held; }
  set value(next) { this.held = next; }
  setAttribute(name, value) { this.attrs.set(name, value); }
  removeAttribute(name) { this.attrs.delete(name); }
  focus() { focused = this; }
  addEventListener(type, run) { this.listeners.set(type, run); }
  append(...nodes) { for (const node of nodes) this.insertBefore(node, null); }

  insertBefore(node, ref) {
    if (node.parentNode !== null) node.parentNode.removeChild(node);
    const at = ref === null ? this.childNodes.length : this.childNodes.indexOf(ref);
    this.childNodes.splice(at, 0, node);
    node.parentNode = this;
    return node;
  }

  removeChild(node) {
    this.childNodes.splice(this.childNodes.indexOf(node), 1);
    node.parentNode = null;
    return node;
  }

  replaceChild(node, old) {
    this.childNodes[this.childNodes.indexOf(old)] = node;
    old.parentNode = null;
    node.parentNode = this;
    return old;
  }
}

const trusted = (extra = {}) => ({ isTrusted: true, key: "", prevented: 0, preventDefault() { this.prevented += 1; }, ...extra });
const doc = { createElement: (tag) => new Node(tag), createElementNS: (_ns, tag) => new Node(tag) };

function walk(node, found = []) {
  found.push(node);
  for (const kid of node.childNodes) walk(kid, found);
  return found;
}

const byTag = (node, tag) => walk(node).filter((item) => item.tag === tag);
const byRole = (node, role) => walk(node).filter((item) => item.attrs.get("role") === role);

function bubble(target, type, extra = {}) {
  const event = trusted({ target, ...extra });
  for (let node = target; node !== null; node = node.parentNode) node.listeners.get(type)?.(event);
  return event;
}

function mounted(nodes) {
  const sent = [];
  const container = doc.createElement("main");
  const mount = createMount(doc, container, { retry() {}, act: (id, inputs) => sent.push([id, inputs]) });
  const verdict = checkReply({ page: { root: 0, nodes }, kinds: [] });
  assert.ok(verdict.ok, JSON.stringify(verdict));
  mount.update(view(verdict.reply.page));
  return { sent, container };
}

const act = (id, inputs = []) => ({ id, inputs });
const text = { kind: "text", text: "plain", tone: "normal" };

test("a form save inside an actioned card sends save and never open", () => {
  const field = { kind: "field", id: "name", label: "Name", value: "", multiline: false };
  const { sent, container } = mounted([
    { component: { kind: "card", action: act("open") }, children: [1] },
    { component: { kind: "form", id: "fo", label: "Save", submit: act("save", ["name"]) }, children: [2] },
    { component: field },
  ]);
  const save = byTag(container, "button").find((node) => node.attrs.get("type") === "submit");
  bubble(save, "click");
  bubble(byTag(container, "form")[0], "submit");
  assert.deepEqual(sent.map(([id]) => id), ["save"]);
});

test("a click into a field, a switch or a tab inside an actioned card sends no open, and plain text still does", () => {
  const { sent, container } = mounted([
    { component: { kind: "card", action: act("open") }, children: [1, 2, 3, 4] },
    { component: { kind: "field", id: "name", label: "Name", value: "", multiline: false } },
    { component: { kind: "switch", id: "sw", label: "Sw", on: false } },
    { component: { kind: "tabs", id: "tb", labels: ["One", "Two"], selected: 0 }, children: [5, 6] },
    { component: text },
    { component: text },
    { component: text },
  ]);
  bubble(byTag(container, "input")[0], "click");
  bubble(byRole(container, "switch")[0], "click");
  bubble(byRole(container, "tab")[1], "click");
  assert.deepEqual(sent, []);
  bubble(walk(container).find((node) => node.own === "plain"), "click");
  assert.deepEqual(sent.map(([id]) => id), ["open"]);
});

test("a click on the actioned card itself and on a card inside a card sends only the nearest act", () => {
  const { sent, container } = mounted([
    { component: { kind: "card", action: act("outer") }, children: [1] },
    { component: { kind: "card", action: act("inner") }, children: [2] },
    { component: text },
  ]);
  const [outer, inner] = byTag(container, "button");
  bubble(outer, "click");
  bubble(inner, "click");
  assert.deepEqual(sent.map(([id]) => id), ["outer", "inner"]);
});

test("a table row act ignores repeat and modifier keydowns and takes one plain Enter or Space", () => {
  const { sent, container } = mounted([
    { component: { kind: "table", columns: [{ label: "c" }], rows: [{ cells: ["a"], action: act("row") }] } },
  ]);
  const row = byTag(container, "tr").find((node) => node.listeners.size > 0);
  const press = (key, extra = {}) => row.listeners.get("keydown")(trusted({ key, target: row, ...extra }));
  press("Enter", { repeat: true });
  press("Enter", { metaKey: true });
  press(" ", { metaKey: true });
  press("Enter", { ctrlKey: true });
  press("Enter", { altKey: true });
  assert.deepEqual(sent, []);
  press("Enter");
  press(" ");
  assert.deepEqual(sent.map(([id]) => id), ["row", "row"]);
});

test("tab arrows, Home and End select and focus a tab, wrap, and ignore modifiers and untrusted keys", () => {
  const { sent, container } = mounted([
    { component: { kind: "stack", direction: "column", gap: 1 }, children: [1, 5] },
    { component: { kind: "tabs", id: "tb", labels: ["One", "Two", "Three"], selected: 0 }, children: [2, 3, 4] },
    { component: text },
    { component: text },
    { component: text },
    { component: { kind: "button", label: "Go", action: act("act:go", ["tb"]) } },
  ]);
  const strip = byRole(container, "tablist")[0];
  const tabs = byRole(container, "tab");
  const selected = () => tabs.map((tab) => tab.attrs.get("aria-selected"));
  const press = (key, extra = {}) => {
    const event = trusted({ key, ...extra });
    strip.listeners.get("keydown")(event);
    return event;
  };
  assert.equal(press("ArrowRight").prevented, 1);
  assert.deepEqual(selected(), ["false", "true", "false"]);
  assert.equal(focused, tabs[1]);
  press("ArrowRight");
  press("ArrowRight");
  assert.deepEqual(selected(), ["true", "false", "false"]);
  assert.equal(focused, tabs[0]);
  press("ArrowLeft");
  assert.deepEqual(selected(), ["false", "false", "true"]);
  assert.equal(focused, tabs[2]);
  press("Home");
  assert.equal(focused, tabs[0]);
  press("End");
  assert.deepEqual(selected(), ["false", "false", "true"]);
  assert.equal(focused, tabs[2]);
  for (const extra of [{ metaKey: true }, { ctrlKey: true }, { altKey: true }]) {
    assert.equal(press("ArrowLeft", extra).prevented, 0);
    assert.equal(press("Home", extra).prevented, 0);
  }
  assert.equal(press("ArrowLeft", { isTrusted: false }).prevented, 0);
  assert.equal(press("Tab").prevented, 0);
  assert.deepEqual(selected(), ["false", "false", "true"]);
  bubble(byTag(container, "button").find((node) => node.own === "Go"), "click");
  assert.deepEqual(sent, [["act:go", { tb: "2" }]]);
});

test("a text field keeps what was typed, with no system spelling substitution", () => {
  const { container } = mounted([
    { component: { kind: "stack", direction: "column", gap: 2 }, children: [1, 2] },
    { component: { kind: "field", id: "line", label: "Line", value: "", multiline: false } },
    { component: { kind: "field", id: "many", label: "Many", value: "", multiline: true } },
  ]);
  const fields = [...byTag(container, "input"), ...byTag(container, "textarea")];
  assert.equal(fields.length, 2);
  for (const field of fields) assert.equal(field.attrs.get("spellcheck"), "false");
});
