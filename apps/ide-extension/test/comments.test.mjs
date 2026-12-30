import assert from "node:assert/strict";
import test from "node:test";

import { file, HEAD, no, ok, project, set } from "./changes.mjs";

const FILE = "/p/.crazyagent/worktrees/ag-1-1/src/a.ts";
const thread = (uri, line = 4) => ({
  uri, range: { start: { line } }, comments: [], canReply: true, gone: false, dispose() { this.gone = true; },
});
const answered = (reply) => ({ answer: ({ name }) => (name === "ide.change_comment" ? reply() : undefined) });

test("lines of an open set's changed files can be commented on, and no others", async (t) => {
  const files = [
    file(),
    file({ path: "gone.ts", status: "deleted" }),
    file({ path: "raw.bin", kind: "binary" }),
    file({ path: "new.ts", old_path: "old.ts", status: "renamed" }),
  ];
  const sets = [set(), set({ id: "ag-1-2", open: false })];
  const { stand, control, press } = await project(t, { sets, files });
  const [{ commentingRangeProvider: { provideCommentingRanges }, label }] = stand.commenting;
  assert.equal(label, "Comment for the agent");
  const { file: at, from } = stand.vscode.Uri;
  const ranges = (uri) => provideCommentingRanges({ uri, lineCount: 9 }).map((range) => range.at);
  await press(control.groups[0].resourceStates[3]);
  const [, before, after] = stand.ran[0];
  for (const uri of [at(FILE), at(FILE.replace("src/a.ts", "new.ts")), after]) assert.deepEqual(ranges(uri), [[0, 0, 8, 0]], `${uri}`);
  const side = (head, path) => from({ scheme: "crazyagent-after", path: "/x", query: JSON.stringify(["ag-1-1", head, path]) });
  const closed = [
    before, at("/p/src/a.ts"), at(FILE.replace("a.ts", "b.ts")), at(FILE.replace("src/a.ts", "gone.ts")),
    at(FILE.replace("src/a.ts", "raw.bin")), at(FILE.replace("ag-1-1", "ag-1-2")), side("0", "src/a.ts"),
    from({ scheme: "untitled", path: FILE }),
  ];
  for (const uri of closed) assert.deepEqual(ranges(uri), [], `${uri}`);
  assert.deepEqual(ranges(side(HEAD, "src/a.ts")), [[0, 0, 8, 0]]);
});

test("a comment goes with its file and line and is shown as sent, as plain text", async (t) => {
  const { stand, sent } = await project(t, {}, answered(() => ok({})));
  const at = thread(stand.vscode.Uri.file(FILE));
  const written = `${"\u{1F600}".repeat(199)}ab`;
  stand.documents.push({ uri: at.uri, lineCount: 9, lineAt: (line) => ({ text: line === 4 ? written : "other" }) });
  await stand.commands.get("crazyagent.comments.send")({ thread: at, text: "[why](command:x)?" });
  const quoted = `${"\u{1F600}".repeat(199)}a`;
  assert.deepEqual(sent("ide.change_comment"), [{ id: "ag-1-1", head: HEAD, path: "src/a.ts", line: 5, quoted, text: "[why](command:x)?" }]);
  assert.deepEqual(stand.said, [["info", "Sent to Fix the parser with its file and line."]]);
  const [shown] = at.comments;
  assert.deepEqual([shown.author.name, shown.label, shown.body.isTrusted, at.canReply], ["You", "Sent", undefined, false]);
  assert.equal(shown.body.value, "\\[why\\]\\(command:x\\)?");
});

test("a comment that did not go stays with its text and can be sent again", async (t) => {
  let reply = no("agents_not_running");
  const { stand, sent } = await project(t, {}, answered(() => reply));
  const send = stand.commands.get("crazyagent.comments.send");
  const at = thread(stand.vscode.Uri.file(FILE));
  await send({ thread: at, text: "why?" });
  assert.deepEqual([at.comments[0].label, at.comments[0].body.value, at.canReply], ["Not sent", "why?", true]);
  assert.deepEqual(stand.said.at(-1), ["warning", "Not sent. The agent has stopped. Start it again in CrazyAgent."]);
  reply = "hang up";
  await send({ thread: at, text: "why?" });
  assert.match(stand.said.at(-1)[1], /could not confirm the agent got this comment/u);
  reply = ok({});
  await send({ thread: at, text: "why?" });
  assert.equal(at.comments[0].label, "Sent");
  assert.equal(sent("ide.change_comment").length, 3);
  for (const text of [" ", "\u00e9".repeat(1025)]) await send({ thread: thread(at.uri), text });
  assert.equal(sent("ide.change_comment").length, 3);
  assert.deepEqual(stand.said.at(-1), ["warning", "Not sent. Write a comment of up to 2048 bytes."]);
});

test("a file that changed under an open diff takes no comment, and closed sets lose theirs", async (t) => {
  const { stand, at: held, refresh, sent, control, press } = await project(t, {}, answered(() => ok({})));
  const send = stand.commands.get("crazyagent.comments.send");
  await press(control.groups[0].resourceStates[0]);
  const kept = thread(stand.vscode.Uri.file(FILE));
  await send({ thread: kept, text: "one" });
  held.sets = [set({ head: "cd".repeat(20) })];
  await refresh();
  const old = thread(stand.ran[0][2]);
  await send({ thread: old, text: "two" });
  assert.equal(sent("ide.change_comment").length, 1);
  assert.match(stand.said.at(-1)[1], /^Not sent\. The agent's files changed/u);
  assert.equal(kept.gone, false);
  held.sets = [set({ open: false })];
  await refresh();
  assert.equal(kept.gone, true);
});
