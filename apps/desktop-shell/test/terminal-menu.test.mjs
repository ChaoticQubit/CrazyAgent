import assert from "node:assert/strict";
import { test } from "node:test";

const { createTerminals, targetForAction } = await import("../frontend/terminals.js");
const { createTerminalBox } = await import("../frontend/terminal-box.js");

const settle = () => new Promise((done) => setImmediate(done));

function shell() {
  const calls = [];
  const channels = [];
  let next = 0;
  const invoke = async (command, args) => {
    calls.push([command, args]);
    if (command === "terminal_list") return [];
    if (command !== "terminal_open") return null;
    next += 1;
    return { view: next, terminal: `shell-${next}` };
  };
  const channel = () => {
    const made = { onmessage: null };
    channels.push(made);
    return made;
  };
  const sent = (command) => calls.filter(([name]) => name === command).map(([, args]) => args);
  return { calls, channels, invoke, channel, sent };
}

function terminalsOver() {
  const host = shell();
  const terminals = createTerminals({
    invoke: host.invoke,
    channel: host.channel,
    measure: () => ({ rect: [10, 20, 600, 400], viewport: 800, covered: false }),
    draw: () => {},
    reveal: () => {},
  });
  return { ...host, terminals };
}

function node(tag) {
  const listeners = {};
  return {
    tag,
    children: [],
    style: {},
    hidden: false,
    isConnected: true,
    className: "",
    set textContent(text) {
      this.text = text;
      this.children = [];
    },
    get textContent() {
      return this.text ?? "";
    },
    setAttribute() {},
    removeAttribute() {},
    getAttribute: () => null,
    addEventListener(type, run) {
      listeners[type] = run;
    },
    click(isTrusted) {
      listeners.click({ isTrusted });
    },
    append(...added) {
      this.children.push(...added);
    },
    contains: () => false,
    scrollIntoView() {},
    getBoundingClientRect: () => ({ left: 10, top: 20, width: 600, height: 400 }),
  };
}

async function box() {
  const host = shell();
  const section = node("section");
  const frames = [];
  const document = {
    body: node("body"),
    hidden: false,
    createElement: node,
    querySelector: (selector) => (selector.includes("terminal-box") ? section : null),
    querySelectorAll: () => [],
    elementFromPoint: () => section.children.find((child) => child.className === "terminal-screen") ?? null,
  };
  const window = {
    innerHeight: 800,
    location: { hash: "#/project/p1/terminals" },
    MutationObserver: class { observe() {} },
    addEventListener() {},
    setInterval() {},
    requestAnimationFrame: (run) => frames.push(run),
  };
  const invoke = host.invoke;
  const Channel = function Channel() { return host.channel(); };
  const terminals = createTerminalBox({ window, document, invoke, Channel });
  for (const run of frames.splice(0)) run();
  terminals.open("term:shell:p1");
  await settle();
  const tools = section.children.find((child) => child.className === "terminal-tools");
  return { ...host, tools };
}

test("a right-click on a view asks the shell for that view's menu at the point", async () => {
  const { terminals, channels, sent } = terminalsOver();
  terminals.open("term:shell:p1");
  await settle();
  terminals.open("term:shell:p1");
  await settle();
  channels[1].onmessage({ type: "menu", x: 40, y: 55 });
  assert.deepEqual(sent("terminal_menu"), [{ view: 2, x: 40, y: 55 }]);
  channels[0].onmessage({ type: "menu", x: 40, y: 55 });
  assert.equal(sent("terminal_menu").length, 1, "a view that is not in front gets no menu");
});

test("a view that is gone or a point that is no number opens no menu", async () => {
  const { terminals, channels, sent } = terminalsOver();
  terminals.open("term:shell:p1");
  await settle();
  channels[0].onmessage({ type: "menu", x: "1", y: 2 });
  channels[0].onmessage({ type: "menu", x: Number.NaN, y: 2 });
  channels[0].onmessage({ type: "ended", code: "terminal_ended", closed: true });
  channels[0].onmessage({ type: "menu", x: 1, y: 2 });
  assert.deepEqual(sent("terminal_menu"), []);
});

test("the toolbar offers the menu's entries, and only a real press acts", async () => {
  const { tools, sent, calls } = await box();
  assert.deepEqual(tools.children.map((button) => button.textContent), [
    "Copy", "Copy output", "Paste", "Jump to latest", "Close terminal",
  ]);
  const before = calls.length;
  for (const button of tools.children) button.click(false);
  await settle();
  assert.equal(calls.length, before, "a scripted click does nothing");
  const asked = sent("terminal_ask").length;
  for (const button of tools.children.slice(0, 4)) button.click(true);
  await settle();
  assert.deepEqual(sent("terminal_ask").slice(asked).map((args) => args.ask), ["copy", "output", "paste", "jump"]);
});

test("no action a screen names opens the menu, copies or pastes", async () => {
  const { terminals, calls } = terminalsOver();
  terminals.open("term:shell:p1");
  await settle();
  const before = calls.length;
  for (const id of [
    "paste", "menu", "output", "terminal_ask", "terminal_menu",
    "term:paste:p1", "term:menu:p1", "term:ask:paste", "term:shell:p1:paste",
  ]) {
    assert.equal(targetForAction(id), null, id);
    assert.equal(terminals.open(id), false, id);
  }
  assert.equal(calls.length, before);
});
