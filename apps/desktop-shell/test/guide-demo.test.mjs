import assert from "node:assert/strict";
import { test } from "node:test";
import { actions, loadPlugin, ok, refused, texts } from "./fake-host.mjs";

const OFFER = { page: "offer" };
const DEMO = { id: "crazyagent-demo-1", name: "CrazyAgent demo", repository_count: 0 };
const GOAL = "This is the CrazyAgent demo: a small web page for a bakery (index.html, style.css, app.js, test/app.test.js). Add a dark mode switch to the page: a button in the header that switches between light and dark colors and remembers the choice. Add a test for it beside test/app.test.js and keep every test passing with node --test. Use plain HTML, CSS and JavaScript only: add no dependencies, no package files and no downloads. Ask me which theme the page starts in; until I answer, it starts light.";
const agentIn = (state) => ({ id: "a1", project: DEMO.id, harness: "codex", task: GOAL, state, branch: "b", base: "c", target: "main", terminal: true, started_ms: "1", session: false });
const pool = { id: "pool-1", name: "Main", members: ["1"], projects: [], strategy: null, fallback_allowed: false };
const account = { id: "1", provider: "chatgpt", label: "Main", limited: false, signed_in: true, five_hour: null, weekly: null };
const harness = (id, path = `/bin/${id}`) => ({ id, name: id, path, version: null, chosen: false });

async function open(change = {}) {
  const state = { projects: [], demo: change.projects?.[0]?.id ?? null, pools: [pool], repository: "no_commit", ...change };
  const plugin = await loadPlugin("guide-ui", {
    "projects.list": () => ok({ items: state.projects, more: false }),
    "settings.guide": () => ok({ hidden: false, project: true, agent: false, question: false, accepted: false, demo: state.demo }),
    "model.pools": () => ok({ pools: state.pools }),
    "model.accounts": ok({ items: [account], more: false }),
    "model.save_pool": ok(null),
    "harness.list": ok([harness("claude-code"), harness("codex")]),
    "owner.new_demo_folder": ok({}),
    "projects.adopt": () => {
      state.projects = [DEMO];
      state.demo = state.made ?? DEMO.id;
      return ok(DEMO);
    },
    "projects.save_setup": ok(null),
    "agent_desk.repository": () => ok({ state: state.repository, commit: ["README.md"], left_out: [], digest: "d", files: 1 }),
    "agent_desk.create_repository": () => {
      state.repository = "ready";
      return ok({ done: true });
    },
    "agent_desk.open": () => (state.started = true) && ok(agentIn("running")),
    "agent_desk.list": () => ok({ items: state.started ? [agentIn("running")] : [], more: false }),
    "agent_desk.finished": ok({ items: [], more: false }),
    ...state.fixtures,
  });
  const draw = async (input = OFFER) => (await plugin.render(input)).page;
  const writes = () => plugin.calls.map(([name]) => name).filter((name) => /owner|adopt|save|create|open|start/u.test(name));
  return { plugin, state, draw, writes };
}

test("with no pool picked Create does nothing", async () => {
  const { plugin, draw, writes } = await open();
  assert.deepEqual(actions(await draw()), ["demo:open"]);
  await plugin.act("demo:open");
  assert.deepEqual(actions(await draw()), ["demo:create", "demo:cancel"]);
  await plugin.act("demo:create", { "demo-pool": "none" });
  assert.deepEqual(writes(), []);
});

test("with a pool the calls run in order and start one agent with the goal", async () => {
  const { plugin, draw, writes } = await open();
  await draw();
  await plugin.act("demo:open");
  await plugin.act("demo:create", { "demo-pool": "pool-1" });
  assert.deepEqual(writes(), [
    "owner.new_demo_folder", "projects.adopt", "model.save_pool", "projects.save_setup", "agent_desk.create_repository", "agent_desk.open",
  ]);
  assert.deepEqual(plugin.calls.find(([name]) => name === "agent_desk.open")[1], { project: DEMO.id, harness: "codex", task: GOAL });
  const page = await draw();
  assert.ok(texts(page).includes("The demo's agent is running. Open it to follow the guide."));
  assert.deepEqual(actions(page), [`go:project:agents:${DEMO.id}`]);
});

test("a refused step shows its sentence, and the next Create goes on without a second folder", async () => {
  const { plugin, state, draw, writes } = await open({ fixtures: { "projects.save_setup": () => (state.failing ? refused("projects_setup_invalid") : ok(null)) } });
  state.failing = true;
  await plugin.act("demo:open");
  await plugin.act("demo:create", { "demo-pool": "pool-1" });
  assert.ok(texts(await draw()).includes("Couldn't save the demo's setup. (projects_setup_invalid)"));
  assert.ok(!writes().includes("agent_desk.open"));
  state.failing = false;
  await plugin.act("demo:create", { "demo-pool": "pool-1" });
  assert.equal(writes().filter((name) => name === "owner.new_demo_folder").length, 1);
  assert.equal(writes().at(-1), "agent_desk.open");
});

test("a taken folder name says so", async () => {
  const { plugin, draw, writes } = await open({ fixtures: { "owner.new_demo_folder": refused("home_folder_exists") } });
  await plugin.act("demo:open");
  await plugin.act("demo:create", { "demo-pool": "pool-1" });
  assert.ok(texts(await draw()).includes("Your projects folder already holds a project or folder named CrazyAgent demo. Rename or move it, then try again."));
  assert.deepEqual(writes(), ["owner.new_demo_folder"]);
});

test("the guide shows on the demo project only and ticks what happened", async () => {
  const fixtures = {
    "agent_desk.list": ok({ items: [agentIn("running")], more: false }),
    "agent_desk.finished": ok({ items: [], more: false }),
    "questions.list": ok({ items: [], next: null }),
  };
  const { draw } = await open({ projects: [DEMO], fixtures });
  const page = await draw({ page: "demo", target: { kind: "project", id: DEMO.id } });
  assert.deepEqual(actions(page), [`go:project:questions:${DEMO.id}`, `go:project:changes:${DEMO.id}`, `go:project:settings-remove:${DEMO.id}`]);
  assert.equal(texts(page).filter((one) => one === "Done").length, 1);
  assert.ok(!texts(await draw({ page: "demo", target: { kind: "project", id: "other" } })).includes("Demo guide"));
});

test("a demo project with no agent yet is finished from Home without a second folder", async () => {
  const none = ok({ items: [], more: false });
  const { plugin, draw, writes } = await open({ projects: [DEMO], fixtures: { "agent_desk.list": none, "agent_desk.finished": none } });
  assert.deepEqual(actions(await draw()), ["demo:open"]);
  await plugin.act("demo:open");
  await plugin.act("demo:create", { "demo-pool": "pool-1" });
  assert.ok(!writes().includes("owner.new_demo_folder"));
  assert.equal(writes().at(-1), "agent_desk.open");
});

test("a project of the demo's name that the app did not make is not the demo", async () => {
  const mine = { ...DEMO, id: "mine" };
  const agent = { "agent_desk.list": ok({ items: [agentIn("running")], more: false }), "agent_desk.finished": ok({ items: [], more: false }) };
  const { plugin, draw, writes } = await open({ projects: [mine], demo: null, fixtures: { ...agent, "owner.new_demo_folder": refused("home_folder_exists") } });
  assert.deepEqual(actions(await draw()), ["demo:open"], "it is offered no way in as the demo");
  assert.ok(!texts(await draw({ page: "demo", target: { kind: "project", id: "mine" } })).includes("Demo guide"));
  await plugin.act("demo:open");
  await plugin.act("demo:create", { "demo-pool": "pool-1" });
  assert.deepEqual(writes(), ["owner.new_demo_folder"], "nothing is set up and no agent starts in it");
});

test("a project the app's folder is not in is given nothing, even when it was just added", async () => {
  const { plugin, draw, writes } = await open({ made: "another" });
  await plugin.act("demo:open");
  await plugin.act("demo:create", { "demo-pool": "pool-1" });
  assert.deepEqual(writes(), ["owner.new_demo_folder", "projects.adopt"]);
  assert.ok(texts(await draw()).includes("Your projects folder already holds a project or folder named CrazyAgent demo. Rename or move it, then try again."));
});

test("the card says the agent is running only while one is", async () => {
  const agents = { state: "running" };
  const fixtures = {
    "agent_desk.list": () => ok({ items: [agentIn(agents.state)], more: false }),
    "agent_desk.finished": ok({ items: [], more: false }),
  };
  const { plugin, draw } = await open({ fixtures });
  await plugin.act("demo:open");
  await plugin.act("demo:create", { "demo-pool": "pool-1" });
  assert.ok(texts(await draw()).includes("The demo's agent is running. Open it to follow the guide."));
  agents.state = "stopped";
  assert.ok(texts(await draw()).includes("Your demo project is ready. Open it to follow the guide."));
});
