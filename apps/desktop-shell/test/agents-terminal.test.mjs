import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import test from "node:test";
import { actions, loadPlugin, ok, refused, texts } from "./fake-host.mjs";

const target = { kind: "project", id: "p1" };
const agent = (id, state, task = `Task of ${id}`, over = {}) => ({
  id, project: "p1", harness: "claude-code", task, state, branch: `agent/${id}`, base: "b", target: "main", terminal: true, started_ms: "0", ...over,
});
const session = (state) => agent("ag-7", state, "Interactive session", { session: true });
const only = (...items) => ok({ items, more: false });
const ready = ok({ state: "ready", files: 0, commit: [], left_out: [], digest: "" });
const harness = (id, path = `/bin/${id}`) => ({ id, name: id, path, version: null, chosen: false });
const account = (signed_in) => ({ id: "1", provider: "claude", label: "Claude 1", limited: false, five_hour: null, weekly: null, signed_in });
const rejected = (code) => ({ refused: { kind: "rejected", code } });
const pool = { id: "mine", name: "Mine", members: ["1"], projects: [], strategy: null, fallback_allowed: false };
const rowsOf = (running) => running.map(([project, count]) => ({ project, running: count }));
const counts = (...running) => ok({ items: rowsOf(running), places: rowsOf(running), more: false });
const fixtures = (over = {}) => ({
  "agent_desk.repository": ready,
  "harness.list": ok([harness("claude-code"), harness("codex", null)]),
  "model.pick": ok({ account: "1", model: "" }),
  "model.accounts": only(account(true)),
  "model.pools": ok({ pools: [] }),
  "model.project_usage": ok({ rows: [], more: false }),
  "agent_desk.list": only(agent("ag-1", "running"), agent("ag-2", "stopped")),
  "agent_desk.finished": only(),
  "agent_desk.leftovers": only(),
  "questions.list": ok({ items: [], next: null }),
  "agent_desk.counts": counts(["p1", 1]),
  "agent_desk.given": ok({ chunks: [], more: false, unsent: false }),
  ...over,
});
const draw = async (plugin, over = {}) => plugin.render({ page: "agents", target, ...over });
const page = async (plugin) => (await draw(plugin)).page;
const kinds = (drawn, kind) => drawn.nodes.map((node) => node.component)
  .filter((component) => component.kind === kind && component.id !== "find" && component.id !== "find.query");
const boxes = (drawn) => kinds(drawn, "desktop_only");
const handles = (drawn) => boxes(drawn).map((box) => box.handle);
const goes = (drawn) => actions(drawn).filter((id) => id.startsWith("go:"));
const at = (drawn, found) => drawn.nodes.findIndex((node) => found(node.component));
const marked = (drawn) => kinds(drawn, "list_row").filter((row) => row.icon === "chevron-right").map((row) => row.action.id);

test("the first draw of a ready project names the session beside the agents, with no press", async () => {
  const plugin = await loadPlugin("agents-ui", fixtures());
  const drawn = await page(plugin);
  assert.deepEqual(boxes(drawn).map((box) => [box.feature, box.handle, box.title]), [["terminal", "session", "Interactive session"]]);
  const [split] = kinds(drawn, "split");
  assert.deepEqual([split.direction, split.fill], ["row", true]);
  const box = at(drawn, (node) => node.kind === "desktop_only");
  assert.ok(box < at(drawn, (node) => node.kind === "form"));
  assert.ok(box < at(drawn, (node) => node.text === "Task of ag-1"));
  assert.deepEqual(marked(drawn), ["pick:"]);
  assert.ok(!actions(drawn).some((id) => id.startsWith("term:")), "no button opens a terminal");
  assert.deepEqual(goes(drawn), []);
  assert.deepEqual(plugin.calls.filter(([name]) => name === "model.pick").at(0),
    ["model.pick", { harness: "claude-code", role: null, project: "p1", task: "" }]);
});

test("the start form comes last beside a terminal, and before the agents in the terminal app", async () => {
  const plugin = await loadPlugin("agents-ui", fixtures({ "agent_desk.finished": only(agent("ag-5", "closed")) }));
  const form = (drawn) => at(drawn, (node) => node.kind === "form" && node.id === "start");
  const row = (drawn) => at(drawn, (node) => node.text === "Task of ag-1");
  const folded = (drawn) => at(drawn, (node) => node.title === "Finished");
  const tag = (drawn) => at(drawn, (node) => node.title === "Tag a file");
  const beside = await page(plugin);
  assert.ok(row(beside) < form(beside) && folded(beside) < form(beside) && form(beside) < tag(beside));
  const alone = (await draw(plugin, { client: "terminal" })).page;
  assert.ok(form(alone) < row(alone) && form(alone) < tag(alone) && tag(alone) < row(alone));
});

test("the terminal keeps its place in the page whatever is drawn over it and beside it", async () => {
  const items = Array.from({ length: 40 }, (_, each) => agent(`ag-${each + 10}`, "stopped"));
  const lists = [[], [session("stopped")], [session("running")], [session("running"), agent("ag-1", "running")], [session("running"), ...items]];
  const places = [];
  for (const list of lists) {
    const plugin = await loadPlugin("agents-ui", fixtures({ "agent_desk.list": only(...list), "agent_desk.stop": refused("agents_not_running") }));
    places.push(at(await page(plugin), (node) => node.kind === "desktop_only"));
    await plugin.act("stop:ag-1");
    places.push(at(await page(plugin), (node) => node.kind === "desktop_only"));
    for (const id of ["ag-1", "ag-10"].filter((each) => list.some((one) => one.id === each))) {
      await plugin.act(`pick:${id}`);
      places.push(at(await page(plugin), (node) => node.kind === "desktop_only"));
    }
  }
  assert.deepEqual([...new Set(places)].length, 1, JSON.stringify(places));
});

test("the styles keep the terminal out of every scrolling part and let only the list scroll", () => {
  const css = readFileSync(new URL("../frontend/page.css", import.meta.url), "utf8");
  const rule = (selector) => css.split("\n").filter((line) => line.startsWith(`${selector} {`)).join("");
  const own = '[data-plugin="agents-ui"]';
  for (const [selector, words] of [
    ['.frame-main:has(> [data-plugin="terminals-ui"] .terminal-box)', ["padding-bottom: var(--space-3)"]],
    [".terminal-tabs", ["flex-wrap: nowrap", "overflow-x: auto"]],
    [".terminal-tabs .btn", ["max-width: 220px"]],
    [`.frame-main:has(> ${own} .ui-fill)`, ["overflow: hidden"]],
    [`${own} .ui-split.ui-fill`, ["flex-wrap: nowrap", "min-height: 0"]],
    [`${own} .ui-fill > .ui-split-side:first-child`, ["overflow: hidden", "flex: 1 1 0 !important", "height: auto"]],
    [`${own} .ui-fill > .ui-split-side.ui-split-rest`, ["overflow: auto"]],
    [`${own} .ui-split-side:first-child > .ui-stack:has(> .terminal-box)`, ["overflow: hidden"]],
    [`${own} .terminal-box > .terminal-screen`, ["height: auto !important", "min-height: 0"]],
  ]) for (const want of words) assert.ok(rule(selector).includes(want), `${selector}: ${want}`);
});

test("a start shows the new agent's terminal at once, even before the list has it", async () => {
  let listed = [session("running")];
  const made = agent("ag-9", "running", "Fix it\nand more");
  const plugin = await loadPlugin("agents-ui", fixtures({ "agent_desk.open": ok(made), "agent_desk.list": () => only(...listed) }));
  assert.deepEqual(handles(await page(plugin)), ["session"]);
  await plugin.act("start", { harness: "claude-code", "task.turn0": "Fix it\nand more" });
  assert.deepEqual(plugin.calls.at(-1), ["agent_desk.open", { project: "p1", harness: "claude-code", task: "Fix it\nand more" }]);
  const { page: after, keep } = await draw(plugin);
  assert.deepEqual(boxes(after).map((box) => [box.handle, box.title]), [["ag-9", "Fix it"]]);
  assert.deepEqual(JSON.parse(keep), ["ag-9"]);
  assert.deepEqual(kinds(after, "field").map((field) => field.id), ["task.turn1"], "the typed task is gone");
  listed = [session("running"), made];
  const later = await page(plugin);
  assert.deepEqual(handles(later), ["ag-9"]);
  assert.deepEqual(marked(later), ["pick:ag-9"]);
  assert.ok(actions(later).includes("stop:ag-9"));
});

test("a press on a row shows that agent, and the session's row leads back", async () => {
  const plugin = await loadPlugin("agents-ui", fixtures({ "agent_desk.list": only(session("running"), agent("ag-1", "running")) }));
  await page(plugin);
  await plugin.act("pick:ag-1");
  assert.deepEqual(handles(await page(plugin)), ["ag-1"]);
  await plugin.act("pick:ag-7");
  assert.deepEqual(handles(await page(plugin)), ["session"]);
});

test("the picked agent is remembered while it runs, and a stopped or gone one gives way to the session", async () => {
  for (const [keep, handle] of [
    ['["ag-1"]', "ag-1"], ['["ag-2"]', "session"], ['["ag-404"]', "session"], ['["ag-7"]', "session"],
    ["not json", "session"], ["[1]", "session"], ["{}", "session"], [undefined, "session"],
  ]) {
    const plugin = await loadPlugin("agents-ui", fixtures({ "agent_desk.list": only(session("running"), agent("ag-1", "running"), agent("ag-2", "stopped")) }));
    const drawn = await draw(plugin, keep === undefined ? {} : { keep });
    assert.deepEqual(handles(drawn.page), [handle], keep);
  }
});

test("a stopped terminal agent keeps its place, where the box starts it again, and a headless one starts headless", async () => {
  const plugin = await loadPlugin("agents-ui", fixtures({
    "agent_desk.list": only(agent("ag-2", "stopped"), agent("ag-3", "stopped", "Look into it", { terminal: false })),
  }));
  const before = actions(await page(plugin));
  assert.ok(!before.includes("restart:ag-2") && before.includes("restart:ag-3"));
  await plugin.act("pick:ag-2");
  const shown = await page(plugin);
  assert.deepEqual(handles(shown), ["ag-2"]);
  assert.ok(goes(shown).includes("go:project:changes:p1"));
  await plugin.act("pick:ag-3");
  const other = await page(plugin);
  assert.deepEqual(handles(other), []);
  assert.equal(actions(other).filter((id) => id === "restart:ag-3").length, 1);
});

test("a finished agent says how it ended in the same place", async () => {
  for (const [state, words] of [["accepted", "Its changes were accepted."], ["discarded", "Its changes were discarded."]]) {
    const plugin = await loadPlugin("agents-ui", fixtures({ "agent_desk.finished": only(agent("ag-3", state)) }));
    await page(plugin);
    await plugin.act("pick:ag-3");
    const drawn = await page(plugin);
    assert.ok(texts(drawn).includes(words));
    assert.deepEqual(handles(drawn), []);
  }
});

test("a name is the first line of the task cut short, however long the task is", async () => {
  const rows = [
    ["\n\n  Fix the login page  \nand more", "Fix the login page"],
    ["", "Agent with no task"],
    ["a\u202eb \ud800 c", "a b   c"],
    [`${"word ".repeat(1600)}`, `${"word ".repeat(12).slice(0, 59).trimEnd()}…`],
    ["\u{1f600}".repeat(4000), `${"\u{1f600}".repeat(59)}…`],
  ];
  for (const [task, name] of rows) {
    const items = Array.from({ length: 20 }, (_, each) => agent(`ag-${each}`, "stopped", task));
    const drawn = await page(await loadPlugin("agents-ui", fixtures({ "agent_desk.list": only(...items) })));
    assert.equal(texts(drawn).filter((each) => each === name).length, 20, name);
    assert.ok(JSON.stringify(drawn).length < 40_000, "the page does not carry the tasks");
  }
});

test("a task that was not sent is said once and offered to copy, until the owner is done with it", async () => {
  const task = `Fix it\nthen this \u202e${"y".repeat(6000)}`;
  let unsent = false;
  const plugin = await loadPlugin("agents-ui", fixtures({
    "agent_desk.list": only(session("running"), agent("ag-1", "running", task)),
    "agent_desk.given": ({ id }) => ok({ chunks: [], more: false, unsent: unsent && id === "ag-1" }),
  }));
  const said = (drawn) => texts(drawn).filter((each) => each.includes("The task may not have been sent")).length;
  await page(plugin);
  assert.ok(!plugin.calls.some(([name]) => name === "agent_desk.given"), "the session has no task");
  await plugin.act("pick:ag-1");
  assert.equal(said(await page(plugin)), 0);
  unsent = true;
  const drawn = await page(plugin);
  assert.equal(said(drawn), 1);
  assert.equal(kinds(drawn, "field").find((field) => field.label === "Task to copy").value, task.replace("\u202e", " "));
  assert.deepEqual(handles(drawn), ["ag-1"], "its terminal stays");
  await plugin.act("typed:ag-1");
  const { page: done, keep } = await draw(plugin);
  assert.equal(said(done), 0);
  assert.deepEqual(JSON.parse(keep), ["ag-1", "ag-1"]);
});

test("with every place taken the page says which agents to stop, each with Stop, over all projects", async () => {
  const mine = [agent("ag-1", "running"), agent("ag-2", "stopped")];
  const plugin = await loadPlugin("agents-ui", fixtures({
    "agent_desk.list": ({ project }) => (project === "p1" ? only(...mine) : only(agent("ag-20", "running", "Port the parser", { project: "p2" }), agent("ag-21", "stopped", "Old", { project: "p2" }))),
    "agent_desk.counts": counts(["p1", 1], ["p2", 7]), "agent_desk.stop": ok(null),
  }));
  const drawn = await page(plugin);
  assert.ok(texts(drawn).includes("8 agents are running, the most at once. Stop one to start another."));
  assert.deepEqual(handles(drawn), [], "a session that has no place is not tried");
  const stops = drawn.nodes.filter((node) => node.component.kind === "button" && node.component.action.id.startsWith("stop:"));
  assert.deepEqual(stops.map((node) => node.component.action.id), ["stop:ag-1", "stop:ag-20"]);
  const menus = new Set(drawn.nodes.filter((node) => node.component.kind === "menu").flatMap((node) => node.children));
  assert.ok(stops.every((node) => !menus.has(drawn.nodes.indexOf(node))), "in sight, not behind a menu");
  assert.ok(!texts(drawn).includes("Old"));
  assert.ok(texts(drawn).includes("Port the parser"));
  assert.deepEqual(actions(drawn).filter((id) => id.endsWith(":ag-20")), ["stop:ag-20"], "only what works from this project");
  assert.ok(kinds(drawn, "form").some((form) => form.id === "start"), "a typed task is not lost");
  await plugin.act("pick:ag-1");
  assert.equal(actions(await page(plugin)).filter((id) => id === "stop:ag-1").length, 1);
  const seven = await loadPlugin("agents-ui", fixtures({ "agent_desk.counts": counts(["p1", 1], ["p2", 6]) }));
  assert.deepEqual(handles(await page(seven)), ["session"]);
});

test("a project that cannot start one shows no box, one sentence, at most one button and no start", async () => {
  const rows = [
    ["no harness", { "harness.list": ok([harness("claude-code", null), harness("codex", null)]) },
      "Install Claude Code or Codex to start agents.", "Open Harnesses", ["go:settings:harnesses"]],
    ["no account", { "model.pick": rejected("model_rows_pool"), "model.accounts": only() },
      "Sign in to an account to start agents.", "Open Accounts", ["go:settings:accounts"]],
    ["only signed out accounts", { "model.pick": rejected("model_pick_none"), "model.accounts": only(account(false)) },
      "Sign in to an account to start agents.", "Open Accounts", ["go:settings:accounts"]],
    ["no pool made", { "model.pick": rejected("model_rows_pool") },
      "No pool. Pick a pool to start.", "Open Pools", ["go:settings:pools"]],
    ["no pool picked", { "model.pick": rejected("model_rows_pool"), "model.pools": ok({ pools: [pool] }) },
      "No pool. Pick a pool to start.", "Open project settings", ["go:project:settings-pool:p1"]],
    ["pool with no usable account", { "model.pick": rejected("model_pick_none") },
      "No account in this project's pool is signed in for this harness. Check the pool's accounts.", "Open Pools", ["go:settings:pools"]],
  ];
  for (const [name, over, sentence, label, leads] of rows) {
    const plugin = await loadPlugin("agents-ui", fixtures(over));
    const { desktop, tui } = await plugin.renderBoth({ page: "agents", target });
    for (const drawn of [desktop, tui]) {
      assert.deepEqual(boxes(drawn.page), [], name);
      assert.equal(texts(drawn.page).filter((each) => each === sentence).length, 1, `${name}: ${JSON.stringify(texts(drawn.page))}`);
      assert.deepEqual(goes(drawn.page), leads, name);
      assert.ok(texts(drawn.page).includes(label), name);
      assert.deepEqual(kinds(drawn.page, "form"), [], name);
      assert.ok(drawn.kinds.includes("clock.Tick") && drawn.kinds.includes("model.ModelChanged"), "it is looked at again by itself");
    }
  }
});

test("a project id no button can carry is led to the pools", async () => {
  const plugin = await loadPlugin("agents-ui", fixtures({
    "model.pick": rejected("model_rows_pool"), "model.pools": ok({ pools: [pool] }),
  }));
  const { page: drawn } = await plugin.render({ page: "agents", target: { kind: "project", id: "p:1" } });
  assert.deepEqual(goes(drawn), ["go:settings:pools"]);
});

test("a pool picked later brings the terminal with no press, and the refused start's note goes", async () => {
  let picked = true;
  const plugin = await loadPlugin("agents-ui", fixtures({
    "model.pick": () => (picked ? ok({ account: "1", model: "" }) : rejected("model_rows_pool")),
    "agent_desk.open": refused("agents_project_no_pool"),
  }));
  await page(plugin);
  await plugin.act("start", { harness: "claude-code", "task.turn0": "Fix it" });
  const note = (drawn) => texts(drawn).some((each) => each.startsWith("This project has no account pool"));
  assert.ok(note(await page(plugin)), "a pool that serves another harness still opens the session");
  picked = false;
  const without = await page(plugin);
  assert.deepEqual(handles(without), []);
  assert.ok(!note(without), "one sentence says it");
  assert.deepEqual(goes(without), ["go:settings:pools"]);
  picked = true;
  const { page: again, kinds: watched } = await draw(plugin);
  assert.deepEqual(handles(again), ["session"]);
  assert.ok(!note(again) && !watched.includes("clock.Tick"));
});

test("a session that already runs is named whatever an account says now", async () => {
  const plugin = await loadPlugin("agents-ui", fixtures({
    "agent_desk.list": only(session("running")), "model.pick": rejected("model_rows_pool"),
  }));
  const drawn = await page(plugin);
  assert.deepEqual(handles(drawn), ["session"]);
  assert.deepEqual(kinds(drawn, "form"), []);
  assert.deepEqual(goes(drawn), ["go:settings:pools"]);
});

test("a read that cannot answer leaves the box to say what is wrong", async () => {
  const rows = [{ "harness.list": refused() }, { "model.pick": refused("model_pick_refused") },
    { "model.pick": rejected("model_rows_pool"), "model.accounts": refused() }];
  for (const over of rows) {
    const plugin = await loadPlugin("agents-ui", fixtures(over));
    assert.deepEqual(handles(await page(plugin)), ["session"], JSON.stringify(Object.keys(over)));
  }
});

test("a typed in session of another project takes a place and is listed with Stop", async () => {
  const theirs = agent("ag-30", "running", "Interactive session", { project: "p2", session: true });
  const plugin = await loadPlugin("agents-ui", fixtures({
    "agent_desk.list": ({ project }) => (project === "p1" ? only(agent("ag-1", "running")) : only(theirs)),
    "agent_desk.counts": ok({ items: rowsOf([["p1", 7]]), places: rowsOf([["p1", 7], ["p2", 1]]), more: false }),
  }));
  const drawn = await page(plugin);
  assert.ok(texts(drawn).includes("8 agents are running, the most at once. Stop one to start another."), texts(drawn).join("|"));
  assert.ok(texts(drawn).includes("In other projects"));
  assert.ok(actions(drawn).includes("stop:ag-30"), actions(drawn).join(" "));
});

test("an agent whose task reads like the session is not taken for the project's terminal", async () => {
  const plugin = await loadPlugin("agents-ui", fixtures({ "agent_desk.list": only(agent("ag-1", "running", "Interactive session")) }));
  assert.deepEqual(handles(await page(plugin)), ["session"]);
  await plugin.act("pick:ag-1");
  assert.deepEqual(handles(await page(plugin)), ["ag-1"], "it is picked like any other agent");
});
