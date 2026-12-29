import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import test from "node:test";
import {
  FRONTEND, Node, PLACES, PULL_MS, checkPlaces, setup, texts, where, withClass,
} from "./frame-support.mjs";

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

const navClasses = (root) => withClass(root, "frame-nav")[0].childNodes.map((node) => node.className);
const links = (root) => withClass(root, "frame-links")[0].childNodes;

test("the sidebar reads brand, projects, then Home, New project, Settings, Metrics and the service", () => {
  const { root } = setup({ hash: "#/metrics" });
  assert.deepEqual(navClasses(root), ["frame-brand", "frame-nav-pages", "frame-links", "frame-foot"]);
  assert.deepEqual(texts(withClass(root, "frame-brand")[0]), ["CrazyAgent"]);
  assert.deepEqual(links(root).map((node) => texts(node).join("")), ["Home", "New project", "Settings", "Metrics"]);
  assert.ok(links(root).every((node) => where(node, (item) => item.tag === "svg").length === 1));
  assert.deepEqual(links(root).map((node) => node.attrs.get("aria-current") ?? ""), ["", "", "", "page"]);
});

test("New project in the sidebar does what Cmd+N does, and only for a trusted press", () => {
  const { root, location } = setup({ hash: "#/metrics" });
  const button = links(root)[1];
  button.click({ isTrusted: false });
  assert.equal(location.hash, "#/metrics");
  button.click();
  assert.equal(location.hash, "#/home");
});

const named = (name, ...more) => {
  const second = 3 + more.length;
  return {
    page: {
      root: 0,
      nodes: [
        { component: { kind: "list", selectable: false }, children: [1, second] },
        { ...go("go:project:overview:a"), children: [2, ...more.map((_, at) => at + 3)] },
        { component: { kind: "text", text: name, tone: "normal" } },
        ...more.map((component) => ({ component })),
        { ...go("go:project:overview:b"), children: [second + 1] },
        { component: { kind: "text", text: "Beta", tone: "normal" } },
      ],
    },
    kinds: ["agent_desk.AgentsChanged"],
  };
};

test("an agent event redraws the sidebar and moves neither the focus nor the scroll", async () => {
  const armed = [];
  const timers = { set: (run, ms) => armed.push({ run, ms }), clear() {} };
  const session = {
    answer: async () => ({ reply: {}, uncertain: false }),
    close() {},
    pull: async () => ({ link: { state: "connected" }, kinds: ["agent_desk.AgentsChanged"], refused: [] }),
  };
  const places = [row("*", "nav", "side", "list", "Projects")];
  const { root, workers } = setup({ places, hash: "#/home", session, timers });
  const [side] = workers;
  side.reply(named("Alpha"));
  const region = withClass(root, "frame-nav-pages")[0];
  const second = () => where(region, (node) => node.tag === "button")[1];
  const before = second();
  before.focus();
  await armed.find((timer) => timer.ms === PULL_MS).run();
  const asked = [];
  const focus = Node.prototype.focus;
  Node.prototype.focus = function spied(options) {
    asked.push([this.getAttribute("data-go"), options]);
    focus.call(this);
  };
  try {
    side.reply(named("Alpha", { kind: "status_chip", tone: "success", text: "2" }));
  } finally {
    Node.prototype.focus = focus;
  }
  assert.ok(second() === before && before.doc.activeElement === before, "the focus stays on the project");
  assert.deepEqual(asked, [], "and never leaves it, so nothing scrolls to it");
  assert.ok(texts(region).includes("2"), "the number follows the event");
});

test("a project's name is its hover text, so a cut one can be read", () => {
  const places = [row("*", "nav", "side", "list", "Projects")];
  const { root, workers } = setup({ places, hash: "#/home" });
  const long = "a very long project name ".repeat(8).trim();
  workers[0].reply(named(long));
  const names = where(withClass(root, "frame-nav-pages")[0], (node) => node.tag === "button");
  assert.deepEqual(names.map((node) => node.attrs.get("title")), [long, "Beta"]);
});

test("the footer says how the background service is", async () => {
  const states = ["connected", "host_restarting", "host_leaving", "host_starting", "host_stopped"];
  const armed = [];
  const timers = { set: (run, ms) => armed.push({ run, ms }), clear() {} };
  const session = {
    answer: async () => ({ reply: {}, uncertain: false }),
    close() {},
    pull: async () => ({ link: { state: states.shift() }, kinds: [], refused: [] }),
  };
  const { root } = setup({ places: [], hash: "#/home", session, timers });
  const foot = withClass(root, "frame-foot")[0];
  const said = () => texts(foot).join("");
  assert.equal(foot.attrs.get("role"), "status");
  assert.equal(said(), "Connecting to the background service");
  await armed.shift().run();
  assert.equal(said(), "Background service running");
  for (const words of ["restarting", "restarting", "starting", "not running"]) {
    await armed.shift().run();
    assert.equal(said(), `Background service ${words}`);
  }
});

test("only the project list scrolls, a working project shows a dot, and a name is cut", () => {
  assert.match(css, /button\.ui-list-row:not\(\[aria-current\]\):hover \{/u, "the pointer keeps the open row marked");
  assert.match(css, /\.frame-nav \{[^}]*overflow: auto;/u);
  assert.match(css, /\.frame-nav-pages \{[^}]*flex: 1 1 auto;[^}]*min-height: [^}]*overflow: auto;/u);
  assert.match(css, /\.frame-nav-pages \.ui-list-row:has\(> \.badge\.tone-ok\) > \.icon \{[^}]*background: var\(--ok\);/u);
  assert.match(css, /\.frame-nav-pages \.ui-list-row \.ui-text \{[^}]*text-overflow: ellipsis;/u);
  assert.match(css, /\.frame-nav-pages \.ui-list-row > \.badge \+ \.ui-text \{[^}]*position: absolute;/u);
});
