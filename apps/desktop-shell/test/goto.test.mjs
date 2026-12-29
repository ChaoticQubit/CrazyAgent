import assert from "node:assert/strict";
import test from "node:test";
import { liveRows } from "../frontend/goto.js";
import { readFileSync } from "node:fs";
import { actsOf, keyPress, PLACES, rendersOf, setup, trusted, withClass, where } from "./frame-support.mjs";

const NAV = PLACES.filter((row) => row.plugin === "keys-help" || row.plugin === "projects-ui" || row.slot === "tabs"
  || row.plugin === "agents-ui");
const sidebar = {
  page: {
    root: 0,
    nodes: [
      { component: { kind: "list", selectable: false }, children: [1] },
      { component: { kind: "list_row", action: { id: "go:project:overview:p1", inputs: [] } }, children: [2] },
      { component: { kind: "text", text: "Ledger", tone: "normal" } },
    ],
  },
  kinds: [],
};
const drawn = (query, rows) => {
  const nodes = [{ component: { kind: "stack", direction: "column", gap: 3 }, children: [] }];
  const add = (component, kids = []) => {
    nodes.push(kids.length === 0 ? { component } : { component, children: [] });
    const at = nodes.length - 1;
    for (const kid of kids) nodes[at].children.push(add(kid));
    return at;
  };
  nodes[0].children.push(add({ kind: "form", id: "find", label: "Find", submit: { id: "find", inputs: ["find.query"] } },
    [{ kind: "field", id: "find.query", label: "Search", value: query, multiline: false }]));
  if (rows.length > 0) {
    const listed = add({ kind: "list", selectable: false }, [{ kind: "heading", text: "rows" }]);
    nodes[listed].children = [];
    nodes.pop();
    for (const [id, label] of rows) {
      nodes[listed].children.push(add({ kind: "list_row", action: { id, inputs: [] } }, [{ kind: "text", text: label, tone: "normal" }]));
    }
    nodes[0].children.push(listed);
  }
  return { page: { root: 0, nodes }, kinds: [] };
};

function app(hash = "#/project/p1/overview", terminals) {
  const world = setup({ places: NAV, hash, terminals });
  const worker = (page) => world.workers.findLast((each) => each.name === "projects-ui" && each.posted[0].input.page === page);
  worker("nav").reply(sidebar);
  const press = (key, more = { metaKey: true }) => world.target.emit("keydown", keyPress(key, more));
  const field = () => where(world.root, (node) => node.tag === "input" && node.getAttribute("aria-label") === "Go to")[0];
  const type = (value) => {
    field().value = value;
    field().listeners.get("input")(trusted());
  };
  const rows = () => withClass(world.root, "go-to-label").map((node) => node.own);
  const enter = () => field().listeners.get("keydown")(keyPress("Enter"));
  return { ...world, worker, press, type, rows, field, enter };
}

const agents = [["open:agent:p1:ag-7", "Fix the totals"]];

test("places are listed at once and stay usable while the page is late or refused", () => {
  const { press, type, rows, enter, location, worker } = app();
  press("k");
  assert.ok(worker("goto"), "the page is drawn while Go to is open");
  assert.ok(rows().includes("Ledger"), "places need no reply");
  type("ledger / agents");
  assert.deepEqual(rows(), ["Ledger / Agents"]);
  enter();
  assert.equal(location.hash, "#/project/p1/agents");
  assert.equal(worker("goto").ended, 1, "the page ends with Go to");
});

test("running agents are listed when the page answers, and one opens its project's Agents tab", () => {
  const { press, type, rows, enter, location, worker } = app();
  press("k");
  worker("goto").reply(drawn("", agents));
  assert.ok(rows().includes("Fix the totals"));
  type("totals");
  assert.deepEqual(rows(), ["Fix the totals"]);
  enter();
  assert.equal(location.hash, "#/project/p1/agents");
});

const agentsWorker = (world) => world.workers.findLast((each) => each.name === "agents-ui" && each.posted[0].input.page === "agents");
const textNode = [{ component: { kind: "text", text: "Agents", tone: "normal" } }];

function pickFirst(world, typed, rows) {
  world.press("k");
  world.type(typed);
  world.worker("goto").reply(drawn(typed, rows));
  world.enter();
  world.frame.go(world.location.hash);
}

test("a picked agent is shown on its project's Agents tab", () => {
  const world = app();
  pickFirst(world, "totals", agents);
  agentsWorker(world).reply(shown(textNode));
  assert.deepEqual(actsOf(agentsWorker(world)).map((act) => act.id), ["pick:ag-7"]);
});

test("a hand-over is dropped when the owner goes elsewhere before the page is drawn", () => {
  const world = app();
  pickFirst(world, "zz9", [["open:file:0", "src/zz9.rs"]]);
  const left = agentsWorker(world);
  world.location.hash = "#/home";
  world.frame.go("#/home");
  world.worker("nav").reply(sidebar);
  world.location.hash = "#/project/p1/agents";
  world.frame.go("#/project/p1/agents");
  const page = agentsWorker(world);
  page.reply(shown(textNode));
  assert.equal(actsOf(page).length + (left === page ? 0 : actsOf(left).length), 0);
});

test("what was typed for the task goes along with a picked file", () => {
  const world = app("#/project/p1/agents");
  const page = agentsWorker(world);
  page.reply(shown([{ component: { kind: "field", id: "task.turn0", label: "Task", value: "", multiline: true } }]));
  where(world.root, (node) => node.tag === "textarea")[0].value = "Read";
  world.press("k");
  world.type("zz9");
  world.worker("goto").reply(drawn("zz9", [["open:file:0", "src/zz9.rs"]]));
  world.enter();
  assert.deepEqual(actsOf(page).at(-1)?.inputs, { path: "src/zz9.rs", typed: "Read" });
});

test("what is typed is asked of the page, and only the files of what is typed now are listed", () => {
  const { press, type, rows, worker } = app();
  press("k");
  worker("goto").reply(drawn("", []));
  type("tot");
  const asked = actsOf(worker("goto"));
  assert.equal(asked.length, 1);
  assert.deepEqual([asked[0].id, asked[0].inputs], ["find", { "find.query": "tot" }]);
  type("totals");
  assert.equal(actsOf(worker("goto")).length, 1, "one search at a time");
  assert.ok(!rows().includes("src/totals.rs"));
});

test("files of the typed words are listed under the places, in the page's order", () => {
  const { press, type, rows, worker } = app();
  press("k");
  type("zz9");
  worker("goto").reply(drawn("zz9", [["open:file:0", "b/zz9.rs"], ["open:file:1", "a/zz9.rs"]]));
  assert.deepEqual(rows(), ["b/zz9.rs", "a/zz9.rs"]);
  type("zz");
  assert.ok(!rows().includes("b/zz9.rs"), "an answer to other words is not shown");
});

test("outside a project the page is asked for no files", () => {
  const { press, worker } = app("#/home");
  press("k");
  assert.deepEqual(worker("goto").posted[0].input.target, { kind: "none" });
});

const shown = (nodes) => ({ page: { root: 0, nodes }, kinds: [] });

test("a picked file is typed into the box of the terminal on the Agents tab", () => {
  const typed = [];
  const terminals = { tag: (...args) => { typed.push(args); return true; }, open: () => false, run: () => false };
  const world = app("#/project/p1/overview", terminals);
  world.press("k");
  world.type("zz9");
  world.worker("goto").reply(drawn("zz9", [["open:file:0", "src/zz9.rs"]]));
  world.enter();
  assert.equal(world.location.hash, "#/project/p1/agents");
  world.frame.go(world.location.hash);
  const page = world.workers.findLast((each) => each.name === "agents-ui" && each.posted[0].input.page === "agents");
  page.reply(shown([{ component: { kind: "desktop_only", feature: "terminal", title: "Project terminal", handle: "session" } }]));
  assert.deepEqual(typed, [["p1", "@src/zz9.rs"]]);
  assert.equal(actsOf(page).length, 0);
});

test("with no terminal on the Agents tab the page takes the picked file into the task", () => {
  const world = app();
  world.press("k");
  world.type("zz9");
  world.worker("goto").reply(drawn("zz9", [["open:file:0", "src/zz9.rs"]]));
  world.enter();
  world.frame.go(world.location.hash);
  const page = world.workers.findLast((each) => each.name === "agents-ui" && each.posted[0].input.page === "agents");
  page.reply(shown([{ component: { kind: "text", text: "Agents", tone: "normal" } }]));
  const [act] = actsOf(page);
  assert.deepEqual([act.id, act.inputs], ["tag:given", { path: "src/zz9.rs", typed: "" }]);
});

test("with typing in the terminal only, a file picked from another tab goes into the task", () => {
  const terminals = { tag: () => false, open: () => false, run: () => false };
  const world = app("#/project/p1/overview", terminals);
  pickFirst(world, "zz9", [["open:file:0", "src/zz9.rs"]]);
  agentsWorker(world).reply(shown([{ component: { kind: "desktop_only", feature: "terminal", title: "T", handle: "session" } }]));
  assert.deepEqual(actsOf(agentsWorker(world)).map((act) => act.id), ["tag:given"]);
});

test("Go to has a surface, so the page behind does not show through its rows", () => {
  const world = app();
  world.press("k");
  const panel = where(world.root, (node) => node.getAttribute?.("aria-label") === "Go to" && node.getAttribute?.("role") === "dialog")[0];
  assert.match(panel?.className ?? "", /\bgo-to\b/);
  const css = readFileSync(new URL("../frontend/page.css", import.meta.url), "utf8");
  assert.match(css, /\.overlay-panel\.go-to \{[^}]*background: var\(--surface\)/);
});

test("Go to's note passes on that files were left out", () => {
  const found = liveRows({ nodes: [{ component: { kind: "field", id: "find.query", value: "a" } }, { component: { kind: "text", text: "2 files are left out: why." } }] });
  assert.equal(found.left, "2 files are left out: why.");
});
