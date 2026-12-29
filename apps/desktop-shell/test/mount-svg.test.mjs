import assert from "node:assert/strict";
import test from "node:test";

const FRONTEND = new URL("../frontend/", import.meta.url);
const { createMount } = await import(new URL("mount.js", FRONTEND).href);
const { h } = await import(new URL("view-inputs.js", FRONTEND).href);
const { ICON_NAMES } = await import(new URL("../frontend/sdk/ui_shape.js", import.meta.url).href);
const { ICONS, SVG_NS, SVG_TAGS, iconShapes } = await import(new URL("icons.js", FRONTEND).href);

class Node {
  constructor(doc, tag, ns = null) {
    this.doc = doc;
    this.tag = tag;
    this.ns = ns;
    this.childNodes = [];
    this.parentNode = null;
    this.attrs = new Map();
    this.plainClass = "";
    this.own = "";
  }

  get className() {
    if (this.ns !== null) throw new TypeError("className of an SVG element is read only");
    return this.plainClass;
  }

  set className(value) {
    if (this.ns !== null) throw new TypeError("className of an SVG element is read only");
    this.plainClass = value;
  }

  get nextSibling() {
    if (this.parentNode === null) return null;
    return this.parentNode.childNodes[this.parentNode.childNodes.indexOf(this) + 1] ?? null;
  }

  get textContent() {
    return this.own;
  }

  set textContent(value) {
    this.childNodes = [];
    this.own = value;
  }

  setAttribute(name, value) {
    this.doc.ops.push(`attr:${this.tag}:${name}`);
    this.attrs.set(name, value);
  }

  removeAttribute(name) {
    this.attrs.delete(name);
  }

  append(...nodes) {
    for (const node of nodes) this.insertBefore(node, null);
  }

  insertBefore(node, ref) {
    this.doc.ops.push(`insert:${node.tag}`);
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

  addEventListener() {}
}

function recording() {
  const doc = {
    ops: [],
    created: 0,
    namespaced: [],
    createElement(tag) {
      doc.created += 1;
      return new Node(doc, tag);
    },
    createElementNS(ns, tag) {
      doc.created += 1;
      doc.namespaced.push(ns);
      return new Node(doc, tag, ns);
    },
  };
  return doc;
}

function setup() {
  const doc = recording();
  const container = doc.createElement("main");
  doc.created = 0;
  return { doc, container, mount: createMount(doc, container, { retry() {}, act() {} }) };
}

function icon(name) {
  const shapes = iconShapes(name);
  return h("svg", "0", "icon", {
    ns: SVG_NS,
    attrs: { viewBox: "0 0 24 24", "aria-hidden": "true" },
    kids: shapes.map((part, at) => h(part.tag, `s${at}`, "", { ns: SVG_NS, attrs: { ...part.attrs } })),
  });
}

const raw = (parts) => ({
  tag: "svg", key: "0", cls: "", attrs: {}, style: {}, text: null, on: null, kids: [], arg: null, ns: SVG_NS, ...parts,
});

const tags = (nodes) => nodes.map((node) => node.tag);

test("the icon table names the icons a page may name, frozen, and reads only its own keys", () => {
  assert.deepEqual(Object.keys(ICONS).sort(), [...ICON_NAMES].sort());
  assert.ok(Object.isFrozen(ICONS));
  for (const name of Object.keys(ICONS)) {
    assert.ok(Object.isFrozen(ICONS[name]), name);
    for (const part of ICONS[name]) {
      assert.ok(Object.isFrozen(part) && Object.isFrozen(part.attrs), name);
      assert.ok(SVG_TAGS.includes(part.tag), name);
    }
  }
  for (const name of ["__proto__", "constructor", "toString", "hasOwnProperty", "nope", "", 7, undefined, null]) {
    assert.equal(iconShapes(name), null, String(name));
  }
});

test("an icon is built with createElementNS, its class set as an attribute, and its shapes beneath it", () => {
  const { doc, container, mount } = setup();
  mount.update(icon("info"));
  const svg = container.childNodes[0];
  assert.equal(svg.tag, "svg");
  assert.equal(svg.ns, SVG_NS);
  assert.equal(svg.attrs.get("class"), "icon");
  assert.equal(svg.attrs.get("viewBox"), "0 0 24 24");
  assert.deepEqual(tags(svg.childNodes), ["circle", "path", "path"]);
  for (const kid of svg.childNodes) assert.equal(kid.ns, SVG_NS);
  assert.equal(svg.childNodes[0].attrs.get("r"), "10");
  assert.deepEqual(doc.namespaced, [SVG_NS, SVG_NS, SVG_NS, SVG_NS]);
});

test("an HTML element is still made with createElement", () => {
  const { doc, mount } = setup();
  mount.update(h("p", "0", "x", { text: "t" }));
  assert.deepEqual(doc.namespaced, []);
});

test("an equal icon update creates and changes nothing, and a changed name keeps the shapes that match", () => {
  const { doc, container, mount } = setup();
  mount.update(icon("info"));
  const svg = container.childNodes[0];
  const circle = svg.childNodes[0];
  doc.ops.length = 0;
  doc.created = 0;
  mount.update(icon("info"));
  assert.deepEqual([doc.created, doc.ops], [0, []]);
  mount.update(icon("circle-check"));
  assert.equal(container.childNodes[0], svg);
  assert.equal(svg.childNodes[0], circle);
  assert.deepEqual(tags(svg.childNodes), ["circle", "path"]);
  assert.equal(svg.childNodes[1].attrs.get("d"), "m16 9-5.5 5.5L8 12");
});

test("an element that changes between HTML and SVG is rebuilt", () => {
  const { container, mount } = setup();
  mount.update(raw({ tag: "span", ns: null }));
  const html = container.childNodes[0];
  mount.update(raw({}));
  assert.notEqual(container.childNodes[0], html);
  assert.equal(container.childNodes[0].ns, SVG_NS);
});

test("an SVG node refuses style, handler, link and image attributes and any tag or namespace outside the shapes", () => {
  const { mount } = setup();
  for (const attrs of [{ style: "x" }, { onload: "x" }, { onclick: "x" }, { href: "x" }, { "xlink:href": "x" }, { src: "x" }]) {
    assert.throws(() => mount.update(raw({ attrs })), /mount invariant/, JSON.stringify(attrs));
  }
  for (const tag of ["use", "foreignObject", "image", "script", "a", "style", "animate", "set", "switch", "textPath"]) {
    assert.throws(() => mount.update(raw({ tag })), /mount invariant/, tag);
  }
  assert.throws(() => mount.update(raw({ ns: "http://www.w3.org/1999/xhtml" })), /mount invariant/);
  assert.throws(() => mount.update(raw({ ns: "http://www.w3.org/1998/Math/MathML" })), /mount invariant/);
  assert.throws(() => mount.update(raw({ on: "act", arg: { id: "a", inputs: [] } })), /mount invariant/);
});

test("an HTML node refuses a link attribute too", () => {
  const { mount } = setup();
  assert.throws(() => mount.update(raw({ tag: "span", ns: null, attrs: { href: "x" } })), /mount invariant/);
});
