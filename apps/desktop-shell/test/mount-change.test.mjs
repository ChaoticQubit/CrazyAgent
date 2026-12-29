import assert from "node:assert/strict";
import test from "node:test";

import { FRONTEND, recording, trusted, where } from "./frame-support.mjs";

const { createMount } = await import(new URL("mount.js", FRONTEND).href);
const { view } = await import(new URL("view.js", FRONTEND).href);
const { checkReply } = await import(new URL("sdk/ui.js", FRONTEND).href);

function page(...components) {
  const nodes = [{ component: { kind: "stack", direction: "column", gap: 2 }, children: [] }];
  const add = (component, parent) => {
    const { children, ...own } = component;
    nodes[parent].children = [...(nodes[parent].children ?? []), nodes.length];
    const at = nodes.push({ component: own }) - 1;
    for (const child of children ?? []) add(child, at);
  };
  for (const component of components) add(component, 0);
  const verdict = checkReply({ page: { root: 0, nodes }, kinds: [] });
  assert.ok(verdict.ok, JSON.stringify(verdict));
  return view(verdict.reply.page, "p");
}

function setup(answer = () => true) {
  const doc = recording();
  const made = doc.createElement;
  doc.createElement = (tag) => Object.assign(made(tag), { tagName: tag.toUpperCase() });
  const listeners = new Map();
  doc.addEventListener = (type, run) => listeners.set(type, run);
  const root = doc.createElement("div");
  doc.body.append(root);
  const acts = [];
  const mount = createMount(doc, root, {
    retry() {},
    act(id, inputs) {
      acts.push([id, inputs]);
      return answer(id);
    },
  });
  const all = (tag) => where(root, (node) => node.tag === tag);
  const role = (name) => where(root, (node) => node.attrs.get("role") === name);
  const outside = (target, extra = {}) => listeners.get("pointerdown")?.(trusted({ target, ...extra }));
  return { doc, root, mount, acts, all, role, outside };
}

const press = (node, extra = {}) => node.listeners.get("click")(trusted({ target: node, ...extra }));
const key = (node, name, extra = {}) => {
  const event = { isTrusted: true, key: name, target: node, prevented: 0, stopped: 0, ...extra };
  event.preventDefault = () => { event.prevented += 1; };
  event.stopPropagation = () => { event.stopped += 1; };
  node.listeners.get("keydown")(event);
  return event;
};

const choices = [{ value: "a", label: "A" }, { value: "b", label: "B" }, { value: "c", label: "C" }];
const change = (id) => ({ id: `save:${id}`, inputs: [id] });
const segmented = (selected = 0, extra = {}) => ({ kind: "segmented", id: "s", label: "Mode", choices, selected, change: change("s"), ...extra });
const select = (selected = 0) => ({ kind: "select", id: "m", label: "Model", choices, selected, change: change("m") });
const flip = (on = false) => ({ kind: "switch", id: "w", label: "Live", on, change: change("w") });
const strip = (selected = 0) => ({
  kind: "tabs", id: "t", labels: ["One", "Two"], selected, change: change("t"),
  children: [{ kind: "text", text: "one", tone: "normal" }, { kind: "text", text: "two", tone: "normal" }],
});

test("a trusted pick on a segmented control with change acts once with the new value", () => {
  const { mount, acts, role } = setup();
  mount.update(page(segmented()));
  press(role("radio")[1]);
  assert.deepEqual(acts, [["save:s", { s: "b" }]]);
  press(role("radio")[1]);
  assert.equal(acts.length, 1, "the value picked already is no new pick");
});

test("an untrusted event and a redraw never fire a change", () => {
  const { mount, acts, role, all } = setup();
  mount.update(page(segmented(), select(), flip(), strip()));
  press(role("radio")[1], { isTrusted: false });
  press(role("switch")[0], { isTrusted: false });
  press(role("tab")[1], { isTrusted: false });
  all("select")[0].value = "b";
  all("select")[0].listeners.get("change")({ isTrusted: false });
  mount.update(page(segmented(2), select(2), flip(true), strip(1)));
  mount.update(page(segmented(0), select(0), flip(false), strip(0)));
  assert.deepEqual(acts, []);
});

test("a select, a switch, tabs and the arrow keys each fire their change with the new value", () => {
  const { mount, acts, role, all } = setup();
  mount.update(page(segmented(), select(), flip(), strip()));
  all("select")[0].value = "c";
  all("select")[0].listeners.get("change")(trusted());
  press(role("switch")[0]);
  press(role("tab")[1]);
  key(role("radiogroup")[0], "ArrowLeft");
  assert.deepEqual(acts, [
    ["save:m", { m: "c" }], ["save:w", { w: "true" }], ["save:t", { t: "1" }], ["save:s", { s: "c" }],
  ]);
});

test("a pick the frame refuses to send goes back to what was shown", () => {
  const { mount, role, all } = setup(() => false);
  mount.update(page(segmented(), select(), flip()));
  press(role("radio")[1]);
  press(role("switch")[0]);
  all("select")[0].value = "c";
  all("select")[0].listeners.get("change")(trusted());
  assert.deepEqual(role("radio").map((radio) => radio.attrs.get("aria-checked")), ["true", "false", "false"]);
  assert.equal(role("switch")[0].attrs.get("aria-checked"), "false");
  assert.equal(all("select")[0].value, "a");
});

test("after a pick the next draw shows what the plugin says is saved", () => {
  const { mount, role, all } = setup();
  mount.update(page(segmented(), select(), flip()));
  press(role("radio")[1]);
  press(role("switch")[0]);
  all("select")[0].value = "c";
  all("select")[0].listeners.get("change")(trusted());
  mount.update(page(segmented(), select(), flip()));
  assert.equal(role("radio")[0].attrs.get("aria-checked"), "true");
  assert.equal(role("switch")[0].attrs.get("aria-checked"), "false");
  assert.equal(all("select")[0].value, "a");
});

const field = (id, focus) => ({ kind: "field", id, label: id, value: "", multiline: false, ...(focus ? { focus } : {}) });

test("the first drawn field asking for focus gets it once, when it first appears", () => {
  const { doc, mount, all } = setup();
  mount.update(page(field("plain"), field("one", true), field("two", true)));
  assert.equal(doc.activeElement, all("input")[1]);
  doc.activeElement = null;
  mount.update(page(field("plain"), field("one", true), field("two", true)));
  assert.equal(doc.activeElement, null, "a redraw asks nothing again");
  mount.update(page(field("plain"), field("later", true)));
  assert.equal(doc.activeElement, all("input")[1], "a field that appears later gets it");
});

test("a field never takes the focus from one the owner is typing in, on this page or another", () => {
  const { doc, mount, all } = setup();
  mount.update(page(field("plain")));
  all("input")[0].focus();
  mount.update(page(field("plain"), field("one", true)));
  assert.equal(doc.activeElement, all("input")[0]);
  const elsewhere = doc.createElement("textarea");
  doc.activeElement = elsewhere;
  mount.update(page(field("plain"), field("two", true)));
  assert.equal(doc.activeElement, elsewhere);
});

const button = (label, id) => ({ kind: "button", label, action: { id, inputs: [] } });
const fold = (open = false) => ({ kind: "fold", title: "More", open, children: [{ kind: "text", text: "in", tone: "normal" }] });
const menu = { kind: "menu", label: "Project actions", children: [button("Stop all", "stop"), button("Settings", "settings")] };
const note = { kind: "text", text: "new line", tone: "normal" };

test("a fold opens and closes on its title and stays as the owner left it when the page moves it", () => {
  const { mount, all } = setup();
  mount.update(page(fold()));
  const title = () => all("summary")[0];
  const opened = () => all("details")[0].attrs.has("open");
  assert.equal(press(all("details")[0], { target: title() }), undefined);
  assert.ok(opened());
  mount.update(page(note, fold()));
  assert.ok(opened(), "a redraw that shifts the fold keeps it open");
  press(all("details")[0], { target: all("p")[1] });
  assert.ok(opened(), "a press inside it does not close it");
  press(all("details")[0], { target: title() });
  assert.ok(!opened());
  mount.update(page(note, fold(true)));
  assert.ok(opened(), "a page that changes its mind is obeyed");
});

test("a menu opens with the focus on its first item and arrows move between items", () => {
  const { doc, mount, all, role } = setup();
  mount.update(page(menu));
  assert.equal(role("menu").length, 0, "a closed menu is no floating menu");
  press(all("details")[0], { target: all("summary")[0] });
  assert.equal(role("menu").length, 1);
  const items = role("menuitem");
  assert.equal(doc.activeElement, items[0]);
  key(all("details")[0], "ArrowDown", { target: items[0] });
  assert.equal(doc.activeElement, items[1]);
  key(all("details")[0], "ArrowDown", { target: items[1] });
  assert.equal(doc.activeElement, items[0]);
  key(all("details")[0], "ArrowUp", { target: items[0] });
  assert.equal(doc.activeElement, items[1]);
});

test("a menu closes on Esc, on an item press, on a press elsewhere and when focus leaves it", () => {
  const { doc, mount, acts, all, outside, root } = setup();
  mount.update(page(menu));
  const details = () => all("details")[0];
  const open = () => press(details(), { target: all("summary")[0] });
  const opened = () => details().attrs.has("open");

  open();
  const escape = key(details(), "Escape");
  assert.deepEqual([opened(), escape.prevented, escape.stopped], [false, 1, 1]);
  assert.equal(doc.activeElement, all("summary")[0]);
  assert.equal(key(details(), "Escape").stopped, 0, "a closed menu leaves Esc to the frame");

  open();
  const item = all("button")[0];
  press(item);
  press(details(), { target: item });
  assert.deepEqual([acts, opened()], [[["stop", {}]], false]);

  open();
  outside(all("summary")[0]);
  assert.ok(opened(), "a press on the menu keeps it");
  outside(root);
  assert.ok(!opened());

  open();
  details().listeners.get("focusout")(trusted({ relatedTarget: null }));
  assert.ok(opened(), "focus going nowhere has not left the menu");
  details().listeners.get("focusout")(trusted({ relatedTarget: root.parentNode }));
  assert.ok(opened(), "nor has focus going to an ancestor");
  const other = doc.createElement("button");
  doc.body.append(other);
  details().listeners.get("focusout")(trusted({ relatedTarget: other }));
  assert.ok(!opened());
});

test("a redraw after a pick leaves the focus on the choice or tab that was pressed", () => {
  const { doc, mount, role } = setup();
  mount.update(page(segmented(), strip()));
  for (const [name, at] of [["radio", 2], ["tab", 1]]) {
    const pressed = role(name)[at];
    pressed.focus();
    press(pressed);
    assert.equal(doc.activeElement, pressed, name);
  }
});

test("tabs with a change also show what the plugin says on the next draw, and go back when refused", () => {
  const selected = (role) => role("tab").map((tab) => tab.attrs.get("aria-selected"));
  const sent = setup();
  sent.mount.update(page(strip()));
  press(sent.role("tab")[1]);
  sent.mount.update(page(strip()));
  assert.deepEqual(selected(sent.role), ["true", "false"]);
  const refused = setup(() => false);
  refused.mount.update(page(strip()));
  press(refused.role("tab")[1]);
  assert.deepEqual(selected(refused.role), ["true", "false"]);
});

test("an untrusted press on a fold or menu title opens nothing, not even by the browser itself", () => {
  const { mount, all } = setup();
  mount.update(page(fold(), menu));
  for (const at of [0, 1]) {
    let prevented = 0;
    const event = { isTrusted: false, target: all("summary")[at], preventDefault() { prevented += 1; } };
    all("details")[at].listeners.get("click")(event);
    assert.deepEqual([prevented, all("details")[at].attrs.has("open")], [1, false]);
  }
});
