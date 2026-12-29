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
  "agent_desk.leftovers": ok({ items: ["ag-9"], more: false }),
  "agent_desk.output": ({ from }) => ok(from === "0"
    ? { data: printed, next: "10", ended: false, dropped: "0" }
    : { data: "", next: "10", ended: false, dropped: "0" }),
  ...over,
});
const draw = async (plugin) => (await plugin.render({ page: "agents", target })).page;
const fieldIds = (page) => page.nodes.filter((node) => node.component.kind === "field").map((node) => node.component.id);

test("agents show under Agents and Finished with the buttons their state allows", async () => {
  const plugin = await loadPlugin("agents-ui", fixtures());
  const { desktop, tui } = await plugin.renderBoth({ page: "agents", target });
  for (const drawn of [desktop, tui]) {
    for (const want of ["Finished", "Task of ag-1", "Task of ag-3", "Left over copies", "ag-9"]) {
      assert.ok(texts(drawn.page).includes(want), want);
    }
  }
  const offered = actions(desktop.page);
  for (const want of ["show:ag-1", "interrupt:ag-1", "stop:ag-1", "restart:ag-2", "remove:ag-3", "leftover:ag-9",
    "go:project:changes:p1"]) assert.ok(offered.includes(want), want);
  for (const never of ["stop:ag-2", "remove:ag-1", "restart:ag-3"]) assert.ok(!offered.includes(never), never);
});

test("Show output reads the run once from where it stopped and draws what the agent said", async () => {
  const plugin = await loadPlugin("agents-ui", fixtures());
  await draw(plugin);
  await plugin.act("show:ag-1");
  const page = await draw(plugin);
  for (const want of ["Reading the code ", "Used Read", "Done.", "half   pair"]) {
    assert.ok(texts(page).includes(want), `${want} in ${JSON.stringify(texts(page))}`);
  }
  await draw(plugin);
  assert.deepEqual(plugin.calls.filter(([name]) => name === "agent_desk.output").at(-1),
    ["agent_desk.output", { id: "ag-1", from: "10" }]);
  assert.ok(actions(await draw(plugin)).includes("hide"));
  await plugin.act("hide");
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
  await plugin.act("show:ag-1");
  const page = await draw(plugin);
  assert.ok(texts(page).includes("h\u00e9llo"), JSON.stringify(texts(page)));
  assert.ok(texts(page).includes("Earlier output is not shown."));
});

test("a start from the desktop runs on a terminal, which the page then names", async () => {
  const running = { ...agent("ag-1", "running"), terminal: true };
  const plugin = await loadPlugin("agents-ui", fixtures({
    "agent_desk.open": ok(running),
    "agent_desk.list": ok({ items: [running], more: false }),
  }));
  const terminalNode = (page) => page.nodes.map((node) => node.component).find((component) => component.kind === "desktop_only");
  const before = await plugin.render({ page: "agents", target, client: "desktop" });
  assert.equal(terminalNode(before.page).handle, "session");
  await plugin.act("start", { harness: "claude-code", "task.0": "Fix it" });
  assert.deepEqual(plugin.calls.at(-1), ["agent_desk.open", { project: "p1", harness: "claude-code", task: "Fix it" }]);
  const after = await plugin.render({ page: "agents", target, client: "desktop" });
  assert.equal(terminalNode(after.page).handle, "ag-1");
  const offered = actions(after.page);
  assert.ok(offered.includes("screen:ag-1") && offered.includes("stop:ag-1"));
  assert.ok(!offered.includes("show:ag-1") && !offered.includes("interrupt:ag-1"));
});

test("the terminal app starts an agent without a screen and opens its transcript", async () => {
  const plugin = await loadPlugin("agents-ui", fixtures({ "agent_desk.start": ok(agent("ag-1", "running")) }));
  const page = (await plugin.render({ page: "agents", target, client: "tui" })).page;
  assert.deepEqual(fieldIds(page), ["task.0"]);
  await plugin.act("start", { harness: "claude-code", "task.0": "Fix it" });
  assert.deepEqual(plugin.calls.at(-1), ["agent_desk.start", { project: "p1", harness: "claude-code", task: "Fix it" }]);
  const after = (await plugin.render({ page: "agents", target, client: "tui" })).page;
  assert.ok(actions(after).includes("hide"));
  assert.ok(fieldIds(after).includes("task.1"));
});

test("an empty task starts nothing, and a refused harness leaves the list", async () => {
  const plugin = await loadPlugin("agents-ui", fixtures({ "agent_desk.open": refused("agents_harness_unserved") }));
  await draw(plugin);
  await plugin.act("start", { harness: "codex", "task.0": "  " });
  assert.ok(!plugin.calls.some(([name]) => name === "agent_desk.open"));
  assert.ok(texts(await draw(plugin)).includes("Write what the agent should do."));
  await plugin.act("start", { harness: "codex", "task.0": "Fix it" });
  const page = await draw(plugin);
  assert.ok(texts(page).includes("This build can't run that harness yet."));
  const select = page.nodes.find((node) => node.component.kind === "select").component;
  assert.deepEqual(select.choices.map((choice) => choice.value), ["claude-code"]);
  assert.deepEqual(fieldIds(page), ["task.0"], "the typed task stays");
  await plugin.act("start", { harness: "claude-code", "task.0": "Fix it" });
  assert.ok(texts(await draw(plugin)).includes("No harness can run agents in this build."));
});

test("send, stop, interrupt, restart and the removals each call their own verb", async () => {
  const unit = ok(null);
  const plugin = await loadPlugin("agents-ui", fixtures({
    "agent_desk.send": unit, "agent_desk.stop": unit, "agent_desk.interrupt": unit,
    "agent_desk.restart": unit, "agent_desk.remove": unit, "agent_desk.remove_leftover": unit,
  }));
  await draw(plugin);
  await plugin.act("show:ag-1");
  assert.ok(fieldIds(await draw(plugin)).includes("message.0"));
  const rows = [
    ["send:ag-1", { "message.0": "go on" }, ["agent_desk.send", { id: "ag-1", text: "go on" }]],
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
  assert.ok(fieldIds(await draw(plugin)).includes("message.1"), "a sent message clears its field");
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
  const none = await loadPlugin("agents-ui", fixtures({
    "agent_desk.list": ok({ items: [], more: false }), "agent_desk.finished": ok({ items: [], more: false }), "agent_desk.leftovers": ok({ items: [], more: false }),
  }));
  assert.ok(texts(await draw(none)).includes("No agents yet"));
  const down = await loadPlugin("agents-ui", { "agent_desk.list": refused() });
  assert.ok(texts(await draw(down)).includes("Couldn't load agents."));
  await down.act("refresh");
  const half = await loadPlugin("agents-ui", fixtures({
    "agent_desk.finished": refused(), "agent_desk.leftovers": refused(),
  }));
  const page = await draw(half);
  assert.ok(texts(page).includes("Task of ag-1"));
  assert.ok(texts(page).includes("Couldn't load finished agents."));
  assert.ok(texts(page).includes("Couldn't load left over copies."));
  assert.ok(texts((await none.render({ page: "agents" })).page).includes("No project is open."));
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
  assert.ok(texts(await settings(plugin)).includes("That didn't work (agents_record_write_failed)."));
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
  assert.ok(!before.includes("remove:ag-6"));
  await plugin.act("restart:ag-5");
  assert.ok(!actions(await draw(plugin)).includes("restart:ag-5"));
});

test("a task over the bus bound says how long it may be", async () => {
  const plugin = await loadPlugin("agents-ui", fixtures({ "agent_desk.open": refused("cap_input_too_large") }));
  await draw(plugin);
  await plugin.act("start", { harness: "claude-code", "task.0": "long" });
  assert.ok(texts(await draw(plugin)).includes("That text is too long. Use 8 KB or less."));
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

const boxes = (page) => page.nodes.filter((node) => node.component.kind === "desktop_only").map((node) => node.component);
const terminals = (page) => actions(page).filter((id) => id.startsWith("term:"));
const goes = (page) => actions(page).filter((id) => id.startsWith("go:") && id !== "go:project:changes:p1");
const at = (page, found) => page.nodes.findIndex((node) => found(node.component));
const sessionRow = (state) => agent("ag-7", state, "Interactive session");
const only = (...items) => ok({ items, more: false });

test("the first draw of a ready project names the session above the agents, with no press", async () => {
  const plugin = await loadPlugin("agents-ui", fixtures());
  const { desktop, tui } = await plugin.renderBoth({ page: "agents", target });
  for (const drawn of [desktop, tui]) {
    assert.deepEqual(boxes(drawn.page).map((box) => [box.feature, box.handle]), [["terminal", "session"]]);
  }
  const box = at(desktop.page, (node) => node.kind === "desktop_only");
  assert.ok(box < at(desktop.page, (node) => node.kind === "form"), "the terminal is first, so it is whole on screen");
  assert.ok(box < at(desktop.page, (node) => node.text === "Task of ag-1"));
  assert.deepEqual(terminals(desktop.page), ["term:agent:ag-2"], "no button opens a session");
  assert.deepEqual(terminals(tui.page), []);
  assert.deepEqual(goes(desktop.page), []);
  assert.deepEqual(plugin.calls.filter(([name]) => name === "model.pick").at(0),
    ["model.pick", { harness: "claude-code", role: null, project: "p1", task: "" }]);
});

test("a project that cannot start one shows no box, one sentence and at most one button", async () => {
  const running = Array.from({ length: 8 }, (_, each) => agent(`ag-${each}`, "running"));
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
      "No pool. Pick a pool to start.", "Open project settings", ["go:project:settings:p1"]],
    ["pool with no usable account", { "model.pick": rejected("model_pick_none") },
      "No account in this project's pool is signed in for this harness. Check the pool's accounts.", "Open Pools", ["go:settings:pools"]],
    ["eight at work", { "agent_desk.list": only(...running), "agent_desk.finished": only() },
      "Too many agents are running. Stop one and try again.", null, []],
  ];
  for (const [name, over, sentence, label, leads] of rows) {
    const plugin = await loadPlugin("agents-ui", fixtures(over));
    const { desktop, tui } = await plugin.renderBoth({ page: "agents", target });
    for (const drawn of [desktop, tui]) {
      assert.deepEqual(boxes(drawn.page), [], name);
      assert.ok(texts(drawn.page).includes(sentence), `${name}: ${JSON.stringify(texts(drawn.page))}`);
      assert.deepEqual(goes(drawn.page), leads, name);
      if (label !== null) assert.ok(texts(drawn.page).includes(label), name);
    }
    assert.deepEqual(terminals(desktop.page), [], `${name}: no button for a terminal with nowhere to show`);
  }
});

test("a project id no button can carry is led to the pools", async () => {
  const plugin = await loadPlugin("agents-ui", fixtures({
    "model.pick": rejected("model_rows_pool"), "model.pools": ok({ pools: [pool] }),
  }));
  const { page } = await plugin.render({ page: "agents", target: { kind: "project", id: "p:1" } });
  assert.ok(actions(page).includes("go:settings:pools") && !actions(page).some((id) => id.startsWith("go:project:settings")));
});

test("a pool picked later brings the terminal with no press, and the refused start's note goes", async () => {
  let picked = false;
  const plugin = await loadPlugin("agents-ui", fixtures({
    "model.pick": () => (picked ? ok({ account: "1", model: "" }) : rejected("model_rows_pool")),
    "agent_desk.open": refused("agents_project_no_pool"),
  }));
  assert.deepEqual(boxes(await draw(plugin)), []);
  await plugin.act("start", { harness: "claude-code", "task.0": "Fix it" });
  const refusedPage = await draw(plugin);
  assert.ok(texts(refusedPage).some((text) => text.startsWith("This project has no account pool")));
  assert.deepEqual(goes(refusedPage), ["go:settings:pools"], "one button");
  picked = true;
  const page = await draw(plugin);
  assert.deepEqual(boxes(page).map((box) => box.handle), ["session"]);
  assert.ok(!texts(page).some((text) => text.startsWith("This project has no account pool") || text.startsWith("No pool.")));
});

test("a session that already runs is named whatever an account says now", async () => {
  const plugin = await loadPlugin("agents-ui", fixtures({
    "agent_desk.list": only(sessionRow("running")), "model.pick": rejected("model_rows_pool"),
  }));
  assert.deepEqual(boxes(await draw(plugin)).map((box) => box.handle), ["session"]);
  assert.ok(!plugin.calls.some(([name]) => name === "model.pick"));
});

test("a read that cannot answer leaves the box to say what is wrong", async () => {
  const rows = [{ "harness.list": refused() }, { "model.pick": refused("model_pick_refused") },
    { "model.pick": rejected("model_rows_pool"), "model.accounts": refused() }];
  for (const over of rows) {
    const plugin = await loadPlugin("agents-ui", fixtures(over));
    assert.deepEqual(boxes(await draw(plugin)).map((box) => box.handle), ["session"], JSON.stringify(Object.keys(over)));
  }
});

test("Show instructions draws what the host kept for the agent, and hides again", async () => {
  const plugin = await loadPlugin("agents-ui", fixtures({
    "agent_desk.given": ok({ chunks: ["# Project rules\n", "Use tabs.\n"], more: false, unsent: false }),
  }));
  assert.ok(actions(await draw(plugin)).includes("given:ag-2"));
  await plugin.act("given:ag-2");
  const shown = await draw(plugin);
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
  await plugin.act("start", { harness: "claude-code", "task.0": "Fix it" });
  const page = await draw(plugin);
  assert.ok(texts(page).some((text) => text.startsWith("This project has no account pool")));
  assert.ok(actions(page).includes("go:settings:pools") && actions(page).includes("go:project:settings:p1"));
  await plugin.act("start", { harness: "claude-code", "task.0": " " });
  assert.ok(!actions(await draw(plugin)).includes("go:settings:pools"));
});
