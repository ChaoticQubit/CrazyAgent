import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import { test } from "node:test";
import { view } from "../frontend/view.js";
import { settle } from "../frontend/view-inputs.js";
import { actions, loadPlugin, ok, refused, texts } from "./fake-host.mjs";

const table = JSON.parse(readFileSync(new URL("./commit-messages.json", import.meta.url), "utf8"));
const target = { kind: "project", id: "p1" };
const agent = (over = {}) => ({
  id: "ag-1", project: "p1", harness: "claude-code", task: "Fix the parser\nand more", state: "stopped",
  branch: "agent/ag-1", base: "b", target: "main", terminal: false, started_ms: "0", ...over,
});
const part = (tree) => ({
  files: [], total: 0, cut: false, tree, pages: 1, continued: false, lines: "",
});
const INVALID = "Write a commit message of up to 4096 bytes that has no hidden characters and does not start with a dash.";
const MOVED = "The agent's files changed since you read them, so nothing was accepted. Read the new changes, then accept.";

async function load(over = {}, task = agent().task) {
  const moving = { tree: "a".repeat(40) };
  const plugin = await loadPlugin("changes-ui", {
    "agent_desk.list": ok({ items: [agent({ task })], more: false }),
    "agent_desk.changes": ok({ files: [{ path: "a.txt", status: "added" }], total: 1, cut: false }),
    "agent_desk.diff": () => ok(part(moving.tree)),
    "agent_desk.accept": ok({ commit: "0123456789abcdef" }),
    ...over,
  });
  const draw = async () => (await plugin.render({ page: "changes", target })).page;
  await draw();
  return { plugin, moving, draw };
}

const field = (page) => page.nodes.map((node) => node.component).find((found) => found.kind === "field" && found.id.startsWith("message."));
const sent = (plugin) => plugin.calls.filter(([name]) => name === "agent_desk.accept").map(([, input]) => input.message);

async function open(loaded) {
  await loaded.plugin.act("accept:ag-1");
  return field(await loaded.draw());
}

const send = (loaded, box, message) => loaded.plugin.act("send:ag-1", { [box.id]: message });

/** What the shell holds in the fields after it draws a page over what it held. */
function hold(page, held) {
  settle(view(page, "t"), held, undefined);
  return held;
}

test("Accept shows the proposed message to edit and sends nothing until it is submitted", async () => {
  const loaded = await load();
  const box = await open(loaded);
  assert.equal(box.value, "agent: Fix the parser");
  assert.equal(box.multiline, true);
  assert.deepEqual(sent(loaded.plugin), []);
  await send(loaded, box, "Parse tabs\n\n# kept\nSigned-off-by: Someone <someone@example.invalid>");
  assert.deepEqual(sent(loaded.plugin), ["Parse tabs\n\n# kept\nSigned-off-by: Someone <someone@example.invalid>"]);
  const after = await loaded.draw();
  assert.equal(field(after), undefined);
  assert.ok(texts(after).includes("Accepted as commit 01234567."));
});

test("a message the host would refuse is not sent and the dialog says why", async () => {
  for (const message of [...table.bad, "x".repeat(4097)]) {
    const loaded = await load();
    const box = await open(loaded);
    await send(loaded, box, message);
    assert.deepEqual(sent(loaded.plugin), [], JSON.stringify(message));
    const after = await loaded.draw();
    assert.ok(texts(after).includes(INVALID), JSON.stringify(message));
    assert.deepEqual(field(after), box, "the field keeps what was typed");
  }
});

test("every message the host commits is sent as typed", async () => {
  for (const message of [...table.good, "x".repeat(4096)]) {
    const loaded = await load();
    await send(loaded, await open(loaded), message);
    assert.deepEqual(sent(loaded.plugin), [message]);
  }
});

test("what was typed stays through a redraw, newer changes and a refused Accept", async () => {
  const loaded = await load({ "agent_desk.accept": refused("agents_accept_conflict") });
  const box = await open(loaded);
  const held = hold(await loaded.draw(), new Map());
  held.get(box.id).value = "typed\tby hand";
  await send(loaded, box, "typed\tby hand");
  let page = await loaded.draw();
  assert.equal(field(page).value, box.value, "a refused Accept keeps the dialog open");
  assert.equal(hold(page, held).get(box.id).value, "typed\tby hand");
  loaded.moving.tree = "b".repeat(40);
  page = await loaded.draw();
  assert.ok(texts(page).includes(MOVED));
  assert.equal(hold(page, held).get(box.id).value, "typed\tby hand");
  await send(loaded, box, "typed\tby hand");
  assert.equal(sent(loaded.plugin).length, 1, "newer changes keep Accept off");
  await loaded.plugin.act("review:ag-1", { [box.id]: "typed by hand" });
  page = await loaded.draw();
  assert.equal(field(page), undefined);
  assert.equal((await open(loaded)).value, "typed by hand");
});

test("closing the dialog keeps the message for the next Accept", async () => {
  const loaded = await load();
  const box = await open(loaded);
  const dialog = (await loaded.draw()).nodes.map((node) => node.component).find((found) => found.kind === "dialog");
  assert.equal(dialog.close, "keep:ag-1");
  await loaded.plugin.act("keep:ag-1", { [box.id]: "half written\u202e\there" });
  assert.equal(field(await loaded.draw()), undefined);
  assert.equal((await open(loaded)).value, "half written[U+202E]    here");
});

test("an Accept the host finds stale shows the newer changes are waiting", async () => {
  const loaded = await load({
    "agent_desk.accept": () => {
      loaded.moving.tree = "b".repeat(40);
      return refused("agents_changes_moved");
    },
  });
  await send(loaded, await open(loaded), "mine");
  const page = await loaded.draw();
  assert.ok(texts(page).includes(MOVED));
  assert.ok(actions(page).includes("review:ag-1"));
});

test("an Accept of an agent that cannot be checked says to stop it first", async () => {
  const loaded = await load({ "agent_desk.accept": () => refused("agents_changes_unchecked") });
  await send(loaded, await open(loaded), "mine");
  const said = texts(await loaded.draw()).join("\n");
  assert.match(said, /Stop the agent first/u);
});

test("committing your own files first accepts with the message already written", async () => {
  let dirty = true;
  const loaded = await load({
    "agent_desk.accept": () => (dirty ? refused("agents_your_files_in_the_way") : ok({ commit: "0123456789abcdef" })),
    "agent_desk.commit_owner_files": () => {
      dirty = false;
      return ok({ commit: "fedcba9876543210" });
    },
  });
  await send(loaded, await open(loaded), "the owner's words");
  const page = await loaded.draw();
  assert.equal(field(page), undefined);
  const commit = page.nodes.map((node) => node.component).find((found) => found.kind === "field");
  await loaded.plugin.act("commit:ag-1", { [commit.id]: "wip" });
  assert.deepEqual(sent(loaded.plugin), ["the owner's words", "the owner's words"]);
});

test("a task with characters that cannot be drawn still proposes a message that can be sent", async () => {
  const loaded = await load({}, `Fix\tthe \u200b\u202eparser ${"é".repeat(60)}`);
  const box = await open(loaded);
  assert.ok(box.value.startsWith("agent: Fix the ��parser é"), box.value);
  assert.ok(new TextEncoder().encode(box.value).length <= 90);
  assert.ok(texts(await loaded.draw()).some((found) => found.startsWith("The proposed message held characters you can't see.")));
  await send(loaded, box, box.value);
  assert.deepEqual(sent(loaded.plugin), [box.value]);
});

test("committing your files never accepts with a message written for another set", async () => {
  let dirty = true;
  const loaded = await load({
    "agent_desk.list": ok({ items: [agent(), agent({ id: "ag-2", task: "Other work" })], more: false }),
    "agent_desk.accept": () => (dirty ? refused("agents_your_files_in_the_way") : ok({ commit: "0123456789abcdef" })),
    "agent_desk.commit_owner_files": () => {
      dirty = false;
      return ok({ commit: "fedcba9876543210" });
    },
  });
  await send(loaded, await open(loaded), "words for the first");
  await loaded.plugin.act("pick:ag-2");
  await loaded.draw();
  await loaded.plugin.act("accept:ag-2");
  const other = field(await loaded.draw());
  await loaded.plugin.act("keep:ag-2", { [other.id]: "words for the second" });
  await loaded.plugin.act("pick:ag-1");
  const commit = (await loaded.draw()).nodes.map((node) => node.component).find((found) => found.kind === "field");
  await loaded.plugin.act("commit:ag-1", { [commit.id]: "wip" });
  assert.deepEqual(sent(loaded.plugin), ["words for the first", "words for the first"]);
});

test("what to run after an Accept that left Git's list behind stays on the page", async () => {
  let state = "stopped";
  const loaded = await load({
    "agent_desk.list": () => ok({ items: [agent({ state })], more: false }),
    "agent_desk.accept": () => { state = "accepted"; return refused("agents_index_left_old"); },
  });
  await loaded.plugin.act("accept:ag-1");
  const box = (await loaded.draw()).nodes.map((node) => node.component).find((found) => found.kind === "field" && found.id.startsWith("message."));
  await loaded.plugin.act("send:ag-1", { [box.id]: "feat: x" });
  const page = await loaded.draw();
  assert.ok(!page.nodes.some((node) => node.component.kind === "dialog"));
  assert.ok(texts(page).some((line) => line.includes("git reset -- followed by")), JSON.stringify(texts(page)));
});
