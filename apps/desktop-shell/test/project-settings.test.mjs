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
const NO_CHOICES = ok({ access: "sandboxed", network: "open", levels: [{ id: "sandboxed", unavailable: "" }], toolchains: [], tool_cache: "shared", tool_cache_unavailable: "", home_caches: "clear_when_raised", home_caches_unavailable: "" });
const SETUP = ok({ about: "A shop.", tech_stack: ["Rust", "React"], platforms: ["cli", "website"], research: [], pool: null });
const graphIs = (state, more = {}) => ok({ state, built_ms: null, commit: null, reason: null, ...more });
const settings = (fixtures = {}) => loadPlugin("project-ui", {
  "projects.setup": SETUP, "projects.overview": overviewOf(), "projects.commands": ok({ items: [], mode: "type_and_run", version: "1" }), "project_policy.get": POLICY, "project_policy.choices": NO_CHOICES,
  "projects.list": ok({ items: [{ id: "p1", name: "Alpha", repository_count: 1 }], more: false }),
  "project_policy.placed_outside": ok(false), "project_policy.folder_history": ok(false), "project_policy.read_folders": ok([]),
  "project_policy.move_state": ok(null),
  "model.pools": ok({ pools: [] }), "agent_desk.landing": ok({ branch: null, mode: "squash" }), "agent_desk.graph": graphIs("waiting"), ...fixtures,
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
  assert.deepEqual(placed.map(({ label }) => label), [
    "General", "Overview", "Pool", "MCP servers", "Skills and hooks", "Memory", "Agent access", "Sandbox", "GitHub", "Remove project",
  ]);
  for (const { segment } of placed.filter((each) => !["settings-mcp", "settings-skills", "settings-memory", "settings-github"].includes(each.segment))) {
    const { desktop, tui } = await plugin.renderBoth(at(segment));
    const links = (page) => page.nodes.map((node) => node.component).filter((each) => each.kind === "button" && each.action.id.startsWith("go:project:"));
    assert.deepEqual(links(desktop.page), []);
    assert.deepEqual(links(tui.page).map((each) => [each.label, each.action.id]),
      placed.filter((each) => each.segment !== segment).map((each) => [each.label, `go:project:${each.segment}:p1`]));
  }
});

test("Pool leads to Pools while there is none", async () => {
  const plugin = await settings({ "model.pools": ok({ pools: [] }) });
  const { desktop } = await plugin.renderBoth(POOL);
  assert.ok(texts(desktop.page).includes("No pools yet") && actions(desktop.page).includes("go:settings:pools"));
});

test("General draws its name and its description each in a card with its own button", async () => {
  const { desktop } = await (await settings()).renderBoth(GENERAL);
  const held = (id) => desktop.page.nodes.find(({ component, children }) => component.kind === "card"
    && children.some((at) => desktop.page.nodes[at].component.id === id));
  assert.ok(held("project-name") !== undefined && held("about") !== undefined && held("about") !== held("project-name"));
});

test("saving the setup keeps the research and pool the page does not show", async () => {
  const plugin = await settings({
    "projects.setup": ok({ about: "A shop.", tech_stack: [], platforms: ["cli"], research: ["market_research"], pool: "main" }),
    "projects.save_setup": ok(null),
  });
  await plugin.render(GENERAL);
  await plugin.act("save-setup", { about: "New", tech: "Rust\n\n React " });
  assert.deepEqual(sent(plugin, "projects.save_setup"), [{
    project: "p1",
    setup: { about: "New", tech_stack: ["Rust", "React"], platforms: ["cli"], research: ["market_research"], pool: "main" },
  }]);
});

test("a platform saves on the click, says Saved and leaves the typed text alone", async () => {
  let held = SETUP.ok;
  const plugin = await settings({ "projects.setup": () => ok(held), "projects.save_setup": ({ setup }) => { held = setup; return ok(null); } });
  const { page } = await plugin.render(GENERAL);
  assert.deepEqual(found(page, "platform-cli").change, { id: "platform:cli", inputs: ["platform-cli"] });
  assert.ok(!texts(page).includes("Saved"));
  await plugin.act("platform:cli", { "platform-cli": "false" });
  await plugin.act("platform:desktop_app", { "platform-desktop_app": "true" });
  await plugin.act("platform:mainframe", { "platform-mainframe": "true" });
  assert.deepEqual(sent(plugin, "projects.save_setup").map(({ setup }) => [setup.about, setup.platforms]), [
    ["A shop.", ["website"]], ["A shop.", held.platforms],
  ]);
  assert.equal(held.platforms.length, 2);
  await plugin.act("platform:cli", { "platform-cli": "true" });
  assert.ok(texts((await plugin.render(GENERAL)).page).includes("Saved"));
});

test("a platform that can't be saved says so and stays as stored", async () => {
  const plugin = await settings({ "projects.save_setup": refused("disk_full") });
  await plugin.render(GENERAL);
  await plugin.act("platform:cli", { "platform-cli": "false" });
  const { page } = await plugin.render(GENERAL);
  assert.ok(texts(page).includes("That wasn't saved (disk_full). Try again.") && !texts(page).includes("Saved"));
  assert.equal(found(page, "platform-cli").on, true);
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
  assert.ok(!texts((await plugin.render(OVERVIEW)).page).includes("Saved"));
  await plugin.act("overview:written:after_landing", { written: "off" });
  assert.ok(texts((await plugin.render(OVERVIEW)).page).includes("Saved"));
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

test("what Run does is one of three choices, saved when picked", async () => {
  let mode = "type_and_run";
  const plugin = await settings({
    "projects.commands": () => ok({ items: [], mode, version: "1" }),
    "projects.save_command_mode": (input) => { mode = input.mode; return ok(null); },
  });
  const control = async () => (await plugin.render(OVERVIEW)).page.nodes
    .map((node) => node.component).find((component) => component.id === "run");
  const before = await control();
  assert.deepEqual(before.choices.map((choice) => choice.label), ["Type and run", "Type only", "Off, Copy only"]);
  assert.equal(before.selected, 0);
  await plugin.act(before.change.id, { run: "off" });
  assert.deepEqual(sent(plugin, "projects.save_command_mode"), [{ project: "p1", mode: "off" }]);
  assert.equal((await control()).selected, 2);
});

test("a Run choice that can't be saved says so", async () => {
  const plugin = await settings({ "projects.save_command_mode": refused("disk_full") });
  const first = await plugin.render(OVERVIEW);
  const change = first.page.nodes.map((node) => node.component).find((component) => component.id === "run").change;
  await plugin.act(change.id, { run: "type_only" });
  const { page } = await plugin.render(OVERVIEW);
  assert.ok(page.nodes.some((node) => node.component.kind === "notice"), texts(page).join(" | "));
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

const MEANS = "Folders inside this project that Git doesn't track. Agents that start after you save can't open them, here or in any agent's copy. Agents with Full access still can. An agent may be able to open one by moving a copy that was made, or got the folder, after it started. Files Git once saved from one, even if only staged or stashed, can stay readable in the project's Git data.";
const TRACKED = "Git tracked files in /srv/private before. Agents can still read those files in the project's Git history. Replace any key that was in them.";
const UNTOLD = "CrazyAgent couldn't tell whether Git ever tracked files in /srv/private. If it did, agents can still read them in the project's Git data. Replace any key that was in them.";
const NONE = "CrazyAgent found no commit that holds files from /srv/private. Files that Git has staged or stashed from it may still be readable.";
const historyLines = (page) => texts(page).filter((line) => line !== MEANS && /Git (history|data|has)/.test(line));

test("hiding a folder says before the save what agents can still read in the Git history", async () => {
  for (const [answer, lines] of [
    [ok(true), [TRACKED]], [ok(null), [UNTOLD]], [refused("projects_moving"), [UNTOLD]], [ok(false), [NONE]],
    [refused("hidden_path_missing"), []],
  ]) {
    const plugin = await settings({ "project_policy.folder_history": answer });
    const { page } = await plugin.render(SANDBOX);
    assert.deepEqual(historyLines(page), []);
    await plugin.act("hidden-add", { [fieldId(page, "hidden-path")]: "/srv/private" });
    const { desktop, tui } = await plugin.renderBoth(SANDBOX);
    for (const shown of [desktop.page, tui.page]) {
      assert.ok(texts(shown).includes(MEANS));
      assert.deepEqual(historyLines(shown), lines, JSON.stringify(answer));
    }
    assert.deepEqual([sent(plugin, "project_policy.folder_history"), sent(plugin, "project_policy.save")], [[{ project: "p1", folder: "/srv/private" }], []]);
    await plugin.act("hidden-undo");
    assert.deepEqual(historyLines((await plugin.render(SANDBOX)).page), []);
  }
});

test("hidden folders are called unheld only where the host says it cannot hold them", async () => {
  for (const unheld of [false, true]) {
    const get = ok({ policy: null, read_paths: [], hidden_paths: [], version: "0", hidden_unheld: unheld });
    const said = await (await settings({ "project_policy.get": get })).renderBoth({ ...SANDBOX, modifier: "Ctrl" });
    for (const { page } of [said.desktop, said.tui]) assert.deepEqual([texts(page).includes("Hidden folders work only on macOS and Linux for now."), texts(page).includes(MEANS)], [unheld, !unheld]);
  }
});

test("the history of a folder is asked for only when it is hidden and goes with it from the list", async () => {
  const plugin = await settings({
    "project_policy.get": ok({ policy: null, read_paths: [], hidden_paths: ["/srv/held"], version: "3" }),
    "project_policy.folder_history": ok(true),
  });
  const { page } = await plugin.render(SANDBOX);
  await plugin.act("read-add", { [fieldId(page, "read-path")]: "/srv/private" });
  assert.deepEqual(sent(plugin, "project_policy.folder_history"), []);
  await plugin.act("hidden-add", { [fieldId((await plugin.render(SANDBOX)).page, "hidden-path")]: "/srv/private" });
  assert.deepEqual(historyLines((await plugin.render(SANDBOX)).page), [TRACKED]);
  await plugin.act("hidden-remove:1");
  assert.deepEqual(historyLines((await plugin.render(SANDBOX)).page), []);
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

test("a folder CrazyAgent refuses is explained in words", async () => {
  for (const [kind, code, words] of [
    ["read", "read_path_credentials", "keys or sign-ins"], ["read", "read_path_missing", "isn't there"],
    ["hidden", "hidden_path_outside_project", "inside the project"], ["hidden", "hidden_path_tracked", "Git tracks"], ["hidden", "hidden_path_profile_refused", "couldn't load the rules"],
  ]) {
    const plugin = await settings({ "project_policy.save": refused(code) });
    const { page } = await plugin.render(SANDBOX);
    await plugin.act(`${kind}-add`, { [fieldId(page, `${kind}-path`)]: "/srv/new" });
    await plugin.render(SANDBOX);
    await plugin.act(`${kind}-save`);
    const shown = texts((await plugin.render(SANDBOX)).page);
    assert.ok(shown.some((line) => line.includes(words)), code);
    assert.ok(shown.includes("/srv/new"), "the unsaved folder stays");
  }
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

test("every section still draws, with a way to try again, when nothing can be read", async () => {
  const gone = refused("offline");
  for (const page of [GENERAL, OVERVIEW, POOL, ACCESS, SANDBOX]) {
    const plugin = await settings({
      "projects.setup": gone, "projects.overview": gone, "agent_desk.landing": gone,
      "model.pools": gone, "project_policy.get": gone, "project_policy.choices": gone,
    });
    const { desktop, tui } = await plugin.renderBoth(page);
    for (const drawn of [desktop.page, tui.page]) assert.ok(actions(drawn).includes("retry"), page.page);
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
  tool_cache: "shared", tool_cache_unavailable: "", home_caches: "clear_when_raised", home_caches_unavailable: "",
  ...extra,
});

const ALL_LEVELS = ["sandboxed", "own_branch", "full"].map((id) => ({ id, unavailable: "" }));

/** The option cards of a drawn page. Input: the page. Output: each card's action, its lines and
 * whether it is the selected one. */
function options(page) {
  return page.nodes.filter((node) => node.component.kind === "card" && node.component.action).map((node) => {
    const inside = [];
    const walk = (at) => {
      inside.push(page.nodes[at].component);
      (page.nodes[at].children ?? []).forEach(walk);
    };
    (node.children ?? []).forEach(walk);
    return {
      id: node.component.action.id,
      lines: inside.filter((each) => each.kind === "text").map((each) => each.text),
      on: inside.some((each) => each.kind === "status_chip" && each.text === "Selected"),
    };
  });
}

const chosen = (page) => options(page).filter((each) => each.on).map((each) => each.id);
const saves = (page) => actions(page).includes("access-save");

test("agent access draws the level and the network as cards of one short line, with the saved ones selected", async () => {
  const plugin = await settings({ "project_policy.choices": choicesOf() });
  const { desktop } = await plugin.renderBoth(ACCESS);
  const cards = options(desktop.page);
  assert.deepEqual(cards.map((each) => each.id), ["access:sandboxed", "access:own_branch", "network:open", "network:https", "network:none", "tool_cache:shared", "tool_cache:per_agent", "home_caches:keep", "home_caches:clear_when_raised", "home_caches:clear_every_launch"]);
  for (const { id, lines } of cards.filter((each) => !each.id.startsWith("home_caches:"))) {
    assert.equal(lines.length, 2, id);
    assert.ok(lines[1].length <= 140, `${id}: ${lines[1].length}`);
  }
  assert.deepEqual(chosen(desktop.page), ["access:own_branch", "network:open", "tool_cache:shared", "home_caches:clear_when_raised"]);
  assert.ok(texts(desktop.page).includes("Full access isn't available in this version."));
  assert.deepEqual([found(desktop.page, "toolchain-rust").on, found(desktop.page, "toolchain-node").on], [true, false]);
  assert.ok(texts(desktop.page).includes("Installed, not used by this project."));
  assert.ok(!saves(desktop.page));
});

test("a pick waits for Save agent access, which shows only while something is unsaved", async () => {
  const plugin = await settings({ "project_policy.choices": choicesOf() });
  await plugin.render(ACCESS);
  await plugin.act("access:sandboxed");
  let { page } = await plugin.render(ACCESS);
  assert.deepEqual(chosen(page), ["access:sandboxed", "network:open", "tool_cache:shared", "home_caches:clear_when_raised"]);
  assert.ok(saves(page));
  await plugin.act("access:own_branch");
  page = (await plugin.render(ACCESS)).page;
  assert.ok(!saves(page));
  await plugin.act("network:none");
  await plugin.act("toolchain:node", { "toolchain-node": "true" });
  page = (await plugin.render(ACCESS)).page;
  assert.ok(saves(page) && found(page, "toolchain-node").on);
  await plugin.act("access-undo");
  page = (await plugin.render(ACCESS)).page;
  assert.deepEqual([chosen(page), found(page, "toolchain-node").on, saves(page)], [["access:own_branch", "network:open", "tool_cache:shared", "home_caches:clear_when_raised"], false, false]);
  assert.deepEqual(sent(plugin, "project_policy.save"), []);
});

test("Save agent access sits under the group last changed", async () => {
  const plugin = await settings({ "project_policy.choices": choicesOf() });
  await plugin.render(ACCESS);
  const order = async () => {
    const ids = (await plugin.render(ACCESS)).page.nodes.map((node) => node.component.action?.id ?? node.component.id);
    return ids.filter((id) => ["access:own_branch", "access-save", "network:open", "toolchain-rust"].includes(id));
  };
  await plugin.act("access:sandboxed");
  assert.deepEqual(await order(), ["access:own_branch", "access-save", "network:open", "toolchain-rust"]);
  await plugin.act("network:none");
  assert.deepEqual(await order(), ["access:own_branch", "network:open", "access-save", "toolchain-rust"]);
});

test("a level, network or toolchain the page does not offer is not taken", async () => {
  const plugin = await settings({ "project_policy.choices": choicesOf() });
  await plugin.render(ACCESS);
  for (const id of ["access:full", "access:root", "network:all", "toolchain:go"]) await plugin.act(id, { "toolchain-go": "true" });
  assert.ok(!saves((await plugin.render(ACCESS)).page));
});

test("saving access keeps the folders and records only the toolchains the owner changed", async () => {
  let version = "3";
  const plugin = await settings({
    "project_policy.get": () => ok({ policy: '{"access":"sandboxed","toolchains":[{"toolchain":"python","allowed":true}],"ide_git_hooks":true}', read_paths: ["/srv/docs"], hidden_paths: [], version }),
    "project_policy.choices": choicesOf({ access: "sandboxed" }),
    "project_policy.save": () => { version = "4"; return ok("4"); },
  });
  await plugin.render(ACCESS);
  await plugin.act("access:own_branch");
  await plugin.act("network:none");
  await plugin.act("toolchain:rust", { "toolchain-rust": "false" });
  await plugin.act("access-save");
  const [saved] = sent(plugin, "project_policy.save");
  assert.deepEqual(JSON.parse(saved.policy), {
    access: "own_branch", network: "none", ide_git_hooks: true,
    toolchains: [{ toolchain: "python", allowed: true }, { toolchain: "rust", allowed: false }],
  });
  assert.deepEqual([saved.read_paths, saved.version], [["/srv/docs"], "3"]);
  const shown = texts((await plugin.render(ACCESS)).page);
  assert.ok(!shown.some((line) => line.startsWith("Agent access changed")));
  assert.equal(shown[shown.indexOf("Toolchains") + 1], "Saved");
});

test("one tool cache per agent is picked, saved and keeps every other stored setting", async () => {
  const plugin = await settings({
    "project_policy.get": ok({ policy: '{"access":"sandboxed","ide_git_hooks":true,"home_caches":"keep"}', read_paths: ["/srv/docs"], hidden_paths: [], version: "3" }),
    "project_policy.choices": choicesOf({ access: "sandboxed", home_caches: "keep" }),
    "project_policy.save": ok("4"),
  });
  await plugin.render(ACCESS);
  await plugin.act("tool_cache:everyone");
  assert.ok(!saves((await plugin.render(ACCESS)).page));
  await plugin.act("tool_cache:per_agent");
  const { page } = await plugin.render(ACCESS);
  assert.ok(saves(page) && chosen(page).includes("tool_cache:per_agent"));
  await plugin.act("access-save");
  const [saved] = sent(plugin, "project_policy.save");
  assert.deepEqual(JSON.parse(saved.policy), { access: "sandboxed", ide_git_hooks: true, home_caches: "keep", network: "open", toolchains: [], tool_cache: "per_agent" });
});

test("a system with no tool cache says why and offers no choice", async () => {
  const why = "Only macOS gives agents a tool cache here.";
  const plugin = await settings({ "project_policy.choices": choicesOf({ tool_cache_unavailable: why }) });
  const { page } = await plugin.render(ACCESS);
  assert.ok(texts(page).includes(why));
  assert.ok(!options(page).some((each) => each.id.startsWith("tool_cache:")));
  await plugin.act("tool_cache:per_agent");
  assert.ok(!saves((await plugin.render(ACCESS)).page));
});

test("under Full access the tool cache choice says it has no effect", async () => {
  const note = "Full access runs agents without a sandbox, so their tools use their own caches.";
  const plugin = await settings({ "project_policy.choices": choicesOf({ access: "full", levels: ALL_LEVELS }) });
  assert.ok(texts((await plugin.render(ACCESS)).page).includes(note));
  await plugin.act("access:sandboxed");
  assert.ok(!texts((await plugin.render(ACCESS)).page).includes(note));
});

test("access changed elsewhere drops the unsaved picks and says so", async () => {
  let version = "3";
  const plugin = await settings({
    "project_policy.get": () => ok({ policy: null, read_paths: [], hidden_paths: [], version }),
    "project_policy.choices": choicesOf(),
  });
  await plugin.render(ACCESS);
  await plugin.act("access:sandboxed");
  version = "4";
  const { page } = await plugin.render(ACCESS);
  assert.deepEqual(chosen(page), ["access:own_branch", "network:open", "tool_cache:shared", "home_caches:clear_when_raised"]);
  assert.ok(!saves(page) && texts(page).some((line) => line.startsWith("Agent access changed since you opened it.")));
});

test("an owner who says no to a save keeps the picks and is told nothing went wrong", async () => {
  const plugin = await settings({ "project_policy.choices": choicesOf(), "project_policy.save": refused("owner_declined") });
  await plugin.render(ACCESS);
  await plugin.act("access:sandboxed");
  await plugin.act("access-save");
  const { page } = await plugin.render(ACCESS);
  assert.ok(saves(page) && chosen(page).includes("access:sandboxed"));
  assert.ok(!texts(page).some((line) => line.includes("owner_declined") || line === "Saved"));
});

test("choosing Full access sends the host's own warning, which names that agents can act as the owner", async () => {
  const plugin = await settings({
    "project_policy.get": ok({ policy: null, read_paths: [], hidden_paths: [], version: "0" }),
    "project_policy.choices": choicesOf({ levels: ALL_LEVELS }),
    "project_policy.save_full_access": ok("1"),
  });
  await plugin.render(ACCESS);
  await plugin.act("access:full");
  const { page } = await plugin.render(ACCESS);
  await plugin.act("access-save");
  const [saved] = sent(plugin, "project_policy.save_full_access");
  const host = readFileSync(new URL("../../host/src/project_policy.rs", import.meta.url), "utf8");
  assert.equal(saved.access_warning, /const FULL_ACCESS_WARNING: &str = "([^"]+)";/.exec(host)[1]);
  assert.ok(saved.access_warning.endsWith(" They can also act as you in CrazyAgent, such as asking or answering questions in another agent's name."));
  const warned = page.nodes.map((node) => node.component).find((each) => each.kind === "notice");
  assert.deepEqual([warned.text, warned.tone], [saved.access_warning, "warning"]);
});

test("full access is offered with its warning and is never preselected", async () => {
  const plugin = await settings({ "project_policy.choices": choicesOf({ levels: ALL_LEVELS }) });
  const { desktop } = await plugin.renderBoth(ACCESS);
  assert.ok(options(desktop.page).find((each) => each.id === "access:full").lines[1].includes("they can read your keys and change any file"));
  assert.deepEqual(chosen(desktop.page), ["access:own_branch", "network:open", "tool_cache:shared", "home_caches:clear_when_raised"]);
  assert.ok(texts(desktop.page).some((line) => line.includes("Processes an agent starts outside its terminal can keep running after it stops.")));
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

test("General shows the saved branch and kind of commit, and a refused branch says why", async () => {
  const plugin = await settings({
    "agent_desk.landing": ok({ branch: "stage", mode: "merge" }),
    "agent_desk.save_landing": refused("agents_landing_branch_invalid"),
  });
  const { desktop } = await plugin.renderBoth(GENERAL);
  assert.equal(found(desktop.page, "land-on").value, "stage");
  assert.deepEqual(chosen(desktop.page), ["landing:merge"]);
  await plugin.act("save-landing", { "land-on": "  " });
  assert.deepEqual(plugin.calls.at(-1), ["agent_desk.save_landing", { project: "p1", landing: { branch: null, mode: "merge" } }]);
  assert.ok(texts((await plugin.render(GENERAL)).page).includes("Choose a branch your project has, not an agent's own."));
});

test("the kind of commit saves on the click and keeps the saved branch", async () => {
  let held = { branch: "stage", mode: "merge" };
  const plugin = await settings({ "agent_desk.landing": () => ok(held), "agent_desk.save_landing": ({ landing }) => { held = landing; return ok(null); } });
  await plugin.render(GENERAL);
  await plugin.act("landing:rebase");
  await plugin.act("landing:merge");
  assert.deepEqual(sent(plugin, "agent_desk.save_landing"), []);
  await plugin.act("landing:squash");
  assert.deepEqual(held, { branch: "stage", mode: "squash" });
  const { page } = await plugin.render(GENERAL);
  assert.deepEqual(chosen(page), ["landing:squash"]);
  assert.ok(texts(page).includes("Saved"));
});

test("an owner who says no to where work lands is shown what is stored and no error", async () => {
  const plugin = await settings({ "agent_desk.save_landing": refused("owner_declined") });
  await plugin.render(GENERAL);
  await plugin.act("landing:merge");
  const { page } = await plugin.render(GENERAL);
  assert.deepEqual(chosen(page), ["landing:squash"]);
  assert.ok(!page.nodes.some((node) => node.component.kind === "notice") && !texts(page).includes("Saved"));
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
  const open = await settings({ "owner.trash_project": refused("projects_trash_terminals") });
  await open.render(REMOVE);
  await open.act("trash");
  assert.ok(!open.calls.some(([name]) => name === "projects.remove"));
  assert.ok(texts((await open.render(REMOVE)).page).includes("Close this project's terminals first, those in its editor too."));
  const moved = await settings({ "owner.trash_project": ok({}), "projects.remove": ok(true) });
  await moved.render(REMOVE);
  await moved.act("trash");
  assert.deepEqual(moved.calls.filter(([name]) => name === "owner.trash_project" || name === "projects.remove"),
    [["owner.trash_project", { project: "p1" }], ["projects.remove", { project: "p1" }]]);
  assert.ok(texts((await moved.render(REMOVE)).page).includes("Project removed. Its folder is in the Trash."));
});
