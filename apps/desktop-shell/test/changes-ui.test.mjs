import assert from "node:assert/strict";
import test from "node:test";
import { actions, loadPlugin, ok, refused, texts } from "./fake-host.mjs";
import { recording, withClass } from "./frame-support.mjs";
import { createMount } from "../frontend/mount.js";
import { view } from "../frontend/view.js";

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
async function acceptNow(plugin, id) {
  await plugin.act(`accept:${id}`);
  const box = (await draw(plugin)).nodes.map((node) => node.component).find((found) => found.kind === "field" && found.id.startsWith("message."));
  await plugin.act(`send:${id}`, { [box.id]: box.value });
}
const forms = (page) => page.nodes.filter((node) => node.component.kind === "form").map((node) => node.component.submit.id);
const offers = async (plugin, id) => {
  await plugin.act(`pick:${id}`);
  return actions(await draw(plugin)).filter((action) => action.includes(":") && !/^(pick|next|go|part|retry|editor):/u.test(action));
};

test("each set is listed and the first shows its files, on the desktop and the TUI", async () => {
  const plugin = await loadPlugin("changes-ui", fixtures());
  const { desktop, tui } = await plugin.renderBoth({ page: "changes", target });
  for (const drawn of [desktop, tui]) {
    for (const want of ["Task of ag-1", "Task of ag-4", "Changes from Task of ag-1", "Modified", "src/f0.rs", "65 changed files"]) {
      assert.ok(texts(drawn.page).includes(want), want);
    }
  }
});

test("the list marks the picked set, and no words of the page do", async () => {
  const plugin = await loadPlugin("changes-ui", fixtures());
  const marked = (page) => page.nodes.map((node) => node.component)
    .filter((component) => component.kind === "list_row" && component.current === true).map((component) => component.action.id);
  const { desktop, tui } = await plugin.renderBoth({ page: "changes", target });
  for (const { page } of [desktop, tui]) {
    assert.deepEqual(marked(page), ["pick:ag-1"]);
    assert.ok(!texts(page).some((words) => words.includes("▸")));
  }
  await plugin.act("pick:ag-4");
  assert.deepEqual(marked(await draw(plugin)), ["pick:ag-4"]);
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
  const tree = "a".repeat(40);
  const inputs = { accept: { id: "ag-1", tree, message: "agent: Task of ag-1" }, discard: { id: "ag-1", tree } };
  for (const verb of ["accept", "discard", "restore", "undo", "update"]) {
    if (verb === "accept") await acceptNow(plugin, "ag-1");
    else await plugin.act(`${verb}:ag-1`);
    const sent = inputs[verb] ?? { id: "ag-1" };
    assert.deepEqual(plugin.calls.filter(([name]) => name === `agent_desk.${verb}`).at(-1), [`agent_desk.${verb}`, sent]);
    await draw(plugin);
  }
  await acceptNow(plugin, "ag-1");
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
  await acceptNow(plugin, "ag-1");
  assert.deepEqual(forms(await draw(plugin)), ["commit:ag-1"]);
  await plugin.act("commit:ag-1", { "commit.turn0": " " });
  assert.ok(!plugin.calls.some(([name]) => name === "agent_desk.commit_owner_files"));
  await plugin.act("commit:ag-1", { "commit.turn0": "wip" });
  assert.deepEqual(plugin.calls.slice(-2), [
    ["agent_desk.commit_owner_files", { project: "p1", message: "wip" }],
    ["agent_desk.accept", { id: "ag-1", tree: "a".repeat(40), message: "agent: Task of ag-1" }],
  ]);
  assert.deepEqual(forms(await draw(plugin)), []);
});

test("no sets, a refused read, refused files, a refused write and no project each show", async () => {
  const none = await loadPlugin("changes-ui", { "agent_desk.list": ok({ items: [], more: false }) });
  assert.ok(texts(await draw(none)).includes("No changes yet"));
  const down = await loadPlugin("changes-ui", { "agent_desk.list": refused() });
  assert.ok(texts(await draw(down)).includes("Couldn't load changes."));
  const half = await loadPlugin("changes-ui", fixtures({
    "agent_desk.changes": refused(), "agent_desk.accept": refused("agents_accept_conflict"),
  }));
  assert.ok(texts(await draw(half)).includes("Couldn't load the changed files."));
  await acceptNow(half, "ag-1");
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
    assert.ok(texts(await draw(plugin)).join(" ").includes(want), want);
  }
});

const reply = async (plugin) => plugin.render({ page: "changes", target });
const tick = async (plugin) => (await reply(plugin)).kinds.includes("clock.Tick");
const sent = (plugin, verb) => plugin.calls.filter(([name]) => name === `agent_desk.${verb}`).map(([, input]) => input);
const none = () => ok({ files: [], total: 0, cut: false });

test("a finished agent appears on the event, with no press", async () => {
  let held = [];
  const plugin = await loadPlugin("changes-ui", fixtures({ "agent_desk.list": () => ok({ items: held, more: false }) }));
  const first = await reply(plugin);
  assert.ok(first.kinds.includes("agent_desk.AgentsChanged"));
  assert.ok(texts(first.page).includes("No changes yet"));
  assert.ok(!actions(first.page).includes("refresh"));
  held = [agent("ag-1", "finished")];
  assert.ok(texts(await draw(plugin)).includes("Changes from Task of ag-1"));
});

test("the list sits beside the diff", async () => {
  const plugin = await loadPlugin("changes-ui", fixtures());
  const split = (await draw(plugin)).nodes.find((node) => node.component.kind === "split");
  assert.deepEqual([split.component.direction, split.component.fill, split.children.length], ["row", true, 2]);
});

test("a set with no changed file is not listed, and a stopped one is asked once", async () => {
  const plugin = await loadPlugin("changes-ui", fixtures({
    "agent_desk.list": ok({ items: [agent("ag-0", "stopped"), agent("ag-1", "stopped")], more: false }),
    "agent_desk.changes": ({ id }) => (id === "ag-0" ? none() : ok({ files: [file(0)], total: 1, cut: false })),
  }));
  const page = await draw(plugin);
  assert.ok(!texts(page).includes("Task of ag-0"));
  assert.ok(texts(page).includes("Changes from Task of ag-1"));
  await draw(plugin);
  assert.equal(sent(plugin, "changes").filter((input) => input.id === "ag-0").length, 1);
});

test("the page looks again by itself only while the shown agent, or an empty page, waits on one", async () => {
  const quiet = await loadPlugin("changes-ui", fixtures({ "agent_desk.list": ok({ items: [agent("ag-1", "stopped")], more: false }) }));
  assert.equal(await tick(quiet), false);
  const busy = await loadPlugin("changes-ui", fixtures({ "agent_desk.list": ok({ items: [agent("ag-4", "running")], more: false }) }));
  assert.equal(await tick(busy), true);
  const beside = await loadPlugin("changes-ui", fixtures({
    "agent_desk.changes": ({ id }) => (id === "ag-4" ? none() : ok({ files: [file(0)], total: 1, cut: false })),
  }));
  assert.equal(await tick(beside), false);
  const waiting = await loadPlugin("changes-ui", {
    "agent_desk.list": ok({ items: [agent("ag-4", "running")], more: false }), "agent_desk.changes": none,
  });
  assert.equal(await tick(waiting), true);
});

test("newer changes are offered, and the diff being read stays until the owner takes them", async () => {
  let tree = "a".repeat(40);
  let line = "+.first";
  let path = "src/f0.rs";
  let items = [agent("ag-1", "running")];
  const plugin = await loadPlugin("changes-ui", fixtures({
    "agent_desk.list": () => ok({ items, more: false }),
    "agent_desk.diff": () => ok(part({ tree, lines: rows("@.@@ -1,1 +1,1 @@", line) })),
    "agent_desk.changes": () => ok({ files: [{ path, status: "modified" }], total: 1, cut: false }),
    "agent_desk.accept": refused("agents_changes_moved"),
  }));
  const before = await draw(plugin);
  tree = "b".repeat(40);
  line = "+.second";
  path = "src/new.rs";
  items = [agent("ag-9", "running"), agent("ag-1", "running")];
  const after = await draw(plugin);
  assert.deepEqual(diffs(after), diffs(before));
  assert.ok(texts(after).includes("Changes from Task of ag-1"));
  assert.ok(texts(after).includes("Task of ag-9"));
  assert.ok(texts(after).includes("src/f0.rs") && !texts(after).includes("src/new.rs"));
  assert.ok(texts(after).includes("Newer changes are waiting"));
  assert.equal(await tick(plugin), false);
  assert.deepEqual(actions(after).filter((id) => /^(accept|discard|show)/u.test(id)), ["show"]);
  await acceptNow(plugin, "ag-1");
  assert.deepEqual(sent(plugin, "accept"), []);
  await plugin.act("keep:ag-1", {});
  assert.deepEqual(diffs(await draw(plugin)), diffs(before));
  await plugin.act("show");
  const shown = await draw(plugin);
  assert.equal(diffs(shown)[0].lines[1].text, "second");
  assert.ok(texts(shown).includes("src/new.rs"));
  assert.ok(actions(shown).includes("accept:ag-1") && actions(shown).includes("discard:ag-1"));
});

test("the diff keeps its element on the page when newer changes come and when its agent stops", async () => {
  let tree = "a".repeat(40);
  let state = "running";
  const plugin = await loadPlugin("changes-ui", fixtures({
    "agent_desk.list": () => ok({ items: [agent("ag-1", state)], more: false }),
    "agent_desk.diff": () => ok(part({ tree })),
  }));
  const doc = recording();
  const root = doc.createElement("div");
  doc.body.append(root);
  const mount = createMount(doc, root, { act() {}, retry() {} });
  const diff = async () => {
    mount.update(view(await draw(plugin)));
    return withClass(root, "ui-diff")[0];
  };
  const first = await diff();
  assert.ok(first);
  state = "stopped";
  assert.ok(await diff() === first);
  tree = "b".repeat(40);
  assert.ok(await diff() === first);
});

test("a part turned after the files changed is not taken", async () => {
  let tree = "a".repeat(40);
  const plugin = await loadPlugin("changes-ui", fixtures({ "agent_desk.diff": () => ok(part({ tree })) }));
  await draw(plugin);
  tree = "b".repeat(40);
  await plugin.act("part:1");
  const redrawn = await draw(plugin);
  assert.ok(texts(redrawn).includes("Part 1 of 3, 2 changed files"));
  assert.ok(texts(redrawn).includes("Newer changes are waiting"));
});

const MOVED = "The agent's files changed since you read them, so nothing was discarded. These are the new changes.";

test("Discard is not sent when the files changed since they were read, and the newer ones are shown", async () => {
  let tree = "a".repeat(40);
  const plugin = await loadPlugin("changes-ui", fixtures({
    "agent_desk.diff": () => ok(part({ tree })), "agent_desk.discard": ok(null),
  }));
  await draw(plugin);
  tree = "b".repeat(40);
  await plugin.act("discard:ag-1");
  assert.deepEqual(sent(plugin, "discard"), []);
  const shown = await draw(plugin);
  assert.ok(texts(shown).includes(MOVED));
  assert.ok(!texts(shown).includes("Newer changes are waiting"));
  await plugin.act("discard:ag-1");
  assert.deepEqual(sent(plugin, "discard"), [{ id: "ag-1", tree: "b".repeat(40) }]);
});

test("a refusal after the agent was stopped says so for Accept and Discard", async () => {
  const said = "The agent's files changed since you read them. The agent was stopped and nothing else was changed. Read the new diff, then decide.";
  for (const verb of ["discard", "accept"]) {
    let tree = "a".repeat(40);
    const moved = () => {
      tree = "b".repeat(40);
      return refused("agents_changes_moved_after_stop");
    };
    const plugin = await loadPlugin("changes-ui", fixtures({
      "agent_desk.diff": () => ok(part({ tree })), "agent_desk.discard": moved, "agent_desk.accept": moved,
    }));
    await draw(plugin);
    if (verb === "discard") await plugin.act("discard:ag-1");
    else {
      await plugin.act("accept:ag-1");
      const field = (await draw(plugin)).nodes.find((node) => node.component.kind === "field" && node.component.id.startsWith("message."));
      await plugin.act("send:ag-1", { [field.component.id]: "feat: x" });
    }
    assert.equal(sent(plugin, verb).length, 1, verb);
    const page = await draw(plugin);
    assert.ok(texts(page).includes(said), verb);
    if (verb === "accept") {
      const under = (node) => [node.component.text, ...(node.children ?? []).flatMap((at) => under(page.nodes[at]))];
      const open = page.nodes.find((node) => node.component.kind === "dialog");
      assert.ok(under(open).includes(said), JSON.stringify(under(open)));
    }
  }
});

test("a Discard the host refuses shows the newer changes and says why", async () => {
  let tree = "a".repeat(40);
  const plugin = await loadPlugin("changes-ui", fixtures({
    "agent_desk.diff": () => ok(part({ tree })),
    "agent_desk.discard": () => {
      tree = "b".repeat(40);
      return refused("agents_changes_moved");
    },
  }));
  await draw(plugin);
  await plugin.act("discard:ag-1");
  assert.deepEqual(sent(plugin, "discard"), [{ id: "ag-1", tree: "a".repeat(40) }]);
  const shown = await draw(plugin);
  assert.ok(texts(shown).includes(MOVED));
  assert.deepEqual((await offers(plugin, "ag-1")).at(-1), "discard:ag-1");
});

const LOST = ["logs/ (no permission to open or move it)", "and 3 more"];

/** A page whose host cannot set files aside. */
const refusing = (over = {}) => fixtures({
  "agent_desk.discard": refused("agents_ignored_files_not_kept"),
  "agent_desk.unkept": ok({ files: LOST }),
  "agent_desk.discard_without": ok(null),
  ...over,
});

test("a Discard that would lose files names them on the desktop and the TUI and offers a second press", async () => {
  const plugin = await loadPlugin("changes-ui", refusing());
  await draw(plugin);
  assert.ok(!actions(await draw(plugin)).includes("without:ag-1"));
  await plugin.act("discard:ag-1");
  const { desktop, tui } = await plugin.renderBoth({ page: "changes", target });
  for (const { page } of [desktop, tui]) {
    const shown = texts(page).join("\n");
    for (const file of LOST) assert.ok(shown.includes(file), file);
    assert.match(shown, /Nothing was discarded/u);
    assert.match(shown, /deleted for good/u);
    assert.ok(actions(page).includes("without:ag-1"));
  }
  await plugin.act("without:ag-1");
  assert.deepEqual(sent(plugin, "discard_without"), [{ id: "ag-1", tree: "a".repeat(40), files: LOST }]);
  const after = await draw(plugin);
  assert.ok(texts(after).includes("Discarded without the files that were listed. You can restore the rest."));
  assert.ok(!actions(after).includes("without:ag-1"));
});

test("a second press shows the list again when it is no longer the one that was read", async () => {
  let files = LOST;
  const plugin = await loadPlugin("changes-ui", refusing({
    "agent_desk.unkept": () => ok({ files }),
    "agent_desk.discard_without": () => {
      files = [".env (the disk is full)"];
      return refused("agents_ignored_files_not_kept");
    },
  }));
  await draw(plugin);
  await plugin.act("discard:ag-1");
  await plugin.act("without:ag-1");
  const shown = await draw(plugin);
  assert.ok(texts(shown).some((words) => words.includes(files[0])));
  assert.ok(!texts(shown).some((words) => words.includes(LOST[0])));
  assert.ok(actions(shown).includes("without:ag-1"));
});

test("the second press goes when another set is read, and is not sent without its list", async () => {
  const plugin = await loadPlugin("changes-ui", refusing());
  await draw(plugin);
  await plugin.act("without:ag-1");
  assert.deepEqual(sent(plugin, "discard_without"), []);
  await plugin.act("discard:ag-1");
  await plugin.act("pick:ag-4");
  await draw(plugin);
  await plugin.act("pick:ag-1");
  assert.ok(!actions(await draw(plugin)).includes("without:ag-1"));
});

test("a list of files that cannot be read still says why nothing was discarded", async () => {
  const plugin = await loadPlugin("changes-ui", refusing({ "agent_desk.unkept": refused("agents_unknown") }));
  await draw(plugin);
  await plugin.act("discard:ag-1");
  const shown = await draw(plugin);
  assert.match(texts(shown).join("\n"), /Nothing was discarded: some files in the agent's copy can't be kept/u);
  assert.ok(!actions(shown).includes("without:ag-1"));
});

test("a list that cannot be read for a moment keeps the diff open", async () => {
  let down = false;
  const plugin = await loadPlugin("changes-ui", fixtures({
    "agent_desk.list": () => (down ? refused() : ok({ items, more: false })),
  }));
  const before = await draw(plugin);
  down = true;
  const after = await draw(plugin);
  assert.deepEqual(diffs(after), diffs(before));
  assert.ok(texts(after).includes("Couldn't load changes."));
});

test("an unread diff offers no Accept", async () => {
  const unread = await loadPlugin("changes-ui", fixtures({ "agent_desk.diff": refused() }));
  await draw(unread);
  assert.deepEqual(await offers(unread, "ag-1"), ["update:ag-1"]);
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

const huge = (over = {}) => part({
  cut: true, pages: 2, total: 65, lines: "",
  files: [
    changed({ status: "added", old_path: null, new_path: "bin/run", old_mode: null, new_mode: 0o100755, hunks: 0 }),
    changed({ status: "added", old_path: null, new_path: "link", old_mode: null, new_mode: 0o120000, hunks: 0, leads_to: "../../out" }),
    changed({ status: "added", old_path: null, new_path: "odd", old_mode: null, new_mode: 0o120000, hunks: 0, leads_to: null }),
    changed({ status: "deleted", old_path: "gone.txt", new_path: null, new_mode: null, hunks: 0 }),
  ],
  ...over,
});
const WARNING = "These changes are too large to show in full. Only the file names are shown. Read the files in the agent's folder first.";

test("a change too large to show names its files and offers Accept without the full diff", async () => {
  const plugin = await loadPlugin("changes-ui", fixtures({
    "agent_desk.diff": ({ after }) => ok(huge(after === 0 ? {} : { files: [changed({ new_path: "last.txt", old_path: "last.txt" })] })),
  }));
  const { desktop, tui } = await plugin.renderBoth({ page: "changes", target });
  for (const { page } of [desktop, tui]) {
    for (const want of [WARNING, "65 changed files", "Added: bin/run (Executable)", "Added: link (Symbolic link to ../../out)", "Added: odd (Symbolic link, where it leads could not be read)", "Deleted: gone.txt", "Accept without the full diff"]) {
      assert.ok(texts(page).includes(want), want);
    }
    assert.ok(actions(page).includes("accept:ag-1"));
    assert.deepEqual(diffs(page), []);
  }
  assert.deepEqual(sent(plugin, "changes").filter(({ id }) => id === "ag-1").length, 1);
  await plugin.act("part:1");
  assert.ok(texts(await draw(plugin)).includes("Modified: last.txt"));
});

test("accepting a change too large to show sends the confirmed verb with the tree read", async () => {
  const plugin = await loadPlugin("changes-ui", fixtures({
    "agent_desk.diff": ok(huge()), "agent_desk.accept_unshown": ok({ commit: "0123456789abcdef" }),
  }));
  await draw(plugin);
  await acceptNow(plugin, "ag-1");
  assert.deepEqual(sent(plugin, "accept_unshown"), [{ id: "ag-1", tree: "a".repeat(40), message: "agent: Task of ag-1" }]);
  assert.deepEqual(sent(plugin, "accept"), []);
  assert.ok(texts(await draw(plugin)).includes("Accepted as commit 01234567."));
});

test("a change too large to show that moved is not accepted", async () => {
  let tree = "a".repeat(40);
  const plugin = await loadPlugin("changes-ui", fixtures({ "agent_desk.diff": () => ok(huge({ tree })) }));
  await draw(plugin);
  await plugin.act("accept:ag-1");
  tree = "b".repeat(40);
  const page = await draw(plugin);
  const box = page.nodes.map((node) => node.component).find((found) => found.kind === "field" && found.id.startsWith("message."));
  await plugin.act("send:ag-1", { [box.id]: box.value });
  assert.deepEqual([...sent(plugin, "accept_unshown"), ...sent(plugin, "accept")], []);
  assert.ok(texts(await draw(plugin)).some((line) => line.includes("changed since")));
});

test("a large change the host finds moved is told so and never sent as one that was read", async () => {
  const plugin = await loadPlugin("changes-ui", fixtures({
    "agent_desk.diff": ok(huge()),
    "agent_desk.accept": ok({ commit: "0123456789abcdef" }),
    "agent_desk.accept_unshown": refused("agents_changes_moved"),
  }));
  await draw(plugin);
  await acceptNow(plugin, "ag-1");
  assert.equal(sent(plugin, "accept_unshown").length, 1);
  assert.deepEqual(sent(plugin, "accept"), []);
  const shown = texts(await draw(plugin)).join("\n");
  assert.match(shown, /changed since you read them, so nothing was accepted/u);
});

const STOPPED = {
  agents_project_left_changed: /could not be put back.*Activity/u,
  agents_ignored_files_not_kept: /Nothing was discarded: some files in the agent's copy can't be kept\. The Changes page lists them/u,
  agents_copy_unreadable: /copy can.t be read right now, so nothing was changed/u,
  agents_copy_remove_failed: /copy could not be deleted/u,
  agents_files_set_aside: /saved meanwhile.*Activity/u,
  agents_your_files_changed: /changed at that moment/u,
  agents_landing_write_failed: /disk has room/u,
  agents_merged_other_work: /merged another branch.*nothing was changed.*Activity names the merge.*merge it into yours first/u,
  agents_accept_leaves_files: /^Nothing was accepted: .*only a link, and its files and commits would stay behind\. The project's Activity names the folder\. .*then accept\.$/mu,
  agents_copy_removing: /^The agent's copy is still being deleted\. Try again in a moment\.$/mu,
  agents_too_many_copies: /more working copies.*nothing was started or changed.*Remove.*try again/u,
  agents_update_unfinished: /couldn't be moved.*Nothing was lost.*update again/u,
  agents_merges_too_many: /too many commits.*nothing was changed/u,
  agents_merges_unreadable: /commits couldn't be read.*nothing was changed/u,
  agents_landing_unsettled: /neither finished nor undone/u,
  agents_branch_held: /couldn't move your branch/u,
  agents_index_locked: /Another git command/u,
  agents_disk_cannot_lock: /no safe way to lock/u,
  agents_index_lock_taken: /lock on this project was taken away/u,
  agents_index_left_old: /git reset -- followed by the files the agent changed.*bare git reset would also unstage your own staged files/u,
  agents_new_files_changed: /changed the new files/u,
  agents_record_write_failed: /couldn't save/u,
  diff_too_large: /more files than can be read/u,
};

test("an accept that is stopped says why in words", async () => {
  for (const [code, words] of Object.entries(STOPPED)) {
    const plugin = await loadPlugin("changes-ui", fixtures({ "agent_desk.accept": refused(code) }));
    await draw(plugin);
    await acceptNow(plugin, "ag-1");
    const shown = texts(await draw(plugin)).join("\n");
    assert.match(shown, words, code);
    assert.ok(!shown.includes(code), code);
    assert.ok(!shown.includes("in the way"), code);
  }
});

test("characters that draw a line end or nothing are marked in the diff", async () => {
  const blanks = ["\u2028", "\u2029", "\u3164", "\u2800", "\u034f"];
  const lines = rows("@.@@ -1,1 +1,5 @@", ...blanks.map((blank, at) => `+.a${at}${blank}b`));
  const plugin = await loadPlugin("changes-ui", fixtures({ "agent_desk.diff": ok(part({ lines })) }));
  const shown = texts(await draw(plugin)).join("\n");
  for (const [at, blank] of blanks.entries()) {
    assert.ok(shown.includes(`a${at}\ufffdb`), `U+${blank.codePointAt(0).toString(16)}`);
    assert.ok(!shown.includes(blank));
  }
});

test("the file being read can be opened in the editor, in the agent's copy at its first change", async () => {
  const lines = rows("@.@@ -3,2 +7,4 @@ fn main", "+.new");
  const plugin = await loadPlugin("changes-ui", fixtures({ "agent_desk.diff": ok(part({ lines })) }));
  const { desktop, tui } = await plugin.renderBoth({ page: "changes", target });
  const shows = (page) => actions(page).filter((id) => id.startsWith("editor:"));
  assert.deepEqual(shows(desktop.page), ["editor:show:ag-1:7"]);
  assert.deepEqual(shows(tui.page), []);
  const at = desktop.page.nodes.findIndex((node) => node.component.action?.id === "editor:show:ag-1:7");
  assert.equal(desktop.page.nodes[at - 1].component.text, "src/f0.rs");
});

test("there is nothing to open for a deleted file, a link, a hidden name or a closed set", async () => {
  for (const over of [
    { status: "deleted", new_path: null },
    { new_mode: 0o120000 },
    { new_path: "a\u202eb" },
  ]) {
    const plugin = await loadPlugin("changes-ui", fixtures({ "agent_desk.diff": ok(part({ files: [changed(over)] })) }));
    assert.ok(!actions(await draw(plugin)).some((id) => id.startsWith("editor:")), JSON.stringify(over));
  }
  for (const id of ["ag-2", "ag-3"]) {
    const plugin = await loadPlugin("changes-ui", fixtures());
    await draw(plugin);
    await plugin.act(`pick:${id}`);
    assert.ok(!actions(await draw(plugin)).some((each) => each.startsWith("editor:")), id);
  }
});
