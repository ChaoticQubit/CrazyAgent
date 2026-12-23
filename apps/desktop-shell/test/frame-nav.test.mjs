import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import test from "node:test";
import { FRONTEND, PLACES, checkPlaces, setup, where, withClass } from "./frame-support.mjs";

const { PROJECT_TAB_ORDER } = await import(new URL("places.js", FRONTEND).href);
const css = readFileSync(new URL("page.css", FRONTEND), "utf8");

const row = (route, slot, plugin, page, label) => ({ route, slot, plugin, page, label, target: null });
const tab = (name) => [
  row(`project/${name}`, "tabs", "beta", name, name),
  row(`project/${name}`, "main", "beta", name, name),
];

test("project tabs follow the one order, however the table lists them", () => {
  const places = ["settings", "questions", "overview"].flatMap(tab);
  const { root } = setup({ places, hash: "#/project/p1/overview" });
  const tabs = withClass(root, "frame-tabs")[0].childNodes;
  assert.deepEqual(tabs.map((node) => node.own), ["overview", "questions", "settings"]);
  assert.equal(PROJECT_TAB_ORDER[0], "overview");
  assert.equal(PROJECT_TAB_ORDER.at(-1), "settings");
});

test("a tab the order does not name is refused, so a new one cannot land anywhere", () => {
  assert.throws(() => checkPlaces(tab("surprise")), /surprise has a tab order/u);
  assert.equal(checkPlaces(PLACES), PLACES);
});

const go = (id) => ({ component: { kind: "list_row", action: { id } }, children: [] });
const sidebar = {
  page: {
    root: 0,
    nodes: [
      { component: { kind: "list", selectable: false }, children: [1, 2] },
      go("go:project:overview:a"),
      go("go:project:overview:b"),
    ],
  },
  kinds: [],
};

test("the sidebar marks the open project on any of its tabs, and nothing elsewhere", () => {
  const places = [row("*", "nav", "side", "list", "Projects")];
  const { root, workers, location, target } = setup({ places, hash: "#/project/a/settings" });
  workers[0].reply(sidebar);
  const rows = where(withClass(root, "frame-nav-pages")[0], (node) => node.tag === "button");
  const open = () => rows.map((node) => node.attrs.get("aria-current") ?? "");
  assert.deepEqual(open(), ["true", ""]);
  location.hash = "#/project/b/overview";
  target.emit("hashchange", {});
  assert.deepEqual(open(), ["", "true"]);
  location.hash = "#/home";
  target.emit("hashchange", {});
  assert.deepEqual(open(), ["", ""]);
});

test("the frame reads navigation, then tabs, then settings areas, then the page", () => {
  const { root } = setup({ hash: "#/home" });
  const shell = withClass(root, "frame")[0];
  assert.deepEqual(shell.childNodes.map((node) => node.className), ["frame-nav", "frame-body"]);
  assert.deepEqual(shell.childNodes[1].childNodes.map((node) => node.className), ["frame-tabs", "settings-nav", "frame-main"]);
});

test("the frame takes the height the link bar leaves, and the bar leaves none when connected", () => {
  assert.match(css, /#root \{[^}]*display: flex; flex-direction: column;/u);
  assert.match(css, /#frame \{ flex: 1; min-height: 0; \}/u);
  assert.match(css, /#link:has\(> #host-link:empty\) \{ display: none; \}/u);
  assert.doesNotMatch(css, /#frame \{[^}]*height: 100%/u);
});
