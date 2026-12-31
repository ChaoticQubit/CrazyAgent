import assert from "node:assert/strict";
import test from "node:test";
import { actions, loadPlugin, ok, refused, texts } from "./fake-host.mjs";

const target = { kind: "project", id: "p1" };
const agent = (state) => ({
  id: "ag-1", project: "p1", harness: "claude-code", task: "Task", state, branch: "agent/ag-1", base: "b", target: "main", terminal: false, started_ms: "0",
});
const FILES = ["sub/endless.bin (larger than 512 MB)"];
const SAID = "Git can't read every file in the agent's copy, so its changes can't be shown or accepted.";
const read = {
  files: [{
    old_path: "a.rs", new_path: "a.rs", status: "modified", old_mode: 0o100644, new_mode: 0o100644, similarity: null, binary: false, hunks: 1,
  }],
  total: 1, cut: false, tree: "a".repeat(40), pages: 1, continued: false,
  lines: Buffer.from("@.@@ -1,1 +1,1 @@\n-.old\n+.new\n").toString("base64"),
};

/** A page of one agent whose copy cannot be read. */
const unread = (over = {}, state = "stopped") => loadPlugin("changes-ui", {
  "agent_desk.list": ok({ items: [agent(state)], more: false }),
  "agent_desk.diff": refused("agents_copy_unread"),
  "agent_desk.changes": refused("agents_copy_unread"),
  "agent_desk.unkept": ok({ files: FILES }),
  "agent_desk.discard": refused("agents_ignored_files_not_kept"),
  "agent_desk.discard_without": ok(null),
  ...over,
});
const draw = async (plugin) => (await plugin.render({ page: "changes", target })).page;
const sent = (plugin, verb) => plugin.calls.filter(([name]) => name === `agent_desk.${verb}`).map(([, input]) => input);
const offered = (page) => actions(page).filter((action) => /^(accept|update|discard|without):/u.test(action));

test("a copy Git cannot read names the files and offers only Discard, on the desktop and the TUI", async () => {
  const plugin = await unread();
  const { desktop, tui } = await plugin.renderBoth({ page: "changes", target });
  for (const { page } of [desktop, tui]) {
    const said = texts(page);
    assert.equal(said.filter((words) => words === SAID).length, 1);
    assert.ok(said.includes(FILES[0]), said.join("\n"));
    assert.ok(!said.some((words) => words.startsWith("Couldn't load")));
    assert.deepEqual(offered(page), ["discard:ag-1"]);
  }
});

test("a Discard of a copy Git cannot read lists what is lost, and a second press goes on", async () => {
  const plugin = await unread();
  await draw(plugin);
  await plugin.act("discard:ag-1");
  assert.deepEqual(sent(plugin, "discard"), [{ id: "ag-1", tree: "" }]);
  const listed = await draw(plugin);
  assert.match(texts(listed).join("\n"), /deleted for good/u);
  assert.ok(offered(listed).includes("without:ag-1"));
  await plugin.act("without:ag-1");
  assert.deepEqual(sent(plugin, "discard_without"), [{ id: "ag-1", tree: "", files: FILES }]);
  assert.ok(texts(await draw(plugin)).includes("Discarded without the files that were listed. You can restore the rest."));
});

test("a stopped agent's changes that are still being read can be discarded, a running one's cannot", async () => {
  const late = { "agent_desk.diff": refused("agents_changes_reading"), "agent_desk.changes": refused("agents_changes_reading") };
  const stopped = await unread(late);
  assert.deepEqual(offered(await draw(stopped)), ["discard:ag-1"]);
  await stopped.act("discard:ag-1");
  assert.deepEqual(sent(stopped, "discard"), [{ id: "ag-1", tree: "" }]);
  const running = await unread(late, "running");
  assert.deepEqual(offered(await draw(running)), []);
});

test("changes that turn out unreadable on Accept or Discard are shown as such", async () => {
  for (const verb of ["accept", "discard"]) {
    let broken = false;
    const answer = (value) => () => (broken ? refused("agents_copy_unread") : ok(value));
    const plugin = await unread({
      "agent_desk.diff": answer(read),
      "agent_desk.changes": answer({ files: [{ path: "a.rs", status: "modified" }], total: 1, cut: false }),
      [`agent_desk.${verb}`]: () => {
        broken = true;
        return refused("agents_copy_unread");
      },
    });
    await draw(plugin);
    await plugin.act(`${verb}:ag-1`);
    if (verb === "accept") {
      const nodes = (await draw(plugin)).nodes.map((node) => node.component);
      const field = nodes.find((node) => node.kind === "field" && node.id.startsWith("message."));
      await plugin.act("send:ag-1", { [field.id]: "feat: x" });
    }
    const page = await draw(plugin);
    assert.ok(texts(page).includes(FILES[0]), verb);
    assert.ok(!page.nodes.some((node) => node.component.kind === "dialog"), verb);
    assert.deepEqual(offered(page), ["discard:ag-1"], verb);
  }
});

test("every line of what is lost is drawn whole, and says what is deleted beside it", async () => {
  const long = `${"deep/".repeat(120)}data.bin (larger than 512 MB)`;
  const lines = ["Every change since the last commit on the agent's branch (Git could not read the copy)", ...Array.from({ length: 62 }, (_, at) => `${at}.bin (larger than 512 MB)`), long];
  const plugin = await unread({ "agent_desk.unkept": ok({ files: lines }) });
  await draw(plugin);
  await plugin.act("discard:ag-1");
  const { desktop, tui } = await plugin.renderBoth({ page: "changes", target });
  for (const { page } of [desktop, tui]) {
    const said = texts(page);
    assert.deepEqual([...new Set(said.filter((words) => lines.includes(words)))], lines);
    assert.ok(said.includes("If you go on, everything listed here is deleted for good. Everything else can be restored, except ignored folders that tools make again, such as node_modules, target, dist and build."));
  }
});

test("a copy whose files another git holds says how to go on and can be discarded", async () => {
  const locked = refused("agents_copy_locked");
  const plugin = await unread({ "agent_desk.diff": locked, "agent_desk.changes": locked, "agent_desk.discard": ok(null) });
  const page = await draw(plugin);
  assert.match(texts(page).join("\n"), /A Git command is using the agent's copy, so nothing was changed\. Try again in a moment\./u);
  assert.deepEqual(offered(page), ["discard:ag-1"]);
  await plugin.act("discard:ag-1");
  assert.deepEqual(sent(plugin, "discard"), [{ id: "ag-1", tree: "" }]);
});
