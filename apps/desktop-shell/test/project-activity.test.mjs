import assert from "node:assert/strict";
import test from "node:test";
import { actions, loadPlugin, ok, refused, texts } from "./fake-host.mjs";

const AT = { page: "overview", target: { kind: "project", id: "p1" } };
const TAB_IDS = ["quick_info", "features", "competitors", "install_and_use"];
const tab = (id) => ({ tab: id, text: "", version: "0", edited: false, proposal: null, proposal_version: "0" });
const MINUTE = 60_000;
const row = (goal, kind, minutes, agent = "a1", text = `${kind} ${goal}`) =>
  ({ at_ms: String(Date.now() - minutes * MINUTE), agent, kind, goal, text });
const listed = (items, more = false) => ok({ items, more });

const open = (activity) => loadPlugin("project-ui", {
  "model.money": ok({
    main_number: "dollars", prices: "bundled", project_limits: "hidden",
    spend_confirm: "confirm_each", all_limited: "notice", resets_source: "off",
  }),
  "model.accounts": ok({ items: [], more: false }),
  "model.project_usage": ok({ rows: [], more: false }),
  "projects.list": ok({ items: [{ id: "p1", name: "Alpha", repository_count: 1 }], more: false }),
  "projects.setup": ok({ about: "", tech_stack: [], platforms: [], research: [], pool: null }),
  "projects.overview": ok({ tabs: TAB_IDS.map(tab), refresh: { overview: "after_landing", apply: "always_ask", roadmap: "off" } }),
  "projects.roadmap": ok({ text: "", version: "0", edited: false, proposal: null, proposal_version: "0" }),
  "agent_desk.activity": activity,
});
const asked = (plugin) => plugin.calls.filter(([name]) => name === "agent_desk.activity").map(([, input]) => input.after);
const folds = (page) => page.nodes.filter((node) => node.component.kind === "fold").map((node) => node.component.title);
const drawn = (page) => page.nodes.filter((node) => node.component.kind === "text").map((node) => node.component.text);

test("activity is grouped by goal, the newest goal first, each row with its time", async () => {
  const plugin = await open(listed([
    row("Fix login", "accepted", 1), row("Add search", "finished", 5, "a2"), row("Fix login", "started", 130),
  ]));
  const { desktop, tui } = await plugin.renderBoth(AT);
  for (const { page } of [desktop, tui]) {
    assert.deepEqual(folds(page), ["Fix login · 2 items · last 1 min ago", "Add search · 1 item · last 5 min ago"]);
    const words = drawn(page);
    assert.ok(words.indexOf("accepted Fix login") < words.indexOf("started Fix login"));
    assert.ok(words.includes("2 h ago"));
    assert.ok(texts(page).includes("Activity"));
  }
  assert.deepEqual(asked(plugin).at(-1), 0);
});

test("the choice of views is named once and a row's button follows its words", async () => {
  const plugin = await open(listed([row("Fix login", "accepted", 1)]));
  const { page } = (await plugin.renderBoth(AT)).desktop;
  const choice = page.nodes.map((node) => node.component).find((component) => component.id === "activity");
  assert.equal(choice.label, "Activity");
  const at = page.nodes.findIndex((node) => node.component.action?.id.startsWith("go:project:changes"));
  assert.equal(page.nodes[at - 1].component.kind, "text");
});

test("several accepts, and every way a change can end, draw as one page with one button", async () => {
  const kinds = ["landing_finished", "landing_undone", "files_kept", "files_left", "index_left", "not_accepted"];
  const plugin = await open(listed([
    row("Fix login", "accepted", 1), row("Add search", "accepted", 2, "a2"), row("Fix login", "accepted", 3),
    ...kinds.map((kind) => row("Fix login", kind, 4)),
  ]));
  for (const view of ["goal", "timeline"]) {
    await plugin.act("activity:view", { activity: view });
    const { desktop, tui } = await plugin.renderBoth(AT);
    for (const { page } of [desktop, tui]) {
      assert.equal(actions(page).filter((id) => id.startsWith("go:project:changes")).length, 1);
      for (const kind of kinds) assert.ok(drawn(page).includes(`${kind} Fix login`), kind);
    }
  }
});

test("a project with nothing yet says so, and a failed read offers another try", async () => {
  const empty = await open(listed([]));
  assert.ok(drawn((await empty.renderBoth(AT)).desktop.page).includes("Nothing has happened here yet."));
  const broken = await open(refused());
  const { page } = (await broken.renderBoth(AT)).desktop;
  assert.ok(texts(page).some((each) => each.startsWith("Couldn't load the activity")));
  assert.ok(actions(page).includes("retry"));
});

test("an accepted row leads to Changes, where Undo is", async () => {
  const plugin = await open(listed([row("Fix login", "accepted", 1), row("Fix login", "finished", 2)]));
  const { page } = (await plugin.renderBoth(AT)).desktop;
  assert.deepEqual(actions(page).filter((id) => id.startsWith("go:project:changes")), ["go:project:changes:p1"]);
});

test("a goal shows eight rows until Show all", async () => {
  const plugin = await open(listed(Array.from({ length: 11 }, (_, at) => row("Long", "finished", at, "a1", `row ${at}`))));
  const before = (await plugin.renderBoth(AT)).desktop.page;
  assert.equal(drawn(before).filter((each) => each.startsWith("row ")).length, 8);
  await plugin.act("activity:all:0", {});
  const after = (await plugin.renderBoth(AT)).desktop.page;
  assert.equal(drawn(after).filter((each) => each.startsWith("row ")).length, 11);
});

test("Timeline lists every row newest first and names its goal", async () => {
  const plugin = await open(listed([row("Fix login", "accepted", 1), row("Add search", "a_new_kind", 5, "a2")]));
  await plugin.renderBoth(AT);
  await plugin.act("activity:view", { activity: "timeline" });
  const { page } = (await plugin.renderBoth(AT)).desktop;
  assert.deepEqual(folds(page), []);
  assert.ok(drawn(page).includes("accepted Fix login"));
  assert.ok(drawn(page).includes("5 min ago · Add search"));
});

test("older rows are reached a page at a time and a count says it is only of the page", async () => {
  const plugin = await open(({ after }) => listed([row("Big", "finished", after + 1, "a1", `from ${after}`)], after === 0));
  const first = (await plugin.renderBoth(AT)).desktop.page;
  assert.deepEqual(folds(first), ["Big · 1 item on this page · last 1 min ago"]);
  assert.ok(actions(first).includes("activity:older"));
  assert.ok(!actions(first).includes("activity:newer"));
  await plugin.act("activity:older", {});
  const second = (await plugin.renderBoth(AT)).desktop.page;
  assert.equal(asked(plugin).at(-1), 64);
  assert.ok(drawn(second).includes("from 64"));
  assert.deepEqual(folds(second), ["Big · 1 item on this page"]);
  assert.ok(actions(second).includes("activity:newer"));
  assert.ok(!actions(second).includes("activity:older"));
});

test("the page follows the agents as they start and stop", async () => {
  const plugin = await open(listed([]));
  const reply = await plugin.render(AT);
  assert.ok(reply.kinds.includes("agent_desk.AgentsChanged"), JSON.stringify(reply));
});

test("an agent or a terminal whose end is not known is told of with the mark of a failure", async () => {
  const words = "a program may still be running. Restart this computer to end it for sure";
  const plugin = await open(listed([row("Fix login", "end_unknown", 1, "a1", words), row("", "end_unknown", 2, "shell-4", `closed, ${words}`)]));
  const { desktop, tui } = await plugin.renderBoth(AT);
  for (const { page } of [desktop, tui]) {
    assert.ok(drawn(page).includes(words) && drawn(page).includes(`closed, ${words}`));
    assert.ok(folds(page).some((title) => title.startsWith("Without a goal")));
    const marks = page.nodes.map((node) => node.component).filter((component) => component.kind === "list_row").map(({ icon }) => icon);
    assert.deepEqual(marks, ["circle-x", "circle-x"]);
  }
});
