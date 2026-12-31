import { readFile } from "node:fs/promises";
import assert from "node:assert/strict";
import test from "node:test";
import { actions, loadPlugin, ok, refused, texts } from "./fake-host.mjs";

const target = { kind: "project", id: "p1" };
const agent = (id, state, task = `Task of ${id}`) => ({
  id, project: "p1", harness: "claude-code", task, state, branch: `agent/${id}`, base: "b", target: "main", terminal: false, started_ms: "0",
});
const lines = (...records) => Buffer.from(records.map((record) => `${JSON.stringify(record)}\n`).join("")).toString("base64");
const printed = lines(
  { type: "system", subtype: "init" },
  { type: "assistant", message: { content: [{ type: "text", text: "Reading\tthe code\u202e" }, { type: "tool_use", name: "Read" }] } },
  { type: "result", result: "Done." },
  { type: "result", result: "half \ud800 pair" },
);
const ready = ok({ state: "ready", files: 0, commit: [], left_out: [], digest: "" });
const harness = (id, path = `/bin/${id}`) => ({ id, name: id, path, version: null, chosen: false });
const account = (signed_in) => ({ id: "1", provider: "claude", label: "Claude 1", limited: false, five_hour: null, weekly: null, signed_in });
const rejected = (code) => ({ refused: { kind: "rejected", code } });
const pool = { id: "mine", name: "Mine", members: ["1"], projects: [], strategy: null, fallback_allowed: false };
const fixtures = (over = {}) => ({
  "agent_desk.repository": ready,
  "harness.list": ok([harness("claude-code"), harness("codex", null)]),
  "model.pick": ok({ account: "1", model: "" }),
  "model.accounts": ok({ items: [account(true)], more: false }),
  "model.pools": ok({ pools: [] }),
  "agent_desk.list": ok({ items: [agent("ag-1", "running"), agent("ag-2", "stopped"), agent("ag-3", "accepted")], more: false }),
  "agent_desk.finished": ok({ items: [agent("ag-3", "accepted")], more: false }),
  "agent_desk.leftovers": ok({ items: ["ag-9"], more: false }), "questions.list": ok({ items: [], next: null }),
  "agent_desk.counts": ok({ items: [{ project: "p1", running: 1 }], places: [{ project: "p1", running: 1 }], more: false }),
  "agent_desk.given": ok({ chunks: [], more: false, unsent: false }),
  "model.project_usage": ok({ rows: [], more: false }),
  "agent_desk.output": ({ from }) => ok(from === "0"
    ? { data: printed, next: "10", ended: false, dropped: "0" }
    : { data: "", next: "10", ended: false, dropped: "0" }),
  ...over,
});
const draw = async (plugin) => (await plugin.render({ page: "agents", target })).page;
const boxes = (page) => page.nodes.filter((node) => node.component.kind === "desktop_only").map((node) => node.component);
const only = (...items) => ok({ items, more: false });
const fieldIds = (page) => page.nodes.filter((node) => node.component.kind === "field" && node.component.id !== "find.query").map((node) => node.component.id);

test("the rest of a discarded agent's copy can be removed, and only while there is one", async () => {
  const discarded = (id, copy_left) => ({ ...agent(id, "discarded"), copy_left });
  const items = [discarded("ag-4", true), discarded("ag-5", false)];
  const list = ok({ items, more: false });
  const plugin = await loadPlugin("agents-ui", fixtures({ "agent_desk.list": list, "agent_desk.finished": list, "agent_desk.remove": ok(null) }));
  const { desktop, tui } = await plugin.renderBoth({ page: "agents", target });
  for (const drawn of [desktop, tui]) {
    const offered = actions(drawn.page);
    assert.ok(offered.includes("remove:ag-4"));
    assert.ok(!offered.includes("remove:ag-5"));
  }
});

test("agents show with their name, state and the buttons their state allows, the finished ones folded", async () => {
  const plugin = await loadPlugin("agents-ui", fixtures());
  const { desktop, tui } = await plugin.renderBoth({ page: "agents", target });
  for (const drawn of [desktop, tui]) {
    for (const want of ["Finished", "Task of ag-1", "Task of ag-3", "Left over copies", "ag-9"]) {
      assert.ok(texts(drawn.page).includes(want), want);
    }
    const offered = actions(drawn.page);
    for (const want of ["pick:ag-1", "interrupt:ag-1", "stop:ag-1", "given:ag-1", "pick:ag-2", "restart:ag-2", "remove:ag-3", "leftover:ag-9"]) {
      assert.ok(offered.includes(want), want);
    }
    for (const never of ["stop:ag-2", "remove:ag-1", "restart:ag-3", "refresh", "show:ag-1"]) assert.ok(!offered.includes(never), never);
    const folds = drawn.page.nodes.map((node) => node.component).filter((component) => component.kind === "fold");
    const own = [["Finished", false], ["Left over copies", false]];
    const tag = [["Tag a file", false]];
    assert.deepEqual(folds.map((fold) => [fold.title, fold.open]), drawn === desktop ? [...own, ...tag] : [...tag, ...own]);
  }
  assert.ok(!texts(desktop.page).some((each) => /\bag-[123]\b/u.test(each.replace(/Task of ag-\d/gu, ""))), "no agent is called by its id");
});

test("a picked agent with no screen shows what it said in the terminal's place and is read on", async () => {
  const plugin = await loadPlugin("agents-ui", fixtures());
  await draw(plugin);
  await plugin.act("pick:ag-1");
  const { page, kinds } = await plugin.render({ page: "agents", target });
  assert.deepEqual(page.nodes.filter((node) => node.component.kind === "desktop_only"), []);
  assert.ok(kinds.includes("clock.Tick"), "it follows by itself");
  for (const want of ["Reading the code ", "Used Read", "Done.", "half   pair"]) {
    assert.ok(texts(page).includes(want), `${want} in ${JSON.stringify(texts(page))}`);
  }
  await draw(plugin);
  assert.deepEqual(plugin.calls.filter(([name]) => name === "agent_desk.output").at(-1),
    ["agent_desk.output", { id: "ag-1", from: "10" }]);
  await plugin.act("pick:");
  assert.ok(!texts(await draw(plugin)).includes("Done."));
});

test("output split across reads is one line, and dropped output says so", async () => {
  const whole = Buffer.from(`${JSON.stringify({ type: "result", result: "h\u00e9llo" })}\n`);
  const cut = whole.indexOf(0xc3) + 1;
  const chunks = [whole.subarray(0, cut), whole.subarray(cut)];
  const plugin = await loadPlugin("agents-ui", fixtures({
    "agent_desk.output": ({ from }) => {
      const at = Number(from);
      return ok(at < 2
        ? { data: chunks[at].toString("base64"), next: String(at + 1), ended: false, dropped: at === 0 ? "5" : "0" }
        : { data: "", next: "2", ended: false, dropped: "0" });
    },
  }));
  await draw(plugin);
  await plugin.act("pick:ag-1");
  const page = await draw(plugin);
  assert.ok(texts(page).includes("h\u00e9llo"), JSON.stringify(texts(page)));
  assert.ok(texts(page).includes("Earlier output is not shown."));
});

test("the terminal app starts an agent without a screen, shows its transcript and keeps every action", async () => {
  const plugin = await loadPlugin("agents-ui", fixtures({ "agent_desk.start": ok(agent("ag-1", "running")) }));
  const tui = async () => (await plugin.render({ page: "agents", target, client: "tui" })).page;
  const page = await tui();
  assert.deepEqual(boxes(page), [], "it has no terminal to draw");
  assert.deepEqual(fieldIds(page), ["task.turn0"]);
  await plugin.act("start", { harness: "claude-code", "task.turn0": "Fix it" });
  assert.deepEqual(plugin.calls.at(-1), ["agent_desk.start", { project: "p1", harness: "claude-code", task: "Fix it" }]);
  const after = await tui();
  assert.ok(texts(after).includes("Done."));
  assert.deepEqual(fieldIds(after), ["message.ag-1.turn0", "task.turn1"]);
  for (const want of ["stop:ag-1", "interrupt:ag-1", "given:ag-1"]) assert.ok(actions(after).includes(want), want);
});

test("a terminal agent in the terminal app says where its terminal is", async () => {
  const plugin = await loadPlugin("agents-ui", fixtures({ "agent_desk.list": only({ ...agent("ag-1", "running"), terminal: true }) }));
  const tui = async () => (await plugin.render({ page: "agents", target, client: "tui" })).page;
  await tui();
  await plugin.act("pick:ag-1");
  const page = await tui();
  assert.ok(texts(page).includes("This agent works in a terminal. Open the desktop app to see it."));
  assert.ok(actions(page).includes("stop:ag-1"));
});

test("an empty task starts nothing, and a refused harness leaves the list", async () => {
  const plugin = await loadPlugin("agents-ui", fixtures({
    "harness.list": ok([harness("claude-code"), harness("codex")]), "agent_desk.open": refused("agents_harness_unserved"),
  }));
  await draw(plugin);
  await plugin.act("start", { harness: "codex", "task.turn0": "  " });
  assert.ok(!plugin.calls.some(([name]) => name === "agent_desk.open"));
  assert.ok(texts(await draw(plugin)).includes("Write what the agent should do."));
  await plugin.act("start", { harness: "codex", "task.turn0": "Fix it" });
  const page = await draw(plugin);
  assert.ok(texts(page).includes("This build can't run that harness yet."));
  const select = page.nodes.find((node) => node.component.kind === "select").component;
  assert.deepEqual(select.choices.map((choice) => choice.value), ["claude-code"]);
  assert.deepEqual(fieldIds(page), ["task.turn0"], "the typed task stays");
  await plugin.act("start", { harness: "claude-code", "task.turn0": "Fix it" });
  assert.ok(texts(await draw(plugin)).includes("No harness can run agents in this build."));
});

test("only installed harnesses are offered, the one used last picked already", async () => {
  const select = (page) => page.nodes.find((node) => node.component.kind === "select").component;
  const one = select(await draw(await loadPlugin("agents-ui", fixtures())));
  assert.deepEqual([one.choices.map((choice) => choice.value), one.selected], [["claude-code"], 0]);
  const items = [{ ...agent("ag-1", "running"), started_ms: "5" }, { ...agent("ag-2", "stopped"), harness: "codex", started_ms: "9" }];
  const both = select(await draw(await loadPlugin("agents-ui", fixtures({
    "harness.list": ok([harness("claude-code"), harness("codex")]), "agent_desk.list": only(...items),
  }))));
  assert.equal(both.choices[both.selected].value, "codex");
});

test("send, stop, interrupt, restart and the removals each call their own verb", async () => {
  const unit = ok(null);
  const plugin = await loadPlugin("agents-ui", fixtures({
    "agent_desk.send": unit, "agent_desk.stop": unit, "agent_desk.interrupt": unit,
    "agent_desk.restart": unit, "agent_desk.remove": unit, "agent_desk.remove_leftover": unit,
  }));
  await draw(plugin);
  await plugin.act("pick:ag-1");
  assert.ok(fieldIds(await draw(plugin)).includes("message.ag-1.turn0"));
  const rows = [
    ["send:ag-1", { "message.ag-1.turn0": "go on" }, ["agent_desk.send", { id: "ag-1", text: "go on" }]],
    ["stop:ag-1", {}, ["agent_desk.stop", { id: "ag-1" }]],
    ["interrupt:ag-1", {}, ["agent_desk.interrupt", { id: "ag-1" }]],
    ["restart:ag-2", {}, ["agent_desk.restart", { id: "ag-2" }]],
    ["remove:ag-3", {}, ["agent_desk.remove", { id: "ag-3" }]],
    ["leftover:ag-9", {}, ["agent_desk.remove_leftover", { project: "p1", name: "ag-9" }]],
  ];
  for (const [id, inputs, call] of rows) {
    await plugin.act(id, inputs);
    assert.deepEqual(plugin.calls.at(-1), call, id);
  }
  assert.ok(fieldIds(await draw(plugin)).includes("message.ag-1.turn1"), "a sent message clears its field");
});

test("a refused write says why until the next one passes", async () => {
  const plugin = await loadPlugin("agents-ui", fixtures({
    "agent_desk.stop": refused("agents_not_running"), "agent_desk.interrupt": ok(null),
  }));
  await draw(plugin);
  await plugin.act("stop:ag-1");
  assert.ok(texts(await draw(plugin)).includes("That agent is not running."));
  await plugin.act("interrupt:ag-1");
  assert.ok(!texts(await draw(plugin)).includes("That agent is not running."));
});

test("no agents, a refused list, a refused side read and no project each show their state", async () => {
  const empty = { "agent_desk.list": only(), "agent_desk.finished": only(), "agent_desk.leftovers": only() };
  const none = await loadPlugin("agents-ui", fixtures(empty));
  const { desktop, tui } = await none.renderBoth({ page: "agents", target });
  assert.ok(texts(tui.page).includes("No agents yet"));
  assert.ok(actions(desktop.page).includes("pick:"), "the project's own terminal is always listed");
  const down = await loadPlugin("agents-ui", { "agent_desk.list": refused() });
  assert.ok(texts(await draw(down)).includes("Couldn't load agents."));
  const half = await loadPlugin("agents-ui", fixtures({
    "agent_desk.finished": refused(), "agent_desk.leftovers": refused(), "agent_desk.counts": refused(), "model.project_usage": refused(),
  }));
  const page = await draw(half);
  assert.ok(texts(page).includes("Task of ag-1"));
  assert.ok(texts(page).includes("Couldn't load finished agents."));
  assert.ok(texts(page).includes("Couldn't load left over copies."));
  assert.ok(texts((await none.render({ page: "agents" })).page).includes("No project is open."));
});

test("a list that stops answering keeps the terminal and the last rows, and says so", async () => {
  let up = true;
  const plugin = await loadPlugin("agents-ui", fixtures({ "agent_desk.list": () => (up ? only(agent("ag-1", "running")) : refused()) }));
  await draw(plugin);
  up = false;
  const page = await draw(plugin);
  assert.deepEqual(boxes(page).map((box) => box.handle), ["session"]);
  assert.ok(texts(page).includes("Task of ag-1"));
  assert.ok(texts(page).some((each) => each.startsWith("The list is not up to date.")));
});

test("what the project's agents used today and this week is drawn below them, or nothing is", async () => {
  const used = (over) => ({ account: "1", model: "m", input_tokens: "1200000", output_tokens: "50000", cents: "412", unpriced_tokens: "0", ...over });
  let since = [];
  const plugin = await loadPlugin("agents-ui", fixtures({
    "model.project_usage": (input) => { since.push(BigInt(input.since_ms)); return ok({ rows: [used(), used({ model: "n", unpriced_tokens: since.length > 1 ? "0" : "9" })], more: false }); },
    "model.money": ok({ prices: "api", monthly: [] }),
  }));
  const page = await draw(plugin);
  const rows = page.nodes.find((node) => node.component.kind === "kv").component.rows.map((each) => [each.key, each.value]);
  assert.deepEqual(rows, [["Today", "2.5M tokens, $8.24"], ["Last 7 days", "2.5M tokens, at least $8.24"]]);
  assert.ok(since[0] < since[1] && since[1] <= BigInt(Date.now()));
  assert.ok(!texts(await draw(await loadPlugin("agents-ui", fixtures()))).includes("Usage"));
});

const settings = async (plugin) => (await plugin.render({ page: "cleanup" })).page;
const saved = ok({ mode: "once_landed", days: 3 });

test("the finished agents setting shows the saved pick and saves a change", async () => {
  const plugin = await loadPlugin("agents-ui", { "agent_desk.cleanup": saved, "agent_desk.save_cleanup": ok(null) });
  const { desktop, tui } = await plugin.renderBoth({ page: "cleanup" });
  for (const drawn of [desktop, tui]) assert.ok(texts(drawn.page).includes("3 days after the agent finishes"));
  const select = desktop.page.nodes.find((node) => node.component.kind === "select").component;
  assert.equal(select.choices[select.selected].value, "once_landed");
  await plugin.act("cleanup", { mode: "after_days", days: "7" });
  assert.deepEqual(plugin.calls.at(-1), ["agent_desk.save_cleanup", { settings: { mode: "after_days", days: 7 } }]);
  assert.ok(texts(await settings(plugin)).includes("Finished agents setting saved."));
});

test("bad days save nothing, and a refused read or save says so", async () => {
  const plugin = await loadPlugin("agents-ui", {
    "agent_desk.cleanup": saved, "agent_desk.save_cleanup": refused("agents_record_write_failed"),
  });
  for (const days of ["0", "366", "1.5", ""]) await plugin.act("cleanup", { mode: "manual", days });
  assert.ok(!plugin.calls.some(([name]) => name === "agent_desk.save_cleanup"));
  assert.ok(texts(await settings(plugin)).includes("Enter a whole number of days from 1 to 365."));
  await plugin.act("cleanup", { mode: "manual", days: "2" });
  assert.ok(texts(await settings(plugin)).includes("The app couldn't save its record. Check that the disk has room, then try again."));
  const down = await loadPlugin("agents-ui", { "agent_desk.cleanup": refused() });
  assert.ok(texts(await settings(down)).includes("Couldn't load the finished agents setting."));
});

test("a discarded agent offers no removal, and an unserved harness is not started again", async () => {
  const items = [{ ...agent("ag-5", "stopped"), harness: "codex" }, agent("ag-6", "discarded")];
  const plugin = await loadPlugin("agents-ui", fixtures({
    "agent_desk.list": ok({ items, more: false }), "agent_desk.finished": ok({ items: [items[1]], more: false }),
    "agent_desk.restart": refused("agents_harness_unserved"),
  }));
  const before = actions(await draw(plugin));
  assert.ok(before.includes("restart:ag-5"));
  assert.ok(before.includes("given:ag-6"));
  assert.ok(!before.includes("remove:ag-6"));
  await plugin.act("restart:ag-5");
  assert.ok(!actions(await draw(plugin)).includes("restart:ag-5"));
});

test("a task over the bus bound says how long it may be", async () => {
  const plugin = await loadPlugin("agents-ui", fixtures({ "agent_desk.open": refused("cap_input_too_large") }));
  await draw(plugin);
  await plugin.act("start", { harness: "claude-code", "task.turn0": "long" });
  assert.ok(texts(await draw(plugin)).includes("That text is too long. Use 8 KB or less."));
});

test("a project with more than an agent can take says what to turn off", async () => {
  const plugin = await loadPlugin("agents-ui", fixtures({ "agent_desk.open": rejected("agents_bundle_too_large") }));
  await draw(plugin);
  await plugin.act("start", { harness: "claude-code", "task.turn0": "do" });
  assert.ok(texts(await draw(plugin)).includes("This project gives agents more MCP servers, skills or hooks than one agent can take. Turn some off, then start again."));
});

test("a project whose Codex skills cannot be read says which folders to check", async () => {
  const plugin = await loadPlugin("agents-ui", fixtures({ "agent_desk.open": rejected("agents_project_skills_unread") }));
  await draw(plugin);
  await plugin.act("start", { harness: "codex", "task.turn0": "do" });
  assert.ok(texts(await draw(plugin)).includes("This project's Codex skill folders can't be read to their end, so CrazyAgent can't keep its skills out. Nothing was started. Check .agents/skills and .codex/skills in the project, then start again."));
});

test("a start whose hooks cannot be placed says nothing was started and what to do", async () => {
  for (const [code, line] of [
    ["agents_bundle_hook_unplaced", "An approved hook can't run as you approved it, because the app's copy is missing or changed. Nothing was started. Remove that plugin's hooks under Skills and hooks and add them again."],
    ["agents_hooks_home_unusable", "Your home folder's path has a space or a special character, so hooks can't run from it. Nothing was started. Turn your hooks off under Skills and hooks, then start again."],
    ["agents_hooks_folder_unsafe", "The folder the app puts hooks in can't be made, or isn't yours alone. Nothing was started. Turn your hooks off under Skills and hooks to start without them."],
  ]) {
    const plugin = await loadPlugin("agents-ui", fixtures({ "agent_desk.open": rejected(code) }));
    await draw(plugin);
    await plugin.act("start", { harness: "codex", "task.turn0": "do" });
    assert.ok(texts(await draw(plugin)).includes(line), code);
  }
});

test("each long list turns its own page", async () => {
  const items = [agent("ag-1", "accepted")];
  const plugin = await loadPlugin("agents-ui", fixtures({
    "agent_desk.list": ok({ items: [], more: false }),
    "agent_desk.finished": ({ after }) => ok({ items, more: after === 0 }),
    "agent_desk.leftovers": ({ after }) => ok({ items: ["ag-9"], more: after === 0 }),
  }));
  await plugin.render({ page: "agents", target });
  await plugin.act("page:done:64");
  await plugin.act("page:left:64");
  await plugin.render({ page: "agents", target });
  for (const verb of ["finished", "leftovers"]) {
    assert.deepEqual(plugin.calls.filter(([name]) => name === `agent_desk.${verb}`).at(-1), [
      `agent_desk.${verb}`, { project: "p1", after: 64 },
    ]);
  }
});

test("Instructions opens the task and what the host kept for the agent in a drawer, and closes", async () => {
  const plugin = await loadPlugin("agents-ui", fixtures({
    "agent_desk.given": ok({ chunks: ["# Project rules\n", "Use tabs.\n"], more: false, unsent: false }),
  }));
  assert.ok(actions(await draw(plugin)).includes("given:ag-2"));
  await plugin.act("given:ag-2");
  const shown = await draw(plugin);
  const sheet = shown.nodes.map((node) => node.component).find((component) => component.kind === "drawer");
  assert.deepEqual([sheet.title, sheet.close], ["Instructions", "hide-given"]);
  assert.equal(texts(shown).filter((each) => each === "Task of ag-2").length, 2, "its row and its instructions");
  assert.ok(texts(shown).join("").includes("# Project rules\nUse tabs.\n") || texts(shown).includes("Use tabs.\n"));
  assert.deepEqual(plugin.calls.filter(([name]) => name === "agent_desk.given").at(-1), ["agent_desk.given", { id: "ag-2" }]);
  await plugin.act("hide-given");
  assert.ok(!texts(await draw(plugin)).includes("Use tabs.\n"));
});

test("a project with no commit shows what goes in and why the rest stays out, then asks", async () => {
  const held = { state: "no_repository", files: 3, commit: ["src/ (2 files)", "a\u202eb"], left_out: [".env", "vendor/lib/", "and 2 more"], digest: "d1" };
  let found = held;
  const plugin = await loadPlugin("agents-ui", fixtures({
    "agent_desk.repository": () => ok(found),
    "agent_desk.create_repository": () => {
      found = { state: "ready", files: 0, commit: [], left_out: [], digest: "" };
      return ok({ done: true });
    },
  }));
  const page = await draw(plugin);
  for (const want of ["A first commit would hold 3 files.", "src/ (2 files)", "a b", ".env (looks like it holds a secret)",
    "vendor/lib/ (a git repository of its own)", "and 2 more", "Files your .gitignore lists stay out too."]) assert.ok(texts(page).includes(want), want);
  assert.ok(actions(page).includes("git"));
  assert.ok(!actions(page).includes("start"), "nothing can start yet");
  assert.ok(!plugin.calls.some(([name]) => name === "agent_desk.create_repository"));
  await plugin.act("git");
  assert.deepEqual(plugin.calls.at(-1), ["agent_desk.create_repository",
    { project: "p1", commit: held.commit, left_out: held.left_out, digest: "d1" }]);
  assert.ok((await draw(plugin)).nodes.some((node) => node.component.kind === "form" && node.component.id === "start"));
});

test("a repository with no commit says so, and a declined first commit leaves the offer quietly", async () => {
  const plugin = await loadPlugin("agents-ui", fixtures({
    "agent_desk.repository": ok({ state: "no_commit", files: 1, commit: ["README.md"], left_out: [], digest: "d2" }),
    "agent_desk.create_repository": refused("owner_declined"),
  }));
  const before = texts(await draw(plugin));
  assert.ok(before.some((line) => line.includes("this project needs a first commit.")));
  assert.ok(before.includes("A first commit would hold 1 file."));
  await plugin.act("git");
  const after = await draw(plugin);
  assert.ok(actions(after).includes("git"));
  assert.ok(!texts(after).some((each) => each.includes("owner_declined")));
});

test("a declined removal is not reported as a problem", async () => {
  const plugin = await loadPlugin("agents-ui", fixtures({ "agent_desk.remove": refused("owner_declined") }));
  await draw(plugin);
  await plugin.act("remove:ag-3");
  assert.deepEqual(plugin.calls.at(-1), ["agent_desk.remove", { id: "ag-3" }]);
  assert.ok(!texts(await draw(plugin)).some((line) => line.includes("owner_declined")));
});

test("a start refused for a missing pool says so and leads to the pools and the project", async () => {
  const plugin = await loadPlugin("agents-ui", fixtures({ "agent_desk.open": refused("agents_project_no_pool") }));
  await draw(plugin);
  await plugin.act("start", { harness: "claude-code", "task.turn0": "Fix it" });
  const page = await draw(plugin);
  assert.ok(texts(page).some((text) => text.startsWith("This project has no account pool")));
  assert.ok(actions(page).includes("go:settings:pools") && actions(page).includes("go:project:settings-pool:p1"));
  await plugin.act("start", { harness: "claude-code", "task.turn0": " " });
  assert.ok(!actions(await draw(plugin)).includes("go:settings:pools"));
});

const typedInto = (page, id) => fieldIds(page).find((field) => field.startsWith(`message.${id}.`));
const taskField = (page) => fieldIds(page).find((field) => field.startsWith("task."));

test("each agent has its own message box, and sending leaves the task box as it is", async () => {
  const plugin = await loadPlugin("agents-ui", fixtures({
    "agent_desk.list": only(agent("ag-1", "running"), agent("ag-2", "running")),
    "agent_desk.send": ok(null), "agent_desk.start": ok(agent("ag-3", "running")),
  }));
  const tui = async () => (await plugin.render({ page: "agents", target, client: "tui" })).page;
  await tui();
  await plugin.act("pick:ag-1");
  const first = await tui();
  await plugin.act("pick:ag-2");
  const second = await tui();
  assert.notEqual(typedInto(first, "ag-1"), undefined);
  assert.equal(typedInto(second, "ag-1"), undefined, "no box of ag-1 is drawn under ag-2");
  assert.notEqual(typedInto(second, "ag-2"), undefined);

  await plugin.act("send:ag-2", { [typedInto(second, "ag-2")]: "go on" });
  const sent = await tui();
  assert.notEqual(typedInto(sent, "ag-2"), typedInto(second, "ag-2"), "the sent box clears");
  assert.equal(taskField(sent), taskField(second), "the half typed task stays");

  await plugin.act("start", { harness: "claude-code", [taskField(sent)]: "Fix it" });
  await plugin.act("pick:ag-2");
  const started = await tui();
  assert.notEqual(taskField(started), taskField(sent), "the started task clears");
  assert.equal(typedInto(started, "ag-2"), typedInto(sent, "ag-2"), "the half typed message stays");
  await plugin.act("pick:ag-1");
  assert.equal(typedInto(await tui(), "ag-1"), typedInto(first, "ag-1"));
});

test("a task that was not typed is said again on the next run, once the dismissed one stopped", async () => {
  const running = only({ ...agent("ag-1", "running"), terminal: true });
  let listed = running;
  const served = { "agent_desk.given": ok({ chunks: [], more: false, unsent: true }), "agent_desk.list": () => listed };
  const plugin = await loadPlugin("agents-ui", fixtures(served));
  const note = async () => {
    const page = await draw(plugin);
    return page.nodes.some((node) => node.component.id === "untyped.ag-1");
  };
  await draw(plugin);
  await plugin.act("pick:ag-1");
  assert.ok(await note());
  await plugin.act("typed:ag-1");
  assert.ok(!(await note()), "dismissed for this run");

  listed = only();
  await draw(plugin);
  listed = running;
  await plugin.act("pick:ag-1");
  assert.ok(!(await note()), "a page that does not list it keeps the dismissal");

  listed = only({ ...agent("ag-1", "stopped"), terminal: true });
  await draw(plugin);
  listed = running;
  await plugin.act("pick:ag-1");
  assert.ok(await note(), "the next run says it again");
});

const chosen = (id, path) => ({ id, name: id === "codex" ? "Codex" : "Claude Code", path, version: null, chosen: true });
const found = (...candidates) => ok({ id: "claude-code", candidates, path: null, chosen: true });

test("a chosen file that is gone is said, and holds a start back only when no other copy is found", async () => {
  const gone = "The Claude Code file you chose is gone.";
  const swapped = "The file you chose for Claude Code is gone, so agents run another copy.";
  const open = async (over) => draw(await loadPlugin("agents-ui", fixtures(over)));
  const none = await open({ "harness.list": ok([chosen("claude-code", null)]), "harness.find": found() });
  assert.ok(texts(none).includes(gone), JSON.stringify(texts(none)));
  assert.ok(actions(none).includes("go:settings:harnesses"));
  assert.ok(!texts(none).includes("Install Claude Code or Codex to start agents."));
  assert.deepEqual(fieldIds(none), [], "nothing can start");

  const other = await open({ "harness.list": ok([chosen("claude-code", null)]), "harness.find": found("/bin/claude") });
  assert.ok(texts(other).includes(swapped), JSON.stringify(texts(other)));
  assert.ok(actions(other).includes("go:settings:harnesses"));
  assert.deepEqual(fieldIds(other), ["task.turn0"], "the other copy starts");

  const beside = await open({ "harness.list": ok([chosen("claude-code", null), harness("codex")]), "harness.find": found() });
  assert.ok(texts(beside).includes(gone), "the harness that dropped out of the form is said");
  assert.deepEqual(fieldIds(beside), ["task.turn0"]);

  const unread = await open({ "harness.list": ok([chosen("claude-code", null)]), "harness.find": refused("offline") });
  assert.deepEqual(fieldIds(unread), ["task.turn0"], "a read that cannot say stops nothing");
});

test("a gone file's other copy is searched for once per change of the choice", async () => {
  let listed = ok([chosen("claude-code", null)]);
  let searches = 0;
  for (const answer of [found("/bin/claude"), found()]) {
    searches = 0;
    listed = ok([chosen("claude-code", null)]);
    const plugin = await loadPlugin("agents-ui", fixtures({
      "harness.list": () => listed,
      "harness.find": () => (searches += 1, answer),
    }));
    const first = texts(await draw(plugin));
    assert.deepEqual(texts(await draw(plugin)), first);
    await draw(plugin);
    assert.equal(searches, 1);
    listed = ok([{ ...chosen("claude-code", null), chosen: false }]);
    await draw(plugin);
    listed = ok([chosen("claude-code", null)]);
    await draw(plugin);
    assert.equal(searches, 2);
  }
});

test("a chosen file that is gone is read again until it is fixed", async () => {
  let listed = ok([chosen("claude-code", null)]);
  const plugin = await loadPlugin("agents-ui", fixtures({ "harness.list": () => listed, "harness.find": found("/bin/claude") }));
  await draw(plugin);
  listed = ok([harness("claude-code")]);
  assert.ok(!texts(await draw(plugin)).some((text) => text.includes("you chose")));
});

test("the host's lines before the instructions are on the agent's page, in a terminal or not", async () => {
  const line = "Codex did not take 2 of this agent's hooks, so they do not run.";
  const source = await readFile(new URL("../../host/src/agents/brief.rs", import.meta.url), "utf8");
  const heading = /HEADER_TITLE: &str = "(.*?)\\n/u.exec(source)[1];
  const given = (before) => ok({ chunks: [`${before}${heading}\n\nCodex did not write this.`], more: false, unsent: false });
  const notices = (tree) => tree.nodes.map((node) => node.component).filter((each) => each.kind === "notice").map((each) => each.text);
  for (const [state, terminal] of [["running", false], ["stopped", false], ["running", true]]) {
    for (const [before, shown] of [[`${line}\n\n`, [line]], ["", []]]) {
      const plugin = await loadPlugin("agents-ui", fixtures({
        "agent_desk.given": given(before), "agent_desk.list": only({ ...agent("ag-1", state), terminal }),
      }));
      await draw(plugin);
      await plugin.act("pick:ag-1");
      for (const reply of Object.values(await plugin.renderBoth({ page: "agents", target }))) {
        assert.deepEqual(notices(reply.page), shown, `${state} ${terminal}`);
      }
    }
  }
});

test("a refused read of the untyped task is asked again until it answers", async () => {
  const running = only({ ...agent("ag-1", "running"), terminal: true });
  let given = refused("host_store_busy");
  const plugin = await loadPlugin("agents-ui", fixtures({ "agent_desk.given": () => given, "agent_desk.list": running }));
  await plugin.render({ page: "agents", target });
  await plugin.act("pick:ag-1");
  const drawn = () => plugin.render({ page: "agents", target });
  const noted = (reply) => reply.page.nodes.some((node) => node.component.id === "untyped.ag-1");
  const unread = await drawn();
  assert.equal(noted(unread), false);
  assert.ok(unread.kinds.includes("clock.Tick"), JSON.stringify(unread.kinds));
  given = ok({ chunks: [], more: false, unsent: true });
  const read = await drawn();
  assert.equal(noted(read), true);
  assert.ok(!read.kinds.includes("clock.Tick"), JSON.stringify(read.kinds));
});
