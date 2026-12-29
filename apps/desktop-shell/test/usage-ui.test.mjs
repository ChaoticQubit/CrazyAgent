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
const used = (id, model, input, output, cents) => ({
  account: String(id), model, input_tokens: String(input), output_tokens: String(output), cents: String(cents),
});
const fixtures = (changed = {}) => ({
  "model.money": ok(settings()),
  "model.accounts": ok({ items: [account(1, "Work", { limited: true })], more: false }),
  "model.usage_table": ok({ rows: [used(1, "claude-opus-4", 9_000_000_000n, 2000, 1234)], more: false }),
  "model.set_money": ok(null),
  "model.set_reset": ok(null),
  "model.project_usage": ok({ rows: [used(1, "gpt-5", 100, 20, 7)], more: false }),
  "projects.list": ok({ items: [{ id: "p1", name: "Alpha", repository_count: 1 }], more: false }),
  ...changed,
});
const chartOf = (page) => page.nodes.map((node) => node.component).find((part) => part.kind === "chart");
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

test("a range press reads from that day's start and All reads everything", async () => {
  const plugin = await loadPlugin("usage-ui", fixtures());
  await plugin.act("range:today");
  await plugin.render({ page: "metrics" });
  const today = Number(calls(plugin, "model.usage_table").at(-1).since_ms);
  assert.equal(today, new Date().setHours(0, 0, 0, 0));
  await plugin.act("range:all");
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
  assert.ok(texts(page).includes("Free resets") && actions(page).includes("money:spend_confirm:off"));
  assert.ok(!actions(page).includes("money:spend_confirm:confirm_each"));
  await plugin.act("money:spend_confirm:off");
  assert.deepEqual(calls(plugin, "model.set_money"), [{ field: "spend_confirm", value: "off" }]);
  assert.ok(texts((await plugin.render({ page: "spend" })).page).includes("Couldn't save that choice."));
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
  assert.ok(columns(before).includes("Cost") && actions(before).includes("money:main_number:tokens"));
  await plugin.act("money:prices:off");
  assert.deepEqual(calls(plugin, "model.set_money"), [{ field: "prices", value: "off" }]);
  const { desktop, tui } = await plugin.renderBoth({ page: "metrics" });
  for (const drawn of [desktop, tui]) {
    assert.ok(!columns(drawn.page).includes("Cost"));
    assert.ok(!actions(drawn.page).some((id) => id.startsWith("money:main_number:")));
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
  await plugin.act("project:show", { project: "p1" });
  const { desktop, tui } = await plugin.renderBoth({ page: "metrics" });
  assert.equal(calls(plugin, "model.project_usage").at(-1).project, "p1");
  for (const drawn of [desktop, tui]) {
    const seen = texts(drawn.page);
    for (const words of ["gpt-5", "$0.07", "Account limits here", HIDDEN_NOTE, "Tokens this project's agents used. Counts come from each run's own record."]) {
      assert.ok(seen.includes(words), words);
    }
    assert.ok(!seen.includes("Account limits") && !actions(drawn.page).includes("edit:1:weekly"));
    assert.ok(actions(drawn.page).includes("money:project_limits:shown"));
  }
  assert.equal(selectOf(desktop.page).selected, 1);
  shown = "shown";
  const open = (await plugin.render({ page: "metrics" })).page;
  assert.ok(texts(open).includes("Account limits") && !texts(open).includes(HIDDEN_NOTE));
});

test("a picked project that left the list falls back, and a refused list offers no filter", async () => {
  let items = [{ id: "p1", name: "Alpha", repository_count: 1 }];
  const plugin = await loadPlugin("usage-ui", fixtures({ "projects.list": () => ok({ items, more: false }) }));
  await plugin.act("project:show", { project: "p1" });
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
const lines = (page) => texts(page).filter((words) => /^(5-hour|Weekly):/u.test(words));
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
  }
});

test("a window the provider did not report says so and shows no share", async () => {
  const { desktop, tui } = await windows(null, null);
  for (const drawn of [desktop, tui]) {
    assert.deepEqual(lines(drawn.page), ["5-hour: not reported", "Weekly: not reported"]);
    assert.ok(!texts(drawn.page).some((words) => words.includes("%")));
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
  assert.ok(texts((await plugin.render({ page: "metrics" })).page).includes(line));
  await plugin.act("edit:1:five_hour");
  const open = (await plugin.render({ page: "metrics" })).page;
  assert.ok(texts(open).includes(line) && actions(open).includes("save:1:five_hour"));
});
