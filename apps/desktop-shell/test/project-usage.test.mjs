import assert from "node:assert/strict";
import test from "node:test";
import { loadPlugin, ok, refused, texts } from "./fake-host.mjs";

const AT = { page: "overview", target: { kind: "project", id: "p1" } };
const money = (prices) => ok({
  main_number: "dollars", prices, project_limits: "hidden",
  spend_confirm: "confirm_each", all_limited: "notice", resets_source: "off",
});
const used = (id, model, input, output, cents, unpriced = 0) => ({
  account: String(id), model, input_tokens: String(input), output_tokens: String(output), cents: String(cents),
  unpriced_tokens: String(unpriced),
});
const DAY = 86_400_000;

const open = (changed = {}, today = [], week = []) => loadPlugin("project-ui", {
  "projects.list": ok({ items: [{ id: "p1", name: "Alpha", repository_count: 1 }], more: false }),
  "projects.setup": refused("offline"),
  "projects.overview": refused("offline"),
  "projects.roadmap": ok({ text: "", version: "0", edited: false, proposal: null, proposal_version: "0" }),
  "agent_desk.activity": ok({ items: [], more: false }),
  "model.money": money("bundled"),
  "model.accounts": ok({ items: [{ id: "1", provider: "claude", label: "Work", limited: false, five_hour: null, weekly: null, signed_in: true }], more: false }),
  "model.project_usage": ({ since_ms }) => ok({ rows: Date.now() - Number(since_ms) < 2 * DAY ? today : week, more: false }),
  ...changed,
});
const tableOf = (page) => page.nodes.map((node) => node.component).find((part) => part.kind === "table");
const cells = (page) => tableOf(page).rows.map((row) => row.cells);

test("the card shows each account and model today and over 7 days, most tokens first", async () => {
  const week = [used(1, "small", 10, 5, 1), used(9, "big", 2000, 500, 250)];
  const plugin = await open({}, [used(9, "big", 100, 20, 12)], week);
  const { desktop, tui } = await plugin.renderBoth(AT);
  for (const drawn of [desktop, tui]) assert.ok(texts(drawn.page).includes("Usage"));
  assert.deepEqual(tableOf(desktop.page).columns.map((column) => column.label),
    ["Account", "Model", "Tokens today", "Cost today", "Tokens, 7 days", "Cost, 7 days"]);
  assert.deepEqual(cells(desktop.page), [
    ["Removed account 9", "big", "120", "$0.12", "2.5K", "$2.50"],
    ["Work", "small", "0", "$0.00", "15", "$0.01"],
  ]);
  const reads = plugin.calls.filter(([name]) => name === "model.project_usage").map(([, input]) => input);
  assert.deepEqual(reads.map((input) => input.project), ["p1", "p1", "p1", "p1"]);
});

test("prices off leaves the card without cost, and a cut table says so", async () => {
  const plugin = await open({
    "model.money": money("off"),
    "model.project_usage": ok({ rows: [used(1, "m", 1, 2, 0)], more: true }),
  });
  const { desktop } = await plugin.renderBoth(AT);
  assert.deepEqual(cells(desktop.page), [["Work", "m", "3", "3"]]);
  assert.ok(texts(desktop.page).includes("There are more rows than this card shows, so it is partial."));
});

test("a project with no usage says so and a refused read says it could not load", async () => {
  const empty = (await (await open()).render(AT)).page;
  assert.ok(texts(empty).includes("No agent used tokens in the last 7 days."));
  assert.equal(tableOf(empty), undefined);
  const down = await open({ "model.project_usage": refused("offline") });
  const { desktop } = await down.renderBoth(AT);
  assert.ok(texts(desktop.page).includes("Couldn't load usage. (offline)"));
});

test("the card follows the model events", async () => {
  const drawn = await (await open()).render(AT);
  assert.ok(drawn.kinds.includes("model.ModelChanged"));
});

test("a model with no price shows no cost on the card and says so, and names stay text", async () => {
  const rows = [used(1, "<i>new</i>", 100, 50, 0, 150)];
  const plugin = await open({
    "model.accounts": ok({ items: [{ id: "1", provider: "claude", label: "<b>Work</b>", limited: false, five_hour: null, weekly: null, signed_in: true }], more: false }),
  }, rows, rows);
  const { desktop } = await plugin.renderBoth(AT);
  assert.deepEqual(cells(desktop.page), [["<b>Work</b>", "<i>new</i>", "150", "no price", "150", "no price"]]);
  assert.ok(texts(desktop.page).includes("150 tokens have no price, so they are left out of the dollars."));
});
