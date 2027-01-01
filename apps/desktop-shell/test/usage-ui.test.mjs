import assert from "node:assert/strict";
import test from "node:test";
import { actions, loadPlugin, ok, refused, texts } from "./fake-host.mjs";

const settings = (changed = {}) => ({
  main_number: "dollars", prices: "bundled", project_limits: "hidden",
  spend_confirm: "confirm_each", all_limited: "notice", resets_source: "off", ...changed,
});
const account = (id, label, changed = {}) => ({
  id: String(id), provider: "claude", label, limited: false, signed_in: true,
  five_hour: null, weekly: null, ...changed,
});
const used = (id, model, input, output, cents, unpriced = 0) => ({
  account: String(id), model, input_tokens: String(input), output_tokens: String(output), cents: String(cents),
  unpriced_tokens: String(unpriced),
});
const fixtures = (changed = {}) => ({
  "model.money": ok(settings()),
  "model.accounts": ok({ items: [account(1, "Work", { limited: true })], more: false }),
  "model.usage_table": ok({ rows: [used(1, "claude-opus-4", 9_000_000_000n, 2000, 1234)], more: false }),
  "model.set_money": ok(null),
  "model.set_reset": ok(null),
  "model.limit_reads": ok({ items: [] }),
  "model.check_limits": ok(null),
  "model.resets": ok({ items: [] }),
  "model.pools": ok({ pools: [] }),
  "model.project_usage": ok({ rows: [used(1, "gpt-5", 100, 20, 7)], more: false }),
  "projects.list": ok({ items: [{ id: "p1", name: "Alpha", repository_count: 1 }], more: false }),
  ...changed,
});
const chartOf = (page) => page.nodes.map((node) => node.component).find((part) => part.kind === "chart");
const segmented = (page) => page.nodes.map((node) => node.component).filter((part) => part.kind === "segmented");
const segment = (page, id) => segmented(page).find((part) => part.id === id);
const pickedIn = (page, id) => segment(page, id)?.choices[segment(page, id).selected].value;
const calls = (plugin, name) => plugin.calls.filter(([called]) => called === name).map(([, input]) => input);

test("the Metrics page shows each account and model with its spend and limit state", async () => {
  const plugin = await loadPlugin("usage-ui", fixtures());
  const { desktop, tui } = await plugin.renderBoth({ page: "metrics" });
  for (const drawn of [desktop, tui]) {
    const seen = texts(drawn.page);
    for (const words of ["Metrics", "$12.34", "Work", "claude-opus-4", "At a limit"]) assert.ok(seen.includes(words), words);
  }
  const chart = chartOf(desktop.page);
  assert.deepEqual(chart.bars[0].values, [1234]);
  assert.deepEqual(chart.bars[0].texts, ["$12.34"]);
});

test("token counts past a bar's range are scaled and keep their words", async () => {
  const plugin = await loadPlugin("usage-ui", fixtures({ "model.money": ok(settings({ main_number: "tokens" })) }));
  const bar = chartOf((await plugin.render({ page: "metrics" })).page).bars[0];
  assert.ok(bar.values[0] <= 4_294_967_295 && bar.values[0] > 1_000_000_000);
  assert.deepEqual(bar.texts, ["9B", "2K"]);
});

test("a picked range reads from that day's start and All reads everything", async () => {
  const plugin = await loadPlugin("usage-ui", fixtures());
  await plugin.act("range:pick", { range: "today" });
  await plugin.render({ page: "metrics" });
  const today = Number(calls(plugin, "model.usage_table").at(-1).since_ms);
  assert.equal(today, new Date().setHours(0, 0, 0, 0));
  await plugin.act("range:pick", { range: "all" });
  await plugin.render({ page: "metrics" });
  assert.equal(String(calls(plugin, "model.usage_table").at(-1).since_ms), "0");
});

test("a typed reset time is saved, a past one is refused, and clearing sends none", async () => {
  const plugin = await loadPlugin("usage-ui", fixtures());
  const page = (await plugin.render({ page: "metrics" })).page;
  assert.ok(actions(page).includes("edit:1:weekly"));
  await plugin.act("edit:1:weekly");
  assert.ok(actions((await plugin.render({ page: "metrics" })).page).includes("save:1:weekly"));
  await plugin.act("save:1:weekly", { "at-1-weekly": "2001-01-01 10:00" });
  assert.ok(texts((await plugin.render({ page: "metrics" })).page).includes("Pick a time in the future."));
  assert.deepEqual(calls(plugin, "model.set_reset"), []);
  await plugin.act("save:1:weekly", { "at-1-weekly": "2999-01-02 03:04" });
  const [sent] = calls(plugin, "model.set_reset");
  assert.equal(sent.window, "weekly");
  assert.equal(Number(sent.at_ms), new Date(2999, 0, 2, 3, 4).getTime());
  await plugin.act("clear:1:five_hour");
  assert.equal(calls(plugin, "model.set_reset").at(-1).at_ms, null);
});

test("no usage shows the empty state and a refused read the load error", async () => {
  const empty = await loadPlugin("usage-ui", fixtures({ "model.usage_table": ok({ rows: [], more: false }) }));
  assert.ok(texts((await empty.render({ page: "metrics" })).page).includes("No usage in this range"));
  const down = await loadPlugin("usage-ui", fixtures({ "model.usage_table": refused() }));
  const { desktop, tui } = await down.renderBoth({ page: "metrics" });
  for (const drawn of [desktop, tui]) assert.ok(texts(drawn.page).includes("Couldn't load usage."));
});

test("the free resets page saves only the pressed setting and says when a save is refused", async () => {
  const plugin = await loadPlugin("usage-ui", fixtures({ "model.set_money": refused() }));
  const page = (await plugin.render({ page: "spend" })).page;
  assert.ok(texts(page).includes("Free resets"));
  assert.deepEqual(segmented(page).map((part) => [part.id, part.change]), ["spend_confirm", "all_limited", "resets_source"]
    .map((id) => [id, { id: `money:${id}`, inputs: [id] }]));
  assert.equal(pickedIn(page, "spend_confirm"), "confirm_each");
  await plugin.act("money:spend_confirm", { spend_confirm: "off" });
  assert.deepEqual(calls(plugin, "model.set_money"), [{ field: "spend_confirm", value: "off" }]);
  const after = (await plugin.render({ page: "spend" })).page;
  assert.ok(texts(after).includes("Couldn't save that choice."));
  assert.equal(pickedIn(after, "spend_confirm"), "confirm_each");
  const down = await loadPlugin("usage-ui", { "model.money": refused() });
  assert.ok(texts((await down.render({ page: "spend" })).page).includes("Couldn't load your free resets settings."));
});

test("prices off drops the cost column and the main number choice", async () => {
  let held = settings();
  const plugin = await loadPlugin("usage-ui", fixtures({
    "model.money": () => ok(held),
    "model.set_money": ({ field, value }) => {
      held = { ...held, [field]: value };
      return ok(null);
    },
  }));
  const columns = (page) => page.nodes.map((node) => node.component).find((part) => part.kind === "table")
    .columns.map((column) => column.label);
  const before = (await plugin.render({ page: "metrics" })).page;
  assert.ok(columns(before).includes("Cost") && segment(before, "main_number") !== undefined);
  await plugin.act("money:prices", { prices: "off" });
  assert.deepEqual(calls(plugin, "model.set_money"), [{ field: "prices", value: "off" }]);
  const { desktop, tui } = await plugin.renderBoth({ page: "metrics" });
  for (const drawn of [desktop, tui]) {
    assert.ok(!columns(drawn.page).includes("Cost"));
    assert.equal(segment(drawn.page, "main_number"), undefined);
    assert.equal(pickedIn(drawn.page, "prices"), "off");
    assert.ok(!texts(drawn.page).includes("Couldn't save that choice."));
  }
});

test("Cancel closes the reset editor and a refused save keeps it open", async () => {
  const plugin = await loadPlugin("usage-ui", fixtures({ "model.set_reset": refused() }));
  await plugin.act("edit:1:five_hour");
  await plugin.act("save:1:five_hour", { "at-1-five_hour": "2999-01-02 03:04" });
  const open = (await plugin.render({ page: "metrics" })).page;
  assert.ok(texts(open).includes("Couldn't save the reset time.") && actions(open).includes("cancel"));
  await plugin.act("cancel");
  const closed = (await plugin.render({ page: "metrics" })).page;
  assert.ok(!actions(closed).includes("cancel") && actions(closed).includes("edit:1:five_hour"));
});

test("a page at every bound still passes the reply check", async () => {
  const long = "m".repeat(128);
  const all = Array.from({ length: 128 }, (_, at) => account(at + 1, "a".repeat(384), { limited: true, signed_in: false }));
  const plugin = await loadPlugin("usage-ui", fixtures({
    "model.accounts": ({ after }) => {
      const from = after === null ? 0 : Number(after);
      return ok({ items: all.slice(from, from + 32), more: from + 32 < all.length });
    },
    "model.usage_table": ok({ rows: all.map((row) => used(row.id, long, 5, 5, 5)), more: true }),
  }));
  const { desktop, tui } = await plugin.renderBoth({ page: "metrics" });
  for (const drawn of [desktop, tui]) assert.equal(chartOf(drawn.page).bars.length, 64);
});

const HIDDEN_NOTE = "Limits belong to accounts, not projects. Pick All projects to see them, or show them here.";
const selectOf = (page) => page.nodes.map((node) => node.component).find((part) => part.kind === "select");

test("picking a project reads its usage alone and hides the account limits until Shown", async () => {
  let shown = "hidden";
  const plugin = await loadPlugin("usage-ui", fixtures({ "model.money": () => ok(settings({ project_limits: shown })) }));
  const all = (await plugin.render({ page: "metrics" })).page;
  assert.deepEqual(selectOf(all).choices, [{ value: ":all", label: "All projects" }, { value: "p1", label: "Alpha" }]);
  assert.ok(!texts(all).includes("Account limits here") && texts(all).includes("Account limits"));
  await plugin.act("project:pick", { project: "p1" });
  const { desktop, tui } = await plugin.renderBoth({ page: "metrics" });
  assert.equal(calls(plugin, "model.project_usage").at(-1).project, "p1");
  for (const drawn of [desktop, tui]) {
    const seen = texts(drawn.page);
    for (const words of ["gpt-5", "$0.07", "Account limits here", HIDDEN_NOTE, "Tokens this project's agents used. Counts come from each run's own record."]) {
      assert.ok(seen.includes(words), words);
    }
    assert.ok(!seen.includes("Account limits") && !actions(drawn.page).includes("edit:1:weekly"));
    assert.equal(pickedIn(drawn.page, "project_limits"), "hidden");
  }
  assert.equal(selectOf(desktop.page).selected, 1);
  shown = "shown";
  const open = (await plugin.render({ page: "metrics" })).page;
  assert.ok(texts(open).includes("Account limits") && !texts(open).includes(HIDDEN_NOTE));
});

test("a picked project that left the list falls back, and a refused list offers no filter", async () => {
  let items = [{ id: "p1", name: "Alpha", repository_count: 1 }];
  const plugin = await loadPlugin("usage-ui", fixtures({ "projects.list": () => ok({ items, more: false }) }));
  await plugin.act("project:pick", { project: "p1" });
  items = [];
  const gone = (await plugin.render({ page: "metrics" })).page;
  assert.equal(selectOf(gone).selected, 0);
  assert.ok(texts(gone).includes("claude-opus-4") && !texts(gone).includes("Account limits here"));
  const down = await loadPlugin("usage-ui", fixtures({ "projects.list": refused() }));
  const page = (await down.render({ page: "metrics" })).page;
  assert.equal(selectOf(page), undefined);
  assert.ok(texts(page).includes("claude-opus-4"));
});

test("more projects than a select holds are cut and said so", async () => {
  const many = Array.from({ length: 70 }, (_, at) => ({ id: `p${at}`, name: `Project ${at}`, repository_count: 1 }));
  const plugin = await loadPlugin("usage-ui", fixtures({
    "projects.list": ({ after, limit }) => {
      const from = after === null ? 0 : many.findIndex((each) => each.id === after) + 1;
      return ok({ items: many.slice(from, from + Number(limit)), more: from + Number(limit) < many.length });
    },
  }));
  const { desktop } = await plugin.renderBoth({ page: "metrics" });
  assert.equal(selectOf(desktop.page).choices.length, 64);
  assert.ok(texts(desktop.page).includes("Only the first 63 projects are listed."));
});

const pad = (value) => String(value).padStart(2, "0");
const clock = (at) => `${pad(at.getHours())}:${pad(at.getMinutes())}`;
const daysAway = (days) => {
  const at = new Date();
  at.setDate(at.getDate() + days);
  at.setHours(9, 0, 0, 0);
  return at;
};
const windows = async (five_hour, weekly) => {
  const plugin = await loadPlugin("usage-ui", fixtures({
    "model.accounts": ok({ items: [account(1, "Work", { five_hour, weekly })], more: false }),
  }));
  return plugin.renderBoth({ page: "metrics" });
};
const reading = (percent, at) => ({ percent, resets_at_ms: at === null ? null : String(at.getTime()) });
const meters = (page) => page.nodes.map((node) => node.component).filter((part) => part.kind === "meter");
const lines = (page) => page.nodes.map(({ component }) => (component.kind === "meter" ? `${component.label}: ${component.text}` : component.text ?? ""))
  .filter((words) => /^(5-hour|Weekly):/u.test(words));
const chips = (page) => page.nodes.map((node) => node.component).filter((part) => part.kind === "status_chip");

test("each window says how much is used and when it resets", async () => {
  const soon = daysAway(0);
  const later = daysAway(3);
  const day = later.toLocaleDateString("en-US", { weekday: "short" });
  const { desktop, tui } = await windows(reading(62, soon), reading(88, later));
  for (const drawn of [desktop, tui]) {
    assert.deepEqual(lines(drawn.page), [
      `5-hour: 62% used, resets ${clock(soon)}`,
      `Weekly: 88% used, resets ${day} ${clock(later)}`,
    ]);
    assert.equal(chips(drawn.page).filter((chip) => chip.text === "Near limit" && chip.tone === "warning").length, 1);
    assert.deepEqual(meters(drawn.page).map((meter) => [meter.percent, meter.tone]), [[62, "accent"], [88, "warning"]]);
  }
});

test("a window past its limit fills its bar and keeps the share it read", async () => {
  const { desktop } = await windows(reading(130, daysAway(0)), reading(100, daysAway(0)));
  assert.deepEqual(meters(desktop.page).map((meter) => [meter.percent, meter.tone]), [[100, "danger"], [100, "danger"]]);
  assert.ok(lines(desktop.page)[0].startsWith("5-hour: 130% used, resets "));
});

test("a window the provider did not report says so and shows no share", async () => {
  const { desktop, tui } = await windows(null, null);
  for (const drawn of [desktop, tui]) {
    assert.deepEqual(lines(drawn.page), ["5-hour: not reported", "Weekly: not reported"]);
    assert.ok(!texts(drawn.page).some((words) => words.includes("%")));
    assert.deepEqual(meters(drawn.page), []);
    assert.ok(actions(drawn.page).includes("edit:1:five_hour"));
  }
});

test("a reading older than its reset is not shown as current", async () => {
  const { desktop, tui } = await windows(reading(null, new Date(2001, 0, 2, 3, 4)), reading(null, daysAway(0)));
  for (const drawn of [desktop, tui]) {
    assert.deepEqual(lines(drawn.page), [
      "5-hour: not reported since the reset at 2001-01-02 03:04",
      `Weekly: not reported since the reset at ${clock(daysAway(0))}`,
    ]);
    assert.ok(!texts(drawn.page).some((words) => words.includes("%") || words === "Near limit"));
  }
});

test("a share with no reset time is shown as the last read one, and the editor keeps the line", async () => {
  const plugin = await loadPlugin("usage-ui", fixtures({
    "model.accounts": ok({ items: [account(1, "Work", { five_hour: reading(40, null) })], more: false }),
  }));
  const line = "5-hour: 40% used when last read, reset time not reported";
  assert.ok(lines((await plugin.render({ page: "metrics" })).page).includes(line));
  await plugin.act("edit:1:five_hour");
  const open = (await plugin.render({ page: "metrics" })).page;
  assert.ok(lines(open).includes(line) && actions(open).includes("save:1:five_hour"));
});

const tables = (page) => page.nodes.map((node) => node.component).filter((part) => part.kind === "table");
const byProject = (page) => tables(page).find((part) => part.columns[0].label === "Project")?.rows.map((row) => row.cells);
const projectList = (...names) => ok({ items: names.map((name, at) => ({ id: `p${at + 1}`, name, repository_count: 1 })), more: false });
const split = (total, each) => ({
  "model.usage_table": ok({ rows: total, more: false }),
  "model.project_usage": ({ project }) => ok({ rows: each[project] ?? [], more: false }),
});

test("the project pick acts on change, and a fresh page reads it back from what it kept", async () => {
  const first = await loadPlugin("usage-ui", fixtures());
  const drawn = await first.render();
  assert.deepEqual(selectOf(drawn.page).change, { id: "project:pick", inputs: ["project"] });
  assert.ok(!actions(drawn.page).some((id) => id.startsWith("project:")));
  await first.act("project:pick", { project: "p1" });
  assert.equal((await first.render()).keep, "p1");
  const again = await loadPlugin("usage-ui", fixtures());
  const back = await again.renderBoth({ keep: "p1" });
  for (const reply of [back.desktop, back.tui]) assert.equal(selectOf(reply.page).selected, 1);
  assert.equal(calls(again, "model.project_usage").at(-1).project, "p1");
  await again.act("project:pick", { project: ":all" });
  const all = await again.render({ keep: "p1" });
  assert.equal(selectOf(all.page).selected, 0);
  assert.equal(all.keep, "");
});

test("a kept project that was removed reads all projects and is forgotten", async () => {
  const plugin = await loadPlugin("usage-ui", fixtures());
  const drawn = await plugin.render({ keep: "gone" });
  assert.equal(selectOf(drawn.page).selected, 0);
  assert.equal(drawn.keep, "");
  assert.equal(calls(plugin, "model.usage_table").length, 1);
});

test("All projects splits the total by project and names what no listed project holds", async () => {
  const plugin = await loadPlugin("usage-ui", fixtures({
    "projects.list": projectList("Alpha", "<b>Beta</b>", "Idle"),
    ...split([used(1, "m", 700, 300, 90)], { p1: [used(1, "m", 400, 100, 40)], p2: [used(1, "m", 100, 100, 20)] }),
  }));
  const { desktop, tui } = await plugin.renderBoth();
  for (const drawn of [desktop, tui]) assert.deepEqual(byProject(drawn.page), [
    ["Alpha", "500", "$0.40"], ["<b>Beta</b>", "200", "$0.20"], ["Removed projects", "300", "$0.30"],
  ]);
});

test("a split that covers the total has no removed row, and a cut read says it is partial", async () => {
  const whole = await loadPlugin("usage-ui", fixtures(split([used(1, "m", 4, 1, 3)], { p1: [used(1, "m", 4, 1, 3)] })));
  assert.deepEqual(byProject((await whole.render()).page), [["Alpha", "5", "$0.03"]]);
  const cut = await loadPlugin("usage-ui", fixtures({
    "model.usage_table": ok({ rows: [used(1, "m", 9, 1, 3)], more: true }),
  }));
  const { page } = await cut.render();
  assert.deepEqual(byProject(page), [["Alpha", "120", "$0.07"]]);
  assert.ok(texts(page).includes("There are more rows than this page reads, so the split by project is partial."));
});

test("a model with no price shows no cost and says how many tokens are left out", async () => {
  const note = "150 tokens have no price, so they are left out of the dollars.";
  const mixed = await loadPlugin("usage-ui", fixtures({
    "model.usage_table": ok({ rows: [used(1, "known", 10, 5, 4), used(1, "<i>new</i>", 100, 50, 0, 150)], more: false }),
    "model.accounts": ok({ items: [account(1, "<b>Work</b>")], more: false }),
    "model.project_usage": ok({ rows: [used(1, "<i>new</i>", 100, 50, 0, 150)], more: false }),
  }));
  const { page } = await mixed.render();
  assert.deepEqual(tables(page)[0].rows.map((row) => row.cells).filter((row) => row[1] === "<i>new</i>"),
    [["<b>Work</b>", "<i>new</i>", "100", "50", "no price"]]);
  assert.ok(texts(page).includes(note));
  assert.deepEqual(byProject(page)[0], ["Alpha", "150", "no price"]);
  const none = await loadPlugin("usage-ui", fixtures({
    "model.usage_table": ok({ rows: [used(1, "new", 100, 50, 0, 150)], more: false }),
  }));
  const unpriced = (await none.render()).page;
  assert.ok(texts(unpriced).includes("150 tokens"));
  assert.ok(!JSON.stringify(unpriced).includes("$0.00"));
});

const rowOf = (page, id) => {
  const at = page.nodes.findIndex((node) => node.component.kind === "segmented" && node.component.id === id);
  const parent = page.nodes.find((node) => node.children?.includes(at));
  assert.equal(parent.component.direction, "row");
  return parent.children.map((child) => page.nodes[child].component.id);
};

test("the range, the prices and the main number sit in one row and apply when picked", async () => {
  const plugin = await loadPlugin("usage-ui", fixtures());
  const { desktop, tui } = await plugin.renderBoth({ page: "metrics" });
  for (const { page } of [desktop, tui]) {
    assert.deepEqual(rowOf(page, "range"), ["range", "prices", "main_number", "project"]);
    assert.deepEqual(segment(page, "range").change, { id: "range:pick", inputs: ["range"] });
    assert.deepEqual(segment(page, "range").choices.map((choice) => choice.label), ["Today", "7 days", "30 days", "All"]);
    assert.equal(pickedIn(page, "range"), "7d");
    assert.equal(pickedIn(page, "main_number"), "dollars");
    assert.ok(!actions(page).some((id) => /^(range|money):/u.test(id)));
  }
  await plugin.act("money:main_number", { main_number: "tokens" });
  assert.deepEqual(calls(plugin, "model.set_money"), [{ field: "main_number", value: "tokens" }]);
});

test("a pick that no choice offers changes nothing", async () => {
  const plugin = await loadPlugin("usage-ui", fixtures());
  await plugin.act("range:pick", { range: "year" });
  await plugin.act("money:prices", { prices: "free" });
  await plugin.act("money:prices");
  assert.equal(pickedIn((await plugin.render({ page: "metrics" })).page, "range"), "7d");
  assert.deepEqual(calls(plugin, "model.set_money"), []);
});

test("drawing again keeps the picked range, the project and an open reset editor", async () => {
  const plugin = await loadPlugin("usage-ui", fixtures({ "model.money": ok(settings({ project_limits: "shown" })) }));
  await plugin.act("range:pick", { range: "30d" });
  await plugin.act("project:pick", { project: "p1" });
  await plugin.act("edit:1:weekly");
  const first = await plugin.render({ page: "metrics" });
  const again = await plugin.render({ page: "metrics" });
  assert.deepEqual(again.page, first.page);
  assert.equal(pickedIn(again.page, "range"), "30d");
  assert.equal(again.keep, "p1");
  assert.ok(actions(again.page).includes("save:1:weekly"));
  const [before, last] = calls(plugin, "model.project_usage").slice(-2);
  assert.equal(last.since_ms, before.since_ms);
});

test("a refused read still offers the range", async () => {
  const plugin = await loadPlugin("usage-ui", fixtures({ "model.money": refused() }));
  const { page } = await plugin.render({ page: "metrics" });
  assert.deepEqual(rowOf(page, "range"), ["range", "project"]);
});

const limitRead = (id, changed = {}) => ({
  account: String(id), read_ms: null, tried_ms: null, failed: null, asked: false, next_ms: "0", ...changed,
});
const clockOf = (ms) => new Date(Number(ms)).toTimeString().slice(0, 5);
const readsOf = (...items) => ({ "model.limit_reads": ok({ items }) });
const buttons = (page) => page.nodes.map((node) => node.component).filter((part) => part.kind === "button");
const checkButton = (page) => buttons(page).find((part) => part.label === "Check limits now");

test("Check limits now asks once and the card says when the last read was", async () => {
  const at = Date.now();
  const plugin = await loadPlugin("usage-ui", fixtures(readsOf(limitRead(1, { read_ms: String(at), tried_ms: String(at) }))));
  const { desktop, tui } = await plugin.renderBoth({ page: "metrics" });
  for (const drawn of [desktop, tui]) {
    assert.ok(checkButton(drawn.page));
    assert.ok(texts(drawn.page).includes(`Last read ${clockOf(at)}`));
  }
  await plugin.act(checkButton(desktop.page).action.id);
  assert.equal(calls(plugin, "model.check_limits").length, 1);
});

test("an account never read says so, and no account to read means no button", async () => {
  const never = await loadPlugin("usage-ui", fixtures(readsOf(limitRead(1))));
  assert.ok(texts((await never.render({ page: "metrics" })).page).includes("Not read yet"));
  const none = await loadPlugin("usage-ui", fixtures());
  assert.equal(checkButton((await none.render({ page: "metrics" })).page), undefined);
});

test("a press inside the gap shows the last read and when the next can go out", async () => {
  const at = Date.now();
  const next = at + 60_000;
  const plugin = await loadPlugin("usage-ui", fixtures(readsOf(limitRead(1, { read_ms: String(at), tried_ms: String(at), next_ms: String(next) }))));
  await plugin.act("check");
  const seen = texts((await plugin.render({ page: "metrics" })).page);
  assert.ok(seen.includes(`Last read ${clockOf(at)}`));
  assert.ok(seen.includes(`Can be checked again from ${clockOf(next)}`));
  assert.ok(!seen.some((words) => words.startsWith("Couldn't")));
});

test("a read on its way says Checking now", async () => {
  const plugin = await loadPlugin("usage-ui", fixtures(readsOf(limitRead(1, { asked: true }))));
  assert.ok(texts((await plugin.render({ page: "metrics" })).page).includes("Checking now"));
});

test("a failed read says why in plain words and never shows its code", async () => {
  const at = Date.now();
  const why = {
    usage_sign_in_lapsed: "this account is signed out. Sign in again",
    usage_rate_limited: "the provider got too many requests",
    curl_missing: "this computer has no curl, so install curl and try again",
    usage_unreachable: "no network, or the provider did not answer",
    usage_reply_invalid: "the provider's answer could not be read",
    usage_poll_failed: "the provider could not give the limits",
    some_new_code: "the provider could not give the limits",
  };
  for (const [code, words] of Object.entries(why)) {
    const plugin = await loadPlugin("usage-ui", fixtures(readsOf(limitRead(1, { tried_ms: String(at), failed: code }))));
    const seen = texts((await plugin.render({ page: "metrics" })).page);
    assert.ok(seen.includes(`Check at ${clockOf(at)} failed: ${words}.`), code);
    assert.ok(!seen.some((line) => line.includes(code)), code);
  }
});

test("a refused check or a refused read of the times leaves the numbers on the page", async () => {
  const pressed = await loadPlugin("usage-ui", fixtures({ ...readsOf(limitRead(1)), "model.check_limits": refused("unavailable") }));
  await pressed.act("check");
  assert.ok(texts((await pressed.render({ page: "metrics" })).page).includes("Couldn't check the limits."));
  const unread = await loadPlugin("usage-ui", fixtures({ "model.limit_reads": refused("unavailable") }));
  const seen = texts((await unread.render({ page: "metrics" })).page);
  assert.ok(seen.includes("Couldn't load when limits were last checked."));
  assert.ok(seen.includes("Work"));
});
