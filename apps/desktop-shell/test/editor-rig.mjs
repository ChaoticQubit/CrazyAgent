const { createEditorBox } = await import("../frontend/editor-box.js");

export const settle = async () => {
  for (let turn = 0; turn < 8; turn += 1) await new Promise((done) => setImmediate(done));
};

export function element(tag) {
  const listeners = {};
  const attributes = {};
  return {
    tagName: tag.toUpperCase(),
    className: "",
    hidden: false,
    isConnected: true,
    style: {},
    kids: [],
    text: "",
    get textContent() { return this.text + this.kids.map((kid) => kid.textContent).join(""); },
    set textContent(value) { this.text = value; this.kids = []; },
    setAttribute(name, value) { attributes[name] = String(value); },
    removeAttribute(name) { delete attributes[name]; },
    getAttribute(name) { return attributes[name] ?? null; },
    append(...nodes) { this.kids.push(...nodes); },
    addEventListener(name, run) { listeners[name] = run; },
    press(trusted = true) { listeners.click({ isTrusted: trusted }); },
    getBoundingClientRect: () => ({ left: 10, top: 100, width: 600, height: 400 }),
    contains: () => false,
  };
}

export const all = (node) => [node, ...node.kids.flatMap(all)];

/** A window and a document with at most one editor box. `host` answers each command. */
export function rig(host) {
  const calls = [];
  const intervals = new Map();
  let timeouts = [];
  let frames = [];
  let box = null;
  let sheet = false;
  const window = {
    location: { hash: "#/project/p1/ide" },
    innerHeight: 800,
    MutationObserver: class { observe() {} },
    requestAnimationFrame: (run) => frames.push(run),
    addEventListener() {},
    setInterval: (run, ms) => intervals.set(ms, run),
    setTimeout: (run) => timeouts.push(run),
  };
  const screen = () => all(box.node).find((node) => node.className === "editor-screen");
  const document = {
    hidden: false,
    body: element("body"),
    createElement: element,
    querySelector(selector) {
      if (selector.includes("aria-modal")) return sheet ? {} : null;
      if (box === null || !selector.includes(`[data-plugin="${box.plugin}"]`)) return null;
      return box.node;
    },
    querySelectorAll: () => [],
    elementFromPoint: () => screen(),
  };
  const invoke = async (command, args) => {
    calls.push([command, args]);
    return host(command, args);
  };
  const frame = async () => {
    intervals.get(250)();
    const due = frames;
    frames = [];
    for (const run of due) run();
    await settle();
  };
  const sheets = [];
  const asks = {
    open: (ask, asker) => new Promise((done) => sheets.push({ ask, asker, answer: (approve) => done({ approve }) })),
    drop: (asker) => sheets.filter((each) => each.asker === asker).forEach((each) => {
      each.dropped = true;
      each.answer(false);
    }),
  };
  const editor = createEditorBox({ window, document, invoke, asks });
  const app = {
    editor,
    calls,
    sheets,
    frame,
    hash: () => window.location.hash,
    names: () => calls.map(([command, args]) => args?.action ?? command.replace("editor_", "")),
    async show(project = "p1", plugin = "ide-ui") {
      const node = element("section");
      node.setAttribute("data-run", project);
      box = { node, plugin };
      window.location.hash = `#/project/${project}/ide`;
      await frame();
    },
    async leave() {
      if (box !== null) box.node.isConnected = false;
      box = null;
      window.location.hash = "#/project/p1/agents";
      await frame();
    },
    async sheet(open) { sheet = open; await frame(); },
    async wait() {
      const due = timeouts;
      timeouts = [];
      for (const run of due) run();
      await settle();
      await frame();
    },
    async second() { intervals.get(1000)?.(); await frame(); },
    text: () => (box === null ? "" : box.node.textContent),
    progress: () => all(box.node).find((node) => node.tagName === "PROGRESS" && !node.hidden),
    retry: () => app.button("editor-status"),
    seats: () => all(box.node).find((node) => node.className === "editor-seats"),
    button(place) {
      const held = all(box.node).find((node) => node.className === place);
      return held === undefined || held.hidden ? undefined : all(held).find((node) => node.tagName === "BUTTON" && !node.hidden);
    },
    named: (label) => all(box.node).filter((node) => node.className !== "editor-seats")
      .find((node) => node.tagName === "BUTTON" && node.textContent === label && !node.hidden),
    away: () => all(box.node).find((node) => node.className === "editor-away" && !node.hidden)?.textContent ?? "",
    async tap(label, trusted = true) { app.named(label).press(trusted); await settle(); await frame(); },
    notice: () => all(box.node).find((node) => node.className === "editor-bar")?.textContent ?? "",
  };
  return app;
}

export const IN_TAB = { lost: false, apart: false };
export const LOST = { lost: true, apart: false };

/** A host whose `editor_ask` state is taken from a list, the last one repeated. */
export function states(list, extra = {}) {
  let at = 0;
  return async (command, args) => {
    if (Object.hasOwn(extra, command)) return extra[command](args);
    if (command === "editor_place") return IN_TAB;
    if (command !== "editor_ask") return null;
    const next = list[Math.min(at, list.length - 1)];
    at += 1;
    return next;
  };
}

export const READY = { state: "ready", version: "1", running: false };
