import assert from "node:assert/strict";
import test from "node:test";
import { actions, loadPlugin, ok, refused, texts } from "./fake-host.mjs";

const running = {
  "agent_desk.counts": ok({ items: [{ project: "p1", running: 1 }, { project: "p2", running: 0 }], places: [{ project: "p1", running: 2 }], more: false }),
  "agent_desk.list": ok({
    items: [
      { id: "ag-7", project: "p1", harness: "codex", task: "Fix the totals\nand more", state: "running", branch: "b", base: "b", target: "main", terminal: true, started_ms: "0" },
      { id: "ag-8", project: "p1", harness: "codex", task: "Old", state: "stopped", branch: "b", base: "b", target: "main", terminal: true, started_ms: "0" },
    ],
    more: false,
  }),
};
const project = { page: "goto", target: { kind: "project", id: "p1" } };

test("the page lists the running agents, and files only for two or more typed characters", async () => {
  const plugin = await loadPlugin("projects-ui", { ...running, "project_policy.files": ok({ paths: ["src/totals.rs"], more: true, left_out: 0 }) });
  let page = (await plugin.render(project)).page;
  assert.deepEqual(actions(page), ["open:agent:p1:ag-7"]);
  assert.ok(texts(page).includes("Fix the totals"));
  await plugin.act("find", { "find.query": "t" });
  await plugin.render(project);
  assert.ok(!plugin.calls.some(([verb]) => verb === "project_policy.files"));
  await plugin.act("find", { "find.query": "to" });
  page = (await plugin.render(project)).page;
  assert.deepEqual(plugin.calls.findLast(([verb]) => verb === "project_policy.files"), ["project_policy.files", { project: "p1", query: "to" }]);
  assert.deepEqual(actions(page), ["open:agent:p1:ag-7", "open:file:0"]);
  assert.ok(texts(page).includes("src/totals.rs"));
  assert.ok(texts(page).some((each) => each.startsWith("More files match")));
});

test("a refused read leaves the page empty and drawn", async () => {
  const plugin = await loadPlugin("projects-ui", { "agent_desk.counts": refused(), "project_policy.files": refused() });
  await plugin.act("find", { "find.query": "to" });
  assert.deepEqual(actions((await plugin.render(project)).page), []);
});

test("the Agents page takes a file from Go to after what was typed for the task", async () => {
  const plugin = await loadPlugin("agents-ui", {
    "agent_desk.repository": ok({ state: "ready", files: 0, commit: [], left_out: [], digest: "" }),
    "harness.list": ok([{ id: "claude-code", name: "claude-code", path: "/bin/claude", version: null, chosen: false }]),
    "model.pick": ok({ account: "1", model: "" }),
    "model.accounts": ok({ items: [{ id: "1", provider: "claude", label: "C", limited: false, five_hour: null, weekly: null, signed_in: true }], more: false }),
    "model.pools": ok({ pools: [] }),
    "model.project_usage": ok({ rows: [], more: false }),
    "agent_desk.list": ok({ items: [], more: false }),
    "agent_desk.finished": ok({ items: [], more: false }),
    "agent_desk.leftovers": ok({ items: [], more: false }),
    "agent_desk.counts": ok({ items: [], places: [], more: false }),
    "questions.list": ok({ items: [], next: null }),
  });
  const agentsPage = { page: "agents", target: { kind: "project", id: "p1" } };
  await plugin.render(agentsPage);
  await plugin.act("tag:given", { path: "src/a.rs", typed: "Read" });
  const page = (await plugin.render(agentsPage)).page;
  assert.equal(page.nodes.find((node) => node.component.id === "task.turn1").component.value, "Read @src/a.rs ");
  await plugin.act("tag:given", { path: "a b\nc", typed: "" });
  const after = (await plugin.render(agentsPage)).page;
  assert.equal(after.nodes.find((node) => node.component.id === "task.turn1").component.value, "Read @src/a.rs ");
});

test("Go to says that files were left out", async () => {
  const plugin = await loadPlugin("projects-ui", { ...running, "project_policy.files": ok({ paths: ["a.rs"], more: false, left_out: 1 }) });
  await plugin.render(project);
  await plugin.act("find", { "find.query": "rs" });
  const page = (await plugin.render(project)).page;
  assert.ok(texts(page).includes("1 file is left out: its name has a quote mark, a line break or a character that does not show, or is too long."));
});
