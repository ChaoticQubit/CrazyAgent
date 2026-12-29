import assert from "node:assert/strict";
import test from "node:test";
import { THEME_KEY, applyTheme, holdWindow, readTheme, themeSection } from "../frontend/theme.js";

function element() {
  const node = {
    attrs: new Map(), listeners: new Map(), childNodes: [], textContent: "", className: "", focused: false,
    setAttribute: (name, value) => node.attrs.set(name, value),
    removeAttribute: (name) => node.attrs.delete(name),
    addEventListener: (type, run) => node.listeners.set(type, run),
    append: (...kids) => node.childNodes.push(...kids),
    focus: () => { node.focused = true; },
  };
  return node;
}

function rig(kept = {}) {
  const held = new Map(Object.entries(kept));
  const doc = { documentElement: element(), createElement: element };
  const storage = {
    getItem: (key) => held.get(key) ?? null,
    setItem: (key, value) => held.set(key, value),
    removeItem: (key) => held.delete(key),
  };
  return { doc, storage, held };
}

const parts = (section) => {
  const [, , group, notice] = section.childNodes;
  return { buttons: group.childNodes, notice };
};
const checked = (buttons) => buttons.map((button) => button.attrs.get("aria-checked"));
const theme = (doc) => doc.documentElement.attrs.get("data-theme");
const trusted = (extra = {}) => ({ isTrusted: true, preventDefault() {}, ...extra });

test("a pick shows, is kept and marked; System takes both away", () => {
  const { doc, storage, held } = rig();
  const { buttons } = parts(themeSection(doc, storage, true));
  assert.deepEqual(checked(buttons), ["true", "false", "false"]);
  buttons[2].listeners.get("click")(trusted());
  assert.equal(theme(doc), "dark");
  assert.equal(held.get(THEME_KEY), "dark");
  assert.deepEqual(checked(buttons), ["false", "false", "true"]);
  buttons[0].listeners.get("click")(trusted());
  assert.equal(theme(doc), undefined);
  assert.equal(held.has(THEME_KEY), false);
});

test("arrows move and pick, and an untrusted event does nothing", () => {
  const { doc, storage } = rig();
  const { buttons } = parts(themeSection(doc, storage, false));
  buttons[1].listeners.get("click")({ isTrusted: false });
  assert.equal(theme(doc), undefined);
  buttons[0].listeners.get("keydown")(trusted({ key: "ArrowLeft" }));
  assert.equal(theme(doc), "dark");
  assert.ok(buttons[2].focused);
});

test("a kept choice applies, a junk one is System, and a refused write says so", () => {
  const { doc, storage } = rig({ [THEME_KEY]: "light" });
  applyTheme(doc, readTheme(storage));
  assert.equal(theme(doc), "light");
  assert.equal(readTheme(rig({ [THEME_KEY]: "neon" }).storage), "system");
  storage.setItem = () => { throw new Error("full"); };
  const { buttons, notice } = parts(themeSection(doc, storage, true));
  buttons[2].listeners.get("click")(trusted());
  assert.equal(theme(doc), "dark");
  assert.match(notice.textContent, /couldn't keep it/u);
});

test("a pick is told to the shell, which holds the window to it", () => {
  const { doc, storage } = rig();
  const asked = [];
  const invoke = async (command, args) => { asked.push([command, args]); };
  const { buttons } = parts(themeSection(doc, storage, true, (choice) => holdWindow(invoke, choice)));
  buttons[2].listeners.get("click")(trusted());
  buttons[0].listeners.get("click")(trusted());
  assert.deepEqual(asked, [["window_theme", { choice: "dark" }], ["window_theme", { choice: "system" }]]);
});

test("a shell that refuses the window's theme is let be", async () => {
  await holdWindow(async () => { throw new Error("no window"); }, "light");
});
