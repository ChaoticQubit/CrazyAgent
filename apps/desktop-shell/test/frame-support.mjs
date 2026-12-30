import assert from "node:assert/strict";

export const FRONTEND = new URL("../frontend/", import.meta.url);
export const T3 = new URL("../../../plugins/t3/", import.meta.url);
export const { ACT_DWELL_MS, PULL_MS, createFrame } = await import(new URL("frame.js", FRONTEND).href);
export const { PLACES, SLOTS, checkPlaces } = await import(new URL("places.js", FRONTEND).href);
export const { keyHints, keyTable } = await import(new URL("keys.js", FRONTEND).href);

export class Node {
  constructor(doc, tag) {
    Object.assign(this, { doc, tag, childNodes: [], parentNode: null, className: "", own: "", held: "" });
    Object.assign(this, { scrollTop: 0, scrollHeight: 0, clientHeight: 0 });
    this.attrs = new Map();
    this.listeners = new Map();
    this.style = { setProperty() {}, removeProperty() {} };
  }

  get nextSibling() {
    const at = this.parentNode === null ? -1 : this.parentNode.childNodes.indexOf(this);
    return at < 0 ? null : this.parentNode.childNodes[at + 1] ?? null;
  }

  get previousElementSibling() {
    const at = this.parentNode === null ? -1 : this.parentNode.childNodes.indexOf(this);
    return at > 0 ? this.parentNode.childNodes[at - 1] : null;
  }

  get isConnected() {
    let node = this;
    while (node.parentNode !== null) node = node.parentNode;
    return node === this.doc.body;
  }

  get textContent() { return this.own; }

  set textContent(value) {
    for (const kid of this.childNodes) kid.parentNode = null;
    this.childNodes = [];
    this.own = value;
    this.scrollTop = 0;
  }

  scrollIntoView(how) { this.sought = how; }

  set innerHTML(value) { throw new Error(`innerHTML ${value}`); }

  setAttribute(name, value) {
    assert.notEqual(name, "style");
    this.attrs.set(name, value);
  }

  getAttribute(name) { return this.attrs.get(name) ?? null; }

  removeAttribute(name) { this.attrs.delete(name); }

  append(...nodes) { for (const node of nodes) this.insertBefore(node, null); }

  insertBefore(node, ref) {
    if (node.parentNode !== null) node.parentNode.removeChild(node);
    const at = ref === null ? this.childNodes.length : this.childNodes.indexOf(ref);
    assert.ok(at >= 0);
    this.childNodes.splice(at, 0, node);
    node.parentNode = this;
    return node;
  }

  removeChild(node) {
    const at = this.childNodes.indexOf(node);
    assert.ok(at >= 0);
    this.childNodes.splice(at, 1);
    node.parentNode = null;
    return node;
  }

  replaceChild(node, old) {
    if (node.parentNode !== null) node.parentNode.removeChild(node);
    const at = this.childNodes.indexOf(old);
    this.childNodes[at] = node;
    old.parentNode = null;
    node.parentNode = this;
    return old;
  }

  get value() { return this.held; }
  set value(next) { this.held = next; }
  focus() { this.doc.activeElement = this; }
  addEventListener(type, run) { this.listeners.set(type, run); }

  click(event = trusted()) {
    assert.ok(this.listeners.has("click"), `${this.tag} listens to click`);
    this.listeners.get("click")(event);
  }
}

export const trusted = (extra = {}) => ({ isTrusted: true, preventDefault() {}, ...extra });

export function recording() {
  const heard = new Map();
  const doc = {
    activeElement: null,
    addEventListener: (type, run) => heard.set(type, [...(heard.get(type) ?? []), run]),
    emit: (type, extra) => (heard.get(type) ?? []).forEach((run) => run(trusted(extra))),
    createElement: (tag) => new Node(doc, tag),
    createElementNS: (ns, tag) => Object.assign(new Node(doc, tag), { ns }),
  };
  doc.body = doc.createElement("body");
  return doc;
}

export function walk(node, found = []) {
  found.push(node);
  for (const kid of node.childNodes) walk(kid, found);
  return found;
}

export const where = (node, test) => walk(node).filter(test);
export const withClass = (node, name) => where(node, (item) => item.className.split(" ").includes(name));
export const texts = (node) => walk(node).map((item) => item.own).filter((text) => text !== "");

export function keyPress(key, extra = {}) {
  return { isTrusted: true, key, metaKey: false, ctrlKey: false, altKey: false, shiftKey: false,
    prevented: 0, preventDefault() { this.prevented += 1; }, ...extra };
}

export const page = (title, extra = []) => ({
  page: {
    root: 0,
    nodes: [
      { component: { kind: "dialog", title }, children: [1, ...extra.map((_, at) => at + 2)] },
      { component: { kind: "text", text: `body of ${title}`, tone: "normal" } },
      ...extra.map((component) => ({ component })),
    ],
  },
  kinds: [],
});

export const field = { kind: "field", id: "name", label: "Name", value: "", multiline: false };

const KEYS_ONLY = Object.freeze(PLACES.filter((entry) => entry.plugin === "keys-help"));

export function setup({ places = KEYS_ONLY, hash = "", mac = true, storage = null, session, timers, onLink, terminal, terminals } = {}) {
  const doc = recording();
  const root = doc.createElement("div");
  doc.body.append(root);
  const workers = [];
  const control = { fail: null };
  const calls = { replaced: [], saved: [] };
  const target = {
    on: new Map(),
    addEventListener(type, run) { this.on.set(type, run); },
    emit(type, event) { this.on.get(type)(event); },
  };
  const location = { hash };
  const history = { replaceState: (_state, _title, next) => calls.replaced.push(next) };
  const frame = createFrame({
    document: doc,
    root,
    terminal,
    terminals,
    target,
    location,
    history,
    storage: storage ?? { setItem: (name, value) => calls.saved.push([name, value]) },
    start: (name) => {
      if (control.fail === name) throw new Error(`start ${name}`);
      const worker = {
        name, posted: [], ended: 0, onmessage: null, onerror: null, onmessageerror: null,
        postMessage(message) { this.posted.push(structuredClone(message)); },
        terminate() { this.ended += 1; },
        reply(reply) {
          const render = this.posted.filter((message) => message.type === "render").at(-1);
          this.onmessage({ data: { type: "rendered", call: render.call, reply } });
        },
      };
      workers.push(worker);
      return worker;
    },
    timers: timers ?? { set: () => 1, clear() {} },
    onLink,
    modifier: mac ? "Cmd" : "Ctrl",
    places,
    session,
  });
  return { doc, root, workers, calls, target, location, history, frame, mac, control };
}

export const row = (extra) => ({ route: "home", slot: "main", plugin: "alpha", page: "one", label: "One", target: null, ...extra });
export const place = (...rows) => Object.freeze(rows.map((entry) => Object.freeze(row(entry))));

export const GO = { kind: "button", label: "Go", action: { id: "act:go", inputs: [] } };
export const rendersOf = (worker) => worker.posted.filter((message) => message.type === "render").length;
export const actsOf = (worker) => worker.posted.filter((message) => message.type === "act");
