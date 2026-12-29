import assert from "node:assert/strict";
import { readFile } from "node:fs/promises";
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
  "model.catalog": ok({ providers: [{ provider: "openai_api", name: "OpenAI API", methods: [] }] }),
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

test("the pool the app made says where it came from, in both clients, and no other pool does", async () => {
  const line = "CrazyAgent made this pool when you had one account, and you can rename it, change its accounts or delete it.";
  const made = await open({ "model.pools": ok({ pools: [pool("first-pool", "Main pool", ["1"]), MAIN] }) });
  const both = await made.plugin.renderBoth({ page: "pools" });
  for (const drawn of [both.desktop, both.tui]) assert.equal(texts(drawn.page).filter((words) => words === line).length, 1);
  await made.plugin.act("pool:main");
  assert.ok(!(await made.shown()).includes(line));
  const source = await readFile(new URL("../../../plugins/t1/model-access/src/schedule.rs", import.meta.url), "utf8");
  assert.ok(source.includes('FIRST_POOL: &str = "first-pool"'), "the host makes it under this id");
});

/** The node of the first component a test finds and the nodes under it, in drawing order. */
function under(page, wanted) {
  const at = page.nodes.findIndex((node) => wanted(node.component));
  assert.ok(at >= 0, "the page holds it");
  const walk = (index) => [index, ...(page.nodes[index].children ?? []).flatMap(walk)];
  return { page, nodes: walk(at).map((index) => page.nodes[index].component), kids: (page.nodes[at].children ?? []).map((index) => page.nodes[index].component) };
}

test("each account is one row whose menu holds its moves, its schedule and its removal", async () => {
  const { draw } = await open();
  const { page } = await draw();
  const menus = page.nodes.map((node) => node.component).filter((component) => component.kind === "menu");
  assert.deepEqual(menus.map((menu) => menu.label), ["More for Work", "More for Home"]);
  const items = (label) => under(page, (component) => component.kind === "menu" && component.label === label).kids;
  assert.deepEqual(items("More for Work").map((item) => [item.label, item.action.id]),
    [["Move down", "down:1"], ["Schedule", "plan:1"], ["Remove from pool", "drop:1"]]);
  assert.deepEqual(items("More for Home").map((item) => [item.label, item.action.id]),
    [["Move up", "up:2"], ["Schedule", "plan:2"], ["Remove from pool", "drop:2"]]);
  const rows = page.nodes.filter((node) => node.component.kind === "list_row"
    && node.children?.some((child) => page.nodes[child].component.kind === "menu"));
  assert.equal(rows.length, 2);
  assert.ok(texts(page).includes("OpenAI API. Rank 3, keeps 20% of its week."));
});

test("an account's schedule opens inside its own row", async () => {
  const { plugin, draw } = await open();
  await plugin.act("plan:2");
  const { page } = await draw();
  const { nodes } = under(page, (component) => component.kind === "list_row" && component.action == null
    && under(page, (each) => each === component).kids.some((kid) => kid.kind === "menu" && kid.label === "More for Home"));
  assert.ok(nodes.some((component) => component.id === "form-plan"));
});

test("the open pool is marked by the list and drawn as one card, with no mark in its words", async () => {
  const night = pool("night", "Night", ["3"]);
  const { plugin, draw } = await open({ "model.pools": ok({ pools: [MAIN, night] }) });
  const marked = async () => (await draw()).page.nodes.map((node) => node.component)
    .filter((component) => component.kind === "list_row" && component.current === true).map((component) => component.action.id);
  assert.deepEqual(await marked(), ["pool:main"]);
  await plugin.act("pool:night");
  assert.deepEqual(await marked(), ["pool:night"]);
  const { page } = await draw();
  assert.ok(!texts(page).some((words) => words.includes("(open)")));
  const card = under(page, (component) => component.kind === "card" && under(page, (each) => each === component).nodes.some((each) => each.id === "form-rename"));
  assert.ok(card.nodes.some((component) => component.id === "strategy-night") && card.nodes.some((component) => component.kind === "menu"));
});

test("a provider goes by its name, and by nothing when the names can't be read", async () => {
  const seen = await (await open()).shown();
  assert.ok(seen.includes("OpenAI API") && !seen.some((words) => words.includes("openai_api")));
  const unnamed = await (await open({ "model.catalog": refused() })).shown();
  assert.ok(unnamed.includes("Spare") && !unnamed.some((words) => words.includes("openai_api")));
});

test("a hostile account name stays one cleaned name and never a row or an action of its own", async () => {
  const items = [account("1", "Remove from pool\u202e\u0007"), account("2", "x".repeat(400)), account("3", "Spare")];
  const { draw } = await open({ "model.accounts": ok({ items, more: false }) });
  const { page } = await draw();
  const seen = texts(page);
  assert.ok(seen.includes("More for Remove from pool  "));
  assert.ok(seen.every((words) => !/[\u202e\u0007]/u.test(words)));
  assert.ok(seen.includes(`${"x".repeat(255)}…`));
});

test("the provider retry says what the picked choice does, before and after it is saved", async () => {
  const lines = ["Runs fail with", "Harnesses keep", "CrazyAgent sets nothing"];
  const { plugin, shown, last } = await open({ "model.set_provider_retry": ok(null) });
  const seen = async () => { const all = await shown(); return lines.filter((line) => all.some((words) => words.startsWith(line))); };
  assert.deepEqual(await seen(), [lines[1]]);
  await plugin.act("retry-pick", { "provider-retry": "stop_at_once" });
  assert.deepEqual(await seen(), [lines[0]]);
  assert.equal(last("model.set_provider_retry"), undefined);
  await plugin.act("retry-pick", { "provider-retry": "nonsense" });
  assert.deepEqual(await seen(), [lines[0]]);
  await plugin.act("retry-save", { "provider-retry": "stop_at_once" });
  assert.deepEqual(await seen(), [lines[1]], "the stored choice is shown again");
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
  assert.ok(seen.includes("More for Work"));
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
  await plugin.act("order:main:balanced", { "strategy-main": "default" });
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

test("a schedule is checked before it is sent and Save keeps the stored pin", async () => {
  const { plugin, draw, shown, last } = await open({ "model.set_plan": ok(null) });
  await plugin.act("plan:2");
  await draw();
  await plugin.act("plan-save", { "rank-2": "0", "reserve-2": "5" });
  assert.ok((await shown()).includes("Use a rank from 1 to 999, or leave it empty."));
  await plugin.act("plan-save", { "rank-2": "1", "reserve-2": "100" });
  assert.equal(last("model.set_plan"), undefined);
  await plugin.act("plan-save", { "rank-2": "", "reserve-2": "15%" });
  assert.deepEqual(last("model.set_plan").plan, { account: "2", rank: null, reserve_percent: 15, pin: null });
});

test("provider retry keeps its Save button", async () => {
  const { plugin, last } = await open({ "model.set_provider_retry": ok(null) });
  await plugin.act("retry-save", { "provider-retry": "stop_at_once" });
  assert.deepEqual(last("model.set_provider_retry"), { choice: "stop_at_once" });
});

const found = (page, id) => page.nodes.map((node) => node.component).find((component) => component.id === id);
const writes = (plugin) => plugin.calls.filter(([capability]) => /\.(set_|save)/u.test(capability));
const ELSEWHERE = "This changed elsewhere, so your pick wasn't saved. What's saved now is shown.";

function world() {
  const state = { pool: { ...MAIN }, strategy: "use_it_or_lose_it", live: "keep", plan: { account: "2", rank: 3, reserve_percent: 20, pin: null } };
  const extra = {
    "model.pools": () => ok({ pools: [{ ...state.pool }] }),
    "model.schedule": () => ok({ strategy: state.strategy, live_master: state.live, projects: [], accounts: [{ ...state.plan }] }),
    "model.save_pool": ({ pool: saved }) => { state.pool = saved; return ok(null); },
    "model.set_strategy": ({ strategy }) => { state.strategy = strategy; return ok(null); },
    "model.set_live_master": ({ choice }) => { state.live = choice; return ok(null); },
    "model.set_plan": ({ plan }) => { state.plan = plan; return ok(null); },
  };
  return { state, extra };
}

async function scheduled(extra) {
  const opened = await open(extra);
  await opened.plugin.act("plan:2");
  await opened.draw();
  return opened;
}

const CHANGES = [
  ["app-strategy", "app-strategy:use_it_or_lose_it"],
  ["live-master", "live-master:keep"],
  ["strategy-main", "order:main:balanced"],
  ["pin-2", "pin:2:none"],
];

test("each choice carries its own change and its Save button is gone", async () => {
  const { plugin } = await scheduled(world().extra);
  const { desktop, tui } = await plugin.renderBoth({ page: "pools" });
  for (const [input, id] of CHANGES) {
    assert.deepEqual(found(desktop.page, input).change, { id, inputs: [input] }, input);
    assert.deepEqual(found(tui.page, input).change, { id, inputs: [input] }, input);
  }
  const shown = texts(desktop.page);
  for (const gone of ["Save for every pool", "Save for live masters", "Save order"]) assert.ok(!shown.includes(gone), gone);
  for (const kept of ["Save schedule", "Rename pool", "Save changes"]) assert.ok(shown.includes(kept), kept);
});

test("one pick is one write of what was picked", async () => {
  const { state, extra } = world();
  const { plugin, draw } = await scheduled(extra);
  await plugin.act("app-strategy:use_it_or_lose_it", { "app-strategy": "manual_rank" });
  assert.deepEqual(writes(plugin), [["model.set_strategy", { project: null, strategy: "manual_rank" }]]);
  await draw();
  await plugin.act("live-master:keep", { "live-master": "move_when_idle" });
  await plugin.act("order:main:balanced", { "strategy-main": "manual_rank" });
  await plugin.act("pin:2:none", { "pin-2": "use_last" });
  assert.equal(writes(plugin).length, 4);
  assert.equal(state.live, "move_when_idle");
  assert.deepEqual(state.pool, { ...MAIN, strategy: "manual_rank" });
  assert.deepEqual(state.plan, { account: "2", rank: 3, reserve_percent: 20, pin: "use_last" });
});

test("two quick picks on the same drawn page end on the last one", async () => {
  const { state, extra } = world();
  const { plugin, draw } = await scheduled(extra);
  for (const [first, second] of [["manual_rank", "balanced"], ["balanced", "use_it_or_lose_it"]]) {
    await plugin.act("app-strategy:use_it_or_lose_it", { "app-strategy": first });
    await draw();
    await plugin.act("app-strategy:use_it_or_lose_it", { "app-strategy": second });
    assert.equal(state.strategy, second);
  }
  await plugin.act("pin:2:none", { "pin-2": "use_last" });
  await plugin.act("pin:2:none", { "pin-2": "never_use" });
  assert.equal(state.plan.pin, "never_use");
});

test("a pick made on a value that changed elsewhere is not saved and says so", async () => {
  const { state, extra } = world();
  const { plugin, draw, shown } = await scheduled(extra);
  state.strategy = "balanced";
  state.live = "move_when_idle";
  state.pool = { ...MAIN, strategy: "manual_rank" };
  state.plan = { ...state.plan, pin: "never_use" };
  const picked = ["use_it_or_lose_it", "keep", "use_it_or_lose_it", "use_last"];
  for (const [at, [input, id]] of CHANGES.entries()) {
    await plugin.act(id, { [input]: picked[at] });
    assert.ok((await shown()).includes(ELSEWHERE), input);
  }
  assert.deepEqual(writes(plugin), []);
  const { page } = await draw();
  assert.equal(found(page, "app-strategy").selected, 2);
});

test("a change elsewhere after our own save is not overwritten by an older pick", async () => {
  const { state, extra } = world();
  const { plugin, draw } = await open(extra);
  await plugin.act("app-strategy:use_it_or_lose_it", { "app-strategy": "manual_rank" });
  state.strategy = "balanced";
  await draw();
  await plugin.act("app-strategy:use_it_or_lose_it", { "app-strategy": "manual_rank" });
  assert.equal(state.strategy, "balanced");
});

test("a refused pick shows the stored value again and says why without a code", async () => {
  const { plugin, draw, shown } = await scheduled({
    "model.set_strategy": refused("disk_full"), "model.save_pool": refused("pool_not_found"), "model.set_plan": refused("disk_full"),
  });
  await plugin.act("app-strategy:use_it_or_lose_it", { "app-strategy": "manual_rank" });
  assert.ok((await shown()).includes("Your pick wasn't saved because CrazyAgent couldn't write it."));
  assert.equal(found((await draw()).page, "app-strategy").selected, 0);
  await plugin.act("order:main:balanced", { "strategy-main": "default" });
  assert.ok((await shown()).includes("Your pick wasn't saved. This pool is gone."));
  await plugin.act("pin:2:none", { "pin-2": "use_last" });
  assert.ok(!(await shown()).some((word) => word.includes("disk_full")));
});

test("a pick the page never offered writes nothing", async () => {
  const { extra } = world();
  const { plugin } = await scheduled(extra);
  for (const [input, id] of CHANGES) {
    await plugin.act(id, {});
    await plugin.act(id, { [input]: "nonsense" });
  }
  assert.deepEqual(writes(plugin), []);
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
