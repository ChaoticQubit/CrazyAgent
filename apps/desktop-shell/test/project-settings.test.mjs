import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import test from "node:test";
import { PLACES, projectSections } from "../frontend/places.js";
import { actions, loadPlugin, ok, refused, texts } from "./fake-host.mjs";

const at = (page) => ({ page, target: { kind: "project", id: "p1" } });
const [GENERAL, OVERVIEW, POOL, ACCESS, SANDBOX, REMOVE] = ["settings", "settings-overview", "settings-pool", "settings-access", "settings-sandbox", "settings-remove"].map(at);
const TAB_IDS = ["quick_info", "features", "competitors", "install_and_use"];
const overviewOf = (refresh = "after_landing") => ok({
  tabs: TAB_IDS.map((tab) => ({ tab, text: "", version: "0", edited: false, proposal: null, proposal_version: "0" })),
  refresh: { overview: refresh, apply: "always_ask", roadmap: "off" },
});
const POLICY = ok({ policy: '{"access":"sandboxed"}', read_paths: ["/srv/docs"], hidden_paths: [], version: "3" });
const NO_CHOICES = ok({ access: "sandboxed", network: "open", levels: [{ id: "sandboxed", unavailable: "" }], toolchains: [] });
const SETUP = ok({ about: "A shop.", tech_stack: ["Rust", "React"], platforms: ["cli", "website"], research: [], pool: null });
const settings = (fixtures = {}) => loadPlugin("project-ui", {
  "projects.setup": SETUP, "projects.overview": overviewOf(), "project_policy.get": POLICY, "project_policy.choices": NO_CHOICES,
  "model.pools": ok({ pools: [] }), "agent_desk.landing": ok({ branch: null, mode: "squash" }), ...fixtures,
});
const sent = (plugin, name) => plugin.calls.filter(([capability]) => capability === name).map(([, input]) => input);
const fieldId = (page, prefix) => page.nodes.map((node) => node.component.id).find((id) => id?.startsWith(prefix));

test("each section draws its own page and nothing of the others", async () => {
  const wanted = [
    [GENERAL, "What is it about?"], [OVERVIEW, "Refreshed tabs"], [POOL, "Account pool"], [ACCESS, "Agent access"],
    [SANDBOX, "/srv/docs"], [REMOVE, "Remove project"],
  ];
  for (const [page, line] of wanted) {
    const { desktop } = await (await settings()).renderBoth(page);
    const shown = texts(desktop.page);
    for (const [other, text] of wanted) assert.equal(shown.includes(text), other === page, `${page.page} and ${text}`);
  }
});

test("the terminal app gets a way to every section the table places, under the same names", async () => {
  const plugin = await settings();
  const placed = projectSections(PLACES);
  assert.deepEqual(placed.map(({ label }) => label), ["General", "Overview", "Pool", "Agent access", "Sandbox", "Remove project"]);
  for (const { segment } of placed) {
    const { desktop, tui } = await plugin.renderBoth(at(segment));
    const links = (page) => page.nodes.map((node) => node.component).filter((each) => each.kind === "button" && each.action.id.startsWith("go:project:"));
    assert.deepEqual(links(desktop.page), []);
    assert.deepEqual(links(tui.page).map((each) => [each.label, each.action.id]),
      placed.filter((each) => each.segment !== segment).map((each) => [each.label, `go:project:${each.segment}:p1`]));
  }
});

test("saving the setup keeps the research and pool the page does not show", async () => {
  const plugin = await settings({
    "projects.setup": ok({ about: "A shop.", tech_stack: [], platforms: [], research: ["market_research"], pool: "main" }),
    "projects.save_setup": ok(null),
  });
  await plugin.render(GENERAL);
  await plugin.act("save-setup", { about: "New", tech: "Rust\n\n React ", "platform-cli": "true", "platform-website": "false" });
  assert.deepEqual(sent(plugin, "projects.save_setup"), [{
    project: "p1",
    setup: { about: "New", tech_stack: ["Rust", "React"], platforms: ["cli"], research: ["market_research"], pool: "main" },
  }]);
});

const found = (page, id) => page.nodes.map((node) => node.component).find((component) => component.id === id);

function refreshWorld(extra = {}) {
  const state = { refresh: { overview: "after_landing", apply: "always_ask", roadmap: "off" } };
  const overview = overviewOf().ok;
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
  const { desktop, tui } = await plugin.renderBoth(OVERVIEW);
  for (const page of [desktop.page, tui.page]) {
    assert.deepEqual(found(page, "written").change, { id: "overview:written:after_landing", inputs: ["written"] });
    assert.deepEqual(found(page, "applied").change, { id: "overview:applied:always_ask", inputs: ["applied"] });
    assert.ok(!page.nodes.some((node) => node.component.action?.id === "save-refresh"));
  }
});

test("one Overview pick is one save that keeps the other settings, and two quick picks end on the last", async () => {
  const { state, fixtures } = refreshWorld();
  const plugin = await settings(fixtures);
  await plugin.render(OVERVIEW);
  await plugin.act("overview:written:after_landing", { written: "off" });
  assert.deepEqual(sent(plugin, "projects.save_refresh"), [{ project: "p1", settings: { overview: "off", apply: "always_ask", roadmap: "off" } }]);
  await plugin.render(OVERVIEW);
  await plugin.act("overview:written:after_landing", { written: "refresh_only" });
  await plugin.act("overview:applied:always_ask", { applied: "when_unedited" });
  assert.deepEqual(state.refresh, { overview: "refresh_only", apply: "when_unedited", roadmap: "off" });
});

test("an Overview pick on a value changed elsewhere, refused or never offered keeps what is stored and says why", async () => {
  const elsewhere = refreshWorld();
  const plugin = await settings(elsewhere.fixtures);
  await plugin.render(OVERVIEW);
  elsewhere.state.refresh = { ...elsewhere.state.refresh, overview: "refresh_only" };
  await plugin.act("overview:written:after_landing", { written: "off" });
  await plugin.act("overview:written:after_landing", { written: "nonsense" });
  assert.deepEqual(sent(plugin, "projects.save_refresh"), []);
  const drawn = (await plugin.render(OVERVIEW)).page;
  assert.ok(!texts(drawn).includes("nonsense"));
  assert.equal(found(drawn, "written").selected, 1);
  await plugin.act("overview:written:after_landing", { written: "off" });
  assert.ok(texts((await plugin.render(OVERVIEW)).page).includes("This changed elsewhere, so your pick wasn't saved. What's saved now is shown."));

  const full = refreshWorld({ "projects.save_refresh": refused("disk_full") });
  const broken = await settings(full.fixtures);
  await broken.render(OVERVIEW);
  await broken.act("overview:applied:always_ask", { applied: "when_unedited" });
  const page = (await broken.render(OVERVIEW)).page;
  assert.ok(texts(page).includes("Your pick wasn't saved because CrazyAgent couldn't write it."));
  assert.equal(found(page, "applied").selected, 0);
});

test("a folder save sends the shown version and leaves the policy and the other list", async () => {
  const plugin = await settings({ "project_policy.save": ok("4") });
  const { page } = await plugin.render(SANDBOX);
  await plugin.act("hidden-add", { [fieldId(page, "hidden-path")]: " /srv/private " });
  await plugin.render(SANDBOX);
  await plugin.act("hidden-save");
  assert.deepEqual(sent(plugin, "project_policy.save"), [{
    project: "p1", policy: '{"access":"sandboxed"}', read_paths: ["/srv/docs"], hidden_paths: ["/srv/private"], version: "3",
  }]);
});

test("folders changed elsewhere drop the unsaved change and say so", async () => {
  let paths = ["/srv/docs"];
  const plugin = await settings({ "project_policy.get": () => ok({ policy: null, read_paths: paths, hidden_paths: [], version: "1" }) });
  await plugin.render(SANDBOX);
  await plugin.act("read-remove:0");
  paths = ["/srv/other"];
  const shown = texts((await plugin.render(SANDBOX)).page);
  assert.ok(shown.includes("/srv/other"));
  assert.ok(shown.some((line) => line.startsWith("These folders changed")));
  await plugin.act("read-save");
  assert.deepEqual(sent(plugin, "project_policy.save"), []);
});

test("remove calls the remove verb once and then offers Home", async () => {
  const plugin = await settings({ "projects.remove": ok(true) });
  await plugin.render(REMOVE);
  await plugin.act("remove");
  const { page } = await plugin.render(REMOVE);
  assert.deepEqual(actions(page), ["go:home"]);
  await plugin.act("remove");
  assert.deepEqual(sent(plugin, "projects.remove"), [{ project: "p1" }]);
});

test("a refused remove keeps the page and says why", async () => {
  const plugin = await settings({ "projects.remove": refused("confirm_refused") });
  await plugin.render(REMOVE);
  await plugin.act("remove");
  const shown = texts((await plugin.render(REMOVE)).page);
  assert.ok(shown.includes("The project wasn't removed (confirm_refused)."));
});

test("a refused read of agent access says so in both sections that need it", async () => {
  const plugin = await settings({ "project_policy.get": refused("offline") });
  for (const page of [ACCESS, SANDBOX]) {
    const { desktop } = await plugin.renderBoth(page);
    assert.ok(texts(desktop.page).includes("Couldn't load agent access. (offline)"));
    assert.ok(actions(desktop.page).includes("retry"));
  }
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
  const { desktop } = await plugin.renderBoth(ACCESS);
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
  await plugin.render(ACCESS);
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
  const { page } = await plugin.render(ACCESS);
  await plugin.act("access-save", { access: "full", network: "open" });
  const [saved] = sent(plugin, "project_policy.save_full_access");
  const host = readFileSync(new URL("../../host/src/project_policy.rs", import.meta.url), "utf8");
  assert.equal(saved.access_warning, /const FULL_ACCESS_WARNING: &str = "([^"]+)";/.exec(host)[1]);
  assert.ok(saved.access_warning.endsWith(" They can also act as you in CrazyAgent, such as asking or answering questions in another agent's name."));
  assert.ok(JSON.stringify(page).includes(saved.access_warning));
});

const pool = (id, name, projects = []) => ({ id, name, members: ["1"], projects, strategy: null, fallback_allowed: false });

test("settings offers the pools and Save pool moves the project to the chosen one", async () => {
  const plugin = await settings({
    "model.pools": ok({ pools: [pool("pool-1", "Main", ["p1", "p2"]), pool("pool-2", "Spare", ["p3"])] }),
    "model.save_pool": ok(null),
  });
  const { page } = await plugin.render(POOL);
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
  const shown = texts((await plugin.render(POOL)).page);
  assert.ok(shown.includes("No pool. Agents in this project can't start until you pick one."));
});

test("full access is offered with its warning and is never preselected", async () => {
  const levels = ["sandboxed", "own_branch", "full"].map((id) => ({ id, unavailable: "" }));
  const plugin = await settings({ "project_policy.choices": choicesOf({ levels }) });
  const { desktop } = await plugin.renderBoth(ACCESS);
  const access = desktop.page.nodes.map((node) => node.component).find((component) => component.id === "access");
  assert.deepEqual(access.choices.map((choice) => choice.value), ["sandboxed", "own_branch", "full"]);
  assert.equal(access.selected, 1);
  assert.ok(texts(desktop.page).some((line) => line.includes("they can read your keys and change any file")));
});

test("settings shows the saved branch and kind of commit and saves what the owner picks", async () => {
  const plugin = await settings({
    "agent_desk.landing": ok({ branch: "stage", mode: "merge" }),
    "agent_desk.save_landing": refused("agents_landing_branch_invalid"),
  });
  const { desktop } = await plugin.renderBoth(GENERAL);
  const nodes = desktop.page.nodes.map((node) => node.component);
  assert.equal(nodes.find((node) => node.id === "land-on").value, "stage");
  assert.equal(nodes.find((node) => node.id === "landing-mode").selected, 1);
  await plugin.act("save-landing", { "land-on": "  ", "landing-mode": "squash" });
  assert.deepEqual(plugin.calls.at(-1), ["agent_desk.save_landing", { project: "p1", landing: { branch: null, mode: "squash" } }]);
  assert.ok(texts((await plugin.render(GENERAL)).page).includes("Choose a branch your project has, not an agent's own."));
});

test("a refused read of where work lands says so and offers to try again", async () => {
  const plugin = await settings({ "agent_desk.landing": refused("agents_record_write_failed") });
  const { desktop } = await plugin.renderBoth(GENERAL);
  assert.ok(desktop.page.nodes.some((node) => node.component.kind === "load_error" && node.component.text.startsWith("Couldn't load where accepted work lands.")));
});

test("moving the folder to the Trash removes the project only after the move", async () => {
  const plugin = await settings({ "owner.trash_project": refused("projects_trash_agents") });
  await plugin.render(REMOVE);
  await plugin.act("trash");
  assert.ok(!plugin.calls.some(([name]) => name === "projects.remove"));
  assert.ok(texts((await plugin.render(REMOVE)).page).includes("An agent works in this project, or its work isn't accepted yet. Accept or discard it first."));
  const moved = await settings({ "owner.trash_project": ok({}), "projects.remove": ok(true) });
  await moved.render(REMOVE);
  await moved.act("trash");
  assert.deepEqual(moved.calls.filter(([name]) => name === "owner.trash_project" || name === "projects.remove"),
    [["owner.trash_project", { project: "p1" }], ["projects.remove", { project: "p1" }]]);
  assert.ok(texts((await moved.render(REMOVE)).page).includes("Project removed. Its folder is in the Trash."));
});
