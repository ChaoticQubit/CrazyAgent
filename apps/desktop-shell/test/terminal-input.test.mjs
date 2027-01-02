import assert from "node:assert/strict";
import { test } from "node:test";

const { createTerminals } = await import("../frontend/terminals.js");
const { createTerminalBox } = await import("../frontend/terminal-box.js");

const settle = () => new Promise((done) => setImmediate(done));

function shell(refusal = null) {
  const calls = [];
  let next = 0;
  const invoke = async (command, args) => {
    calls.push([command, args]);
    if (command === "terminal_list") return [];
    if (command === "terminal_send" && refusal !== null) throw refusal;
    if (command !== "terminal_open") return null;
    next += 1;
    return { view: next, terminal: `shell-${next}` };
  };
  const sent = (command) => calls.filter(([name]) => name === command).map(([, args]) => args);
  return { invoke, sent };
}

async function opened(mode, refusal) {
  const host = shell(refusal);
  let state = null;
  const terminals = createTerminals({
    invoke: host.invoke,
    channel: () => ({ onmessage: null }),
    measure: () => ({ rect: [10, 20, 600, 400], viewport: 800, covered: false }),
    draw: (next) => { state = next; },
    reveal: () => {},
    input: () => mode,
  });
  terminals.open("term:shell:p1");
  await settle();
  return { ...host, terminals, state: () => state };
}

test("Terminal only shows no box and gives the view the keyboard", async () => {
  const app = await opened("terminal");
  assert.equal(app.state().box, false);
  assert.equal(app.state().paste, true);
  assert.deepEqual(app.sent("terminal_ask"), [{ view: 1, ask: "focus" }]);
});

test("Both shows the box and keeps the view's keyboard", async () => {
  const app = await opened("both");
  assert.equal(app.state().box, true);
  assert.equal(app.state().paste, true);
  assert.deepEqual(app.sent("terminal_ask"), [{ view: 1, ask: "focus" }]);
});

test("Message box only offers no paste, gives the view no keyboard and sends the box's text", async () => {
  const app = await opened("box");
  assert.equal(app.state().box, true);
  assert.equal(app.state().paste, false);
  assert.deepEqual(app.sent("terminal_ask"), []);
  assert.equal(await app.terminals.send("make test"), true);
  assert.deepEqual(app.sent("terminal_send"), [{ view: 1, text: "make test" }]);
  assert.equal(await app.terminals.send("  \n"), false);
  assert.equal(app.sent("terminal_send").length, 1);
});

test("a message that did not go says why", async () => {
  for (const [code, words] of [
    ["native_terminal_keys_off", /program ended/u],
    ["terminal_message_invalid", /too long/u],
    ["native_terminal_view_covered", /partly hidden/u],
    ["native_terminal_view_unknown", /wasn't sent/u],
  ]) {
    const app = await opened("box", code);
    assert.equal(await app.terminals.send("go"), false);
    assert.match(app.state().message, words, code);
  }
});

test("a message the agent could take as an answer is refused with what to do", async () => {
  const codes = [
    ["agents_terminal_asking", /asking you to choose, so nothing was sent/u],
    ["agents_terminal_unjudged", /input box is not in sight, so nothing was sent/u],
    ["agents_terminal_draft", /already holds text, so nothing was sent/u],
    ["agents_terminal_unread", /typed in the terminal a moment ago, so nothing was sent/u],
    ["agents_terminal_not_ready", /isn't ready for a message yet/u],
    ["agents_message_unconfirmed", /may be in the agent's terminal without having been sent/u],
    ["agents_message_held", /pasted, but Enter was not pressed/u],
    ["terminal_unknown", /program ended/u],
    ["agents_not_running", /program ended/u],
  ];
  for (const [code, words] of codes) {
    const app = await opened("both", code);
    assert.equal(await app.terminals.send("go"), false);
    assert.match(app.state().message, words, code);
    assert.doesNotMatch(app.state().message, /Settings/u, code);
  }
});

test("with Message box only, a refusal that asks for the terminal says how to type there", async () => {
  for (const code of ["agents_terminal_asking", "agents_terminal_unjudged", "agents_terminal_draft", "agents_message_held"]) {
    const app = await opened("box", code);
    await app.terminals.send("go");
    assert.match(app.state().message, /choose Both under Settings, Terminal, Typing/u, code);
  }
  const app = await opened("box", "terminal_message_invalid");
  await app.terminals.send("go");
  assert.doesNotMatch(app.state().message, /Settings/u);
});

function node(tag) {
  const listeners = {};
  return {
    tag, children: [], attrs: {}, listeners, className: "", textContent: "", value: "", hidden: false, style: {},
    isConnected: true, offsetHeight: 0,
    append(...kids) { this.children.push(...kids); },
    setAttribute(name, value) { this.attrs[name] = value; },
    removeAttribute(name) { delete this.attrs[name]; },
    getAttribute(name) { return this.attrs[name] ?? null; },
    addEventListener(type, run) { listeners[type] = run; },
    querySelector: () => null,
    getBoundingClientRect: () => ({ left: 0, top: 0, width: 600, height: 400 }),
    contains: () => true,
    scrolled: 0,
    scrollIntoView() { this.scrolled += 1; },
  };
}

async function boxed(mode, refusal) {
  const host = shell(refusal);
  const box = node("section");
  const frames = [];
  const document = {
    body: node("body"), activeElement: null, hidden: false,
    createElement: node,
    querySelector: (selector) => (selector.includes("terminal-box") ? box : null),
    querySelectorAll: () => [],
    elementFromPoint: () => null,
  };
  const window = {
    location: { hash: "" }, innerHeight: 800,
    MutationObserver: class { observe() {} },
    addEventListener() {}, setInterval() {},
    requestAnimationFrame: (run) => frames.push(run),
  };
  const draw = async () => {
    for (let turn = 0; turn < 4; turn += 1) {
      await settle();
      frames.splice(0).forEach((run) => run());
    }
  };
  const terminals = createTerminalBox({
    window, document, invoke: host.invoke, Channel: class { onmessage = null; }, input: () => mode,
  });
  await draw();
  terminals.open("term:shell:p1");
  await draw();
  const all = (from) => [from, ...from.children.flatMap(all)];
  const find = (test) => all(box).find(test);
  const composer = find((each) => each.className === "terminal-composer");
  const field = find((each) => each.tag === "textarea");
  return { ...host, box, composer, field, find, draw };
}

const enter = (field, extra = {}) => {
  let taken = false;
  field.listeners.keydown({ key: "Enter", isTrusted: true, shiftKey: false, preventDefault: () => { taken = true; }, ...extra });
  return taken;
};

test("Enter in the box sends it once and empties it", async () => {
  const app = await boxed("box");
  assert.equal(app.composer.hidden, false);
  app.field.value = "run the tests";
  assert.equal(enter(app.field), true);
  enter(app.field);
  await app.draw();
  assert.deepEqual(app.sent("terminal_send"), [{ view: 1, text: "run the tests" }]);
  assert.equal(app.field.value, "");
});

test("a refused message stays in the box", async () => {
  const app = await boxed("both", "agents_terminal_asking");
  app.field.value = "run the tests";
  enter(app.field);
  await app.draw();
  assert.equal(app.sent("terminal_send").length, 1);
  assert.equal(app.field.value, "run the tests");
});

test("Shift-Enter, a composing Enter and an untrusted one send nothing", async () => {
  const app = await boxed("both");
  app.field.value = "x";
  for (const extra of [{ shiftKey: true }, { isComposing: true }, { keyCode: 229 }, { isTrusted: false }]) {
    assert.equal(enter(app.field, extra), false, JSON.stringify(extra));
  }
  await app.draw();
  assert.deepEqual(app.sent("terminal_send"), []);
});

test("Terminal only hides the box, and Message box only hides Paste", async () => {
  const typed = await boxed("terminal");
  assert.equal(typed.composer.hidden, true);
  assert.equal(typed.find((each) => each.textContent === "Paste").hidden, false);
  const only = await boxed("box");
  assert.equal(only.find((each) => each.textContent === "Paste").hidden, true);
});

test("opening a terminal brings the box into sight with it", async () => {
  const typed = await boxed("box");
  assert.ok(typed.composer.scrolled > 0);
});
