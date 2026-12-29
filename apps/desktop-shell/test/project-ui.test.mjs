import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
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
  "project_policy.choices": ok({ access: "sandboxed", network: "open", levels: [], toolchains: [] }),
  "model.pools": ok({ pools: [] }),
  "model.project_usage": ok({ rows: [], more: false }),
  "projects.list": LIST, "projects.setup": SETUP, "projects.overview": overviewOf({}), "projects.roadmap": roadmapOf(), ...fixtures,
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
  assert.ok(texts((await off.render(AT)).page).includes("Overview tabs are off in Project settings."));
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

const SETTINGS = { page: "settings", target: { kind: "project", id: "p1" } };
const POLICY = ok({ policy: '{"access":"sandboxed"}', read_paths: ["/srv/docs"], hidden_paths: [], version: "3" });
const NO_CHOICES = ok({ access: "sandboxed", network: "open", levels: [{ id: "sandboxed", unavailable: "" }], toolchains: [] });
const settings = (fixtures = {}) => open({ "project_policy.get": POLICY, "project_policy.choices": NO_CHOICES, "model.pools": ok({ pools: [] }), "agent_desk.landing": ok({ branch: null, mode: "squash" }), ...fixtures });
const sent = (plugin, name) => plugin.calls.filter(([capability]) => capability === name).map(([, input]) => input);
const fieldId = (page, prefix) => page.nodes.map((node) => node.component.id).find((id) => id?.startsWith(prefix));

test("settings draws the setup, the Overview settings, the folders and remove", async () => {
  const plugin = await settings();
  const { desktop } = await plugin.renderBoth(SETTINGS);
  const shown = texts(desktop.page);
  for (const line of ["General", "Overview", "Agent access", "/srv/docs", "No hidden folders.", "Remove project"]) {
    assert.ok(shown.includes(line), line);
  }
});

test("saving the setup keeps the research and pool the page does not show", async () => {
  const plugin = await settings({
    "projects.setup": ok({ about: "A shop.", tech_stack: [], platforms: [], research: ["market_research"], pool: "main" }),
    "projects.save_setup": ok(null),
  });
  await plugin.render(SETTINGS);
  await plugin.act("save-setup", { about: "New", tech: "Rust\n\n React ", "platform-cli": "true", "platform-website": "false" });
  assert.deepEqual(sent(plugin, "projects.save_setup"), [{
    project: "p1",
    setup: { about: "New", tech_stack: ["Rust", "React"], platforms: ["cli"], research: ["market_research"], pool: "main" },
  }]);
});

const found = (page, id) => page.nodes.map((node) => node.component).find((component) => component.id === id);

function refreshWorld(extra = {}) {
  const state = { refresh: { overview: "after_landing", apply: "always_ask", roadmap: "off" } };
  const overview = overviewOf({}).ok;
  return {
    state,
    fixtures: {
      "projects.overview": () => ok({ ...overview, refresh: { ...state.refresh } }),
      "projects.save_refresh": ({ settings: saved }) => { state.refresh = saved; return ok(null); },
      ...extra,
    },
  };
}

test("the Overview choices save when picked, without a Save button", async () => {
  const { fixtures } = refreshWorld();
  const plugin = await settings(fixtures);
  const { desktop, tui } = await plugin.renderBoth(SETTINGS);
  for (const page of [desktop.page, tui.page]) {
    assert.deepEqual(found(page, "written").change, { id: "overview:written:after_landing", inputs: ["written"] });
    assert.deepEqual(found(page, "applied").change, { id: "overview:applied:always_ask", inputs: ["applied"] });
    assert.ok(!page.nodes.some((node) => node.component.action?.id === "save-refresh"));
  }
});

test("one Overview pick is one save that keeps the other settings, and two quick picks end on the last", async () => {
  const { state, fixtures } = refreshWorld();
  const plugin = await settings(fixtures);
  await plugin.render(SETTINGS);
  await plugin.act("overview:written:after_landing", { written: "off" });
  assert.deepEqual(sent(plugin, "projects.save_refresh"), [{ project: "p1", settings: { overview: "off", apply: "always_ask", roadmap: "off" } }]);
  await plugin.render(SETTINGS);
  await plugin.act("overview:written:after_landing", { written: "refresh_only" });
  await plugin.act("overview:applied:always_ask", { applied: "when_unedited" });
  assert.deepEqual(state.refresh, { overview: "refresh_only", apply: "when_unedited", roadmap: "off" });
});

test("an Overview pick on a value changed elsewhere, refused or never offered keeps what is stored and says why", async () => {
  const elsewhere = refreshWorld();
  const plugin = await settings(elsewhere.fixtures);
  await plugin.render(SETTINGS);
  elsewhere.state.refresh = { ...elsewhere.state.refresh, overview: "refresh_only" };
  await plugin.act("overview:written:after_landing", { written: "off" });
  await plugin.act("overview:written:after_landing", { written: "nonsense" });
  assert.deepEqual(sent(plugin, "projects.save_refresh"), []);
  const drawn = (await plugin.render(SETTINGS)).page;
  assert.ok(!texts(drawn).includes("nonsense"));
  assert.equal(found(drawn, "written").selected, 1);
  await plugin.act("overview:written:after_landing", { written: "off" });
  assert.ok(texts((await plugin.render(SETTINGS)).page).includes("This changed elsewhere, so your pick wasn't saved. What's saved now is shown."));

  const full = refreshWorld({ "projects.save_refresh": refused("disk_full") });
  const broken = await settings(full.fixtures);
  await broken.render(SETTINGS);
  await broken.act("overview:applied:always_ask", { applied: "when_unedited" });
  const page = (await broken.render(SETTINGS)).page;
  assert.ok(texts(page).includes("Your pick wasn't saved because CrazyAgent couldn't write it."));
  assert.equal(found(page, "applied").selected, 0);
});

test("a folder save sends the shown version and leaves the policy and the other list", async () => {
  const plugin = await settings({ "project_policy.save": ok("4") });
  const { page } = await plugin.render(SETTINGS);
  await plugin.act("hidden-add", { [fieldId(page, "hidden-path")]: " /srv/private " });
  await plugin.render(SETTINGS);
  await plugin.act("hidden-save");
  assert.deepEqual(sent(plugin, "project_policy.save"), [{
    project: "p1", policy: '{"access":"sandboxed"}', read_paths: ["/srv/docs"], hidden_paths: ["/srv/private"], version: "3",
  }]);
});

test("folders changed elsewhere drop the unsaved change and say so", async () => {
  let paths = ["/srv/docs"];
  const plugin = await settings({ "project_policy.get": () => ok({ policy: null, read_paths: paths, hidden_paths: [], version: "1" }) });
  await plugin.render(SETTINGS);
  await plugin.act("read-remove:0");
  paths = ["/srv/other"];
  const shown = texts((await plugin.render(SETTINGS)).page);
  assert.ok(shown.includes("/srv/other"));
  assert.ok(shown.some((line) => line.startsWith("These folders changed")));
  await plugin.act("read-save");
  assert.deepEqual(sent(plugin, "project_policy.save"), []);
});

test("remove calls the remove verb once and then offers Home", async () => {
  const plugin = await settings({ "projects.remove": ok(true) });
  await plugin.render(SETTINGS);
  await plugin.act("remove");
  const { page } = await plugin.render(SETTINGS);
  assert.deepEqual(actions(page), ["go:home"]);
  await plugin.act("remove");
  assert.deepEqual(sent(plugin, "projects.remove"), [{ project: "p1" }]);
});

test("a refused remove keeps the page and says why", async () => {
  const plugin = await settings({ "projects.remove": refused("confirm_refused"), "project_policy.get": refused("offline") });
  await plugin.render(SETTINGS);
  await plugin.act("remove");
  const shown = texts((await plugin.render(SETTINGS)).page);
  assert.ok(shown.includes("The project wasn't removed (confirm_refused)."));
  assert.ok(shown.includes("Couldn't load agent access. (offline)"));
});

const choicesOf = (extra = {}) => ok({
  access: "own_branch", network: "open",
  levels: [
    { id: "sandboxed", unavailable: "" }, { id: "own_branch", unavailable: "" },
    { id: "full", unavailable: "Full access isn't available in this version." },
  ],
  toolchains: [
    { id: "rust", label: "Rust", used: true, installed: true, allowed: true },
    { id: "node", label: "Node.js", used: false, installed: true, allowed: false },
  ],
  ...extra,
});

test("settings shows the saved level, network and toolchains and leaves out a level this computer cannot run", async () => {
  const plugin = await settings({ "project_policy.choices": choicesOf() });
  const { desktop } = await plugin.renderBoth(SETTINGS);
  const segments = desktop.page.nodes.map((node) => node.component).filter((component) => component.id === "access" || component.id === "network");
  assert.deepEqual(segments.map((each) => each.choices.map((choice) => choice.value)), [["sandboxed", "own_branch"], ["open", "https", "none"]]);
  assert.deepEqual(segments.map((each) => each.selected), [1, 0]);
  assert.ok(texts(desktop.page).includes("Full access isn't available in this version."));
  assert.ok(actions(desktop.page).includes("access-save"));
});

test("saving access keeps the folders and records only the toolchains the owner changed", async () => {
  const plugin = await settings({
    "project_policy.get": ok({ policy: '{"access":"sandboxed","toolchains":[{"toolchain":"python","allowed":true}],"ide_git_hooks":true}', read_paths: ["/srv/docs"], hidden_paths: [], version: "3" }),
    "project_policy.choices": choicesOf({ access: "sandboxed" }),
    "project_policy.save": ok("4"),
  });
  await plugin.render(SETTINGS);
  await plugin.act("access-save", { access: "own_branch", network: "none", "toolchain-rust": "false", "toolchain-node": "false" });
  const [saved] = sent(plugin, "project_policy.save");
  assert.deepEqual(JSON.parse(saved.policy), {
    access: "own_branch", network: "none", ide_git_hooks: true,
    toolchains: [{ toolchain: "python", allowed: true }, { toolchain: "rust", allowed: false }],
  });
  assert.deepEqual([saved.read_paths, saved.version], [["/srv/docs"], "3"]);
});

test("choosing Full access sends the host's own warning, which names that agents can act as the owner", async () => {
  const levels = ["sandboxed", "own_branch", "full"].map((id) => ({ id, unavailable: "" }));
  const plugin = await settings({
    "project_policy.get": ok({ policy: null, read_paths: [], hidden_paths: [], version: "0" }),
    "project_policy.choices": choicesOf({ levels }),
    "project_policy.save_full_access": ok("1"),
  });
  const { page } = await plugin.render(SETTINGS);
  await plugin.act("access-save", { access: "full", network: "open" });
  const [saved] = sent(plugin, "project_policy.save_full_access");
  const host = readFileSync(new URL("../../host/src/project_policy.rs", import.meta.url), "utf8");
  assert.equal(saved.access_warning, /const FULL_ACCESS_WARNING: &str = "([^"]+)";/.exec(host)[1]);
  assert.ok(saved.access_warning.endsWith(" They can also act as you in CrazyAgent, such as asking or answering questions in another agent's name."));
  assert.ok(JSON.stringify(page).includes(saved.access_warning));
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

const pool = (id, name, projects = []) => ({ id, name, members: ["1"], projects, strategy: null, fallback_allowed: false });

test("settings offers the pools and Save pool moves the project to the chosen one", async () => {
  const plugin = await settings({
    "model.pools": ok({ pools: [pool("pool-1", "Main", ["p1", "p2"]), pool("pool-2", "Spare", ["p3"])] }),
    "model.save_pool": ok(null),
  });
  const { page } = await plugin.render(SETTINGS);
  const chooser = page.nodes.map((node) => node.component).find((component) => component.id === "project-pool");
  assert.deepEqual(chooser.choices.map((choice) => choice.label), ["No pool", "Main", "Spare"]);
  assert.equal(chooser.selected, 1);
  await plugin.act("save-pool", { "project-pool": "pool-2" });
  assert.deepEqual(sent(plugin, "model.save_pool").map(({ pool: saved }) => [saved.id, saved.projects]), [
    ["pool-1", ["p2"]], ["pool-2", ["p3", "p1"]],
  ]);
});

test("a project with no pool is told its agents cannot start", async () => {
  const plugin = await settings({ "model.pools": ok({ pools: [pool("pool-1", "Main")] }) });
  const shown = texts((await plugin.render(SETTINGS)).page);
  assert.ok(shown.includes("No pool. Agents in this project can't start until you pick one."));
});

test("full access is offered with its warning and is never preselected", async () => {
  const levels = ["sandboxed", "own_branch", "full"].map((id) => ({ id, unavailable: "" }));
  const plugin = await settings({ "project_policy.choices": choicesOf({ levels }) });
  const { desktop } = await plugin.renderBoth(SETTINGS);
  const access = desktop.page.nodes.map((node) => node.component).find((component) => component.id === "access");
  assert.deepEqual(access.choices.map((choice) => choice.value), ["sandboxed", "own_branch", "full"]);
  assert.equal(access.selected, 1);
  assert.ok(texts(desktop.page).some((line) => line.includes("they can read your keys and change any file")));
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

const LANDS = { page: "settings", target: { kind: "project", id: "p1" } };

test("settings shows the saved branch and kind of commit and saves what the owner picks", async () => {
  const plugin = await settings({
    "agent_desk.landing": ok({ branch: "stage", mode: "merge" }),
    "agent_desk.save_landing": refused("agents_landing_branch_invalid"),
  });
  const { desktop } = await plugin.renderBoth(LANDS);
  const nodes = desktop.page.nodes.map((node) => node.component);
  assert.equal(nodes.find((node) => node.id === "land-on").value, "stage");
  assert.equal(nodes.find((node) => node.id === "landing-mode").selected, 1);
  await plugin.act("save-landing", { "land-on": "  ", "landing-mode": "squash" });
  assert.deepEqual(plugin.calls.at(-1), ["agent_desk.save_landing", { project: "p1", landing: { branch: null, mode: "squash" } }]);
  assert.ok(texts((await plugin.render(LANDS)).page).includes("Choose a branch your project has, not an agent's own."));
});

test("a refused read of where work lands says so and offers to try again", async () => {
  const plugin = await settings({ "agent_desk.landing": refused("agents_record_write_failed") });
  const { desktop } = await plugin.renderBoth(LANDS);
  assert.ok(desktop.page.nodes.some((node) => node.component.kind === "load_error" && node.component.text.startsWith("Couldn't load where accepted work lands.")));
});

test("moving the folder to the Trash removes the project only after the move", async () => {
  const plugin = await settings({ "owner.trash_project": refused("projects_trash_agents") });
  await plugin.render(LANDS);
  await plugin.act("trash");
  assert.ok(!plugin.calls.some(([name]) => name === "projects.remove"));
  assert.ok(texts((await plugin.render(LANDS)).page).includes("An agent works in this project, or its work isn't accepted yet. Accept or discard it first."));
  const moved = await settings({ "owner.trash_project": ok({}), "projects.remove": ok(true) });
  await moved.render(LANDS);
  await moved.act("trash");
  assert.deepEqual(moved.calls.filter(([name]) => name === "owner.trash_project" || name === "projects.remove"),
    [["owner.trash_project", { project: "p1" }], ["projects.remove", { project: "p1" }]]);
  assert.ok(texts((await moved.render(LANDS)).page).includes("Project removed. Its folder is in the Trash."));
});
