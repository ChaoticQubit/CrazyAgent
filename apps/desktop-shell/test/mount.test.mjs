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

  addEventListener(type, run) {
    this.listeners.set(type, run);
  }

  click() {
    this.listeners.get("click")();
  }
}

function recording() {
  const doc = {
    ops: [],
    created: 0,
    createElement(tag) {
      doc.created += 1;
      return new Node(doc, tag);
    },
  };
  return doc;
}

function setup(host = { retry() {} }) {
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
  assert.equal(error.childNodes[0].textContent, "Broken");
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
const column = (...kids) => ({ tag: "div", key: "root", cls: "", attrs: {}, style: {}, text: null, on: null, kids });

test("keyed children keep their elements through a reorder, an insert and a removal", () => {
  const { doc, container, mount } = setup();
  mount.update(column(leaf("a", "A"), leaf("b", "B"), leaf("c", "C")));
  const [a, b, c] = container.childNodes[0].childNodes;
  doc.created = 0;
  mount.update(column(leaf("c", "C"), leaf("a", "A"), leaf("b", "B")));
  assert.deepEqual([...container.childNodes[0].childNodes], [c, a, b]);
  mount.update(column(leaf("c", "C"), leaf("x", "X"), leaf("a", "A"), leaf("b", "B")));
  const [c2, x, a2, b2] = container.childNodes[0].childNodes;
  assert.deepEqual([c2, a2, b2], [c, a, b]);
  assert.equal(x.textContent, "X");
  assert.equal(doc.created, 1);
  mount.update(column(leaf("a", "A"), leaf("c", "C")));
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
  assert.equal(c2.tag, "div");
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
