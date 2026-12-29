import assert from "node:assert/strict";
import test from "node:test";
import { actions, loadPlugin, ok, refused, texts } from "./fake-host.mjs";

const target = { kind: "project", id: "p1" };
const READING = refused("agents_changes_reading");
const agent = (id, state) => ({
  id, project: "p1", harness: "claude-code", task: `Task of ${id}`, state, branch: `agent/${id}`, base: "b", target: "main", terminal: false, started_ms: "0",
});
const listed = (parts) => ok({
  files: parts.map((part, at) => ({ path: `src/f${at}.rs`, status: "modified", part })), total: parts.length, cut: false,
});
const lines = (at, over = {}) => ok({
  files: [{
    old_path: `src/f${at}.rs`, new_path: `src/f${at}.rs`, status: "modified", old_mode: 0o100644, new_mode: 0o100644, similarity: null, binary: false, hunks: 1,
  }],
  total: 2, cut: false, tree: "a".repeat(40), pages: 4, continued: false,
  lines: Buffer.from(`@.@@ -1,1 +1,1 @@\n-.old ${at}\n+.new ${at}\n`).toString("base64"), ...over,
});
const host = (over) => ({ "agent_desk.list": ok({ items: [agent("ag-1", "stopped")], more: false }), ...over });
const render = (plugin) => plugin.render({ page: "changes", target });
const ticks = (reply) => reply.kinds.includes("clock.Tick");
const sent = (plugin, verb) => plugin.calls.filter(([name]) => name === `agent_desk.${verb}`).map(([, input]) => input);
const WAIT = "Reading the changes...";

test("a change that takes long to read says so, looks again and is no error", async () => {
  let stage = 0;
  const plugin = await loadPlugin("changes-ui", host({
    "agent_desk.changes": () => [READING, listed([null, null]), listed([0, 2])][stage],
    "agent_desk.diff": ({ after }) => (stage === 2 ? lines(after) : READING),
  }));
  const first = await render(plugin);
  assert.ok(texts(first.page).includes(WAIT));
  assert.ok(!texts(first.page).includes("No changes yet"));
  assert.equal(ticks(first), true);
  stage = 1;
  const files = await render(plugin);
  assert.ok(texts(files.page).includes("src/f1.rs"), "the files show before their lines");
  assert.ok(texts(files.page).includes(WAIT));
  assert.ok(!actions(files.page).some((action) => /^(accept|discard|update|retry):/u.test(action)), actions(files.page).join(" "));
  assert.equal(ticks(files), true);
  stage = 2;
  const whole = await render(plugin);
  assert.ok(texts(whole.page).includes("new 0"));
  assert.ok(!texts(whole.page).includes(WAIT));
  assert.ok(actions(whole.page).includes("accept:ag-1"));
  assert.equal(ticks(whole), false);
});

test("a file of the list opens its lines, also the one the next part starts with", async () => {
  const plugin = await loadPlugin("changes-ui", host({
    "agent_desk.changes": listed([0, 1, 3]), "agent_desk.diff": ({ after }) => lines(after === 3 ? 2 : after),
  }));
  const { desktop, tui } = await plugin.renderBoth({ page: "changes", target });
  for (const { page } of [desktop, tui]) {
    const offered = actions(page);
    assert.ok(["file:0", "file:1", "file:3", "part:1"].every((id) => offered.includes(id)), offered.join(" "));
  }
  await plugin.act("file:3");
  assert.ok(texts((await render(plugin)).page).includes("new 2"));
});

test("newer changes are looked for by reading the change anew, never a kept part", async () => {
  let tree = "a".repeat(40);
  const plugin = await loadPlugin("changes-ui", host({
    "agent_desk.changes": listed([0, 2]),
    "agent_desk.diff": ({ after }) => lines(after, { tree: after === 0 ? tree : "a".repeat(40) }),
  }));
  await render(plugin);
  await plugin.act("part:2");
  await render(plugin);
  tree = "b".repeat(40);
  assert.ok(texts((await render(plugin)).page).includes("Newer changes are waiting"));
});

test("a look for newer changes that takes long keeps the lines on screen and looks again", async () => {
  let slow = false;
  const plugin = await loadPlugin("changes-ui", host({
    "agent_desk.changes": listed([0, 2]), "agent_desk.diff": ({ after }) => (slow ? READING : lines(after)),
  }));
  await render(plugin);
  slow = true;
  const kept = await render(plugin);
  assert.ok(texts(kept.page).includes("new 0"));
  assert.ok(!texts(kept.page).includes("Newer changes are waiting"));
  assert.equal(ticks(kept), true);
});

test("the sets are read at once, and one still being read holds none of the others up", async () => {
  let open = 0;
  let most = 0;
  const plugin = await loadPlugin("changes-ui", {
    "agent_desk.list": ok({ items: [agent("ag-1", "running"), agent("ag-2", "stopped"), agent("ag-3", "stopped")], more: false }),
    "agent_desk.changes": ({ id }) => {
      open += 1;
      most = Math.max(most, open);
      queueMicrotask(() => { open -= 1; });
      return id === "ag-1" ? READING : listed([0, 2]);
    },
    "agent_desk.diff": ({ after }) => lines(after),
  });
  const first = await render(plugin);
  assert.equal(most, 3);
  assert.ok(texts(first.page).includes("Changes from Task of ag-2"));
  assert.ok(!texts(first.page).includes("Task of ag-1"));
  assert.equal(ticks(first), true);
  assert.equal(sent(plugin, "changes").filter(({ id }) => id === "ag-2").length, 1, "the list is read once");
});
