import assert from "node:assert/strict";
import { mkdirSync, mkdtempSync, rmSync, symlinkSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import test from "node:test";

import { host, secrets } from "./host.mjs";
import { editor, load } from "./vscode.mjs";

const TREE = ".crazyagent/worktrees/a1";
const EDIT = "crazyagent.editAnyway";

function project(t) {
  const root = mkdtempSync(join(tmpdir(), "ca-a-"));
  t.after(() => rmSync(root, { recursive: true, force: true }));
  mkdirSync(join(root, TREE), { recursive: true });
  mkdirSync(join(root, "src"));
  writeFileSync(join(root, "src/a.ts"), "x");
  writeFileSync(join(root, TREE, "b.ts"), "x");
  return root;
}

/** The extension over a host that hands out these asks, one a call. Output: the calls it heard. */
async function begun(t, stand, asks, answer = () => undefined) {
  const left = [...asks];
  const answers = [];
  let done;
  const all = new Promise((resolve) => (done = resolve));
  const peer = await host(t, (call) => {
    if (call.name === "ide.next") {
      answer(call);
      return { kind: "ok", data: left.shift() ?? null };
    }
    if (call.name === "ide.answered") {
      answers.push(call.args);
      if (answers.length === asks.length) done();
      return { kind: "ok", data: null };
    }
    return answer(call);
  });
  const before = { ...process.env };
  Object.assign(process.env, peer.env);
  const context = { subscriptions: [], secrets: secrets() };
  t.after(() => {
    for (const held of context.subscriptions) held.dispose();
    process.env = before;
  });
  load(stand).activate(context);
  if (asks.length > 0) await all;
  return { answers: answers.sort((one, other) => one.ask - other.ask), peer };
}

test("a reveal shows a file, selects a folder and is answered", async (t) => {
  const root = project(t);
  const stand = editor({ folders: [["Project", root]] });
  const asks = [
    { ask: 1, kind: "reveal", path: join(root, "src/a.ts") },
    { ask: 2, kind: "reveal", path: join(root, "src") },
  ];
  const { answers } = await begun(t, stand, asks);
  assert.deepEqual(answers, [{ ask: 1, done: true }, { ask: 2, done: true }]);
  const shown = stand.ran.map(([name, uri]) => [name, uri?.fsPath]).sort();
  assert.deepEqual(shown, [
    ["revealInExplorer", join(root, "src")],
    ["vscode.open", join(root, "src/a.ts")],
  ]);
});

test("a reveal of a line opens the file with that line selected", async (t) => {
  const root = project(t);
  const stand = editor({ folders: [["Project", root]] });
  const path = join(root, "src/a.ts");
  const asks = [
    { ask: 1, kind: "reveal", path, line: 12 },
    { ask: 2, kind: "reveal", path, line: 0 },
  ];
  const { answers } = await begun(t, stand, asks);
  assert.deepEqual(answers, [{ ask: 1, done: true }, { ask: 2, done: false }]);
  assert.equal(stand.ran.length, 1);
  assert.deepEqual(stand.ran[0][2].selection.at, [11, 0, 11, 0]);
});

test("a path outside the workspace, a gone one and an unknown ask are shown nowhere and said so", async (t) => {
  const root = project(t);
  const stand = editor({ folders: [["Project", join(root, "src")]] });
  const asks = [
    { ask: 1, kind: "reveal", path: join(root, "elsewhere") },
    { ask: 2, kind: "reveal", path: join(root, "src/gone") },
    { ask: 3, kind: "run", command: "echo x" },
    { ask: 4, kind: "reveal" },
  ];
  const { answers } = await begun(t, stand, asks);
  assert.deepEqual(answers.map(({ done }) => done), [false, false, false, false]);
  assert.deepEqual(stand.ran, []);
});

test("a host with nothing to ask is asked again only after a pause", async (t) => {
  const began = Date.now();
  let heard = 0;
  let third;
  const reached = new Promise((resolve) => (third = resolve));
  await begun(t, editor(), [], (call) => {
    if (call.name === "ide.next" && (heard += 1) === 3) third();
    return undefined;
  });
  await reached;
  assert.ok(Date.now() - began >= 400, `three asks in ${Date.now() - began} ms`);
});

const asked = (reply) => (call) => (call.name === "ide.edit" ? reply : undefined);

async function editing(t, { file = `${TREE}/b.ts`, reply, chosen, links = false } = {}) {
  const root = project(t);
  if (links) symlinkSync(join(root, "src"), join(root, TREE, "up"));
  const stand = editor({
    folders: [["Project", root], ["Fix the parser", join(root, TREE)]],
    chosen,
    active: join(root, file),
  });
  const { peer } = await begun(t, stand, [], asked(reply));
  await stand.commands.get(EDIT)();
  const writeable = stand.ran.some(([name]) => name === "workbench.action.files.setActiveEditorWriteableInSession");
  return { stand, writeable, calls: peer.calls.filter(({ name }) => name === "ide.edit") };
}

test("Edit anyway asks the owner with the agent's name before the file can be changed", async (t) => {
  const reply = { kind: "ok", data: { name: "Fix the parser", running: true } };
  const yes = await editing(t, { reply, chosen: "Edit anyway" });
  assert.deepEqual(yes.calls.map(({ args }) => args), [{ agent: "a1", path: "b.ts" }]);
  const [level, question, options, ...buttons] = yes.stand.said[0];
  assert.deepEqual([level, question, buttons], [
    "warning", "Fix the parser is running in this worktree. Edit anyway?", ["Edit anyway"],
  ]);
  assert.equal(options.modal, true);
  assert.equal(options.detail, "Your edit becomes part of the agent's changes. The agent is not told.");
  assert.equal(yes.writeable, true);
  const no = await editing(t, { reply, chosen: undefined });
  assert.equal(no.writeable, false);
});

test("a stopped agent's file is asked about in other words", async (t) => {
  const reply = { kind: "ok", data: { name: "Old [x](command:evil)", running: false } };
  const { stand } = await editing(t, { reply });
  assert.equal(stand.said[0][1], "This worktree belongs to Old [x] (command:evil). Edit anyway?");
});

test("a file the host refuses, or outside a worktree, stays read-only and says why", async (t) => {
  const refused = await editing(t, { reply: { kind: "rejected", code: "ide_agent_files_closed" }, chosen: "Edit anyway" });
  assert.equal(refused.writeable, false);
  assert.equal(refused.stand.said.length, 1);
  assert.match(refused.stand.said[0][1], /^The file stays read-only\. .*Settings/u);
  const own = await editing(t, { file: "src/a.ts", chosen: "Edit anyway" });
  assert.deepEqual([own.writeable, own.calls.length], [false, 0]);
  assert.deepEqual(own.stand.said, [["info", "This file is not in an agent's worktree."]]);
});
