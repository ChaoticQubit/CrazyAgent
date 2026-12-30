import assert from "node:assert/strict";
import test from "node:test";
import { actions, loadPlugin, ok, refused, texts } from "./fake-host.mjs";

const AT = { page: "overview", target: { kind: "project", id: "p1" } };
const wireBytes = (value) => Buffer.from(value, "utf8").toString("base64");
const TAB_IDS = ["quick_info", "features", "competitors", "install_and_use"];
const tab = (id, extra = {}) => ({ tab: id, text: wireBytes(""), version: "0", edited: false, proposal: null, proposal_version: "0", ...extra });
const overviewOf = (tabs, refresh = "after_landing") => ok({
  tabs: TAB_IDS.map((id) => tabs[id] ?? tab(id)),
  refresh: { overview: refresh, apply: "always_ask", roadmap: "off" },
});
const SETUP = ok({ about: "A shop.", tech_stack: ["Rust", "React"], platforms: ["cli", "website"], research: [], pool: null });
const LIST = ok({ items: [{ id: "p1", name: "Alpha", repository_count: 1 }], more: false });

const roadmapOf = (extra = {}) => ok({ text: wireBytes(""), version: "0", edited: false, proposal: null, proposal_version: "0", ...extra });

const open = (fixtures = {}) => loadPlugin("project-ui", {
  "model.money": ok({
    main_number: "dollars", prices: "bundled", project_limits: "hidden",
    spend_confirm: "confirm_each", all_limited: "notice", resets_source: "off",
  }),
  "model.accounts": ok({ items: [], more: false }),
  "agent_desk.list": ok({ items: [], more: false }),
  "agent_desk.counts": ok({ items: [], more: false }),
  "questions.counts": ok({ counts: [], next: null }),
  "project_policy.choices": ok({ access: "sandboxed", network: "open", levels: [], toolchains: [], tool_cache: "shared", tool_cache_unavailable: "", home_caches: "clear_when_raised", home_caches_unavailable: "" }),
  "model.pools": ok({ pools: [] }),
  "model.project_usage": ok({ rows: [], more: false }),
  "projects.list": LIST, "projects.setup": SETUP, "projects.overview": overviewOf({}), "projects.roadmap": roadmapOf(), "agent_desk.activity": ok({ items: [], more: false }), ...fixtures,
});
const markdown = (page) => page.nodes.filter((node) => node.component.kind === "markdown").map((node) => node.component.text);
const field = (page) => page.nodes.map((node) => node.component).find((component) => component.kind === "field");

test("overview reads the routed project and draws its about and facts, leaving the name to the head", async () => {
  const plugin = await open({ "projects.overview": overviewOf({ quick_info: tab("quick_info", { text: wireBytes("# Héllo"), version: "3" }) }) });
  const { desktop } = await plugin.renderBoth(AT);
  assert.ok(plugin.calls.some(([name, input]) => name === "projects.overview" && input.project === "p1"));
  assert.ok(!texts(desktop.page).includes("Alpha"));
  assert.deepEqual(markdown(desktop.page), ["A shop.", "# Héllo"]);
  assert.ok(texts(desktop.page).includes("Rust, React"));
  assert.ok(texts(desktop.page).includes("Website, CLI"));
});

test("an unwritten tab says so, and says off when tabs are off", async () => {
  const plugin = await open();
  await plugin.act("tab", { tab: "features" });
  assert.ok(texts((await plugin.render(AT)).page).includes("Not written yet."));
  const off = await open({ "projects.overview": overviewOf({}, "off") });
  const { page } = await off.render(AT);
  assert.ok(texts(page).includes("Overview tabs are off for this project."));
  assert.ok(actions(page).includes("go:project:settings-overview:p1"));
});

test("a refused read shows the failure and offers another try", async () => {
  const plugin = await open({ "projects.overview": refused("offline"), "projects.setup": refused("offline"), "projects.list": refused("offline") });
  const { desktop } = await plugin.renderBoth(AT);
  assert.ok(texts(desktop.page).includes("Couldn't load the Overview tabs. (offline)"));
  assert.ok(texts(desktop.page).includes("Couldn't load project details. (offline)"));
  assert.ok(actions(desktop.page).includes("retry"));
});

test("Save sends the version the editor opened at and keeps the text when the tab changed", async () => {
  let version = "4";
  const plugin = await open({
    "projects.overview": () => overviewOf({ quick_info: tab("quick_info", { text: wireBytes("old"), version }) }),
    "projects.overview_save": refused("overview_tab_changed"),
  });
  await plugin.render(AT);
  await plugin.act("edit");
  assert.equal(field((await plugin.render(AT)).page).value, "old");
  version = "5";
  await plugin.act("save", { "body-quick_info": "mine" });
  const sent = plugin.calls.findLast(([name]) => name === "projects.overview_save")[1];
  assert.equal(sent.version, "4");
  const page = (await plugin.render(AT)).page;
  assert.equal(field(page).value, "mine");
  assert.ok(texts(page).some((line) => line.startsWith("Someone changed this tab")));
  await plugin.act("save", { "body-quick_info": "mine" });
  assert.equal(plugin.calls.findLast(([name]) => name === "projects.overview_save")[1].version, "5");
});

test("a proposal is accepted or rejected with the versions that were shown", async () => {
  const held = tab("quick_info", { text: wireBytes("now"), version: "2", proposal: wireBytes("next"), proposal_version: "7", edited: true });
  const plugin = await open({
    "projects.overview": overviewOf({ quick_info: held }),
    "projects.overview_accept": ok("3"),
    "projects.overview_reject": ok(null),
  });
  await plugin.render(AT);
  await plugin.act("review");
  const { desktop } = await plugin.renderBoth(AT);
  assert.deepEqual(markdown(desktop.page), ["A shop.", "now", "next"]);
  await plugin.act("accept");
  assert.deepEqual(plugin.calls.at(-1), ["projects.overview_accept", { project: "p1", tab: "quick_info", version: "2", proposal_version: "7" }]);
  await plugin.render(AT);
  await plugin.act("reject");
  assert.deepEqual(plugin.calls.at(-1), ["projects.overview_reject", { project: "p1", tab: "quick_info" }]);
});

test("the project name is found past the first page of the host's page limit", async () => {
  const all = Array.from({ length: 40 }, (_, at) => ({ id: `n${at}`, name: `Name ${at}`, repository_count: 1 }));
  all[39] = { id: "p1", name: "Alpha", repository_count: 1 };
  const plugin = await open({
    "projects.list": ({ after, limit }) => {
      const from = after === null ? 0 : all.findIndex((item) => item.id === after) + 1;
      return ok({ items: all.slice(from, from + limit), more: from + limit < all.length });
    },
  });
  assert.ok(texts((await plugin.render({ ...AT, page: "head" })).page).includes("Alpha"));
});

test("waiting proposals are listed first and the roadmap review accepts what it drew", async () => {
  let roadmapProposal = wireBytes("# New plan");
  const plugin = await open({
    "projects.overview": overviewOf({ features: tab("features", { proposal: wireBytes("new"), proposal_version: "2" }) }),
    "projects.roadmap": () => roadmapOf({ text: wireBytes("# Old plan"), version: "3", proposal: roadmapProposal, proposal_version: "7" }),
    "projects.roadmap_accept": ok("4"), "projects.roadmap_reject": ok(null),
  });
  const first = (await plugin.render(AT)).page;
  assert.ok(texts(first).includes("Proposals waiting for you"));
  for (const id of ["waiting:features", "waiting:roadmap", "roadmap:review"]) assert.ok(actions(first).includes(id), id);
  assert.ok(!actions(first).includes("roadmap:accept"));
  await plugin.act("waiting:roadmap");
  const review = (await plugin.render(AT)).page;
  assert.deepEqual(markdown(review).filter((each) => each.includes("plan")), ["# Old plan", "# New plan"]);
  await plugin.act("roadmap:accept");
  assert.deepEqual(plugin.calls.at(-1), ["projects.roadmap_accept", { project: "p1", version: "3", proposal_version: "7" }]);
  await plugin.act("roadmap:reject");
  assert.deepEqual(plugin.calls.at(-1), ["projects.roadmap_reject", { project: "p1" }]);
  await plugin.act("waiting:features");
  assert.ok(actions((await plugin.render(AT)).page).includes("accept"));
});

test("a roadmap proposal replaced under the review is said, and a refused read offers another try", async () => {
  const stale = await open({
    "projects.roadmap": roadmapOf({ proposal: wireBytes("x"), proposal_version: "7" }),
    "projects.roadmap_accept": refused("overview_proposal_changed"),
  });
  await stale.render(AT);
  await stale.act("roadmap:review");
  await stale.render(AT);
  await stale.act("roadmap:accept");
  assert.ok(texts((await stale.render(AT)).page).includes("A newer proposal replaced the one you opened. Look it over and choose again."));
  const down = await open({ "projects.roadmap": refused("offline") });
  assert.ok(texts((await down.render(AT)).page).includes("Couldn't load the roadmap. (offline)"));
});

test("the project's facts sit beside the overview, with the research asked for and a way to change them", async () => {
  const asked = ok({ about: "", tech_stack: ["Rust"], platforms: [], research: ["market_research", "tech_stack_research"], pool: null });
  const plugin = await open({ "projects.setup": asked });
  const { desktop, tui } = await plugin.renderBoth(AT);
  for (const { page } of [desktop, tui]) {
    const root = page.nodes[page.root];
    assert.equal(root.component.kind, "split");
    const beside = page.nodes[root.children[1]];
    assert.equal(beside.component.kind, "card");
    const facts = page.nodes[beside.children[1]].component.rows.map((row) => [row.key, row.value]);
    assert.deepEqual(facts, [["Tech stack", "Rust"], ["Platforms", "None"], ["Research", "Market research, Tech stack research"]]);
    assert.ok(actions(page).includes("go:project:settings:p1"));
  }
});

test("the picked tab is kept and comes back when the page is opened again", async () => {
  const first = await open();
  await first.render(AT);
  await first.act("tab", { tab: "competitors" });
  const { keep } = await first.render(AT);
  assert.equal(keep, "competitors");
  const picked = async (kept) => {
    const again = await open();
    const { page } = await again.render({ ...AT, keep: kept });
    const tabs = page.nodes.map((node) => node.component).find((component) => component.id === "tab");
    return tabs.choices[tabs.selected].value;
  };
  assert.equal(await picked(keep), "competitors");
  assert.equal(await picked("not a tab"), "quick_info");
});
