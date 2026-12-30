import assert from "node:assert/strict";
import test from "node:test";

import { file, HEAD, ok, project, set } from "./changes.mjs";

const NEXT = "cd".repeat(20);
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
