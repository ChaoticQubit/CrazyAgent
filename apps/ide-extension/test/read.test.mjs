import assert from "node:assert/strict";
import test from "node:test";

import { file, HEAD, no, ok, project, set } from "./changes.mjs";

const NEXT = "cd".repeat(20);
const LAST = "ef".repeat(20);
const WAITING = "Fix the parser (newer changes are waiting)";
const answer = ({ name }) => (name === "ide.accept" ? ok({ commit: NEXT, branch: "main" }) : name === "ide.discard" ? ok({}) : undefined);

/** The agent writes once more: another content of `src/a.ts` and a new file. */
async function wrote(page) {
  page.at.sets = [set({ head: NEXT, total: 2 })];
  page.at.files = [file({ content: "c2" }), file({ path: "run.sh", status: "added", content: "c3" })];
  await page.refresh();
}

const read = async (t, held, given = {}) => {
  const page = await project(t, held, { answer, typed: "feat: x", ...given });
  await page.press(page.control.groups[0].resourceStates[0]);
  return page;
};

test("Accept of a set that changed since its files were opened lands nothing and names them", async (t) => {
  const page = await read(t);
  await wrote(page);
  assert.equal(page.control.groups[0].label, "Fix the parser (newer changes are waiting)");
  await page.act("accept");
  assert.deepEqual(page.sent("ide.accept"), []);
  assert.deepEqual(page.stand.asked, []);
  assert.deepEqual(page.stand.said, [["warning",
    "Newer changes of Fix the parser are waiting. Nothing was accepted. Changed since you read them: src/a.ts, run.sh.",
    "Open Them"]]);
});

test("Open Them shows each changed file and then Accept takes the new head", async (t) => {
  const page = await read(t, {}, { chosen: "Open Them" });
  await wrote(page);
  page.stand.ran.length = 0;
  await page.act("accept");
  assert.deepEqual(page.stand.ran.map(([name, ...args]) => [name, args[0].path, args.at(-1)]), [
    ["vscode.diff", "/src/a.ts", { preview: false }],
    ["vscode.open", "/run.sh", { preview: false }],
  ]);
  assert.equal(page.control.groups[0].label, "Fix the parser");
  await page.act("accept");
  assert.deepEqual(page.sent("ide.accept"), [{ id: "ag-1-1", head: NEXT, message: "feat: x" }]);
});

test("the set stays newer until every changed file was opened", async (t) => {
  const page = await read(t);
  await wrote(page);
  await page.press(page.control.groups[0].resourceStates[0]);
  assert.equal(page.control.groups[0].label, "Fix the parser (newer changes are waiting)");
  await page.press(page.control.groups[0].resourceStates[1]);
  assert.equal(page.control.groups[0].label, "Fix the parser");
});

test("a file that left the changes is named, and Open Them accepts that it left", async (t) => {
  const page = await read(t, { files: [file(), file({ path: "b" })] }, { chosen: "Open Them" });
  page.at.sets = [set({ head: NEXT })];
  page.at.files = [file()];
  await page.refresh();
  await page.act("accept");
  assert.match(page.stand.said[0][1], /Changed since you read them: b \(no longer changed\)\.$/u);
  assert.equal(page.control.groups[0].label, "Fix the parser");
});

test("files that come while the message is typed are named and not accepted", async (t) => {
  const page = await read(t);
  page.stand.vscode.window.showInputBox = async () => {
    await wrote(page);
    return "feat: x";
  };
  await page.act("accept");
  assert.deepEqual(page.sent("ide.accept"), []);
  assert.match(page.stand.said[0][1], /Nothing was accepted\. Changed since you read them/u);
});

test("Discard of a set that changed since its files were opened discards nothing", async (t) => {
  const page = await read(t, {}, { chosen: "Discard" });
  await wrote(page);
  await page.act("discard");
  assert.deepEqual(page.sent("ide.discard"), []);
  assert.match(page.stand.said[0][1], /^Newer changes of Fix the parser are waiting\. Nothing was discarded\./u);
});

test("an open diff of the old head says that it is old", async (t) => {
  const page = await read(t);
  assert.deepEqual(page.stand.threads(), []);
  await wrote(page);
  const [, , after] = page.stand.ran[0];
  assert.deepEqual(page.stand.threads().map((thread) => [thread.uri, thread.comments[0].body, thread.canReply]),
    [[after, "This diff is old. Newer changes are waiting.", false]]);
  page.at.sets = [set({ head: HEAD })];
  page.at.files = [file()];
  await page.refresh();
  assert.deepEqual(page.stand.threads(), []);
});

test("a set whose files were never opened is accepted at the head in the list", async (t) => {
  const page = await project(t, {}, { answer, typed: "feat: x" });
  await wrote(page);
  await page.act("accept");
  assert.deepEqual(page.sent("ide.accept"), [{ id: "ag-1-1", head: NEXT, message: "feat: x" }]);
});

test("a set that is no longer open says what it is, not that newer changes wait", async (t) => {
  const page = await read(t);
  page.at.sets = [set({ head: NEXT, open: false })];
  await page.refresh();
  assert.equal(page.control.groups[0].label, "Fix the parser (discarded, can be restored)");
});

test("a set that is read and still runs says both", async (t) => {
  const page = await read(t);
  page.at.sets = [set({ head: NEXT, running: true })];
  await page.refresh();
  assert.equal(page.control.groups[0].label, "Fix the parser (still working, newer changes are waiting)");
});

test("a diff whose document was closed gets no note at a later head", async (t) => {
  const page = await read(t);
  const [, , after] = page.stand.ran[0];
  page.stand.closed.fire({ uri: after });
  await wrote(page);
  assert.deepEqual(page.stand.threads(), []);
});

test("the note of an old diff goes when its set leaves the list", async (t) => {
  const page = await read(t);
  await wrote(page);
  assert.equal(page.stand.threads().length, 1);
  page.at.sets = [];
  await page.refresh();
  assert.deepEqual(page.stand.threads(), []);
});

test("closing the warning of a set whose files cannot be shown keeps what was read", async (t) => {
  const page = await read(t);
  page.at.sets = [set({ head: NEXT, problem: "too_large" })];
  await page.refresh();
  await page.act("discard");
  page.at.sets = [set({ head: NEXT })];
  page.at.files = [file({ content: "c2" })];
  await page.refresh();
  await page.act("accept");
  assert.deepEqual(page.sent("ide.accept"), []);
  assert.equal(page.control.groups[0].label, WAITING);
});

test("what was read outlives a reload of the editor", async (t) => {
  const page = await read(t);
  await wrote(page);
  const after = await page.reload();
  assert.equal(after.control.groups[0].label, WAITING);
  await after.act("accept");
  assert.deepEqual(after.sent("ide.accept"), []);
});

test("a diff the editor restores says that it is old when its set has moved on", async (t) => {
  let moved = false;
  const refused = ({ name }) => (moved && name === "ide.change_text" ? no("ide_changes_moved") : answer({ name }));
  const page = await read(t, {}, { answer: refused });
  const [, , restored] = page.stand.ran[0];
  await wrote(page);
  moved = true;
  const after = await page.reload();
  const [, before] = page.stand.ran[0];
  await assert.rejects(after.stand.readers.get("crazyagent-before")(before));
  await assert.rejects(after.stand.readers.get("crazyagent-after")(restored));
  assert.deepEqual(after.stand.threads().map((thread) => thread.uri), [restored]);
});

test("a set with more files than are kept is still newer after a reload", async (t) => {
  const many = Array.from({ length: 4000 }, (_, at) => file({ path: `src/${"long-name-".repeat(8)}${at}.ts` }));
  let files = many;
  const paged = ({ name, args }) =>
    name === "ide.change_files"
      ? ok({ files: files.slice(args.after, args.after + 150), next: args.after + 150 < files.length ? args.after + 150 : null })
      : answer({ name });
  const page = await read(t, {}, { answer: paged });
  assert.ok([...page.state.held.values()].join("").length < 300_000);
  page.at.sets = [set({ head: NEXT })];
  files = [...many, file()];
  const after = await page.reload();
  await after.act("accept");
  assert.deepEqual(after.sent("ide.accept"), []);
});

test("what was read of a set that is gone is dropped", async (t) => {
  const page = await read(t);
  assert.match([...page.state.held.values()].join(""), /ag-1-1/u);
  page.at.sets = [];
  page.at.reading = true;
  await page.refresh();
  assert.match([...page.state.held.values()].join(""), /ag-1-1/u);
  page.at.reading = false;
  await page.refresh();
  assert.doesNotMatch([...page.state.held.values()].join(""), /ag-1-1/u);
});

test("a file whose text was not served does not count as read", async (t) => {
  let refused = false;
  const served = ({ name, args }) =>
    refused && name === "ide.change_text" && args.side === "after" ? no("ide_change_unread") : answer({ name });
  const page = await read(t, {}, { answer: served });
  page.at.sets = [set({ head: NEXT })];
  page.at.files = [file({ content: "c2" })];
  await page.refresh();
  refused = true;
  await page.press(page.control.groups[0].resourceStates[0]);
  assert.equal(page.control.groups[0].label, WAITING);
  refused = false;
  page.at.sets = [set({ head: LAST })];
  await page.refresh();
  await page.press(page.control.groups[0].resourceStates[0]);
  assert.equal(page.control.groups[0].label, "Fix the parser");
});

test("Open Them takes only the named files that left as told", async (t) => {
  const left = Array.from({ length: 7 }, (_, at) => file({ path: `gone-${at}` }));
  const page = await read(t, { files: [file(), ...left] }, { chosen: "Open Them" });
  page.at.sets = [set({ head: NEXT })];
  page.at.files = [file()];
  await page.refresh();
  await page.act("accept");
  assert.match(page.stand.said[0][1], /gone-4 \(no longer changed\) and 2 more\.$/u);
  await page.act("accept");
  assert.match(page.stand.said[1][1], /gone-5 \(no longer changed\), gone-6 \(no longer changed\)\.$/u);
  assert.deepEqual(page.sent("ide.accept"), []);
});

test("a set with too many changed files sends the owner to the Changes page", async (t) => {
  const page = await read(t, {}, { chosen: "Open Changes" });
  page.at.sets = [set({ head: NEXT, total: 21 })];
  page.at.files = Array.from({ length: 21 }, (_, at) => file({ path: `f-${at}`, content: "c2" }));
  await page.refresh();
  page.stand.ran.length = 0;
  await page.act("accept");
  assert.equal(page.stand.said[0].at(-1), "Open Changes");
  assert.deepEqual(page.stand.ran, []);
  assert.equal(page.sent("ide.open_changes").length, 1);
});

test("a set that was restored starts unread", async (t) => {
  const page = await read(t);
  page.at.sets = [set({ head: NEXT, open: false })];
  await page.refresh();
  page.at.sets = [set({ head: LAST })];
  await page.refresh();
  assert.equal(page.control.groups[0].label, "Fix the parser");
});

test("Restore in the editor leaves the set unread", async (t) => {
  const restored = ({ name }) => (name === "ide.restore" ? ok({}) : answer({ name }));
  const page = await read(t, {}, { answer: restored });
  page.at.sets = [set({ head: NEXT, open: false })];
  const later = page.control.groups[0];
  await page.refresh();
  await page.act("restore", later);
  page.at.sets = [set({ head: LAST })];
  await page.refresh();
  assert.equal(page.control.groups[0].label, "Fix the parser");
});

test("a decision on an agent that could not be checked says to stop it first", async (t) => {
  const unchecked = ({ name }) =>
    name === "ide.accept" || name === "ide.discard" ? no("agents_changes_unchecked") : undefined;
  const page = await read(t, {}, { answer: unchecked, chosen: "Discard" });
  await page.act("accept");
  await page.act("discard");
  const told = page.stand.said.filter(([, line]) => line.includes("Stop the agent first"));
  assert.equal(told.length, 2);
});
