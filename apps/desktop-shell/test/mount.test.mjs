import assert from "node:assert/strict";
import test from "node:test";

const FRONTEND = new URL("../frontend/", import.meta.url);
const { createMount } = await import(new URL("mount.js", FRONTEND).href);
const { view } = await import(new URL("view.js", FRONTEND).href);
const { checkReply } = await import(new URL("sdk/ui.js", FRONTEND).href);

class Node {
  constructor(doc, tag) {
    this.doc = doc;
    this.tag = tag;
    this.childNodes = [];
    this.parentNode = null;
    this.attrs = new Map();
    this.className = "";
    this.own = "";
    this.listeners = new Map();
    this.props = new Map();
    this.held = "";
    this.style = {
      setProperty: (name, value) => {
        this.doc.ops.push(`style:${this.tag}:${name}`);
        this.props.set(name, value);
      },
      removeProperty: (name) => {
        this.doc.ops.push(`unstyle:${this.tag}:${name}`);
        this.props.delete(name);
      },
    };
  }

  get nextSibling() {
    if (this.parentNode === null) return null;
    const at = this.parentNode.childNodes.indexOf(this);
    return this.parentNode.childNodes[at + 1] ?? null;
  }

  get textContent() {
    return this.own;
  }

  set textContent(value) {
    this.doc.ops.push(`text:${this.tag}`);
    for (const kid of this.childNodes) kid.parentNode = null;
    this.childNodes = [];
    this.own = value;
  }

  set innerHTML(value) {
    throw new Error(`innerHTML ${value}`);
  }

  setAttribute(name, value) {
    assert.notEqual(name, "style", "no style attribute");
    this.doc.ops.push(`attr:${this.tag}:${name}`);
    this.attrs.set(name, value);
  }

  removeAttribute(name) {
    this.doc.ops.push(`unattr:${this.tag}:${name}`);
    this.attrs.delete(name);
  }

  detach(node) {
    if (node.parentNode !== null) node.parentNode.removeChild(node);
  }

  append(...nodes) {
    for (const node of nodes) this.insertBefore(node, null);
  }

  insertBefore(node, ref) {
    this.doc.ops.push(`insert:${node.tag}`);
    this.detach(node);
    const at = ref === null ? this.childNodes.length : this.childNodes.indexOf(ref);
    assert.ok(at >= 0, "the reference is a child");
    this.childNodes.splice(at, 0, node);
    node.parentNode = this;
    return node;
  }

  removeChild(node) {
    this.doc.ops.push(`remove:${node.tag}`);
    const at = this.childNodes.indexOf(node);
    assert.ok(at >= 0, "the node is a child");
    this.childNodes.splice(at, 1);
    node.parentNode = null;
    return node;
  }

  replaceChild(node, old) {
    this.doc.ops.push(`replace:${node.tag}`);
    this.detach(node);
    const at = this.childNodes.indexOf(old);
    assert.ok(at >= 0, "the old node is a child");
    this.childNodes[at] = node;
    old.parentNode = null;
    node.parentNode = this;
    return old;
  }

  get value() {
    return this.held;
  }

  set value(next) {
    this.doc.ops.push(`value:${this.tag}`);
    this.held = next;
  }

  focus() {
    this.doc.focused = this;
  }

  addEventListener(type, run) {
    this.listeners.set(type, run);
  }

  fire(type, event = trusted()) {
    assert.ok(this.listeners.has(type), `${this.tag} listens to ${type}`);
    this.listeners.get(type)(event);
    return event;
  }

  click(event = trusted()) {
    return this.fire("click", event);
  }
}

function trusted(extra = {}) {
  return { isTrusted: true, key: "", prevented: 0, preventDefault() { this.prevented += 1; }, ...extra };
}

function recording() {
  const doc = {
    ops: [],
    created: 0,
    createElement(tag) {
      doc.created += 1;
      return new Node(doc, tag);
    },
    createElementNS(ns, tag) {
      doc.created += 1;
      return Object.assign(new Node(doc, tag), { ns });
    },
  };
  return doc;
}

function setup(host = { retry() {}, act() {} }) {
  const doc = recording();
  const container = doc.createElement("main");
  doc.created = 0;
  const mount = createMount(doc, container, host);
  return { doc, container, mount };
}

function checked(nodes, root = 0) {
  const verdict = checkReply({ page: { root, nodes }, kinds: [] });
  assert.ok(verdict.ok, JSON.stringify(verdict));
  return verdict.reply.page;
}

const stack = (...words) => checked([
  { component: { kind: "stack", direction: "column", gap: 1 }, children: words.map((_, i) => i + 1) },
  ...words.map((word) => ({ component: { kind: "heading", text: word } })),
]);

const named = (...words) => checked([
  { component: { kind: "stack", direction: "column", gap: 1 }, children: words.map((_, i) => i + 1) },
  ...words.map((word) => ({ component: { kind: "card", action: { id: `open:${word}`, inputs: [] } } })),
]);

function walk(node, found = []) {
  found.push(node);
  for (const kid of node.childNodes) walk(kid, found);
  return found;
}

test("the first update builds the tree with classes, attributes, text and style properties", () => {
  const { container, mount } = setup();
  const page = checked([
    { component: { kind: "split", direction: "row", ratio: 25 }, children: [1, 2] },
    { component: { kind: "load_error", text: "Broken" } },
    { component: { kind: "heading", text: "Side" } },
  ]);
  mount.update(view(page));
  assert.equal(container.childNodes.length, 1);
  const root = container.childNodes[0];
  assert.equal(root.className, "ui-split ui-row");
  const first = root.childNodes[0];
  assert.equal(first.props.get("flex-basis"), "25%");
  const error = first.childNodes[0];
  assert.equal(error.attrs.get("role"), "alert");
  assert.equal(error.childNodes[1].textContent, "Broken");
  assert.equal(root.childNodes[1].childNodes[0].textContent, "Side");
});

test("a text with markup is set as text and creates no element", () => {
  const { container, mount } = setup();
  const word = "<img src=x onerror=1><script>1</script>";
  mount.update(view(checked([{ component: { kind: "heading", text: word } }])));
  const heading = container.childNodes[0];
  assert.equal(heading.textContent, word);
  assert.equal(heading.childNodes.length, 0);
});

test("a second update of an equal page creates, changes and moves nothing", () => {
  const { doc, container, mount } = setup();
  mount.update(view(stack("a", "b", "c")));
  const before = walk(container);
  doc.ops.length = 0;
  doc.created = 0;
  mount.update(view(stack("a", "b", "c")));
  assert.equal(doc.created, 0);
  assert.deepEqual(doc.ops, []);
  assert.deepEqual(walk(container), before);
  walk(container).forEach((node, at) => assert.equal(node, before[at]));
});

test("a changed leaf keeps every other element and rewrites only that text", () => {
  const { doc, container, mount } = setup();
  mount.update(view(stack("a", "b", "c")));
  const before = walk(container);
  doc.ops.length = 0;
  doc.created = 0;
  mount.update(view(stack("a", "B", "c")));
  assert.equal(doc.created, 0);
  assert.deepEqual(doc.ops, ["text:h3"]);
  const after = walk(container);
  assert.equal(after.length, before.length);
  after.forEach((node, at) => assert.equal(node, before[at]));
  assert.equal(after[3].textContent, "B");
});

const leaf = (key, text, tag = "p") => ({ tag, key, cls: "", attrs: {}, style: {}, text, on: null, kids: [] });
const wrap = (...kids) => ({ tag: "div", key: "root", cls: "", attrs: {}, style: {}, text: null, on: null, kids });

test("keyed children keep their elements through a reorder, an insert and a removal", () => {
  const { doc, container, mount } = setup();
  mount.update(wrap(leaf("a", "A"), leaf("b", "B"), leaf("c", "C")));
  const [a, b, c] = container.childNodes[0].childNodes;
  doc.created = 0;
  mount.update(wrap(leaf("c", "C"), leaf("a", "A"), leaf("b", "B")));
  assert.deepEqual([...container.childNodes[0].childNodes], [c, a, b]);
  mount.update(wrap(leaf("c", "C"), leaf("x", "X"), leaf("a", "A"), leaf("b", "B")));
  const [c2, x, a2, b2] = container.childNodes[0].childNodes;
  assert.deepEqual([c2, a2, b2], [c, a, b]);
  assert.equal(x.textContent, "X");
  assert.equal(doc.created, 1);
  mount.update(wrap(leaf("a", "A"), leaf("c", "C")));
  assert.deepEqual([...container.childNodes[0].childNodes], [a, c]);
  assert.equal(b.parentNode, null);
  assert.equal(x.parentNode, null);
});

test("a page node keeps its element while its index and action id stay, and a new node is built", () => {
  const { container, mount } = setup();
  mount.update(view(named("a", "b")));
  const [a, b] = container.childNodes[0].childNodes;
  mount.update(view(named("a", "b", "c")));
  const [a2, b2, c2] = container.childNodes[0].childNodes;
  assert.equal(a2, a);
  assert.equal(b2, b);
  assert.equal(c2.tag, "button");
});

test("a changed tag at one place replaces just that element", () => {
  const { doc, container, mount } = setup();
  const make = (kind) => checked([
    { component: { kind: "stack", direction: "column", gap: 1 }, children: [1, 2] },
    { component: kind === "h" ? { kind: "heading", text: "x" } : { kind: "text", text: "x", tone: "normal" } },
    { component: { kind: "heading", text: "keep" } },
  ]);
  mount.update(view(make("h")));
  const [first, second] = container.childNodes[0].childNodes;
  doc.ops.length = 0;
  mount.update(view(make("t")));
  const [firstAfter, secondAfter] = container.childNodes[0].childNodes;
  assert.notEqual(firstAfter, first);
  assert.equal(firstAfter.tag, "p");
  assert.equal(secondAfter, second);
});

test("a new root tag replaces the root in the container", () => {
  const { container, mount } = setup();
  mount.update(view(checked([{ component: { kind: "heading", text: "x" } }])));
  const old = container.childNodes[0];
  mount.update(view(checked([{ component: { kind: "text", text: "x", tone: "normal" } }])));
  assert.equal(container.childNodes.length, 1);
  assert.notEqual(container.childNodes[0], old);
});

test("a removed attribute and a removed style property are removed from the element", () => {
  const { container, mount } = setup();
  const chip = (word, tone) => checked([{ component: { kind: "status_chip", text: word, tone } }]);
  mount.update(view(chip("Running", "accent")));
  const element = container.childNodes[0];
  assert.equal(element.attrs.has("data-working"), true);
  mount.update(view(chip("Done", "success")));
  assert.equal(container.childNodes[0], element);
  assert.equal(element.attrs.has("data-working"), false);
  assert.equal(element.className, "badge tone-ok");
  const grid = (columns) => checked([{ component: { kind: "grid", columns } }]);
  mount.update(view(grid(2)));
  const cells = container.childNodes[0];
  assert.equal(cells.props.get("grid-template-columns"), "repeat(2, minmax(0, 1fr))");
  mount.update(view(grid(3)));
  assert.equal(container.childNodes[0], cells);
  assert.equal(cells.props.get("grid-template-columns"), "repeat(3, minmax(0, 1fr))");
});

test("the Try again button calls the host's retry, and an unknown handler is refused", () => {
  let retried = 0;
  const { container, mount } = setup({ retry: () => { retried += 1; } });
  mount.update(view(checked([{ component: { kind: "load_error", text: "x" } }])));
  const button = walk(container).find((node) => node.tag === "button");
  button.click();
  button.click();
  assert.equal(retried, 2);
  const fresh = setup();
  const bad = { tag: "button", key: "0", cls: "", attrs: {}, style: {}, text: "x", on: "steal", kids: [] };
  assert.throws(() => fresh.mount.update(bad), /mount invariant/);
});

test("a view with two children of one key is refused", () => {
  const { mount } = setup();
  const kid = { tag: "p", key: "k", cls: "", attrs: {}, style: {}, text: "x", on: null, kids: [] };
  const parent = { tag: "div", key: "0", cls: "", attrs: {}, style: {}, text: null, on: null, kids: [kid, kid] };
  assert.throws(() => mount.update(parent), /mount invariant/);
});

test("a node with text and children, a style attribute or an on-attribute is refused", () => {
  const { mount } = setup();
  const base = { tag: "div", key: "0", cls: "", attrs: {}, style: {}, text: null, on: null, kids: [] };
  const kid = { ...base, tag: "p", key: "1" };
  assert.throws(() => mount.update({ ...base, text: "x", kids: [kid] }), /mount invariant/);
  assert.throws(() => setup().mount.update({ ...base, attrs: { style: "color: red" } }), /mount invariant/);
  assert.throws(() => setup().mount.update({ ...base, attrs: { onclick: "1" } }), /mount invariant/);
});

test("a page with every layout and display kind mounts and updates without a style attribute", () => {
  const { container, mount } = setup();
  const page = checked([
    { component: { kind: "dialog", title: "All" }, children: [1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11, 12] },
    { component: { kind: "stack", direction: "row", gap: 3 }, children: [13] },
    { component: { kind: "grid", columns: 2 }, children: [14, 15] },
    { component: { kind: "split", direction: "column", ratio: 40 }, children: [16, 20] },
    { component: { kind: "list", selectable: true }, children: [17] },
    { component: { kind: "card", action: null }, children: [19] },
    { component: { kind: "notice", text: "n", tone: "danger" } },
    { component: { kind: "empty", text: "e" } },
    { component: { kind: "load_error", text: "x" } },
    { component: { kind: "key_list", title: "K", rows: [{ keys: "a", meaning: "b" }] } },
    { component: { kind: "table", columns: [{ label: "c" }], rows: [{ cells: ["v"] }] } },
    { component: { kind: "kv", rows: [{ key: "k", value: "v", tone: "normal" }] } },
    { component: { kind: "heading", text: "h" } },
    { component: { kind: "status_chip", text: "Idle", tone: "normal" } },
    { component: { kind: "loading", text: "l" } },
    { component: { kind: "desktop_only", feature: "graph", title: "Graph" } },
    { component: { kind: "text", text: "t", tone: "muted" } },
    { component: { kind: "list_row", action: null }, children: [18] },
    { component: { kind: "text", text: "u", tone: "normal" } },
    { component: { kind: "text", text: "v", tone: "normal" } },
    { component: { kind: "text", text: "w", tone: "normal" } },
  ]);
  mount.update(view(page));
  const tags = new Set(walk(container).map((node) => node.tag));
  for (const tag of ["section", "div", "ul", "li", "table", "dl", "kbd", "span", "h2", "h3", "p", "button"]) {
    assert.ok(tags.has(tag), tag);
  }
  const before = walk(container);
  mount.update(view(page));
  walk(container).forEach((node, at) => assert.equal(node, before[at]));
});

const ui = (nodes, root = 0) => checked(nodes, root);
const pageOf = (...components) => ui([
  { component: { kind: "stack", direction: "column", gap: 1 }, children: components.map((_, i) => i + 1) },
  ...components.map((component) => ({ component })),
]);
const field = (id, value = "") => ({ kind: "field", id, label: id, value, multiline: false });
const choice = (...values) => values.map((value) => ({ value, label: value }));
const pick = (kind, values, selected = 0) => ({ kind, id: "pick", label: "Pick", choices: choice(...values), selected });
const toggle = (on) => ({ kind: "switch", id: "sw", label: "Sw", on });
const byTag = (container, tag) => walk(container).filter((node) => node.tag === tag);
const byRole = (container, role) => walk(container).filter((node) => node.attrs.get("role") === role);

function recorder() {
  const sent = [];
  return { sent, host: { retry() {}, act: (id, inputs) => sent.push([id, inputs]) } };
}

test("a button click sends its action id with the values of the inputs it names, and an untrusted click sends nothing", () => {
  const { sent, host } = recorder();
  const { container, mount } = setup(host);
  mount.update(view(pageOf(
    field("a", "one"), field("b", "two"),
    { kind: "button", label: "Go", action: { id: "act:go", inputs: ["b"] } },
    { kind: "button", label: "Bare", action: { id: "act:bare", inputs: [] } },
  )));
  const [go, bare] = byTag(container, "button");
  go.click();
  bare.click();
  go.click({ isTrusted: false });
  go.click({ isTrusted: undefined });
  assert.deepEqual(sent, [["act:go", { b: "two" }], ["act:bare", {}]]);
});

test("a typed value survives a redraw of the same page and resets only when the plugin's first value changes", () => {
  const { container, mount, doc } = setup(recorder().host);
  const page = (value) => view(pageOf(field("a", value), toggle(false), pick("select", ["x", "y"], 0)));
  mount.update(page("start"));
  const input = byTag(container, "input")[0];
  assert.equal(input.value, "start");
  input.held = "typed";
  input.fire("input");
  const before = walk(container);
  doc.ops.length = 0;
  mount.update(page("start"));
  assert.equal(input.value, "typed");
  assert.deepEqual(doc.ops, []);
  walk(container).forEach((node, at) => assert.equal(node, before[at]));
  mount.update(page("changed"));
  assert.equal(byTag(container, "input")[0], input);
  assert.equal(input.value, "changed");
});

test("a form submits once with its inputs' values, in drawing order, and an untrusted submit sends nothing", () => {
  const { sent, host } = recorder();
  const { container, mount } = setup(host);
  const submit = { id: "act:save", inputs: ["a", "pick", "seg", "sw"] };
  const nodes = [
    { component: { kind: "form", id: "fo", label: "Save", submit }, children: [1, 2, 3, 4] },
    { component: field("a", "x") },
    { component: { ...pick("select", ["p", "q"], 0) } },
    { component: { ...pick("segmented", ["m", "n"], 0), id: "seg" } },
    { component: toggle(false) },
  ];
  mount.update(view(ui(nodes)));
  const form = byTag(container, "form")[0];
  const input = byTag(container, "input")[0];
  input.held = "typed";
  input.fire("input");
  const menu = byTag(container, "select")[0];
  menu.held = "q";
  menu.fire("change");
  const radios = byRole(container, "radio");
  radios[1].click();
  byRole(container, "switch")[0].click();
  assert.deepEqual(sent, []);
  const first = form.fire("submit");
  assert.equal(first.prevented, 1);
  assert.deepEqual(sent, [["act:save", { a: "typed", pick: "q", seg: "n", sw: "true" }]]);
  const loose = form.fire("submit", trusted({ isTrusted: false }));
  assert.equal(loose.prevented, 1);
  assert.equal(sent.length, 1);
  const submitButton = byTag(container, "button").find((node) => node.attrs.get("type") === "submit");
  assert.equal(submitButton.listeners.size, 0);
});

test("card, list row and table row actions are pressable by click, and a table row also by Enter and Space", () => {
  const { sent, host } = recorder();
  const { container, mount } = setup(host);
  const act = (id) => ({ id, inputs: [] });
  mount.update(view(ui([
    { component: { kind: "stack", direction: "column", gap: 1 }, children: [1, 2, 3, 4] },
    { component: { kind: "card", action: act("card:1") }, children: [5] },
    { component: { kind: "list", selectable: true }, children: [6] },
    { component: { kind: "table", columns: [{ label: "c" }], rows: [{ cells: ["a"], action: act("row:1") }, { cells: ["b"] }] } },
    { component: { kind: "card", action: null } },
    { component: { kind: "text", text: "t", tone: "normal" } },
    { component: { kind: "list_row", action: act("lrow:1") } },
  ])));
  const buttons = byTag(container, "button");
  assert.equal(buttons.length, 2);
  buttons.forEach((button) => button.click());
  const rows = byTag(container, "tr").filter((row) => row.listeners.size > 0);
  assert.equal(rows.length, 1);
  rows[0].click();
  rows[0].fire("keydown", trusted({ key: "Enter" }));
  const space = rows[0].fire("keydown", trusted({ key: " " }));
  const other = rows[0].fire("keydown", trusted({ key: "a" }));
  rows[0].fire("keydown", trusted({ key: "Enter", isTrusted: false }));
  assert.equal(space.prevented, 1);
  assert.equal(other.prevented, 0);
  assert.deepEqual(sent.map(([id]) => id), ["card:1", "lrow:1", "row:1", "row:1", "row:1"]);
  assert.equal(rows[0].attrs.get("tabindex"), "0");
});

test("tabs show the owner's tab, keep it through a redraw with another selected tab, and send its index", () => {
  const { sent, host } = recorder();
  const { container, mount } = setup(host);
  const page = (selected) => view(ui([
    { component: { kind: "stack", direction: "column", gap: 1 }, children: [1, 4] },
    { component: { kind: "tabs", id: "tb", labels: ["One", "Two"], selected }, children: [2, 3] },
    { component: field("a", "kept") },
    { component: { kind: "text", text: "t", tone: "normal" } },
    { component: { kind: "button", label: "Go", action: { id: "act:go", inputs: ["tb", "a"] } } },
  ]));
  mount.update(page(0));
  const panels = () => byRole(container, "tabpanel").map((panel) => panel.attrs.has("hidden"));
  assert.deepEqual(panels(), [false, true]);
  const tabs = byRole(container, "tab");
  tabs[1].click();
  assert.deepEqual(panels(), [true, false]);
  assert.deepEqual(tabs.map((tab) => tab.attrs.get("aria-selected")), ["false", "true"]);
  const before = walk(container);
  mount.update(page(0));
  assert.deepEqual(panels(), [true, false]);
  walk(container).forEach((node, at) => assert.equal(node, before[at]));
  byTag(container, "button").find((node) => node.own === "Go").click();
  assert.deepEqual(sent, [["act:go", { tb: "1", a: "kept" }]]);
});

test("segmented arrows move the pick and its focus, a select change to a value not offered is ignored, a switch flips", () => {
  const { sent, host } = recorder();
  const { container, mount, doc } = setup(host);
  const nodes = [
    { component: { kind: "stack", direction: "column", gap: 1 }, children: [1, 2, 3, 4] },
    { component: pick("segmented", ["a", "b", "c"], 0) },
    { component: { ...pick("select", ["x", "y"], 0), id: "menu" } },
    { component: toggle(true) },
    { component: { kind: "button", label: "Go", action: { id: "act:go", inputs: ["pick", "menu", "sw"] } } },
  ];
  mount.update(view(ui(nodes)));
  const group = byRole(container, "radiogroup")[0];
  const radios = byRole(container, "radio");
  group.fire("keydown", trusted({ key: "ArrowRight" }));
  assert.deepEqual(radios.map((radio) => radio.attrs.get("aria-checked")), ["false", "true", "false"]);
  assert.equal(doc.focused, radios[1]);
  group.fire("keydown", trusted({ key: "ArrowUp" }));
  group.fire("keydown", trusted({ key: "ArrowLeft" }));
  assert.equal(doc.focused, radios[2]);
  const stray = group.fire("keydown", trusted({ key: "Tab" }));
  assert.equal(stray.prevented, 0);
  const menu = byTag(container, "select")[0];
  menu.held = "zzz";
  menu.fire("change");
  assert.equal(menu.value, "x");
  const sw = byRole(container, "switch")[0];
  sw.click();
  assert.equal(sw.attrs.get("aria-checked"), "false");
  sw.click({ isTrusted: false });
  assert.equal(sw.attrs.get("aria-checked"), "false");
  byTag(container, "button").find((node) => node.attrs.get("type") === "button" && !node.attrs.has("role")).click();
  assert.deepEqual(sent, [["act:go", { pick: "c", menu: "x", sw: "false" }]]);
});

test("a reused row sends the action it holds now, not the one it was built with", () => {
  const { sent, host } = recorder();
  const { container, mount } = setup(host);
  const page = (inputs) => view(ui([
    { component: { kind: "stack", direction: "column", gap: 2 }, children: [1, 2] },
    { component: { kind: "table", columns: [{ label: "c" }], rows: [{ cells: ["a"], action: { id: "row", inputs } }] } },
    { component: { kind: "field", id: "name", label: "Name", value: "x", multiline: false } },
  ]));
  mount.update(page([]));
  const row = byTag(container, "tr").find((node) => node.listeners.size > 0);
  mount.update(page(["name"]));
  assert.equal(byTag(container, "tr").find((node) => node.listeners.size > 0), row);
  row.click();
  assert.deepEqual(sent, [["row", { name: "x" }]]);
});

test("an untrusted retry click does nothing", () => {
  let retried = 0;
  const { container, mount } = setup({ retry: () => { retried += 1; }, act() {} });
  mount.update(view(checked([{ component: { kind: "load_error", text: "x" } }])));
  const button = byTag(container, "button")[0];
  button.click({ isTrusted: false });
  assert.equal(retried, 0);
  button.click();
  assert.equal(retried, 1);
});

test("a handler the host lacks is refused", () => {
  const { mount } = setup({ retry() {} });
  const press = { tag: "button", key: "0", cls: "", attrs: {}, style: {}, text: "x", on: "act", kids: [], arg: { id: "a", inputs: [] } };
  assert.throws(() => mount.update(press), /mount invariant/);
});

test("a pick for an input the mount does not hold is refused", () => {
  const { container, mount } = setup();
  const pick = { tag: "button", key: "0", cls: "", attrs: {}, style: {}, text: "x", on: "pick", kids: [], arg: { id: "ghost", value: "v" } };
  mount.update(pick);
  assert.throws(() => container.childNodes[0].click(), /mount invariant/);
});
