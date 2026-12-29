import assert from "node:assert/strict";
import test from "node:test";
import { actions, loadPlugin, ok, refused, texts } from "./fake-host.mjs";

const target = { kind: "project", id: "p1" };
const agent = (id, over = {}) => ({
  id, project: "p1", harness: "claude-code", task: `Task of ${id}`, state: "running", branch: `agent/${id}`, base: "b",
  target: "main", terminal: false, started_ms: "0", ...over,
});
const harness = { id: "claude-code", name: "claude-code", path: "/bin/claude", version: null, chosen: false };
const account = { id: "1", provider: "claude", label: "Claude 1", limited: false, five_hour: null, weekly: null, signed_in: true };
const only = (...items) => ok({ items, more: false });
const fixtures = (agents, files, over = {}) => ({
  "agent_desk.repository": ok({ state: "ready", files: 0, commit: [], left_out: [], digest: "" }),
  "harness.list": ok([harness]),
  "model.pick": ok({ account: "1", model: "" }),
  "model.accounts": only(account),
  "model.pools": ok({ pools: [] }),
  "model.project_usage": ok({ rows: [], more: false }),
  "agent_desk.list": only(...agents),
  "agent_desk.finished": only(),
  "agent_desk.leftovers": only(),
  "agent_desk.counts": ok({ items: [], places: [], more: false }),
  "agent_desk.given": ok({ chunks: [], more: false, unsent: false }),
  "agent_desk.output": ok({ data: "", next: "0", ended: false, dropped: "0" }),
  "questions.list": ok({ items: [], next: null }),
  "project_policy.files": files,
  ...over,
});
const draw = async (plugin, client = "desktop") => (await plugin.render({ client, page: "agents", target })).page;
const component = (page, id) => page.nodes.map((node) => node.component).find((each) => each.id === id);
const fieldIds = (page) => page.nodes.map((node) => node.component).filter((each) => each.kind === "field").map((each) => each.id);
const tags = (page) => actions(page).filter((id) => id.startsWith("tag:"));
const two = ok({ paths: ["src/main.rs", "docs/main.md"], more: false, left_out: 0 });

async function found(plugin, query = "main") {
  await draw(plugin);
  await plugin.act("find", { "find.query": query });
  return draw(plugin);
}

test("Find asks for the project's files and lists them by name", async () => {
  const plugin = await loadPlugin("agents-ui", fixtures([], two));
  const before = await draw(plugin);
  assert.ok(fieldIds(before).includes("find.query"));
  assert.deepEqual(tags(before), []);
  assert.ok(!plugin.calls.some(([verb]) => verb === "project_policy.files"), "nothing is listed before Find");
  const page = await found(plugin);
  assert.deepEqual(plugin.calls.filter(([verb]) => verb === "project_policy.files").at(-1),
    ["project_policy.files", { project: "p1", query: "main" }]);
  for (const path of ["src/main.rs", "docs/main.md"]) assert.ok(texts(page).includes(path), path);
  assert.equal(component(page, "find.query").value, "main");
});

test("a press puts the file's tag after what was typed for the task, and nothing is started", async () => {
  const plugin = await loadPlugin("agents-ui", fixtures([], two));
  const page = await found(plugin);
  const [first, second] = tags(page).filter((id) => id.startsWith("tag:task:"));
  await plugin.act(first, { "task.turn0": "Read" });
  let drawn = await draw(plugin);
  assert.equal(component(drawn, "task.turn1").value, "Read @src/main.rs ");
  await plugin.act(second, { "task.turn1": "Read @src/main.rs and\n" });
  drawn = await draw(plugin);
  assert.equal(component(drawn, "task.turn2").value, "Read @src/main.rs and\n@docs/main.md ");
  assert.ok(!plugin.calls.some(([verb]) => verb === "agent_desk.open" || verb === "agent_desk.start"));
});

test("a press from an earlier list adds nothing", async () => {
  let paths = ["a.rs"];
  const plugin = await loadPlugin("agents-ui", fixtures([], () => ok({ paths, more: false, left_out: 0 })));
  const old = tags(await found(plugin))[0];
  paths = ["b.rs"];
  await found(plugin);
  await plugin.act(old, { "task.turn0": "x" });
  assert.ok(fieldIds(await draw(plugin)).includes("task.turn0"));
});

test("an agent with no screen takes the tag in its message", async () => {
  const plugin = await loadPlugin("agents-ui", fixtures([agent("ag-1")], two));
  await draw(plugin);
  await plugin.act("pick:ag-1");
  const page = await found(plugin);
  const press = tags(page).find((id) => id.startsWith("tag:message:"));
  await plugin.act(press, { "message.ag-1.turn0": "See" });
  assert.equal(component(await draw(plugin), "message.ag-1.turn1").value, "See @src/main.rs ");
});

test("a terminal agent's message button follows the file's name, for the window to type into its box", async () => {
  const plugin = await loadPlugin("agents-ui", fixtures([agent("ag-1", { terminal: true })], two));
  await draw(plugin);
  await plugin.act("pick:ag-1");
  const page = await found(plugin);
  const press = tags(page).find((id) => id.startsWith("tag:terminal:"));
  assert.match(press, /^tag:terminal:[0-9]{1,9}:[0-9]{1,3}$/u);
  const at = page.nodes.findIndex((node) => node.component.action?.id === press);
  const row = page.nodes.find((node) => node.children?.includes(at));
  const before = page.nodes[row.children[row.children.indexOf(at) - 1]];
  assert.equal(before.component.text, "src/main.rs");
});

test("a cut list says so, an empty one too, and a refusal is said in words", async () => {
  let reply = ok({ paths: ["a.rs"], more: true, left_out: 0 });
  const plugin = await loadPlugin("agents-ui", fixtures([], () => reply));
  assert.ok(texts(await found(plugin, "a")).some((each) => each.includes("More files match")));
  reply = ok({ paths: [], more: false, left_out: 0 });
  assert.ok(texts(await found(plugin, "zz")).includes("No file matches."));
  reply = { refused: { kind: "rejected", code: "project_files_no_git" } };
  assert.ok(texts(await found(plugin, "a")).includes("Files can be found once the project has a first commit."));
  reply = refused("offline");
  const page = await found(plugin, "a");
  assert.ok(!texts(page).some((each) => each.includes("project_files")));
});

test("only the first twenty files are listed, and the rest are said to be there", async () => {
  const many = ok({ paths: Array.from({ length: 30 }, (_, at) => `f${at}.rs`), more: false });
  const plugin = await loadPlugin("agents-ui", fixtures([], many));
  const page = await found(plugin, "f");
  assert.equal(tags(page).filter((id) => id.startsWith("tag:task:")).length, 20);
  assert.ok(texts(page).some((each) => each.includes("More files match")));
});

test("a name with spaces is tagged between quotes, and names left out are said with why", async () => {
  const plugin = await loadPlugin("agents-ui", fixtures([], ok({ paths: ["to do.md"], more: false, left_out: 2 })));
  const page = await found(plugin, "do");
  assert.ok(texts(page).includes("2 files are left out: their names have a quote mark, a line break or a character that does not show, or are too long."));
  const id = tags(page).find((each) => each.startsWith("tag:task:"));
  const task = fieldIds(page).find((each) => each.startsWith("task."));
  await plugin.act(id, { [task]: "read" });
  const after = await draw(plugin);
  assert.equal(component(after, fieldIds(after).find((each) => each.startsWith("task."))).value, 'read @"to do.md" ');
});
