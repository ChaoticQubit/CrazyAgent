import assert from "node:assert/strict";
import test from "node:test";
import { actions, loadPlugin, ok, refused, texts } from "./fake-host.mjs";

const AT = { page: "settings", target: { kind: "project", id: "p1" } };
const listed = (name) => ok({ items: [{ id: "p1", name, repository_count: 1 }], more: false });

const open = (fixtures = {}) => loadPlugin("project-ui", {
  "projects.list": listed("Alpha"),
  "projects.setup": ok({ about: "", tech_stack: [], platforms: [], research: [], pool: null }),
  "projects.rename": ok(null),
  "project_policy.placed_outside": ok(false),
  "project_policy.move_state": ok(null),
  "agent_desk.landing": ok({ branch: null, mode: "squash" }), "agent_desk.graph": ok({ state: "waiting", built_ms: null, commit: null, reason: null }),
  ...fixtures,
});
const page = async (plugin) => (await plugin.renderBoth(AT)).desktop.page;
const field = (drawn) => drawn.nodes.map((node) => node.component).find((one) => one.id === "project-name");
const renames = (plugin) => plugin.calls.filter(([name]) => name === "projects.rename");

test("General shows the project's name with a Rename button and says the folder keeps its name", async () => {
  const plugin = await open();
  const drawn = await page(plugin);
  assert.equal(field(drawn).value, "Alpha");
  assert.ok(actions(drawn).includes("rename"));
  assert.ok(texts(drawn).includes("The project's folder keeps its name."));
});

test("Rename sends the typed name for this project", async () => {
  const plugin = await open();
  await page(plugin);
  await plugin.act("rename", { "project-name": "  Web shop " });
  assert.deepEqual(renames(plugin), [["projects.rename", { project: "p1", name: "Web shop" }]]);
});

test("a refused name is said in the owner's words", async () => {
  const plugin = await open({ "projects.rename": refused("projects_name_invalid") });
  await page(plugin);
  await plugin.act("rename", { "project-name": "x" });
  assert.ok(texts(await page(plugin)).includes("A name is 1 to 100 characters on one line."));
});

test("a refused name stays with its own project", async () => {
  const items = [{ id: "p1", name: "Alpha", repository_count: 1 }, { id: "p2", name: "Beta", repository_count: 1 }];
  const plugin = await open({ "projects.list": ok({ items, more: false }), "projects.rename": refused("projects_name_invalid") });
  await page(plugin);
  await plugin.act("rename", { "project-name": "x" });
  const other = (await plugin.renderBoth({ page: "settings", target: { kind: "project", id: "p2" } })).desktop.page;
  assert.ok(!texts(other).includes("A name is 1 to 100 characters on one line."));
});
