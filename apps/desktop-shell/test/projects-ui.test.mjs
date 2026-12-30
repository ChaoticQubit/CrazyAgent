import assert from "node:assert/strict";
import test from "node:test";
import { actions, loadPlugin, ok, refused, texts } from "./fake-host.mjs";

const READY = { "harness.list": ok([{ id: "claude-code", path: "/bin/claude" }]), "model.pick": ok({ account: "1" }) };
const projects = (count) => Array.from({ length: count }, (_, at) => ({ id: `p${at + 1}`, name: `Project ${at + 1}`, folder: `Project ${at + 1}` }));
const served = (all) => ({
  "projects.cards": ({ after, limit }) => {
    const from = after === null ? 0 : all.findIndex((card) => card.id === after) + 1;
    return ok({ cards: all.slice(from, from + limit), more: from + limit < all.length });
  },
  "agent_desk.counts": ok({ items: [], more: false }),
  "questions.counts": ok({ counts: [], next: null }),
  "projects.found": ok({ folders: all.map((card) => card.name), more: false, readable: true }),
  "workflow.recovery": ok({ runs: [] }),
});

test("33 projects show 32 cards and More reads after the 32nd", async () => {
  const plugin = await loadPlugin("projects-ui", served(projects(33)));
  const first = (await plugin.render({ page: "projects" })).page;
  assert.equal(first.nodes.filter((node) => node.component.kind === "card").length, 32);
  assert.ok(texts(first).includes("Project 32") && !texts(first).includes("Project 33"));
  assert.deepEqual(actions(first).slice(0, 4), ["new:open", "clone:open", "existing:open", "go:project:overview:p1"]);
  assert.ok(actions(first).includes("more:p32"));
  await plugin.act("more:p32");
  const second = (await plugin.render({ page: "projects" })).page;
  assert.deepEqual(plugin.calls.findLast(([name]) => name === "projects.cards"), ["projects.cards", { after: "p32", limit: 32 }]);
  assert.ok(texts(second).includes("Project 33"));
  assert.ok(actions(second).includes("first"));
});

test("a refused projects.cards falls back to projects.list, on the desktop and the TUI", async () => {
  const plugin = await loadPlugin("projects-ui", {
    "agent_desk.counts": ok({ items: [] }),
    "questions.counts": ok({ counts: [], next: null }),
    "projects.found": ok({ folders: ["a\u202eb"], more: false, readable: true }),
    "projects.cards": refused("unknown_capability"),
    "projects.list": ok({ items: [{ id: "p1", name: "a\u202eb", repository_count: 1 }], more: false }),
    "workflow.recovery": ok({ runs: [] }),
  });
  const { desktop, tui } = await plugin.renderBoth({ page: "projects" });
  for (const drawn of [desktop, tui]) assert.ok(texts(drawn.page).includes("a b"));
  assert.ok(plugin.calls.some(([name]) => name === "projects.list"));
});

test("no projects shows the empty state and a refused read shows the load error", async () => {
  const empty = await loadPlugin("projects-ui", served([]));
  assert.ok(texts((await empty.render()).page).includes("No projects yet"));
  const down = await loadPlugin("projects-ui", { "projects.cards": refused(), "projects.list": refused() });
  const { page } = await down.render();
  assert.ok(texts(page).includes("Couldn't load your projects."));
  assert.deepEqual(actions(page), ["retry"]);
});

test("the sidebar page lists each project as a link", async () => {
  const plugin = await loadPlugin("projects-ui", served(projects(2)));
  const { page } = await plugin.render({ page: "nav" });
  assert.deepEqual(actions(page), ["go:project:overview:p1", "go:project:overview:p2"]);
});

test("the sidebar pages through 64 projects within the host's page limit", async () => {
  const plugin = await loadPlugin("projects-ui", served(projects(65)));
  const { page } = await plugin.render({ page: "nav" });
  assert.equal(actions(page).length, 64);
  assert.ok(texts(page).includes("More projects are on Home"));
});

/** What each sidebar row holds, in order: its action and the kind, tone and text of each part. */
const rows = (page) => page.nodes.filter((node) => node.component.kind === "list_row").map((node) => ({
  icon: node.component.icon,
  parts: node.children.map((at) => page.nodes[at].component).map(({ kind, tone, text }) => [kind, tone, text]),
}));

test("a project with running agents and waiting questions says both after its name", async () => {
  const plugin = await loadPlugin("projects-ui", {
    ...served(projects(2)),
    "agent_desk.counts": ok({ items: [{ project: "p1", running: 2 }, { project: "p2", running: 0 }], more: false }),
    "questions.counts": ({ after }) => ok(after === null
      ? { counts: [{ project: "gone", pending: 4 }], next: "gone" }
      : { counts: [{ project: "p2", pending: 1 }], next: null }),
  });
  const reply = await plugin.render({ page: "nav" });
  assert.deepEqual(rows(reply.page), [
    { icon: "folder", parts: [["text", "normal", "Project 1"], ["status_chip", "success", "2"], ["text", "muted", "agents working"]] },
    { icon: "folder", parts: [["text", "normal", "Project 2"], ["status_chip", "warning", "1"], ["text", "muted", "question"]] },
  ]);
  assert.deepEqual(reply.kinds, [
    "projects.ProjectsChanged", "agent_desk.AgentsChanged", "questions.QuestionAsked", "questions.QuestionSettled",
  ]);
});

test("a sidebar that could not read the projects reads them again by itself, and then only on news", async () => {
  let down = true;
  const { "projects.cards": cards, "projects.list": list, ...rest } = served(projects(1));
  const answer = (served) => (input) => (down ? refused("offline") : typeof served === "function" ? served(input) : served);
  const plugin = await loadPlugin("projects-ui", { ...rest, "projects.cards": answer(cards), "projects.list": answer(list) });
  const lost = await plugin.render({ page: "nav" });
  assert.deepEqual(texts(lost.page), ["Projects unavailable"]);
  assert.ok(lost.kinds.includes("clock.Tick") && lost.kinds.includes("projects.ProjectsChanged"));
  down = false;
  const back = await plugin.render({ page: "nav" });
  assert.deepEqual(actions(back.page), ["go:project:overview:p1"]);
  assert.ok(!back.kinds.includes("clock.Tick"));
});

test("refused counts still list the projects, with names kept as text", async () => {
  const plugin = await loadPlugin("projects-ui", {
    ...served([{ id: "p1", name: "<b>x</b>", folder: "<b>x</b>" }]),
    "agent_desk.counts": refused("offline"),
    "questions.counts": refused("offline"),
  });
  const { page } = await plugin.render({ page: "nav" });
  assert.deepEqual(rows(page), [{ icon: "folder", parts: [["text", "normal", "<b>x</b>"]] }]);
});

const github = (state) => ok({
  state, login: state === "signed_in" ? "octo" : null, method: null, user_code: null, url: null, expires_ms: null, problem: null,
});
const creation = (more = {}) => ({
  ...served([]),
  ...READY,
  "projects.home": ok({ set: true, readable: true }),
  "owner.set_projects_folder": ok({}),
  "model.pools": ok({ pools: [{ id: "pool-1", name: "Work", members: [], projects: [], strategy: null, fallback_allowed: true }] }),
  "agent_desk.repository": ok({ state: "no_repository", files: 0, commit: [], left_out: [], digest: "d1" }),
  "agent_desk.create_repository": ok({ accepted: true }),
  "owner.new_project_folder": ok({}),
  "projects.adopt": ({ folder }) => ok({ id: "site-1", name: folder, repository_count: 0 }),
  "projects.save_setup": ok(null),
  "model.save_pool": ok(null),
  "workflow.start": ok("9"),
  "github.status": github("signed_in"),
  "github.owners": ok({ logins: ["octo", "acme"], more: false, read_ms: "5", loading: false, problem: null }),
  "github.owners_load": ok(null),
  "github.publish_start": ok(null),
  "github.prompt_load": ok(null),
  ...more,
});
const KINDS_ON = ["market_research", "competitor_research", "design_research"];
const FILLED = {
  name: " site ", about: "A site", tech: "Rust\n\n TypeScript ", "platform-website": "true",
  "research-market_research": "true", "research-competitor_research": "true", "research-design_research": "true",
  pool: "pool-1",
};
const STEPS = ["owner.new_project_folder", "projects.adopt", "model.save_pool", "projects.save_setup", "agent_desk.create_repository", "workflow.start"];
const writes = (plugin) => plugin.calls.map(([name]) => name).filter((name) => STEPS.includes(name));
const OPEN = "go:project:overview:site-1";
const opened = async (more, filled = FILLED) => {
  const plugin = await loadPlugin("projects-ui", creation(more));
  await plugin.act("new:open");
  await plugin.act("new:create", filled);
  return { plugin, drawn: await plugin.render({ page: "projects" }) };
};
const form = (page) => page.nodes.map((node) => node.component).find((component) => component.kind === "form");

test("New project is one form: name focused, the first pool picked and three research kinds on", async () => {
  const plugin = await loadPlugin("projects-ui", creation());
  await plugin.act("new:open");
  const { desktop, tui } = await plugin.renderBoth({ page: "projects" });
  for (const drawn of [desktop, tui]) assert.ok(texts(drawn.page).includes("New project"));
  const parts = desktop.page.nodes.map((node) => node.component);
  assert.equal(parts.find((part) => part.kind === "field" && part.id === "name").focus, true);
  assert.deepEqual(parts.filter((part) => part.kind === "switch" && part.on).map((part) => part.id), [...KINDS_ON.map((kind) => `research-${kind}`), "publish"]);
  const pool = parts.find((part) => part.kind === "select");
  assert.deepEqual([pool.choices.map((choice) => choice.label), pool.selected], [["Work", "Choose later"], 0]);
  assert.equal(form(desktop.page).submit.id, "new:create");
  assert.ok(texts(desktop.page).some((line) => line.includes("spends your accounts' tokens")));
});

test("one press on Create makes the project, commits, starts research once and opens it", async () => {
  const { plugin, drawn } = await opened({});
  assert.deepEqual(writes(plugin), STEPS);
  assert.deepEqual(plugin.calls.find(([name]) => name === "projects.save_setup"), ["projects.save_setup", { project: "site-1", setup: {
    about: "A site", tech_stack: ["Rust", "TypeScript"], platforms: ["website"], research: KINDS_ON, pool: "pool-1",
  } }]);
  assert.deepEqual(plugin.calls.find(([name]) => name === "model.save_pool")[1].pool.projects, ["site-1"]);
  const [, started] = plugin.calls.find(([name]) => name === "workflow.start");
  assert.equal(started.workflow, "research");
  assert.equal(drawn.go, OPEN);
  assert.ok(!texts(drawn.page).some((line) => line.startsWith("Did not run")));
  assert.equal((await plugin.render({ page: "projects" })).go, undefined, "it opens once");
});

test("research left off, or no pool chosen, starts nothing that spends tokens", async () => {
  const off = { name: "site", pool: "pool-1" };
  const none = await opened({}, off);
  assert.ok(!writes(none.plugin).includes("workflow.start"));
  assert.equal(none.drawn.go, OPEN);
  assert.ok(!texts(none.drawn.page).some((line) => line.startsWith("Did not run")));
  const later = await opened({}, { ...FILLED, pool: ":default" });
  assert.ok(!writes(later.plugin).includes("workflow.start") && !writes(later.plugin).includes("model.save_pool"));
  assert.ok(texts(later.drawn.page).includes("Did not run: research."));
  assert.equal(later.drawn.go, OPEN, "a pool chosen later is no failure");
});

test("Choose later takes the project out of the pool the app put it in, before anything else can go wrong", async () => {
  const mine = { id: "first-pool", name: "Main pool", members: ["1"], projects: ["p1", "site-1"], strategy: null, fallback_allowed: false };
  const more = { "model.pools": ok({ pools: [mine] }), "projects.save_setup": refused("tech_stack_too_long") };
  const later = await opened(more, { ...FILLED, pool: ":default" });
  assert.deepEqual(writes(later.plugin), ["owner.new_project_folder", "projects.adopt", "model.save_pool", "projects.save_setup"]);
  assert.deepEqual(later.plugin.calls.find(([name]) => name === "model.save_pool")[1].pool, { ...mine, projects: ["p1"] });
  const kept = await opened({ "model.pools": ok({ pools: [mine] }) }, { ...FILLED, pool: "first-pool" });
  assert.deepEqual(writes(kept.plugin), STEPS.filter((name) => name !== "model.save_pool"), "it is in the pool already, and research starts");
});

test("a declined or failed later step stays on the page that says what did not run", async () => {
  const commit = await opened({ "agent_desk.create_repository": refused("owner_declined") });
  assert.ok(!writes(commit.plugin).includes("workflow.start"));
  assert.ok(texts(commit.drawn.page).includes("Did not run: the first commit and research."));
  assert.equal(commit.drawn.go, undefined);
  const research = await opened({ "workflow.start": refused("owner_declined") });
  assert.ok(texts(research.drawn.page).includes("Did not run: research."));
  assert.equal(research.drawn.go, undefined);
  const pool = await opened({ "model.save_pool": refused("offline") });
  assert.ok(!writes(pool.plugin).includes("workflow.start"));
  assert.equal(pool.drawn.go, undefined);
  for (const each of [commit, research, pool]) assert.ok(actions(each.drawn.page).includes(OPEN), "a client that ignores go has the button");
});

test("a second press never makes a second project", async () => {
  const twice = await loadPlugin("projects-ui", creation());
  await twice.act("new:open");
  await Promise.all([twice.act("new:create", FILLED), twice.act("new:create", FILLED)]);
  assert.deepEqual(writes(twice), STEPS);
  let saves = 0;
  const { plugin, drawn } = await opened({ "projects.save_setup": () => (saves++ === 0 ? refused("tech_stack_too_long") : ok(null)) });
  assert.equal(drawn.go, undefined);
  assert.ok(texts(drawn.page).includes("site was added, but its details weren't saved. Pick at most 32 tech stack items."));
  assert.ok(actions(drawn.page).includes(OPEN));
  await plugin.act("new:create", { ...FILLED, name: "other" });
  assert.equal(writes(plugin).filter((name) => name === "projects.adopt").length, 1);
  assert.equal(writes(plugin).filter((name) => name === "owner.new_project_folder").length, 1);
  assert.equal((await plugin.render({ page: "projects" })).go, OPEN);
});

test("a declined sheet and a taken name add nothing", async () => {
  for (const code of ["owner_declined", "home_folder_exists"]) {
    const { plugin, drawn } = await opened({ "owner.new_project_folder": refused(code) });
    assert.deepEqual(writes(plugin), ["owner.new_project_folder"]);
    assert.equal(drawn.go, undefined);
    assert.equal(texts(drawn.page).some((line) => line.startsWith("Your projects folder already has")), code === "home_folder_exists");
  }
});

test("with no pool the page says to create one first and goes there", async () => {
  const { plugin, drawn } = await (async () => {
    const plugin = await loadPlugin("projects-ui", creation({ "model.pools": ok({ pools: [] }) }));
    await plugin.act("new:open");
    return { plugin, drawn: await plugin.render({ page: "projects" }) };
  })();
  assert.ok(texts(drawn.page).some((line) => line.startsWith("Create a pool first")));
  assert.ok(actions(drawn.page).includes("go:settings:pools"));
  assert.ok(!writes(plugin).includes("model.save_pool"));
});

test("without a projects folder New project says to choose one", async () => {
  const plugin = await loadPlugin("projects-ui", creation({ "projects.home": ok({ set: false, readable: false }) }));
  await plugin.act("new:open");
  const { page } = await plugin.render({ page: "projects" });
  assert.deepEqual(actions(page), ["new:folder", "new:cancel"]);
  await plugin.act("new:folder");
  assert.deepEqual(plugin.calls.at(-1), ["owner.set_projects_folder", {}]);
});

const view = (run, project, workflow, paused = null) => ({
  run: String(run), project, workflow, block: null, step: 0, state: "", paused, gaps: 0,
});
const setup = (research) => ({ about: "", tech_stack: [], platforms: [], research, pool: null });
const workflows = (more = {}) => ({
  ...READY,
  "agent_desk.repository": ok({ state: "ready", files: 1, commit: [], left_out: [], digest: "d" }),
  "workflow.runs": ok({ runs: [{ run: "1", gaps: 0 }, { run: "2", gaps: 0 }, { run: "3", gaps: 0 }], more: false }),
  "workflow.status": ({ run }) => ok(view(run, run === "2" ? "other" : "p1", run === "3" ? "planning" : "research", run === "3" ? "x" : null)),
  "workflow.recovery": ok({ runs: [] }),
  "projects.setup": ok(setup(["market_research", "design_research"])),
  ...more,
});
const RUNS = { page: "runs", target: { kind: "project", id: "p1" } };

test("a project's Overview shows its own open runs and the failed ones", async () => {
  const plugin = await loadPlugin("projects-ui", workflows());
  const { desktop, tui } = await plugin.renderBoth(RUNS);
  for (const drawn of [desktop, tui]) {
    const lines = texts(drawn.page);
    for (const line of ["Research and planning", "Research", "Running", "Roadmap planning", "Paused"]) assert.ok(lines.includes(line), line);
    assert.equal(lines.filter((line) => line === "Research").length, 1);
    assert.deepEqual(actions(drawn.page), ["run:cancel:1", "run:cancel:3"]);
  }
  const failed = await loadPlugin("projects-ui", workflows({
    "workflow.recovery": ok({ runs: [{ run: "1", project: "p1", workflow: "research", block: "researcher", reason: "agents_project_unknown", retry: true }] }),
  }));
  const lines = texts((await failed.render(RUNS)).page);
  assert.ok(lines.includes("Failed") && lines.includes("This project is no longer listed.") && !lines.includes("Running"));
  assert.deepEqual(actions((await failed.render(RUNS)).page), ["run:cancel:3", "run:retry:1", "run:dismiss:1"]);
});

test("each run is a row of one list: its name and state, why it failed, and its buttons together", async () => {
  const plugin = await loadPlugin("projects-ui", workflows({
    "workflow.recovery": ok({ runs: [{ run: "1", project: "p1", workflow: "research", block: "researcher", reason: "agents_project_no_pool", retry: true }] }),
    "model.pools": ok({ pools: [] }),
  }));
  const { desktop, tui } = await plugin.renderBoth(RUNS);
  for (const { page: { nodes } } of [desktop, tui]) {
    const shape = (at) => (nodes[at].children?.length > 0 ? nodes[at].children.map(shape)
      : nodes[at].component.label ?? nodes[at].component.text);
    const lists = nodes.filter((node) => node.component.kind === "list");
    assert.equal(lists.length, 1);
    const rows = lists[0].children.map((at) => nodes[at].children.map(shape));
    assert.deepEqual(rows[0], [["Roadmap planning", "Paused"], ["Cancel"]]);
    assert.deepEqual(rows[1][0], ["Research", "Failed"]);
    assert.equal(typeof rows[1][1], "string");
    assert.deepEqual(rows[1][2].slice(0, 2), ["Retry", "Dismiss"]);
    assert.equal(rows[1][2].length, 3);
  }
});

test("with no open run the section offers to start, and a refused read says so", async () => {
  const none = await loadPlugin("projects-ui", workflows({ "workflow.runs": ok({ runs: [], more: false }) }));
  assert.deepEqual(actions((await none.render(RUNS)).page), ["run:research:p1", "run:planning:p1"]);
  const unpicked = await loadPlugin("projects-ui", workflows({ "workflow.runs": ok({ runs: [], more: false }), "projects.setup": ok(setup([])) }));
  assert.deepEqual(actions((await unpicked.render(RUNS)).page), ["run:planning:p1"]);
  const down = await loadPlugin("projects-ui", workflows({ "workflow.runs": refused() }));
  assert.ok(texts((await down.render(RUNS)).page).includes("Couldn't read this project's research and planning."));
});

test("the runs section is drawn again when a run starts, moves or ends", async () => {
  const plugin = await loadPlugin("projects-ui", workflows());
  const { kinds } = await plugin.render(RUNS);
  assert.deepEqual(kinds, [
    "workflow.WorkflowRunStarted",
    "workflow.WorkflowBlockStarted",
    "workflow.WorkflowStepped",
    "workflow.WorkflowRunEnded",
    "model.ModelChanged",
  ]);
});

const TWO_KINDS = "\x01\0\0\0\0\x03\x02\0\0\0\x0f\0\0\0market_research\x0f\0\0\0design_research";

test("Start research and Plan roadmap now send the workflow's own start input", async () => {
  const plugin = await loadPlugin("projects-ui", workflows({
    "workflow.runs": ok({ runs: [], more: false }), "workflow.start": ok("4"),
  }));
  await plugin.render(RUNS);
  const sent = () => {
    const [capability, input] = plugin.calls.at(-1);
    return [capability, input.project, input.workflow, Buffer.from(input.input, "base64").toString("latin1")];
  };
  await plugin.act("run:research:p1");
  assert.deepEqual(sent(), ["workflow.start", "p1", "research", TWO_KINDS]);
  await plugin.act("run:planning:p1");
  assert.deepEqual(sent(), ["workflow.start", "p1", "planning", "\0\0\0\0"]);
});

test("Cancel, Retry and Dismiss name their run, and a refusal is said unless the owner declined", async () => {
  const plugin = await loadPlugin("projects-ui", workflows({
    "workflow.cancel": ok(null), "workflow.retry": refused("workflow_recovery_not_retryable"), "workflow.dismiss": refused("owner_declined"),
  }));
  await plugin.render(RUNS);
  await plugin.act("run:cancel:1");
  assert.deepEqual(plugin.calls.at(-1), ["workflow.cancel", { run: "1" }]);
  await plugin.act("run:retry:1");
  assert.ok(texts((await plugin.render(RUNS)).page).includes("That run can't be tried again. Dismiss it instead."));
  await plugin.act("run:dismiss:1");
  assert.deepEqual(plugin.calls.at(-1), ["workflow.dismiss", { run: "1" }]);
  assert.ok(!texts((await plugin.render(RUNS)).page).some((line) => line.startsWith("That run can't")));
  const before = plugin.calls.length;
  await plugin.act("run:cancel:x");
  assert.equal(plugin.calls.length, before);
});

const HOME_PAGE = { page: "projects" };

test("an existing folder is added where it is, and a copy still running is added when it is there", async () => {
  const plugin = await loadPlugin("projects-ui", {
    "projects.cards": ok({ cards: [], more: false }),
    "owner.add_folder_in_place": ok({ folder: "Ledger" }),
    "projects.adopt": ok({ id: "p9", name: "Ledger", repository_count: 0 }), "github.prompt_load": ok(null),
    "owner.copy_folder_in": ok({ folder: "Big", copying: true }),
  });
  await plugin.act("existing:open");
  await plugin.act("existing:here");
  assert.deepEqual(plugin.calls.slice(-2), [["projects.adopt", { folder: "Ledger" }], ["github.prompt_load", { project: "p9" }]]);
  assert.ok(texts((await plugin.render(HOME_PAGE)).page).includes("Ledger is added."));
  await plugin.act("existing:close");
  await plugin.act("existing:open");
  await plugin.act("existing:copy");
  assert.deepEqual(plugin.calls.at(-1), ["owner.copy_folder_in", {}]);
  assert.ok(texts((await plugin.render(HOME_PAGE)).page).includes("Big is still copying into your projects folder."));
});

test("a refused folder says why and adds nothing", async () => {
  const plugin = await loadPlugin("projects-ui", {
    "projects.cards": ok({ cards: [], more: false }),
    "owner.add_folder_in_place": refused("home_source_owner"),
  });
  await plugin.act("existing:open");
  await plugin.act("existing:here");
  assert.ok(texts((await plugin.render(HOME_PAGE)).page).includes("This folder belongs to another user, so it can't be added."));
  assert.ok(!plugin.calls.some(([name]) => name === "projects.adopt"));
});

test("an opened project with no commit says so, offers it and says research is not running", async () => {
  const plugin = await loadPlugin("projects-ui", workflows({
    "workflow.runs": ok({ runs: [], more: false }),
    "agent_desk.repository": ok({ state: "no_repository", files: 0, commit: [], left_out: [], digest: "d0" }),
    "agent_desk.create_repository": refused("agents_repository_failed"),
  }));
  const { desktop, tui } = await plugin.renderBoth(RUNS);
  for (const drawn of [desktop, tui]) {
    assert.ok(texts(drawn.page).includes("The first commit will be empty."));
    assert.ok(texts(drawn.page).includes("Research is not running."));
  }
  assert.deepEqual(actions(desktop.page), ["run:git:p1", "run:research:p1", "run:planning:p1"]);
  await plugin.act("run:git:p1");
  assert.deepEqual(plugin.calls.at(-1), ["agent_desk.create_repository", { project: "p1", commit: [], left_out: [], digest: "d0" }]);
  assert.ok(texts((await plugin.render(RUNS)).page).some((line) => line.startsWith("Couldn't make the first commit.")));
});

const home = (extra = {}) => ({
  "projects.cards": ok({ cards: [{ id: "p1", name: "atlas", folder: "atlas" }, { id: "p2", name: "beta", folder: "beta" }], more: false }),
  "agent_desk.counts": ok({ items: [{ project: "p1", running: 2 }] }),
  "questions.counts": ok({ counts: [{ project: "p2", pending: 1 }], next: null }),
  "projects.found": ok({ folders: ["atlas", "beta"], more: false, readable: true }),
  "projects.home": ok({ set: true, readable: true, unfinished: false }),
  "workflow.recovery": ok({ runs: [] }),
  ...extra,
});
const under = (page, at) => [page.nodes[at].component.text ?? [], ...(page.nodes[at].children ?? []).map((child) => under(page, child))].flat();
const cardTexts = (page) => page.nodes.flatMap((node, at) => (node.component.kind === "card" ? [under(page, at)] : []));

test("a card says what runs in its project with the sidebar's own counts", async () => {
  const plugin = await loadPlugin("projects-ui", home());
  const { desktop, tui } = await plugin.renderBoth({ page: "projects" });
  for (const shown of [desktop.page, tui.page]) {
    const [atlas, beta] = cardTexts(shown);
    assert.deepEqual(atlas, ["atlas", "2", "agents working", "Open project"]);
    assert.deepEqual(beta, ["beta", "No agents working", "1", "question", "Open project"]);
  }
  const sidebar = await (await loadPlugin("projects-ui", home())).render({ page: "nav" });
  for (const words of ["2", "agents working", "1", "question"]) assert.ok(texts(sidebar.page).includes(words), words);
});

test("a card says nothing about agents when the count is refused", async () => {
  const plugin = await loadPlugin("projects-ui", home({ "agent_desk.counts": refused() }));
  const [atlas] = cardTexts((await plugin.render({ page: "projects" })).page);
  assert.deepEqual(atlas, ["atlas", "Open project"]);
});

test("a project whose folder is gone still has a card that says so", async () => {
  const gone = await loadPlugin("projects-ui", home({ "projects.found": ok({ folders: ["atlas"], more: false, readable: true }) }));
  const [atlas, beta] = cardTexts((await gone.render({ page: "projects" })).page);
  assert.ok(!atlas.includes("Folder missing"));
  assert.ok(beta.includes("Folder missing"));
  for (const unsure of [
    { "projects.found": refused() },
    { "projects.found": ok({ folders: [], more: false, readable: false }) },
    { "projects.found": ok({ folders: [], more: false, readable: true }), "projects.home": ok({ set: true, readable: true, unfinished: true }) },
  ]) {
    const plugin = await loadPlugin("projects-ui", home(unsure));
    assert.ok(!texts((await plugin.render({ page: "projects" })).page).includes("Folder missing"));
  }
});

test("Home's cards follow agents, questions and the window's focus, with New project the one main button", async () => {
  const plugin = await loadPlugin("projects-ui", home({ "projects.cards": ok({ cards: [], more: false }) }));
  const shown = await plugin.render({ page: "projects" });
  for (const kind of ["projects.ProjectsChanged", "agent_desk.AgentsChanged", "questions.QuestionAsked", "window.Focused"]) assert.ok(shown.kinds.includes(kind), kind);
  const primary = shown.page.nodes.filter((node) => node.component.look === "primary");
  assert.deepEqual(primary.map((node) => node.component.label), ["New project"]);
});

test("Clone from GitHub loads the list and opens its page in one press", async () => {
  for (const all of [[], projects(1)]) {
    const plugin = await loadPlugin("projects-ui", { ...served(all), "github.repos_load": ok(null) });
    const before = await plugin.render({ page: "projects" });
    assert.ok(texts(before.page).includes("Clone from GitHub"));
    assert.equal(before.go, undefined);
    await plugin.act("clone:open");
    assert.deepEqual(plugin.calls.at(-1), ["github.repos_load", { page: 1 }]);
    assert.equal((await plugin.render({ page: "projects" })).go, "go:clone");
    await plugin.act("retry");
    assert.equal((await plugin.render({ page: "projects" })).go, undefined);
  }
});

test("Clone from GitHub opens its page when nothing could be read, so the page says why", async () => {
  const plugin = await loadPlugin("projects-ui", { ...served([]), "github.repos_load": refused("github_not_signed_in") });
  await plugin.act("clone:open");
  assert.equal((await plugin.render({ page: "projects" })).go, "go:clone");
});

const sent = (plugin, name) => plugin.calls.filter(([capability]) => capability === name).map(([, input]) => input);
const kinds = (page, kind) => page.nodes.map((node) => node.component).filter((one) => one.kind === kind);
const said = (page) => texts(page).join("\n");

test("New project publishes on GitHub unless turned off, private unless made public", async () => {
  const plugin = await loadPlugin("projects-ui", creation());
  await plugin.act("new:open");
  assert.equal(sent(plugin, "github.owners_load").length, 1);
  const { page } = await plugin.render({ page: "projects" });
  const publish = kinds(page, "switch").find((one) => one.id === "publish");
  assert.equal(publish.on, true);
  const [seen] = kinds(page, "segmented");
  assert.equal(seen.choices[seen.selected].value, "private");
  for (const id of ["publish", "repo-owner", "repo-name", "repo-description", "repo-visibility", "repo-docs"]) {
    assert.ok(form(page).submit.inputs.includes(id), id);
  }
});

test("Create publishes the new project under the plan of the form and opens its card", async () => {
  const { plugin, drawn } = await opened({}, {
    ...FILLED, publish: "true", "repo-owner": "acme", "repo-name": "", "repo-description": "A site",
    "repo-visibility": "public", "repo-docs": "true",
  });
  assert.deepEqual(sent(plugin, "github.publish_start"), [{
    project: "site-1", plan: { owner: "acme", name: "site", description: "A site", is_private: false, docs: true },
  }]);
  assert.equal(sent(plugin, "github.prompt_load").length, 0);
  assert.equal(drawn.go, OPEN);
  assert.match(said(drawn.page), /press Publish/u);
});

test("signed out, Create waits with a sentence and makes nothing", async () => {
  const { plugin, drawn } = await opened({ "github.status": github("signed_out") }, { ...FILLED, publish: "true" });
  assert.match(said(drawn.page), /Sign in to GitHub, or turn publishing off\./u);
  assert.deepEqual(writes(plugin), []);
  assert.ok(actions(drawn.page).includes("go:settings:github"));
});

const publishSwitch = (page) => kinds(page, "switch").find((one) => one.id === "publish");
const SIGN_IN_LINE = "To publish this project, sign in to GitHub first.";

test("signed out, publishing starts off with a line saying how to sign in, and Create goes on", async () => {
  const plugin = await loadPlugin("projects-ui", creation({ "github.status": github("signed_out") }));
  await plugin.act("new:open");
  const { page } = await plugin.render({ page: "projects" });
  assert.equal(publishSwitch(page).on, false);
  assert.ok(texts(page).includes(SIGN_IN_LINE));
  assert.doesNotMatch(said(page), /turn publishing off/u);
  assert.ok(actions(page).includes("go:settings:github"));
  await plugin.act("new:create", { ...FILLED, publish: "false" });
  assert.deepEqual(writes(plugin), STEPS);
  assert.equal(sent(plugin, "github.publish_start").length, 0);
});

test("signing in while the form is open does not tick publishing", async () => {
  let state = "signed_out";
  const plugin = await loadPlugin("projects-ui", creation({ "github.status": () => github(state) }));
  await plugin.act("new:open");
  state = "signed_in";
  const { page } = await plugin.render({ page: "projects" });
  assert.equal(publishSwitch(page).on, false);
  assert.equal(texts(page).includes(SIGN_IN_LINE), false);
  assert.ok(form(page).submit.inputs.includes("repo-owner"));
});

test("signing out while the form is open leaves publishing as it was", async () => {
  let state = "signed_in";
  const plugin = await loadPlugin("projects-ui", creation({ "github.status": () => github(state) }));
  await plugin.act("new:open");
  state = "signed_out";
  const { page } = await plugin.render({ page: "projects" });
  assert.equal(publishSwitch(page).on, true);
});

test("with publishing off the project is looked at, so its Overview can offer it", async () => {
  const { plugin } = await opened({}, { ...FILLED, publish: "false" });
  assert.equal(sent(plugin, "github.publish_start").length, 0);
  assert.deepEqual(sent(plugin, "github.prompt_load"), [{ project: "site-1" }]);
});

test("a publish that cannot start leaves the project created and says why", async () => {
  const { drawn } = await opened({ "github.publish_start": refused("github_repo_name_invalid") }, { ...FILLED, publish: "true" });
  assert.match(said(drawn.page), /publishing wasn't started/u);
  assert.match(said(drawn.page), /letters, digits, dots, dashes and underscores/u);
  assert.equal(drawn.go, undefined, "the reason stays on screen");
  assert.ok(actions(drawn.page).includes(OPEN));
});

test("a form with GitHub off shows no publish switch and publishes nothing", async () => {
  const plugin = await loadPlugin("projects-ui", creation({ "github.status": refused("offline") }));
  await plugin.act("new:open");
  const { page } = await plugin.render({ page: "projects" });
  assert.ok(!kinds(page, "switch").some((one) => one.id === "publish"));
});
