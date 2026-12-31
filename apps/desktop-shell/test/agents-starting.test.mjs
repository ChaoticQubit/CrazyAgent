import assert from "node:assert/strict";
import test from "node:test";
import { actions, loadPlugin, ok, refused, texts } from "./fake-host.mjs";

const target = { kind: "project", id: "p1" };
const agent = (id, state, over = {}) => ({
  id, project: "p1", harness: "claude-code", task: `Task of ${id}`, state, branch: `agent/${id}`, base: "",
  target: "", terminal: false, started_ms: "1", session: false, ...over,
});
const harness = { id: "claude-code", name: "claude-code", path: "/bin/claude", version: null, chosen: false };
const account = { id: "1", provider: "claude", label: "Claude 1", limited: false, five_hour: null, weekly: null, signed_in: true };
const only = (...items) => ok({ items, more: false });
const fixtures = (agents, over = {}) => ({
  "agent_desk.repository": ok({ state: "ready", files: 0, commit: [], left_out: [], digest: "" }),
  "harness.list": ok([harness]),
  "model.pick": ok({ account: "1", model: "" }),
  "model.accounts": only(account),
  "model.pools": ok({ pools: [] }),
  "model.project_usage": ok({ rows: [], more: false }),
  "agent_desk.list": () => only(...agents()),
  "agent_desk.finished": only(),
  "agent_desk.leftovers": only(),
  "agent_desk.counts": ok({ items: [], places: [], more: false }),
  "agent_desk.given": ok({ chunks: [], more: false, unsent: false }),
  "agent_desk.output": ok({ data: "", next: "0", ended: false, dropped: "0" }),
  "questions.list": ok({ items: [], next: null }),
  ...over,
});
const draw = async (plugin, client = "desktop") => plugin.render({ client, page: "agents", target });
const WAITING = "The agent is starting. This page changes by itself when it runs.";
const SENTENCE = "This project has no account pool, so agents and their terminals can't start. Make a pool with your account, then pick it in the project's Settings.";

for (const [client, verb] of [["desktop", "agent_desk.open"], ["tui", "agent_desk.start"]]) {
  test(`${client}: a start answered as starting says so, draws itself again and then shows the agent`, async () => {
    let state = "starting";
    const held = () => agent("ag-1", state, { terminal: client === "desktop" });
    let started = false;
    const plugin = await loadPlugin("agents-ui", fixtures(() => (started ? [held()] : []), {
      [verb]: () => {
        started = true;
        return ok(held());
      },
    }));
    await draw(plugin, client);
    await plugin.act("start", { harness: "claude-code", "task.turn0": "Fix it" });
    const waiting = await draw(plugin, client);
    assert.ok(texts(waiting.page).includes(WAITING), texts(waiting.page).join("|"));
    assert.ok(texts(waiting.page).includes("Starting"));
    assert.ok(waiting.kinds.includes("clock.Tick"), "nothing would draw it again");
    assert.ok(actions(waiting.page).includes("stop:ag-1"));
    for (const never of ["restart:ag-1", "interrupt:ag-1"]) assert.ok(!actions(waiting.page).includes(never), never);
    state = "running";
    const running = await draw(plugin, client);
    assert.ok(!texts(running.page).includes(WAITING));
    assert.ok(texts(running.page).includes("Running"));
  });
}

test("an agent that did not start says why and can be dismissed", async () => {
  let items = [agent("ag-1", "refused", { refused: "agents_project_no_pool" })];
  const plugin = await loadPlugin("agents-ui", fixtures(() => items, {
    "agent_desk.stop": () => {
      items = [];
      return ok(null);
    },
  }));
  await draw(plugin, "tui");
  await plugin.act("pick:ag-1");
  const { page } = await draw(plugin, "tui");
  assert.ok(texts(page).includes("Did not start"));
  assert.ok(texts(page).filter((line) => line === SENTENCE).length >= 2, "in the list and beside it");
  assert.ok(actions(page).includes("stop:ag-1"));
  assert.ok(!actions(page).includes("restart:ag-1"));
  await plugin.act("stop:ag-1");
  assert.ok(!texts((await draw(plugin, "tui")).page).includes(SENTENCE));
});

test("a starting agent that was stopped is not shown again from what the page remembered", async () => {
  let items = [];
  const plugin = await loadPlugin("agents-ui", fixtures(() => items, {
    "agent_desk.start": ok(agent("ag-1", "starting")),
    "agent_desk.stop": ok(null),
  }));
  await draw(plugin, "tui");
  await plugin.act("start", { harness: "claude-code", "task.turn0": "Fix it" });
  await plugin.act("stop:ag-1");
  const { page } = await draw(plugin, "tui");
  assert.ok(!texts(page).includes(WAITING), texts(page).join("|"));
});

test("a change of an agent that still starts says it is starting", async () => {
  const plugin = await loadPlugin("agents-ui", fixtures(() => [agent("ag-1", "starting")], {
    "agent_desk.stop": refused("agents_starting"),
  }));
  await draw(plugin, "tui");
  await plugin.act("stop:ag-1");
  const { page } = await draw(plugin, "tui");
  assert.ok(texts(page).includes("This agent is still starting. Stop it, or wait until it runs."));
});

for (const client of ["desktop", "tui"]) {
  test(`${client}: a late refusal for want of a pool leads to the pools and the project, as one in time does`, async () => {
    const plugin = await loadPlugin("agents-ui", fixtures(() => [agent("ag-1", "refused", { refused: "agents_project_no_pool" })]));
    const offered = actions((await draw(plugin, client)).page);
    for (const press of ["go:settings:pools", "go:project:settings-pool:p1"]) {
      assert.equal(offered.filter((id) => id === press).length, 1, offered.join("|"));
    }
  });
}

test("an agent refused for another reason offers no pool", async () => {
  const plugin = await loadPlugin("agents-ui", fixtures(() => [agent("ag-1", "refused", { refused: "agents_no_account" })]));
  const offered = actions((await draw(plugin, "tui")).page);
  assert.ok(!offered.some((id) => id.includes("pool")), offered.join("|"));
});

test("a late refusal for want of a pool offers the pools once when the page already stops at it", async () => {
  const plugin = await loadPlugin("agents-ui", fixtures(() => [agent("ag-1", "refused", { refused: "agents_project_no_pool" })], {
    "model.pick": refused("model_rows_pool"),
  }));
  const offered = actions((await draw(plugin, "tui")).page);
  assert.equal(offered.filter((id) => id.startsWith("go:") && id.includes("pool")).length, 1, offered.join("|"));
});

const poolless = (id) => agent(id, "refused", { refused: "agents_project_no_pool" });
const POOLS = (page) => actions(page).filter((id) => id === "go:settings:pools").length;

test("two late refusals for want of a pool offer the pools once", async () => {
  const plugin = await loadPlugin("agents-ui", fixtures(() => [poolless("ag-1"), poolless("ag-2")]));
  assert.equal(POOLS((await draw(plugin, "tui")).page), 1);
});

test("a retry refused in time beside a late refusal offers the pools once", async () => {
  const plugin = await loadPlugin("agents-ui", fixtures(() => [poolless("ag-1")], {
    "agent_desk.start": refused("agents_project_no_pool"),
  }));
  await draw(plugin, "tui");
  await plugin.act("start", { harness: "claude-code", "task.turn0": "Fix it" });
  const { page } = await draw(plugin, "tui");
  assert.ok(texts(page).filter((line) => line === SENTENCE).length >= 2, texts(page).join("|"));
  assert.equal(POOLS(page), 1);
});

test("a start refused late for its program says what to do about the program", async () => {
  for (const [code, words] of [
    ["exec_program_missing", /Install Claude Code or Codex/u],
    ["exec_program_replaceable", /could replace the program[^]*only you and administrators/u],
    ["exec_program_second_name", /second name on this disk[^]*install it again with npm/u],
  ]) {
    const items = [agent("ag-1", "refused", { refused: code })];
    const plugin = await loadPlugin("agents-ui", fixtures(() => items));
    const shown = texts((await draw(plugin, "tui")).page);
    assert.ok(shown.some((line) => words.test(line)), `${code}: ${shown.join("|")}`);
  }
});
