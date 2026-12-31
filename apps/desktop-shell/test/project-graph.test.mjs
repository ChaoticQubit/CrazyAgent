import assert from "node:assert/strict";
import test from "node:test";
import { actions, loadPlugin, ok, refused, texts } from "./fake-host.mjs";

const GENERAL = { page: "settings", target: { kind: "project", id: "p1" } };
const TAB_IDS = ["quick_info", "features", "competitors", "install_and_use"];
const overviewOf = (refresh = "after_landing") => ok({
  tabs: TAB_IDS.map((tab) => ({ tab, text: "", version: "0", edited: false, proposal: null, proposal_version: "0" })),
  refresh: { overview: refresh, apply: "always_ask", roadmap: "off" },
});
const POLICY = ok({ policy: '{"access":"sandboxed"}', read_paths: ["/srv/docs"], hidden_paths: [], version: "3" });
const NO_CHOICES = ok({ access: "sandboxed", network: "open", levels: [{ id: "sandboxed", unavailable: "" }], toolchains: [], tool_cache: "shared", tool_cache_unavailable: "", home_caches: "clear_when_raised", home_caches_unavailable: "" });
const SETUP = ok({ about: "A shop.", tech_stack: ["Rust", "React"], platforms: ["cli", "website"], research: [], pool: null });
const graphIs = (state, more = {}) => ok({ state, built_ms: null, commit: null, reason: null, ...more });
const settings = (fixtures = {}) => loadPlugin("project-ui", {
  "projects.setup": SETUP, "projects.overview": overviewOf(), "projects.commands": ok({ items: [], mode: "type_and_run", version: "1" }), "project_policy.get": POLICY, "project_policy.choices": NO_CHOICES,
  "projects.list": ok({ items: [{ id: "p1", name: "Alpha", repository_count: 1 }], more: false }),
  "project_policy.placed_outside": ok(false),
  "project_policy.move_state": ok(null),
  "model.pools": ok({ pools: [] }), "agent_desk.landing": ok({ branch: null, mode: "squash" }), "agent_desk.graph": graphIs("waiting"), ...fixtures,
});
const sent = (plugin, name) => plugin.calls.filter(([capability]) => capability === name).map(([, input]) => input);
const found = (page, id) => page.nodes.map((node) => node.component).find((component) => component.id === id);

test("General says whether the project has a code graph, from when, and why not", async () => {
  const twoHours = { built_ms: String(Date.now() - 2 * 3_600_000 - 1000), commit: "0123456789abcdef0123456789abcdef01234567" };
  const cases = [
    [graphIs("off"), "Agents work without a graph."],
    [graphIs("unsupported"), "CrazyAgent builds graphs on macOS only for now."],
    [graphIs("not_installed"), "Graphify isn't installed, so no graph is built."],
    [graphIs("waiting"), "No graph yet. It's built in the background soon."],
    [graphIs("building", twoHours), "Until then new agents get the graph built 2 h ago from commit 0123456."],
    [graphIs("ready", twoHours), "Built 2 h ago from commit 0123456."],
    [graphIs("failed", { reason: "graph_took_too_long" }), "The graph couldn't be built. It took longer than 10 minutes, so it was ended. It's tried again after the next commit."],
    [graphIs("failed", { reason: "graph_new_reason" }), "The graph couldn't be built. It's tried again after the next commit."],
    [graphIs("waiting", { reason: "graph_hidden_changed" }), "The hidden folders changed, so the old graph isn't used. New agents start without one until it's built again."],
    [graphIs("building", { reason: "graph_hidden_changed" }), "The hidden folders changed, so the old graph isn't used. New agents start without one until it's built again."],
    [graphIs("failed", { reason: "graph_took_too_long" }), "New agents start without a graph."],
  ];
  for (const [state, line] of cases) {
    const plugin = await settings({ "agent_desk.graph": state });
    const { desktop, tui } = await plugin.renderBoth(GENERAL);
    for (const { page } of [desktop, tui]) {
      assert.ok(texts(page).includes(line), `${line} in ${JSON.stringify(texts(page))}`);
      assert.equal(found(page, "graph-on").on, state.ok.state !== "off");
    }
  }
  const none = await settings({ "agent_desk.graph": graphIs("not_installed") });
  assert.ok(actions((await none.render(GENERAL)).page).includes("go:settings:harnesses"));
});

test("a code graph notice stays with the project it was made on", async () => {
  const other = { ...GENERAL, target: { kind: "project", id: "p2" } };
  const unsaved = "Your choice couldn't be saved. Check that the disk has room, then try again.";
  for (const [done, mark] of [[refused("agents_graph_write_failed"), unsaved], [ok(null), "Saved"]]) {
    const plugin = await settings({ "agent_desk.save_graph": done });
    await plugin.render(GENERAL);
    await plugin.act("graph", { "graph-on": "false" });
    assert.ok(texts((await plugin.render(GENERAL)).page).includes(mark), mark);
    assert.ok(!texts((await plugin.render(other)).page).includes(mark), `${mark} on the other project`);
  }
});

test("the code graph's switch saves on the click and says why when it can't", async () => {
  let on = true;
  const plugin = await settings({
    "agent_desk.graph": () => graphIs(on ? "waiting" : "off"), "projects.save_setup": ok(null),
    "agent_desk.save_graph": (asked) => { on = asked.on; return ok(null); },
  });
  const { page } = await plugin.render(GENERAL);
  assert.deepEqual(found(page, "graph-on").change, { id: "graph", inputs: ["graph-on"] });
  await plugin.act("graph", { "graph-on": "false" });
  assert.deepEqual(sent(plugin, "agent_desk.save_graph"), [{ project: "p1", on: false }]);
  const drawn = (await plugin.render(GENERAL)).page;
  assert.equal(found(drawn, "graph-on").on, false);
  assert.ok(texts(drawn).includes("Saved"));
  await plugin.act("platform:cli", { "platform-cli": "true" });
  assert.equal(sent(plugin, "agent_desk.save_graph").length, 1);
  const broken = await settings({ "agent_desk.save_graph": refused("agents_graph_write_failed") });
  await broken.render(GENERAL);
  await broken.act("graph", { "graph-on": "false" });
  assert.ok(texts((await broken.render(GENERAL)).page).includes("Your choice couldn't be saved. Check that the disk has room, then try again."));
});
