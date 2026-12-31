import assert from "node:assert/strict";
import test from "node:test";

import { file, HEAD, no, ok, project, set } from "./changes.mjs";

test("each set is a group of its files with its state, and the badge counts the open ones", async (t) => {
  const sets = [
    set({ running: true, total: 2 }),
    set({ id: "ag-1-2", name: "Big", head: "1", total: 0, problem: "too_large" }),
    set({ id: "ag-1-3", name: "Lost", head: null, total: 0, problem: "unread" }),
    set({ id: "ag-1-4", name: "Old", open: false }),
  ];
  const { control, peer } = await project(t, { sets, files: [file(), file({ path: "b", status: "deleted" })], more: true });
  assert.equal(control.label, "CrazyAgent changes");
  assert.equal(control.inputBox.visible, false);
  assert.equal(control.count, 2);
  assert.deepEqual(control.groups.map((group) => [group.label, group.contextValue, group.resourceStates.length]), [
    ["Fix the parser (still working)", "open", 2],
    ["Big (too large to show here)", "large", 0],
    ["Lost (CrazyAgent couldn't read these changes)", "unread", 0],
    ["Old (discarded, can be restored)", "aside", 2],
    ["More changes are on the Changes page", undefined, 0],
  ]);
  const read = peer.calls.filter((call) => call.name === "ide.change_files").map((call) => call.args.id);
  assert.deepEqual(read, ["ag-1-1", "ag-1-4"]);
});

test("a file says what happened to it, and its name shows no hidden character", async (t) => {
  const files = [
    file({ path: "new.ts", old_path: "old\u202e.ts", status: "renamed", marks: ["program", "settings"] }),
    file({ path: "gone\u0007\u202etxt.exe", status: "deleted" }),
    file({ path: "raw.bin", status: "added", kind: "binary" }),
  ];
  const { control } = await project(t, { files });
  const rows = control.groups[0].resourceStates;
  assert.deepEqual(rows.map((row) => row.resourceUri.path), [
    "/p/.crazyagent/worktrees/ag-1-1/new.ts",
    "/p/.crazyagent/worktrees/ag-1-1/gone\ufffdtxt.exe",
    "/p/.crazyagent/worktrees/ag-1-1/raw.bin",
  ]);
  assert.deepEqual(rows.map(({ decorations }) => [decorations.tooltip, decorations.strikeThrough, decorations.iconPath.id]), [
    ["Renamed from old\ufffd.ts\nCan run as a program\nIDE settings", false, "diff-renamed"],
    ["Deleted", true, "diff-removed"],
    ["Added\nBinary\nThis opens the agent's current file. Accept takes the version CrazyAgent read.", false, "diff-added"],
  ]);
});

test("the files are read again only when the head is another one", async (t) => {
  const { at, control, refresh, sent } = await project(t);
  const [row] = control.groups[0].resourceStates;
  await refresh();
  assert.equal(sent("ide.change_files").length, 1);
  assert.equal(control.groups[0].resourceStates[0], row, "a list that did not change draws nothing");
  at.sets = [set({ head: "cd".repeat(20) })];
  at.files = [file({ path: "b" }), file({ path: "c" })];
  await refresh();
  assert.equal(sent("ide.change_files").length, 2);
  assert.equal(control.groups[0].resourceStates.length, 2);
  assert.equal(control.made, 1, "the group stays the same one");
  t.mock.timers.tick(5_000);
  await refresh();
  assert.ok(sent("ide.changes").length >= 4);
});

test("files that come in pages are all listed, and none while a page is refused", async (t) => {
  let refuse = false;
  const { at, control, refresh } = await project(t, { sets: [] }, {
    answer: ({ name, args }) => {
      if (name !== "ide.change_files") return undefined;
      if (args.after === 0) return ok({ files: [file({ path: "a" })], next: 1 });
      return refuse ? no("ide_changes_moved") : ok({ files: [file({ path: "b" })], next: null });
    },
  });
  refuse = true;
  at.sets = [set({ total: 2 })];
  await refresh();
  assert.deepEqual([control.groups[0].contextValue, control.groups[0].resourceStates.length], ["unread", 0]);
  refuse = false;
  await refresh();
  assert.deepEqual([control.groups[0].contextValue, control.groups[0].resourceStates.length], ["open", 2]);
});

test("a host that is gone or refuses is one line, and the sets come back after it", async (t) => {
  let answer = "hang up";
  const { control, refresh } = await project(t, {}, { answer: ({ name }) => (name === "ide.changes" ? answer : undefined) });
  assert.deepEqual(control.groups.map(({ label }) => label), ["The changes come back when CrazyAgent is running again."]);
  answer = no("ide_agents_unavailable");
  await refresh();
  assert.deepEqual(control.groups.map(({ label }) => label), ["CrazyAgent could not reach its agents."]);
  answer = undefined;
  await refresh();
  assert.deepEqual(control.groups.map(({ label }) => label), ["Fix the parser"]);
  answer = no("ide_changes_too_many");
  await refresh();
  assert.deepEqual(control.groups.map(({ label }) => label), ["Fix the parser"]);
});

test("Accept sends the head that was shown and the typed message, and says the commit", async (t) => {
  const commit = "0123456789".repeat(4);
  const page = await project(t, { sets: [set({ running: true })] }, {
    typed: "feat: parser",
    answer: ({ name }) => (name === "ide.accept" ? ok({ commit, branch: "main" }) : undefined),
  });
  const [group] = page.control.groups;
  await page.act("accept", group);
  assert.deepEqual(page.sent("ide.accept"), [{ id: "ag-1-1", head: HEAD, message: "feat: parser" }]);
  const [{ title, prompt, value, validateInput }] = page.stand.asked;
  assert.equal(title, "Accept Fix the parser");
  assert.equal(prompt, "Commit message. CrazyAgent puts these changes on main. The agent stops.");
  assert.equal(value, "agent: Fix the parser");
  for (const bad of [" ", "-m x", "a\u0007", "\u00e9".repeat(2049)]) assert.match(validateInput(bad), /^Write a commit message/u);
  for (const good of ["a", "a\n\tb", "\u00e9".repeat(2048)]) assert.equal(validateInput(good), undefined);
  assert.deepEqual(page.stand.said, [["info", "Accepted as 0123456 on main."]]);
  assert.ok(page.sent("ide.changes").some(({ anew }) => anew === true));
});

test("an input box left open does not accept files that came meanwhile", async (t) => {
  const page = await project(t, {}, { answer: ({ name }) => (name === "ide.accept" ? no("ide_changes_moved") : undefined) });
  page.stand.vscode.window.showInputBox = async () => {
    page.at.sets = [set({ head: "cd".repeat(20) })];
    await page.refresh();
    return "feat: parser";
  };
  await page.act("accept");
  assert.equal(page.sent("ide.accept")[0].head, HEAD);
  assert.match(page.stand.said[0][1], /nothing was done/u);
});

test("nothing is accepted without a message or for a group that cannot be accepted", async (t) => {
  const sets = [set(), set({ id: "ag-1-2", problem: "too_large" }), set({ id: "ag-1-3", open: false })];
  const page = await project(t, { sets });
  await page.act("accept");
  page.stand.vscode.window.showInputBox = async () => "feat: x";
  await page.act("accept", page.control.groups[1]);
  await page.act("accept", page.control.groups[2]);
  await page.act("accept", { id: "set:ag-9-9" });
  await page.act("restore");
  await page.act("discard", page.control.groups[2]);
  for (const name of ["ide.accept", "ide.restore", "ide.discard"]) assert.deepEqual(page.sent(name), [], name);
});

test("Discard asks first, Restore does not, and each says what came of it", async (t) => {
  const answer = ({ name }) => (["ide.discard", "ide.restore"].includes(name) ? ok({}) : undefined);
  const kept = await project(t, {}, { answer });
  await kept.act("discard");
  assert.deepEqual(kept.sent("ide.discard"), []);
  const [, asked, options, button] = kept.stand.said[0];
  assert.deepEqual([asked, options, button],
    ["Discard the changes of Fix the parser?", { modal: true, detail: "You can restore them." }, "Discard"]);
  t.mock.timers.reset();
  const page = await project(t, { sets: [set(), set({ id: "ag-1-2", open: false })] }, { answer, chosen: "Discard" });
  await page.act("discard");
  await page.act("restore", page.control.groups[1]);
  assert.deepEqual(page.sent("ide.discard"), [{ id: "ag-1-1", head: HEAD }]);
  assert.deepEqual(page.sent("ide.restore"), [{ id: "ag-1-2" }]);
  assert.deepEqual(page.stand.said.slice(1), [
    ["info", "Discarded. You can restore these changes."],
    ["info", "Restored. The changes are ready to review again."],
  ]);
});

test("a choice only the Changes page offers comes with a button that opens it", async (t) => {
  let code = "agents_your_files_in_the_way";
  let open = ok({});
  const page = await project(t, {}, {
    typed: "feat: x", chosen: "Open Changes",
    answer: ({ name }) => (name === "ide.accept" ? no(code) : name === "ide.open_changes" ? open : undefined),
  });
  await page.act("accept");
  assert.deepEqual(page.stand.said, [["warning", "Files of yours are in the way. The Changes page can commit them first.", "Open Changes"]]);
  assert.deepEqual(page.sent("ide.open_changes"), [{}]);
  open = no("ide_changes_page_closed");
  await page.act("accept");
  assert.deepEqual(page.stand.said.at(-1), ["warning", "Open the project's Changes tab in CrazyAgent."]);
  code = "agents_head_detached";
  await page.act("accept");
  assert.deepEqual(page.stand.said.at(-1), ["warning", "Your project is not on a branch. Check one out and try again."]);
  assert.equal(page.sent("ide.open_changes").length, 2);
});

test("a changed file opens as a diff, an added or deleted one as its only side", async (t) => {
  const files = [
    file({ path: "new.ts", old_path: "old.ts", status: "renamed" }),
    file({ path: "add.ts", status: "added" }),
    file({ path: "gone.ts", status: "deleted" }),
    file({ path: "raw.bin", kind: "binary" }),
  ];
  const { control, stand, press } = await project(t, { files });
  for (const [at, row] of control.groups[0].resourceStates.entries()) await press(row, at === 0);
  const shown = stand.ran.map(([name, ...args]) => [name, ...args.map((arg) => (arg.scheme ? [arg.scheme, arg.path] : arg))]);
  assert.deepEqual(shown, [
    ["vscode.diff", ["crazyagent-before", "/old.ts"], ["crazyagent-after", "/new.ts"], "new.ts (Fix the parser)", { preserveFocus: true }],
    ["vscode.open", ["crazyagent-after", "/add.ts"], { preserveFocus: false }],
    ["vscode.open", ["crazyagent-before", "/gone.ts"], { preserveFocus: false }],
    ["vscode.open", ["file", "/p/.crazyagent/worktrees/ag-1-1/raw.bin"], { preserveFocus: false }],
  ]);
});

test("a diff whose sides can look equal says why in its title", async (t) => {
  const files = [file({ marks: ["endings", "encoding"] })];
  const { control, stand, press } = await project(t, { files });
  await press(control.groups[0].resourceStates[0]);
  assert.equal(stand.ran[0][3],
    "src/a.ts (Fix the parser) - Line endings changed, which looks the same - Not UTF-8, so changed bytes can look the same");
});

test("a change with no text opens nothing and says what it is", async (t) => {
  const files = [
    file({ path: "bad\ufffd", named: false }),
    file({ path: "module", kind: "submodule" }),
    file({ path: "added", kind: "submodule", status: "added" }),
    file({ path: "raw.bin", kind: "binary", status: "deleted" }),
  ];
  const { control, stand, press } = await project(t, { files });
  for (const row of control.groups[0].resourceStates) await press(row);
  assert.deepEqual(stand.ran, []);
  assert.deepEqual(stand.said, [
    ["info", "The name of this file is not UTF-8, so it cannot be opened here."],
    ["info", "This is a submodule. The change points it at another commit, so there is no text to show."],
    ["info", "This is a submodule that the change adds, so there is no text to show."],
    ["info", "This is a binary file, so there is no text to show."],
  ]);
});

test("a change of the file mode alone says so and opens no two equal sides", async (t) => {
  const files = [
    file({ path: "run.sh", same: true, marks: ["program", "mode"] }),
    file({ path: "off.sh", same: true, marks: ["mode"] }),
  ];
  const { control, stand, press } = await project(t, { files });
  for (const row of control.groups[0].resourceStates) await press(row);
  assert.deepEqual(stand.ran, []);
  assert.deepEqual(stand.said, [
    ["info", "Only the file mode changed: run.sh can now run as a program."],
    ["info", "Only the file mode changed: off.sh can no longer run as a program."],
  ]);
});

test("a renamed file whose mode changed still opens as a diff", async (t) => {
  const files = [file({ path: "b.sh", old_path: "a.sh", status: "renamed", same: true, marks: ["program", "mode"] })];
  const { control, stand, press } = await project(t, { files });
  await press(control.groups[0].resourceStates[0]);
  assert.equal(stand.ran[0][0], "vscode.diff");
  assert.deepEqual(stand.said, []);
});

test("the Accept prompt says what the files are, not only their tooltips", async (t) => {
  const programs = ["a", "b", "c", "d"].map((path) => file({ path, marks: ["program"] }));
  const files = [
    ...programs,
    file({ path: "off", marks: ["mode"] }),
    file({ path: "lead", kind: "link" }),
    file({ path: "lib", kind: "submodule" }),
    file({ path: ".gitattributes", marks: ["attributes"] }),
    file({ path: ".gitmodules", marks: ["modules"] }),
    file({ path: ".vscode/tasks.json", marks: ["settings"] }),
    file({ path: "crlf.txt", marks: ["endings"] }),
  ];
  const { stand, act } = await project(t, { files }, { typed: undefined });
  await act("accept");
  assert.equal(stand.asked[0].prompt, "Commit message. CrazyAgent puts these changes on main."
    + " Can run as a program: a, b, c and 1 more. No longer runs as a program: off. Symlink: lead. Submodule: lib."
    + " Changes .gitattributes: .gitattributes. Changes .gitmodules: .gitmodules. IDE settings: .vscode/tasks.json."
    + " Line endings changed: crlf.txt.");
});

test("a side is read page by page from the host at the head it was opened at", async (t) => {
  const path = "odd \u202e#?%.ts";
  const { control, stand, press, sent, at, refresh } = await project(t, { files: [file({ path })] }, {
    answer: ({ name, args }) => {
      if (name !== "ide.change_text") return undefined;
      return args.page === 0 ? ok({ text: `${args.side} `, next: 1 }) : ok({ text: "end", next: null });
    },
  });
  await press(control.groups[0].resourceStates[0]);
  at.sets = [];
  await refresh();
  const [, before, after] = stand.ran[0];
  assert.equal(await stand.readers.get("crazyagent-before")(before), "before end");
  assert.equal(await stand.readers.get("crazyagent-after")(after), "after end");
  assert.deepEqual(sent("ide.change_text").at(-1), { id: "ag-1-1", head: HEAD, path, side: "after", page: 1 });
  assert.doesNotMatch(after.path, /\u202e/u);
});

test("a side that cannot be read says why and shows no text", async (t) => {
  const { control, stand, press } = await project(t, {}, {
    answer: ({ name }) => (name === "ide.change_text" ? no("ide_changes_moved") : undefined),
  });
  await press(control.groups[0].resourceStates[0]);
  const read = stand.readers.get("crazyagent-after");
  await assert.rejects(async () => read(stand.ran[0][2]), /files changed since/u);
  const forged = stand.vscode.Uri.from({ scheme: "crazyagent-after", path: "/x", query: "[1]" });
  assert.throws(() => read(forged), /not part of the changes/u);
});

test("a name an agent wrote draws no link and no icon", async (t) => {
  const name = "[Sign in](command:evil) $(flame)\u202e";
  const { control, stand, act } = await project(t, { sets: [set({ name })] }, { chosen: undefined });
  assert.equal(control.groups[0].label, "[Sign in] (command:evil) $ (flame)");
  await act("discard");
  assert.doesNotMatch(stand.said[0][1], /\]\(|\$\(|\u202e/u);
});
