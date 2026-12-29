import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import test from "node:test";
import { FRONTEND, place, setup, texts, withClass } from "./frame-support.mjs";

const { openTab, projectSections } = await import(new URL("places.js", FRONTEND).href);
const { formatRoute, parseRoute } = await import(new URL("route.js", FRONTEND).href);
const { hashForAction } = await import(new URL("go.js", FRONTEND).href);
const css = readFileSync(new URL("page.css", FRONTEND), "utf8");

const HEAD = { route: "project/*", slot: "head", plugin: "head", page: "head", label: "Head", target: "id" };
const section = (tab, label, page = tab) => ({ route: `project/${tab}`, plugin: "set", page, label, target: "id" });
const TABLE = place(
  HEAD,
  { route: "project/overview", slot: "tabs", page: "overview", label: "Overview" },
  { route: "project/overview", page: "overview", label: "Overview", target: "id" },
  { route: "project/settings", slot: "tabs", plugin: "set", page: "settings", label: "Settings" },
  section("settings", "General"),
  section("settings-pool", "Pool"),
  section("settings-remove", "Remove project"),
);
const opened = (hash, places = TABLE) => {
  const app = setup({ places, hash });
  const list = () => withClass(app.root, "settings-nav")[0];
  return {
    ...app,
    list,
    items: () => list().childNodes.map((node) => [texts(node).join(""), node.getAttribute("href"), node.getAttribute("aria-current")]),
    go(next) {
      app.location.hash = next;
      app.target.emit("hashchange", {});
    },
  };
};

test("a section of a project's Settings has an address a link can name", () => {
  const route = { name: "project", id: "p:1", tab: "settings-pool" };
  assert.equal(formatRoute(route), "#/project/p%3A1/settings-pool");
  assert.deepEqual(parseRoute(formatRoute(route)), route);
  assert.equal(hashForAction("go:project:settings-pool:p:1"), "#/project/p%3A1/settings-pool");
});

test("the sections are the placed ones, in the table's order, and an unknown one opens the first", () => {
  assert.deepEqual(projectSections(TABLE), [
    { segment: "settings", label: "General" },
    { segment: "settings-pool", label: "Pool" },
    { segment: "settings-remove", label: "Remove project" },
  ]);
  assert.equal(openTab(TABLE, "settings-pool"), "settings-pool");
  assert.equal(openTab(TABLE, "settings-team"), "settings");
  assert.equal(openTab(TABLE, "agents"), "agents");
});

test("a project's Settings lists its sections beside the page and marks the open one", () => {
  const app = opened("#/project/p1/settings-pool");
  assert.equal(app.list().getAttribute("aria-label"), "Project settings");
  assert.deepEqual(app.items(), [
    ["General", "#/project/p1/settings", null],
    ["Pool", "#/project/p1/settings-pool", "page"],
    ["Remove project", "#/project/p1/settings-remove", null],
  ]);
  assert.deepEqual(app.workers.map((worker) => worker.name), ["head", "set"]);
  app.go("#/project/p1/overview");
  assert.deepEqual(app.items(), []);
  assert.equal(withClass(app.root, "frame-body")[0].className, "frame-body");
});

test("the Settings tab stays the open tab in every section", () => {
  const app = opened("#/project/p1/settings-pool");
  const current = () => withClass(app.root, "frame-tabs")[0].childNodes
    .filter((node) => node.getAttribute("aria-current") === "page").map((node) => node.getAttribute("href"));
  assert.deepEqual(current(), ["#/project/p1/settings"]);
  app.go("#/project/p1/overview");
  assert.deepEqual(current(), ["#/project/p1/overview"]);
});

test("moving between sections keeps the head, and an address no page has becomes the first section", () => {
  const app = opened("#/project/p1/settings");
  app.go("#/project/p1/settings-remove");
  assert.deepEqual(app.workers.map((worker) => [worker.name, worker.ended]), [["head", 0], ["set", 1], ["set", 0]]);
  app.go("#/project/p1/settings-messages");
  assert.equal(app.calls.replaced.at(-1), "#/project/p1/settings");
  assert.equal(app.items()[0][2], "page");
});

test("Settings with one page draws no list, and the app's own Settings keeps its groups", () => {
  assert.deepEqual(opened("#/project/p1/settings", TABLE.slice(0, 5)).items(), []);
  const app = opened("#/settings/theme");
  assert.equal(app.list().getAttribute("aria-label"), "Settings sections");
  assert.equal(withClass(app.root, "frame-body")[0].className, "frame-body with-areas");
});

test("the head and the tabs span the list and the page, and a narrow window stacks them", () => {
  assert.match(css, /\.frame-body\.with-sections \{[^}]*grid-template-rows: auto auto minmax\(0, 1fr\);/u);
  assert.match(css, /\.with-sections > \.frame-head \{[^}]*grid-column: 1 \/ -1;/u);
  assert.match(css, /@media \(max-width: 760px\) \{[^@]*\.frame-body:is\(\.with-areas, \.with-sections\) \{ display: flex; flex-direction: column; \}/u);
  assert.match(css, /\.with-sections > \.frame-tabs \{[^}]*grid-column: 1 \/ -1;/u);
});

test("the list of sections stays where it was scrolled to and brings the open one into sight", () => {
  const app = opened("#/project/p1/settings");
  app.list().scrollTop = 140;
  app.go("#/project/p1/settings-remove");
  assert.equal(app.list().scrollTop, 140);
  const open = app.list().childNodes.find((node) => node.getAttribute("aria-current") === "page");
  assert.deepEqual(open.sought, { block: "nearest" });
});
