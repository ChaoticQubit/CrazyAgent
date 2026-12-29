import assert from "node:assert/strict";
import { test } from "node:test";
import { loadPlugin, ok, refused, texts } from "./fake-host.mjs";

const account = (id, label) => ({ id, provider: "openai_api", label, limited: false, five_hour: null, weekly: null, signed_in: false });
const pool = (id, name, members, more = {}) =>
  ({ id, name, members, projects: ["p1"], strategy: "balanced", fallback_allowed: true, ...more });
const MAIN = pool("main", "Main\u202e", ["1", "2"]);

const fixtures = (extra = {}) => ({
  "model.pools": ok({ pools: [MAIN] }),
  "model.accounts": ok({ items: [account("1", "Work"), account("2", "Home"), account("3", "Spare")], more: false }),
  "model.schedule": ok({
    strategy: "use_it_or_lose_it", live_master: "keep", projects: [],
    accounts: [{ account: "2", rank: 3, reserve_percent: 20, pin: null }],
  }),
  "model.ranking": ok({ pools: [{ pool: "main", strategy: "balanced", ready: ["1"],
    held: [{ account: "2", reason: "weekly_reserve", resets_at_ms: null }] }] }),
  "model.provider_retry": ok("retry_briefly"),
  "model.save_pool": ok(null),
  ...extra,
});

async function open(extra) {
  const plugin = await loadPlugin("models-ui", fixtures(extra));
  const draw = () => plugin.render({ page: "pools" });
  await draw();
  return {
    plugin,
    draw,
    shown: async () => texts((await draw()).page),
    last: (name) => plugin.calls.filter(([capability]) => capability === name).at(-1)?.[1],
  };
}

test("the page shows the pool, its order, its holds and the settings, in both clients", async () => {
  const { plugin } = await open();
  const reply = await plugin.renderBoth({ page: "pools" });
  const seen = texts(reply.desktop.page);
  for (const word of ["Main ", "Position 1", "Reserve reached (20%)", "When a model provider can't be reached"]) {
    assert.ok(seen.includes(word), word);
  }
  assert.ok(texts(reply.tui.page).includes("How every pool picks an account"));
});

test("no pools and a refused read", async () => {
  const empty = await open({ "model.pools": ok({ pools: [] }) });
  assert.ok((await empty.shown()).includes("No pools yet"));
  const broken = await open({ "model.pools": refused() });
  assert.ok((await broken.shown()).includes("Couldn't load pools."));
});

test("a refused schedule or ranking keeps the pool", async () => {
  const { shown } = await open({ "model.schedule": refused(), "model.ranking": refused() });
  const seen = await shown();
  assert.ok(seen.includes("Couldn't load account choice."));
  assert.ok(seen.includes("Remove Work"));
});

test("reorder, rename, order choice, add and remove change one facet and keep the rest", async () => {
  const { plugin, last } = await open();
  const saved = () => last("model.save_pool").pool;
  await plugin.act("down:1");
  assert.deepEqual(saved(), { ...MAIN, members: ["2", "1"] });
  await plugin.act("up:2");
  assert.deepEqual(saved(), { ...MAIN, members: ["2", "1"] });
  await plugin.act("rename-save", { "name-main": " Night " });
  assert.deepEqual(saved(), { ...MAIN, name: "Night" });
  await plugin.act("order-save", { "strategy-main": "default" });
  assert.deepEqual(saved(), { ...MAIN, strategy: null });
  await plugin.act("join:3");
  assert.deepEqual(saved(), { ...MAIN, members: ["1", "2", "3"] });
  await plugin.act("drop:1");
  assert.deepEqual(saved(), { ...MAIN, members: ["2"] });
});

test("a new pool starts with its first account and takes a free id", async () => {
  const { plugin, draw, last } = await open({ "model.pools": ok({ pools: [pool("pool-1", "A", [])] }) });
  await plugin.act("new");
  await draw();
  await plugin.act("new-save", { "new-name": "B", "new-first": "3" });
  assert.deepEqual(last("model.save_pool").pool,
    { id: "pool-2", name: "B", members: ["3"], projects: [], strategy: null, fallback_allowed: false });
});

test("a pool is deleted only after yes", async () => {
  const { plugin, shown, last } = await open({ "model.remove_pool": ok(null) });
  await plugin.act("delete-yes");
  assert.equal(last("model.remove_pool"), undefined);
  await plugin.act("delete:main");
  const asked = (await plugin.render({ page: "pools" })).page;
  assert.equal(asked.nodes.find((node) => node.component.kind === "dialog").component.close, "delete-no");
  await plugin.act("delete-no");
  await plugin.act("delete-yes");
  assert.equal(last("model.remove_pool"), undefined);
  await plugin.act("delete:main");
  assert.ok((await shown()).includes("Unassign and delete"));
  await plugin.act("delete-yes");
  assert.deepEqual(last("model.remove_pool"), { id: "main" });
});

test("a schedule is checked before it is sent", async () => {
  const { plugin, draw, shown, last } = await open({ "model.set_plan": ok(null) });
  await plugin.act("plan:2");
  await draw();
  await plugin.act("plan-save", { "rank-2": "0", "reserve-2": "5", "pin-2": "none" });
  assert.ok((await shown()).includes("Use a rank from 1 to 999, or leave it empty."));
  await plugin.act("plan-save", { "rank-2": "1", "reserve-2": "100", "pin-2": "none" });
  assert.equal(last("model.set_plan"), undefined);
  await plugin.act("plan-save", { "rank-2": "", "reserve-2": "15%", "pin-2": "use_last" });
  assert.deepEqual(last("model.set_plan").plan, { account: "2", rank: null, reserve_percent: 15, pin: "use_last" });
});

test("the app order, live master and provider retry are saved", async () => {
  const { plugin, last } = await open({
    "model.set_strategy": ok(null), "model.set_live_master": ok(null), "model.set_provider_retry": ok(null),
  });
  await plugin.act("app-strategy", { "app-strategy": "manual_rank" });
  assert.deepEqual(last("model.set_strategy"), { project: null, strategy: "manual_rank" });
  await plugin.act("live-master", { "live-master": "move_when_idle" });
  assert.deepEqual(last("model.set_live_master"), { choice: "move_when_idle" });
  await plugin.act("retry-save", { "provider-retry": "stop_at_once" });
  assert.deepEqual(last("model.set_provider_retry"), { choice: "stop_at_once" });
});

test("a full pool of 15 among 64 accounts draws with no room to add", async () => {
  const items = Array.from({ length: 32 }, (_, at) => at);
  const full = pool("full", "Full", Array.from({ length: 15 }, (_, at) => String(at + 1)));
  const { shown, plugin, draw } = await open({
    "model.pools": ok({ pools: [full] }),
    "model.accounts": ({ after }) => ok({
      items: items.map((at) => account(String((after === null ? 0 : 32) + at + 1), `n${at}`)), more: after === null,
    }),
  });
  assert.ok((await shown()).includes("A pool can hold up to 15 accounts. Remove one to add another."));
  await plugin.act("plan:15");
  assert.ok(texts((await draw()).page).includes("Save schedule"));
});

test("another pool is opened, edited and deleted without touching the first", async () => {
  const night = pool("night", "Night", ["3"], { strategy: null, fallback_allowed: false });
  const { plugin, shown, last } = await open({ "model.pools": ok({ pools: [MAIN, night] }), "model.remove_pool": ok(null) });
  await plugin.act("pool:night");
  await plugin.act("rename-save", { "name-night": "Late" });
  assert.deepEqual(last("model.save_pool").pool, { ...night, name: "Late" });
  await plugin.act("delete:night");
  await plugin.act("pool:main");
  assert.ok(!(await shown()).includes("Unassign and delete"));
  await plugin.act("delete-yes");
  assert.equal(last("model.remove_pool"), undefined);
});

test("an empty pool name is refused and two refused reads still draw one retry", async () => {
  const { plugin, shown, last } = await open();
  await plugin.act("rename-save", { "name-main": "  " });
  assert.equal(last("model.save_pool"), undefined);
  assert.ok((await shown()).includes("Name the pool."));
  const broken = await open({ "model.accounts": refused(), "model.provider_retry": refused() });
  assert.equal((await broken.shown()).filter((word) => word === "Try again").length, 1);
});
