import assert from "node:assert/strict";
import test from "node:test";
import { actions, loadPlugin, ok, refused, texts } from "./fake-host.mjs";

const target = { kind: "project", id: "p1" };
const agent = (id, state) => ({
  id, project: "p1", harness: "claude-code", task: `Task of ${id}`, state, branch: `agent/${id}`, base: "b", target: "main", terminal: false, started_ms: "0",
});
const file = (at) => ({ path: `src/f${at}.rs`, status: "modified" });
const items = [agent("ag-1", "stopped"), agent("ag-2", "accepted"), agent("ag-3", "discarded"), agent("ag-4", "running")];
const rows = (...lines) => Buffer.from(lines.map((line) => `${line}\n`).join("")).toString("base64");
const changed = (over = {}) => ({
  old_path: "src/f0.rs", new_path: "src/f0.rs", status: "modified", old_mode: 0o100644, new_mode: 0o100644,
  similarity: null, binary: false, hunks: 1, ...over,
});
const part = (over = {}) => ({
  files: [changed()], total: 2, cut: false, tree: "a".repeat(40), pages: 3, continued: false,
  lines: rows("@.@@ -1,1 +1,1 @@", "-.old", "+.new"), ...over,
});
const diffs = (page) => page.nodes.filter((node) => node.component.kind === "diff").map((node) => node.component);
const fixtures = (over = {}) => ({
  "agent_desk.list": ok({ items, more: false }),
  "agent_desk.diff": ok(part()),
  "agent_desk.changes": ({ after }) => ok({
    files: Array.from({ length: after === 0 ? 64 : 1 }, (_, at) => file(after + at)), total: 65, cut: false,
  }),
  ...over,
});
const draw = async (plugin) => (await plugin.render({ page: "changes", target })).page;
const forms = (page) => page.nodes.filter((node) => node.component.kind === "form").map((node) => node.component.submit.id);
const offers = async (plugin, id) => {
  await plugin.act(`pick:${id}`);
  return actions(await draw(plugin)).filter((action) => action.includes(":") && !/^(pick|next|go|part|retry):/u.test(action));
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
    const sent = verb === "accept" ? { id: "ag-1", tree: "a".repeat(40) } : { id: "ag-1" };
    assert.deepEqual(plugin.calls.filter(([name]) => name === `agent_desk.${verb}`).at(-1), [`agent_desk.${verb}`, sent]);
    await draw(plugin);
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
    ["agent_desk.accept", { id: "ag-1", tree: "a".repeat(40) }],
  ]);
  assert.deepEqual(forms(await draw(plugin)), []);
});

test("no sets, a refused read, refused files, a refused write and no project each show", async () => {
  const none = await loadPlugin("changes-ui", { "agent_desk.list": ok({ items: [], more: false }) });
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

test("the diff draws its lines, marks hidden characters and turns parts", async () => {
  const plugin = await loadPlugin("changes-ui", fixtures({
    "agent_desk.diff": ({ after }) => ok(part({
      files: [changed({ new_path: "a\u202e\tb" })], continued: after === 0,
      lines: rows("@.@@ -1,1 +1,1 @@", "+.x\ty\u202ez\r", "-!long"),
    })),
  }));
  const [block] = diffs(await draw(plugin));
  assert.equal(block.path, "a\ufffd    b");
  assert.deepEqual(block.lines.slice(1), [
    { kind: "add", text: "x    y\ufffdz\ufffd", clipped: false },
    { kind: "remove", text: "long", clipped: true },
  ]);
  assert.ok(texts(await draw(plugin)).includes("This file continues in the next part."));
  await plugin.act("part:1");
  assert.ok(texts(await draw(plugin)).includes("Part 2 of 3, 2 changed files"));
});

test("a full page of long, tabbed lines stays within the page bounds", async () => {
  const hunks = Array.from({ length: 512 }, () => ["@.@@ -1,1 +1,1 @@", `+.${"\t".repeat(47)}`]).flat();
  const wide = rows(...hunks, `+.${"w".repeat(20_000)}`);
  const plugin = await loadPlugin("changes-ui", fixtures({ "agent_desk.diff": ok(part({ lines: wide })) }));
  const blocks = diffs(await draw(plugin));
  assert.ok(blocks.length > 1);
  assert.equal(blocks.reduce((sum, block) => sum + block.lines.length, 0), 1025);
  assert.ok(blocks.at(-1).lines.at(-1).clipped);
});

test("binary, renamed, mode, link and submodule files are named as such", async () => {
  const files = [
    changed({ binary: true, hunks: 0 }),
    changed({ old_path: "was.rs", new_path: "now.rs", status: "renamed", hunks: 0 }),
    changed({ new_mode: 0o100755 }),
    changed({ new_mode: 0o120000 }),
    changed({ status: "added", old_path: null, old_mode: null, new_mode: 0o160000 }),
  ];
  const plugin = await loadPlugin("changes-ui", fixtures({
    "agent_desk.diff": ({ after }) => ok(part({ files: [files[after]], pages: 5 })),
  }));
  const wants = [
    "Binary file, its content is not shown", "Renamed: was.rs → now.rs", "Mode 100644 to 100755",
    "Symbolic link", "Submodule",
  ];
  for (const [at, want] of wants.entries()) {
    await plugin.act(`part:${at}`);
    assert.ok(texts(await draw(plugin)).includes(want), want);
  }
});

test("a diff that moved between parts starts again and Accept never sends an unseen tree", async () => {
  let tree = "a".repeat(40);
  const plugin = await loadPlugin("changes-ui", fixtures({
    "agent_desk.diff": () => ok(part({ tree })),
    "agent_desk.accept": refused("agents_changes_moved"),
  }));
  await draw(plugin);
  tree = "b".repeat(40);
  await plugin.act("part:1");
  const redrawn = await draw(plugin);
  assert.ok(texts(redrawn).includes("Part 1 of 3, 2 changed files"));
  assert.ok(texts(redrawn).includes("The agent's files changed, so the diff starts again from its first page."));
  tree = "c".repeat(40);
  await plugin.act("accept:ag-1");
  assert.deepEqual(plugin.calls.filter(([name]) => name === "agent_desk.accept"), [
    ["agent_desk.accept", { id: "ag-1", tree: "b".repeat(40) }],
  ]);
  assert.ok(texts(await draw(plugin)).includes("The agent's files changed since you read them. Read the new diff, then accept."));
});

test("a diff too large or unread offers no Accept", async () => {
  const large = await loadPlugin("changes-ui", fixtures({
    "agent_desk.diff": ok(part({ cut: true, lines: rows() })),
  }));
  await draw(large);
  assert.deepEqual(await offers(large, "ag-1"), ["update:ag-1", "discard:ag-1"]);
  assert.ok(texts(await draw(large)).includes("These changes are too large to show in full, so they can't be accepted here."));
  const unread = await loadPlugin("changes-ui", fixtures({ "agent_desk.diff": refused() }));
  await draw(unread);
  assert.deepEqual(await offers(unread, "ag-1"), ["update:ag-1", "discard:ag-1"]);
  await unread.act("accept:ag-1");
  assert.ok(!unread.calls.some(([name]) => name === "agent_desk.accept"));
});

test("a long list of agents turns a page", async () => {
  const plugin = await loadPlugin("changes-ui", fixtures({
    "agent_desk.list": ({ after }) => ok({ items, more: after === 0 }),
  }));
  await draw(plugin);
  await plugin.act("older");
  await draw(plugin);
  assert.ok(plugin.calls.some(([name, input]) => name === "agent_desk.list" && input.after === 64));
});
