import assert from "node:assert/strict";
import test from "node:test";

import { clock } from "./frame-clock.mjs";
import { FRONTEND, actsOf, place, setup, texts, trusted, where, withClass } from "./frame-support.mjs";

const { PLUGIN_RESTART_WAITS_MS, PLUGIN_WALL_MS_MAX } = await import(new URL("plugin.js", FRONTEND).href);

const WHY = "Pick one, or write a comment.";
const group = (values = ["a", "b", "c"], extra = {}) => ({
  kind: "radio_group", id: "pick", label: "Pick one", choices: values.map((value) => ({ value, label: `Choice ${value}` })), ...extra,
});
const note = (value = "") => ({ kind: "field", id: "note", label: "Your comment", value, multiline: true });
const more = (on = false) => ({ kind: "switch", id: "more", label: "More", on });
const answer = (any = ["pick", "note"], inputs = any) => ({
  kind: "button", label: "Answer", look: "primary", action: { id: "answer:5", inputs }, needs: { any, why: WHY },
});

function reply(...parts) {
  const nodes = [{ component: { kind: "stack", direction: "row", gap: 2 }, children: parts.map((_, at) => at + 1) }];
  return { page: { root: 0, nodes: [...nodes, ...parts.map((component) => ({ component }))] }, kinds: ["news"] };
}

/** A frame whose one page draws these parts. */
function drawn(...parts) {
  const timers = clock();
  const env = setup({ places: place({}), hash: "#/home", timers });
  env.workers[0].reply(reply(...parts));
  const role = (name) => where(env.root, (node) => node.attrs.get("role") === name);
  const radios = () => role("radio");
  const button = () => where(env.root, (node) => node.tag === "button" && texts(node).join() === "Answer")[0];
  return {
    ...env, timers, radios, button,
    group: () => role("radiogroup")[0],
    checked: () => radios().map((node) => node.attrs.get("aria-checked")),
    stops: () => radios().map((node) => node.attrs.get("tabindex")),
    key: (name, extra = {}) => {
      const event = { prevented: 0, ...trusted({ key: name, target: env.doc.activeElement, ...extra }), preventDefault() { event.prevented += 1; } };
      role("radiogroup")[0].listeners.get("keydown")(event);
      return event;
    },
    press: () => button().click(trusted({ target: button() })),
    sent: () => actsOf(env.workers.at(-1)).map(({ id, inputs }) => [id, inputs]),
    off: () => button().attrs.get("aria-disabled") === "true",
    why: () => withClass(env.root, "ui-why").map((node) => node.textContent),
    redraw: (...next) => {
      env.frame.feed(["news"]);
      env.workers.at(-1).reply(reply(...next));
    },
  };
}

test("a radio group starts with nothing picked, says its name and state, and is one Tab stop", () => {
  const page = drawn(group());
  assert.deepEqual(page.checked(), ["false", "false", "false"]);
  assert.deepEqual(page.stops(), ["0", "-1", "-1"]);
  const name = page.group().attrs.get("aria-labelledby");
  assert.equal(where(page.root, (node) => node.attrs.get("id") === name)[0].textContent, "Pick one");
});

test("arrows move from choice to choice and pick none, and the Tab stop goes with them", () => {
  const page = drawn(group());
  page.radios()[0].focus();
  for (const [name, at] of [["ArrowDown", 1], ["ArrowRight", 2], ["ArrowDown", 0], ["ArrowUp", 2], ["ArrowLeft", 1], ["End", 2], ["Home", 0]]) {
    assert.equal(page.key(name).prevented, 1);
    assert.equal(page.doc.activeElement, page.radios()[at], name);
    assert.deepEqual(page.stops(), [0, 1, 2].map((each) => (each === at ? "0" : "-1")));
  }
  assert.deepEqual(page.checked(), ["false", "false", "false"]);
  assert.equal(page.key("ArrowDown", { metaKey: true }).prevented, 0);
  assert.equal(page.key("Tab").prevented, 0);
});

test("a pick takes the place of the one before, and only the last is sent", () => {
  const page = drawn(group(), answer(["pick"]));
  page.radios()[0].click();
  page.radios()[2].click();
  assert.deepEqual(page.checked(), ["false", "false", "true"]);
  assert.deepEqual(page.stops(), ["-1", "-1", "0"]);
  page.press();
  assert.deepEqual(page.sent(), [["answer:5", { pick: "c" }]]);
});

test("a page that starts with one picked shows it", () => {
  assert.deepEqual(drawn(group(["a", "b"], { selected: 1 })).checked(), ["false", "true"]);
});

test("a button stays off and says why until something it needs is given", () => {
  const page = drawn(group(), note(), answer());
  const reason = () => page.button().attrs.get("aria-describedby");
  assert.equal(page.off(), true);
  assert.deepEqual(page.why(), [WHY]);
  assert.equal(withClass(page.root, "ui-why")[0].attrs.get("id"), reason());
  page.press();
  assert.deepEqual(page.sent(), []);
  page.radios()[1].click();
  assert.equal(page.off(), false);
  assert.deepEqual([page.why(), reason()], [[], undefined]);
  page.press();
  assert.deepEqual(page.sent(), [["answer:5", { pick: "b", note: "" }]]);
});

test("a comment of more than blanks turns the button on, and emptying it turns it off", () => {
  const page = drawn(group(), note(), answer());
  const type = (value) => {
    const field = where(page.root, (node) => node.tag === "textarea")[0];
    field.value = value;
    field.listeners.get("input")(trusted());
  };
  for (const [value, off] of [["  \n", true], ["false", false], ["", true]]) {
    type(value);
    assert.equal(page.off(), off, JSON.stringify(value));
  }
});

test("a switch that is off gives a button nothing", () => {
  const page = drawn(more(), answer(["more"]));
  assert.equal(page.off(), true);
  const flip = () => where(page.root, (node) => node.attrs.get("role") === "switch")[0].click();
  flip();
  assert.equal(page.off(), false);
  flip();
  assert.equal(page.off(), true);
});

test("a pick stays through a redraw and falls to nothing when it is no longer offered", () => {
  const page = drawn(group(), answer(["pick"]));
  page.radios()[1].click();
  page.redraw(group(["x", "b"]), answer(["pick"]));
  assert.deepEqual(page.checked(), ["false", "true"]);
  page.redraw(group(["x", "y"]), answer(["pick"]));
  assert.deepEqual(page.checked(), ["false", "false"]);
  assert.equal(page.off(), true);
});

test("a press waiting for a draw is not sent when the pick it had is gone", () => {
  const page = drawn(group(), answer(["pick"]));
  page.radios()[0].click();
  page.frame.feed(["news"]);
  page.press();
  page.workers[0].reply(reply(group(["x"]), answer(["pick"])));
  assert.deepEqual(page.sent(), []);
});

test("a pick is given back after the page is started again", () => {
  const page = drawn(group(), answer(["pick"]));
  page.radios()[2].click();
  page.frame.feed(["news"]);
  page.timers.fire(PLUGIN_WALL_MS_MAX);
  page.timers.fire(PLUGIN_RESTART_WAITS_MS[0]);
  assert.equal(page.workers.length, 2);
  page.workers[1].reply(reply(group(), answer(["pick"])));
  assert.deepEqual(page.checked(), ["false", "false", "true"]);
  assert.equal(page.off(), false);
});
