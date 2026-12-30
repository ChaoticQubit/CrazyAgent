import assert from "node:assert/strict";
import test from "node:test";

import { file, HEAD, project, set } from "./changes.mjs";

const COPY = "/p/.crazyagent/worktrees/ag-1-1";
const setting = (over) => file({ path: ".vscode/tasks.json", marks: ["settings"], ...over });
const warnings = (stand) => stand.said.filter(([level]) => level === "warning").map(([, text]) => text);

test("a settings file an open set changed is marked, in its copy and in the diff", async (t) => {
  const { stand } = await project(t, { files: [file(), setting()] });
  const [{ provideFileDecoration }] = stand.marking;
  const { file: at, from } = stand.vscode.Uri;
  const side = from({ scheme: "crazyagent-after", path: "/x", query: JSON.stringify(["ag-1-1", HEAD, ".vscode/tasks.json"]) });
  for (const uri of [at(`${COPY}/.vscode/tasks.json`), side]) {
    const { badge, tooltip, color, propagate } = provideFileDecoration(uri);
    assert.deepEqual([badge, tooltip, color.id, propagate],
      ["!", "IDE settings: changes how the IDE behaves in this project", "list.warningForeground", true]);
  }
  for (const path of [`${COPY}/src/a.ts`, "/p/.vscode/tasks.json", "/p/.crazyagent/worktrees/ag-2-2/.vscode/tasks.json"]) {
    assert.equal(provideFileDecoration(at(path)), undefined, path);
  }
});

test("the owner is warned once, and again only when a settings file is written anew", async (t) => {
  const files = ["a", "b", "c", "d\u202e", "e"].map((name) => setting({ path: `.vscode/${name}` }));
  const { at, stand, refresh } = await project(t, { files });
  assert.deepEqual(warnings(stand), [
    "Fix the parser changed IDE settings: .vscode/a, .vscode/b, .vscode/c and 2 more. Check them before you accept: they change how the IDE behaves in this project.",
  ]);
  at.sets = [set({ head: "cd".repeat(20) })];
  at.files = [...files, file()];
  await refresh();
  assert.equal(warnings(stand).length, 1, "another file changed");
  at.sets = [set({ head: "ef".repeat(20) })];
  at.files = [setting({ content: "c2" })];
  await refresh();
  assert.equal(warnings(stand).length, 2);
  assert.match(warnings(stand)[1], /changed IDE settings: \.vscode\/tasks\.json\. Check/u);
});

test("a set that is set aside is not warned of or marked", async (t) => {
  const { stand } = await project(t, { sets: [set({ open: false })], files: [setting()] });
  assert.deepEqual(warnings(stand), []);
  const [{ provideFileDecoration }] = stand.marking;
  assert.equal(provideFileDecoration(stand.vscode.Uri.file(`${COPY}/.vscode/tasks.json`)), undefined);
});

test("the side bar lists the same sets, and a press shows them in Source Control", async (t) => {
  const sets = [set({ total: 2 }), set({ id: "ag-1-2", name: "Big", total: 0, problem: "too_large" }), set({ id: "ag-1-3", open: false })];
  const { at, stand, refresh } = await project(t, { sets });
  const view = stand.views.get("crazyagent.changes");
  const groups = view.rows();
  assert.deepEqual(groups.map(({ item }) => item.label), ["Open", "Can restore"]);
  const [open, aside] = groups.map(({ node }) => view.rows(node).map(({ item }) => [item.label, item.description, item.command.command]));
  assert.deepEqual(open, [
    ["Fix the parser", "2 files", "workbench.view.scm"],
    ["Big", "too large to show here", "workbench.view.scm"],
  ]);
  assert.deepEqual(aside, [["Fix the parser", "1 file", "workbench.view.scm"]]);
  assert.equal(view.message, undefined);
  at.sets = [];
  for (const [reading, line] of [[true, "Reading the changes."], [false, "No change sets waiting."]]) {
    at.reading = reading;
    const next = view.next();
    await refresh();
    await next;
    assert.deepEqual([view.rows(), view.message], [[], line]);
  }
});
