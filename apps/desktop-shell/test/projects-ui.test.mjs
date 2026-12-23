import assert from "node:assert/strict";
import test from "node:test";
import { actions, loadPlugin, ok, refused, texts } from "./fake-host.mjs";

const projects = (count) => Array.from({ length: count }, (_, at) => ({ id: `p${at + 1}`, name: `Project ${at + 1}` }));
const served = (all) => ({
  "projects.cards": ({ after, limit }) => {
    const from = after === null ? 0 : all.findIndex((card) => card.id === after) + 1;
    return ok({ cards: all.slice(from, from + limit), more: from + limit < all.length });
  },
});

test("33 projects show 32 cards and More reads after the 32nd", async () => {
  const plugin = await loadPlugin("projects-ui", served(projects(33)));
  const first = (await plugin.render({ page: "projects" })).page;
  assert.equal(first.nodes.filter((node) => node.component.kind === "card").length, 32);
  assert.ok(texts(first).includes("Project 32") && !texts(first).includes("Project 33"));
  assert.deepEqual(actions(first).slice(0, 2), ["new:open", "go:project:overview:p1"]);
  assert.ok(actions(first).includes("more:p32"));
  await plugin.act("more:p32");
  const second = (await plugin.render({ page: "projects" })).page;
  assert.deepEqual(plugin.calls.at(-1), ["projects.cards", { after: "p32", limit: 32 }]);
  assert.ok(texts(second).includes("Project 33"));
  assert.ok(actions(second).includes("first"));
});

test("a refused projects.cards falls back to projects.list, on the desktop and the TUI", async () => {
  const plugin = await loadPlugin("projects-ui", {
    "projects.cards": refused("unknown_capability"),
    "projects.list": ok({ items: [{ id: "p1", name: "a\u202eb", repository_count: 1 }], more: false }),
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

const creation = (more = {}) => ({
  ...served([]),
  "projects.home": ok({ set: true, readable: true }),
  "owner.set_projects_folder": ok({}),
  "model.pools": ok({ pools: [{ id: "pool-1", name: "Work", members: [], projects: [], strategy: null, fallback_allowed: true }] }),
  "owner.new_project_folder": ok({}),
  "projects.adopt": ({ folder }) => ok({ id: "site-1", name: folder, repository_count: 0 }),
  "projects.save_setup": ok(null),
  "model.save_pool": ok(null),
  ...more,
});
const FILLED = {
  name: " site ", about: "A site", tech: "Rust\n\n TypeScript ", "platform-website": "true",
  "research-market_research": "true", pool: "pool-1",
};
const writes = (plugin) => plugin.calls.map(([name]) => name)
  .filter((name) => name === "owner.new_project_folder" || name === "projects.adopt" || name === "projects.save_setup");

test("New project makes the folder, adds it, saves its setup and offers its Overview", async () => {
  const plugin = await loadPlugin("projects-ui", creation());
  await plugin.act("new:open");
  const { desktop, tui } = await plugin.renderBoth({ page: "projects" });
  for (const drawn of [desktop, tui]) assert.ok(texts(drawn.page).includes("New project"));
  assert.deepEqual(actions(desktop.page), ["new:create", "new:cancel"]);
  await plugin.act("new:create", FILLED);
  assert.deepEqual(writes(plugin), ["owner.new_project_folder", "projects.adopt", "projects.save_setup"]);
  assert.deepEqual(plugin.calls.find(([name]) => name === "projects.save_setup"), ["projects.save_setup", { project: "site-1", setup: {
    about: "A site", tech_stack: ["Rust", "TypeScript"], platforms: ["website"],
    research: ["market_research"], pool: "pool-1",
  } }]);
  assert.deepEqual(plugin.calls.find(([name]) => name === "model.save_pool")[1].pool.projects, ["site-1"], "the chosen pool takes the project");
  const done = (await plugin.render({ page: "projects" })).page;
  assert.ok(texts(done).includes("Created site"));
  assert.deepEqual(actions(done), ["go:project:overview:site-1", "new:cancel"]);
});

test("a create that failed after the folder goes on without making it again", async () => {
  let saves = 0;
  const plugin = await loadPlugin("projects-ui", creation({
    "projects.save_setup": () => (saves++ === 0 ? refused("tech_stack_too_long") : ok(null)),
  }));
  await plugin.act("new:open");
  await plugin.act("new:create", FILLED);
  assert.ok(texts((await plugin.render({ page: "projects" })).page).includes("Pick at most 32 tech stack items."));
  await plugin.act("new:create", FILLED);
  assert.deepEqual(writes(plugin), [
    "owner.new_project_folder", "projects.adopt", "projects.save_setup", "projects.adopt", "projects.save_setup",
  ]);
});

test("a declined sheet and a taken name add nothing", async () => {
  for (const code of ["owner_declined", "home_folder_exists"]) {
    const plugin = await loadPlugin("projects-ui", creation({ "owner.new_project_folder": refused(code) }));
    await plugin.act("new:open");
    await plugin.act("new:create", FILLED);
    assert.deepEqual(writes(plugin), ["owner.new_project_folder"]);
    const lines = texts((await plugin.render({ page: "projects" })).page);
    assert.equal(lines.some((line) => line.startsWith("Your projects folder already has")), code === "home_folder_exists");
  }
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
const workflows = (more = {}) => ({
  "workflow.runs": ok({ runs: [{ run: "1", gaps: 0 }, { run: "2", gaps: 0 }, { run: "3", gaps: 0 }], more: false }),
  "workflow.status": ({ run }) => ok(view(run, run === "2" ? "other" : "p1", run === "3" ? "planning" : "research", run === "3" ? "x" : null)),
  "workflow.recovery": ok({ runs: [] }),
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
    assert.deepEqual(actions(drawn.page), []);
  }
  const failed = await loadPlugin("projects-ui", workflows({
    "workflow.recovery": ok({ runs: [{ run: "1", project: "p1", workflow: "research", block: "researcher", reason: "agent_failed", retry: true }] }),
  }));
  const lines = texts((await failed.render(RUNS)).page);
  assert.ok(lines.includes("Failed") && lines.includes("agent_failed") && !lines.includes("Running"));
});

test("with no open run the section is empty, and a refused read says so", async () => {
  const none = await loadPlugin("projects-ui", workflows({ "workflow.runs": ok({ runs: [], more: false }) }));
  assert.equal((await none.render(RUNS)).page.nodes.length, 1);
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
  ]);
});
