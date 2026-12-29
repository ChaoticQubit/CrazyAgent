import assert from "node:assert/strict";
import test from "node:test";
import { TERMINAL_KEY, createTerminalSettings, readTerminal } from "../frontend/terminal-settings.js";
import { THEME_KEY } from "../frontend/theme.js";

function element() {
  const node = {
    attrs: new Map(), listeners: new Map(), childNodes: [], textContent: "", className: "",
    setAttribute: (name, value) => node.attrs.set(name, value),
    removeAttribute: (name) => node.attrs.delete(name),
    addEventListener: (type, run) => node.listeners.set(type, run),
    append: (...kids) => node.childNodes.push(...kids),
    replaceChildren: (...kids) => { node.childNodes = kids; },
    focus: () => {},
  };
  return node;
}

const settle = () => new Promise((done) => setImmediate(done));

function rig(kept = {}, { dark = false, refuse = false, drawn = null } = {}) {
  const held = new Map(Object.entries(kept));
  const calls = [];
  const typing = [];
  const media = { matches: dark };
  const doc = { documentElement: element(), createElement: element };
  const storage = {
    getItem: (key) => held.get(key) ?? null,
    setItem: (key, value) => held.set(key, value),
    removeItem: (key) => held.delete(key),
  };
  const invoke = async (command, args) => {
    if (command === "terminal_fonts") return ["JetBrains Mono", "Menlo"];
    if (command === "terminal_input") typing.push(args.typing);
    else calls.push([command, args]);
    if (refuse) throw new Error("native_terminal_style_invalid");
    return command === "terminal_style" ? drawn ?? args.font : null;
  };
  const terminal = createTerminalSettings({ doc, storage, invoke, media });
  return { terminal, doc, storage, held, calls, typing, media };
}

const all = (node) => [node, ...node.childNodes.flatMap(all)];
const group = (section, label) => all(section).find((node) => node.attrs.get("aria-label") === label && node.attrs.get("role") === "radiogroup");
const press = (section, label, words, event = { isTrusted: true }) => {
  group(section, label).childNodes.find((button) => button.textContent === words).listeners.get("click")(event);
};
const checked = (section, label) => group(section, label).childNodes
  .filter((button) => button.attrs.get("aria-checked") === "true").map((button) => button.textContent);

test("choosing size 16 keeps it and sends it", async () => {
  const { terminal, held, calls } = rig();
  const section = terminal.section();
  await settle();
  press(section, "Size", "16");
  assert.equal(JSON.parse(held.get(TERMINAL_KEY)).size, 16);
  assert.deepEqual(calls.at(-1), ["terminal_style", { font: "JetBrains Mono", size: 16, colours: "dark" }]);
  assert.deepEqual(checked(section, "Size"), ["16"]);
});

test("the fonts are the ones this system lists", async () => {
  const { terminal, calls } = rig();
  const section = terminal.section();
  await settle();
  press(section, "Font", "Menlo");
  assert.equal(calls.at(-1)[1].font, "Menlo");
  assert.deepEqual(checked(section, "Font"), ["Menlo"]);
});

test("an untrusted click chooses nothing", async () => {
  const { terminal, held, calls } = rig();
  const section = terminal.section();
  await settle();
  press(section, "Size", "16", { isTrusted: false });
  assert.equal(held.size, 0);
  assert.equal(calls.length, 0);
});

test("a kept size or colour outside the lists is never sent", async () => {
  for (const size of [5, 73, 500, "16", null]) {
    const { terminal, calls } = rig({ [TERMINAL_KEY]: JSON.stringify({ size, colours: "red", font: 7 }) });
    await terminal.send();
    assert.deepEqual(calls, [["terminal_style", { font: "JetBrains Mono", size: 13, colours: "dark" }]], String(size));
  }
  assert.equal(readTerminal(rig({ [TERMINAL_KEY]: "{" }).storage).size, 13);
});

test("Follow the app takes the app's theme, and marks the page's terminal box", async () => {
  const kept = { [TERMINAL_KEY]: JSON.stringify({ colours: "app" }) };
  const lit = rig(kept, { dark: false });
  await lit.terminal.send();
  assert.equal(lit.calls[0][1].colours, "light");
  assert.equal(lit.doc.documentElement.attrs.get("data-terminal"), "light");
  const night = rig(kept, { dark: true });
  await night.terminal.send();
  assert.equal(night.calls[0][1].colours, "dark");
  assert.equal(night.doc.documentElement.attrs.has("data-terminal"), false);
  night.storage.setItem(THEME_KEY, "light");
  await night.terminal.send();
  assert.equal(night.calls[1][1].colours, "light");
});

test("a choice the shell refuses says so", async () => {
  const { terminal } = rig({}, { refuse: true });
  const section = terminal.section();
  await settle();
  press(section, "Size", "14");
  await settle();
  assert.ok(all(section).some((node) => /didn't take/u.test(node.textContent)));
});

test("Message box only is kept and tells the shell that typing stays out of the view", async () => {
  const { terminal, held, typing } = rig();
  await terminal.send();
  assert.equal(terminal.input(), "terminal");
  const section = terminal.section();
  await settle();
  press(section, "Typing", "Message box only");
  await settle();
  assert.equal(JSON.parse(held.get(TERMINAL_KEY)).input, "box");
  assert.equal(terminal.input(), "box");
  press(section, "Typing", "Both");
  await settle();
  assert.deepEqual(typing, [true, false, true]);
});

test("a kept font that is gone shows the one drawn, says so and stays kept", async () => {
  const kept = { [TERMINAL_KEY]: JSON.stringify({ font: "Gone Mono", size: 16, colours: "light" }) };
  const { terminal, held, calls } = rig(kept, { drawn: "JetBrains Mono" });
  await terminal.send();
  const section = terminal.section();
  await settle();
  assert.deepEqual(calls.at(-1)[1], { font: "Gone Mono", size: 16, colours: "light" });
  assert.deepEqual(checked(section, "Font"), ["JetBrains Mono"]);
  assert.match(all(section).find((node) => node.attrs.get("role") === "status").textContent, /Gone Mono isn't installed/u);
  assert.equal(JSON.parse(held.get(TERMINAL_KEY)).font, "Gone Mono");
  press(section, "Size", "18");
  await settle();
  assert.deepEqual(checked(section, "Font"), ["JetBrains Mono"]);
  assert.equal(JSON.parse(held.get(TERMINAL_KEY)).font, "Gone Mono");
});

test("the answer to the shell's font marks the page that was drawn before it", async () => {
  const kept = { [TERMINAL_KEY]: JSON.stringify({ font: "Gone Mono" }) };
  const { terminal } = rig(kept, { drawn: "JetBrains Mono" });
  const section = terminal.section();
  await settle();
  await terminal.send();
  assert.deepEqual(checked(section, "Font"), ["JetBrains Mono"]);
});
