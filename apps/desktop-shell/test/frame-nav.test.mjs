import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import test from "node:test";
import { FRONTEND, PLACES, checkPlaces, setup, where, withClass } from "./frame-support.mjs";

const { PROJECT_TAB_ICONS, PROJECT_TAB_ORDER } = await import(new URL("places.js", FRONTEND).href);
const { iconShapes } = await import(new URL("icons.js", FRONTEND).href);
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
  assert.deepEqual(shell.childNodes[1].childNodes.map((node) => node.className), ["frame-head", "frame-tabs", "settings-nav", "frame-main"]);
});

test("the frame takes the height the link bar leaves, and the bar leaves none when connected", () => {
  assert.match(css, /#root \{[^}]*display: flex; flex-direction: column;/u);
  assert.match(css, /#frame \{ flex: 1; min-height: 0; \}/u);
  assert.match(css, /#link:empty \{ display: none; \}/u);
  assert.doesNotMatch(css, /#frame \{[^}]*height: 100%/u);
});

const head = { route: "project/*", slot: "head", plugin: "head", page: "head", label: "Head", target: "id" };

test("the head stays across a project's tabs, is replaced with the project and is gone elsewhere", () => {
  const places = [head, ...tab("overview"), ...tab("agents")];
  const app = setup({ places, hash: "#/project/p1/overview" });
  const { root, workers, location, target } = app;
  const heads = () => workers.filter((worker) => worker.name === "head");
  const region = () => withClass(root, "frame-head")[0];
  const open = (hash) => {
    location.hash = hash;
    target.emit("hashchange", {});
  };
  open("#/project/p1/agents");
  assert.deepEqual([heads().length, heads()[0].ended, region().childNodes.length], [1, 0, 1]);
  open("#/project/p2/agents");
  assert.deepEqual([heads().length, heads()[0].ended, region().childNodes.length], [2, 1, 1]);
  open("#/home");
  assert.deepEqual([heads()[1].ended, region().childNodes.length], [1, 0]);
  assert.match(css, /\.frame-head:empty \{ display: none; \}/u);
});

test("a route covering every project tab is not a tab's own route", () => {
  assert.throws(() => checkPlaces([{ ...head, slot: "tabs" }]), /has a tab order/u);
});

test("every project tab has an icon the table draws, before its label", () => {
  for (const segment of PROJECT_TAB_ORDER) assert.notEqual(iconShapes(PROJECT_TAB_ICONS[segment]), null, segment);
  const places = ["overview", "agents"].flatMap(tab);
  const { root } = setup({ places, hash: "#/project/p1/overview" });
  for (const node of withClass(root, "frame-tabs")[0].childNodes) {
    const [glyph] = node.childNodes;
    assert.deepEqual([glyph.tag, glyph.getAttribute("aria-hidden")], ["svg", "true"]);
    assert.ok(glyph.childNodes.length > 0);
  }
});
