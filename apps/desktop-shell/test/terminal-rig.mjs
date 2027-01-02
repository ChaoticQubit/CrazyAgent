const { createTerminalBox } = await import("../frontend/terminal-box.js");

export const settle = async () => {
  for (let turn = 0; turn < 5; turn += 1) await new Promise((done) => setImmediate(done));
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
    setAttribute(name, value) { attributes[name] = value; },
    getAttribute(name) { return attributes[name] ?? null; },
    removeAttribute(name) { delete attributes[name]; },
    append(...nodes) { this.kids.push(...nodes); },
    addEventListener(name, run) { listeners[name] = run; },
    press() { listeners.click({ isTrusted: true }); },
    getBoundingClientRect: () => ({ left: 0, top: 100, width: 600, height: 400 }),
    contains: () => false,
    scrollIntoView() {},
  };
}

export const all = (node) => [node, ...node.kids.flatMap(all)];

/** A window, a document with at most one terminal box, and the box's terminals. `answer` gives
 * each `terminal_open` its reply, and `listed` what the shell already holds. */
export function rig({ hash = "#/project/p1/agents", answer = null, listed = [], typing = null, input = undefined } = {}) {
  const calls = [];
  const channels = [];
  let box = null;
  let dialog = false;
  let frames = [];
  let tick = null;
  let opened = 0;
  const window = {
    location: { hash },
    innerHeight: 800,
    MutationObserver: class { observe() {} },
    requestAnimationFrame: (run) => frames.push(run),
    addEventListener() {},
    setInterval: (run) => { tick = run; },
  };
  const document = {
    hidden: false,
    body: element("body"),
    activeElement: null,
    createElement: element,
    hasFocus: () => true,
    querySelector(selector) {
      if (selector.includes("aria-modal")) return dialog ? {} : null;
      if (box === null || !selector.includes(`[data-plugin="${box.plugin}"]`)) return null;
      return box.node;
    },
    querySelectorAll: () => [],
    elementFromPoint: () => all(box.node).find((node) => node.className === "terminal-screen"),
  };
  const invoke = async (command, args) => {
    calls.push([command, args]);
    if (command === "terminal_list") return listed;
    if (command === "terminal_plan") return { digest: "d" };
    if (command === "terminal_send" && typing !== null) return typing();
    if (command !== "terminal_open") return null;
    opened += 1;
    const id = args.target.terminal ?? args.target.id ?? (args.target.kind === "shell" ? `shell-${opened}` : "ag-1");
    const made = { view: opened, terminal: id };
    return answer === null ? made : answer(made, args.target);
  };
  const Channel = class { constructor() { channels.push(this); } };
  const show = (handle, plugin = "agents-ui", label = null) => {
    if (box !== null) box.node.isConnected = false;
    const node = element("section");
    node.setAttribute("data-run", handle);
    if (label !== null) node.setAttribute("aria-label", label);
    box = { node, plugin };
  };
  const terminals = createTerminalBox({ window, document, invoke, Channel, input });
  const pass = async (times = 1) => {
    for (let count = 0; count < times; count += 1) {
      tick();
      for (const run of frames.splice(0)) run();
      await settle();
    }
  };
  const sent = (command) => calls.filter(([name]) => name === command).map(([, args]) => args);
  const asked = (what) => sent("terminal_ask").filter((args) => args.ask === what);
  const find = (className) => all(box.node).find((node) => node.className === className);
  const buttons = () => all(box.node).filter((node) => node.tagName === "BUTTON" && !node.hidden);
  return {
    terminals, window, document, channels, pass, sent, asked, show,
    targets: () => sent("terminal_open").map((args) => args.target),
    status: () => find("terminal-status muted").textContent,
    written: () => {
      const node = find("terminal-status muted");
      const writes = [];
      let text = node.textContent;
      Object.defineProperty(node, "textContent", { get: () => text, set: (value) => { writes.push(value); text = value; } });
      return writes;
    },
    screen: () => find("terminal-screen"),
    fix: () => all(find("terminal-fix")).filter((node) => node.tagName === "BUTTON"),
    button: (label) => buttons().find((node) => node.textContent === label),
    tabNodes: () => [...find("terminal-tabs").kids],
    tabs: () => find("terminal-tabs").kids.map((node) => node.textContent),
    tabsHidden: () => find("terminal-tabs").hidden,
    node: () => box.node,
    drop: () => { box.node.isConnected = false; box = null; },
    cover: (on) => { dialog = on; },
    go: (to) => { window.location.hash = to; },
  };
}
