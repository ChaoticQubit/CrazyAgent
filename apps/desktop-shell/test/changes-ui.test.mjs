import assert from "node:assert/strict";
import test from "node:test";
import { actions, loadPlugin, ok, refused, texts } from "./fake-host.mjs";

const target = { kind: "project", id: "p1" };
const agent = (id, state) => ({
  id, project: "p1", harness: "claude-code", task: `Task of ${id}`, state, branch: `agent/${id}`, base: "b", target: "main",
});
const file = (at) => ({ path: `src/f${at}.rs`, status: "modified" });
const items = [agent("ag-1", "stopped"), agent("ag-2", "accepted"), agent("ag-3", "discarded"), agent("ag-4", "running")];
const fixtures = (over = {}) => ({
  "agent_desk.list": ok({ items }),
  "agent_desk.changes": ({ after }) => ok({
    files: Array.from({ length: after === 0 ? 64 : 1 }, (_, at) => file(after + at)), total: 65, cut: false,
  }),
  ...over,
});
const draw = async (plugin) => (await plugin.render({ page: "changes", target })).page;
const forms = (page) => page.nodes.filter((node) => node.component.kind === "form").map((node) => node.component.submit.id);
const offers = async (plugin, id) => {
  await plugin.act(`pick:${id}`);
  return actions(await draw(plugin)).filter((action) => action.includes(":") && !/^(pick|next|go):/u.test(action));
};

test("each set is listed and the first shows its files, on the desktop and the TUI", async () => {
  const plugin = await loadPlugin("changes-ui", fixtures());
  const { desktop, tui } = await plugin.renderBoth({ page: "changes", target });
  for (const drawn of [desktop, tui]) {
    for (const want of ["▸ Task of ag-1", "Task of ag-4", "Changes from Task of ag-1", "Modified", "src/f0.rs", "65 changed files"]) {
      assert.ok(texts(drawn.page).includes(want), want);
    }
  }
});

test("Next and Previous page the files", async () => {
  const plugin = await loadPlugin("changes-ui", fixtures());
  assert.ok(actions(await draw(plugin)).includes("next:64"));
  await plugin.act("next:64");
  assert.ok(texts(await draw(plugin)).includes("src/f64.rs"));
  await plugin.act("previous");
  assert.ok(texts(await draw(plugin)).includes("src/f0.rs"));
});

test("a set offers only what its state allows", async () => {
  const plugin = await loadPlugin("changes-ui", fixtures());
  await draw(plugin);
  assert.deepEqual(await offers(plugin, "ag-1"), ["accept:ag-1", "update:ag-1", "discard:ag-1"]);
  assert.deepEqual(await offers(plugin, "ag-2"), ["undo:ag-2"]);
  assert.deepEqual(await offers(plugin, "ag-3"), ["restore:ag-3"]);
  assert.deepEqual(await offers(plugin, "ag-4"), ["accept:ag-4", "discard:ag-4"]);
});

test("accept, discard, restore, undo and update each call their own verb", async () => {
  const unit = ok(null);
  const plugin = await loadPlugin("changes-ui", fixtures({
    "agent_desk.accept": ok({ commit: "0123456789abcdef" }), "agent_desk.discard": unit,
    "agent_desk.restore": unit, "agent_desk.undo": unit, "agent_desk.update": unit,
  }));
  await draw(plugin);
  for (const verb of ["accept", "discard", "restore", "undo", "update"]) {
    await plugin.act(`${verb}:ag-1`);
    assert.deepEqual(plugin.calls.at(-1), [`agent_desk.${verb}`, { id: "ag-1" }]);
  }
  await plugin.act("accept:ag-1");
  assert.ok(texts(await draw(plugin)).includes("Accepted as commit 01234567."));
});

test("files in the way offer a commit, which commits then accepts", async () => {
  let dirty = true;
  const plugin = await loadPlugin("changes-ui", fixtures({
    "agent_desk.accept": () => (dirty ? refused("agents_your_files_in_the_way") : ok({ commit: "abc" })),
    "agent_desk.commit_owner_files": () => {
      dirty = false;
      return ok({ commit: "def" });
    },
  }));
  await draw(plugin);
  await plugin.act("accept:ag-1");
  assert.deepEqual(forms(await draw(plugin)), ["commit:ag-1"]);
  await plugin.act("commit:ag-1", { "commit.0": " " });
  assert.ok(!plugin.calls.some(([name]) => name === "agent_desk.commit_owner_files"));
  await plugin.act("commit:ag-1", { "commit.0": "wip" });
  assert.deepEqual(plugin.calls.slice(-2), [
    ["agent_desk.commit_owner_files", { project: "p1", message: "wip" }],
    ["agent_desk.accept", { id: "ag-1" }],
  ]);
  assert.deepEqual(forms(await draw(plugin)), []);
});

test("no sets, a refused read, refused files, a refused write and no project each show", async () => {
  const none = await loadPlugin("changes-ui", { "agent_desk.list": ok({ items: [] }) });
  assert.ok(texts(await draw(none)).includes("No changes yet"));
  await none.act("refresh");
  const down = await loadPlugin("changes-ui", { "agent_desk.list": refused() });
  assert.ok(texts(await draw(down)).includes("Couldn't load changes."));
  const half = await loadPlugin("changes-ui", fixtures({
    "agent_desk.changes": refused(), "agent_desk.accept": refused("agents_accept_conflict"),
  }));
  assert.ok(texts(await draw(half)).includes("Couldn't load the changed files."));
  await half.act("accept:ag-1");
  assert.ok(texts(await draw(half)).includes("These changes conflict with your branch. Update from your branch first."));
  assert.ok(texts((await none.render({ page: "changes" })).page).includes("No project is open."));
});
