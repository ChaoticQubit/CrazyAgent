import assert from "node:assert/strict";
import { test } from "node:test";

const { createEditorAsks } = await import("../frontend/editor-asks.js");
const { createPageActs } = await import("../frontend/page-acts.js");

const settle = async () => {
  for (let turn = 0; turn < 12; turn += 1) await new Promise((done) => setImmediate(done));
};
const PLAN = {
  line: "make build", folder: "/p", access: "own_branch", network: "open", mode: "type_and_run",
  digest: "ab".repeat(32),
};

/** The asks over an editor that opens as `opened` says, a host that answers each action with
 * the next of `answers`, and an owner who says `approve`. */
function rig({ opened = { open: true }, answers = [PLAN, { ran: true }], approve = true } = {}) {
  const seen = { actions: [], told: [], went: [], sheets: [], terminals: [] };
  const invoke = async (command, args) => {
    seen.actions.push([command, args]);
    const next = answers.length > 1 ? answers.shift() : answers[0];
    if (typeof next === "string") throw next;
    return next;
  };
  const box = {
    until: async () => opened,
    tell: (project, words, offer = null) => seen.told.push({ project, words, offer }),
  };
  const asks = createEditorAsks({ invoke, box, timers: { setTimeout: (run) => setImmediate(run) } });
  const page = {
    ask: async (plan) => { seen.sheets.push(plan); return { approve }; },
    go: (hash) => seen.went.push(hash),
    terminals: { run: (plugin, id) => { seen.terminals.push([plugin, id]); return true; } },
  };
  const press = async (id, plugin = "project-ui") => {
    const taken = asks.press(plugin, id, null, page);
    await settle();
    return taken;
  };
  return { seen, press, asks, page, last: () => seen.told.at(-1) };
}

test("a run opens the editor, asks with the plan and sends the line's place and digest", async () => {
  const app = rig();
  assert.equal(await app.press("editor:run:p1:3:1"), true);
  assert.deepEqual(app.seen.went, ["#/project/p1/ide"]);
  assert.match(app.seen.told[0].words, /once the editor is open/u);
  assert.deepEqual(app.seen.sheets, [{ kind: "run", ...PLAN, place: "editor", changed: false }]);
  assert.deepEqual(app.seen.actions, [
    ["editor_ask", { project: "p1", action: { plan: { version: 3, line: 1 } } }],
    ["editor_ask", { project: "p1", action: { run: { version: 3, line: 1, digest: PLAN.digest } } }],
  ]);
  assert.equal(app.last().words, "Typed into a new terminal in the editor.");
});

test("a line typed only is left for the owner to run", async () => {
  const app = rig({ answers: [{ ...PLAN, mode: "type_only" }, { ran: true }] });
  await app.press("editor:run:p1:3:1");
  assert.equal(app.last().words, "Typed into a new terminal in the editor. Press Enter there.");
});

test("an editor that is not listening yet is tried again, and not for ever", async () => {
  const late = rig({ answers: [PLAN, "editor_not_listening", "editor_not_listening", { ran: true }] });
  await late.press("editor:run:p1:3:1");
  assert.equal(late.seen.actions.length, 4);
  assert.match(late.last().words, /^Typed into/u);
  const never = rig({ answers: [PLAN, "editor_not_listening"] });
  await never.press("editor:run:p1:3:1");
  await settle();
  await settle();
  assert.equal(never.seen.actions.length, 13);
  assert.match(never.last().words, /nothing ran/u);
});

test("a lost answer is never sent again and is not said to have run nothing", async () => {
  const app = rig({ answers: [PLAN, "host_unanswered"] });
  await app.press("editor:run:p1:3:1");
  assert.equal(app.seen.actions.length, 2);
  assert.match(app.last().words, /may not have run/u);
});

test("an editor that cannot open offers the Terminals tab for the same line", async () => {
  const app = rig({ opened: { code: "editor_server_start_failed" } });
  await app.press("editor:run:p1:3:1");
  assert.deepEqual(app.seen.actions, []);
  assert.equal(app.last().words, "The command was not run in the editor.");
  assert.equal(app.last().offer.label, "Run it in the Terminals tab");
  app.last().offer.run();
  assert.deepEqual(app.seen.terminals, [["project-ui", "term:run:p1:3:1"]]);
});

test("a declined command and an owner who left send nothing to run", async () => {
  const declined = rig({ approve: false });
  await declined.press("editor:run:p1:3:1");
  assert.equal(declined.seen.actions.length, 1);
  assert.equal(declined.last().words, "");
  const left = rig({ opened: { left: true } });
  await left.press("editor:run:p1:3:1");
  assert.deepEqual(left.seen.actions, []);
});

test("a changed command says so, and only the project page may press", async () => {
  const app = rig({ answers: [PLAN, "terminal_command_changed"] });
  await app.press("editor:run:p1:3:1");
  assert.match(app.last().words, /changed\. Nothing ran/u);
  const other = rig();
  assert.equal(await other.press("editor:run:p1:3:1", "evil-ui"), false);
  assert.equal(await other.press("editor:run:p1:3"), false);
  assert.deepEqual(other.seen.went, []);
});

test("a press on a placed page reaches the editor and not the page's plugin", async () => {
  const seen = [];
  const editor = { press: (plugin, id, button, page) => { seen.push([plugin, id, Object.keys(page).sort()]); return true; } };
  const act = createPageActs({
    document: {}, terminals: null, ask: {}, route: () => ({ name: "project", id: "p1" }), go: () => {},
    pool: { deaf: () => false, press: () => assert.fail("the plugin heard of it") }, editor,
  });
  const entry = { plugin: {}, place: { plugin: "project-ui" }, note: { textContent: "" } };
  assert.equal(act(entry, "editor:run:p1:3:1"), true);
  assert.deepEqual(seen, [["project-ui", "editor:run:p1:3:1", ["ask", "go", "route", "terminals"]]]);
});

const BUTTON = (path) => ({ previousElementSibling: { textContent: path } });
const show = async (app, id, path, plugin = "changes-ui", route = { name: "project", id: "p1" }) => {
  const taken = app.asks.press(plugin, id, BUTTON(path), { ...app.page, route });
  await settle();
  return taken;
};

test("a shown file is named by the text beside the press, in the agent's copy at its line", async () => {
  const app = rig({ answers: [{ shown: true }] });
  assert.equal(await show(app, "editor:show:a1:12", "src/a b.ts"), true);
  assert.equal(await show(app, "editor:show:-:0", "secrets.env", "github-ui"), true);
  assert.deepEqual(app.seen.went, ["#/project/p1/ide", "#/project/p1/ide"]);
  assert.deepEqual(app.seen.actions.map(([, args]) => args.action), [
    { reveal: { agent: "a1", path: "src/a b.ts", line: 12 } },
    { reveal: { agent: null, path: "secrets.env", line: null } },
  ]);
  assert.equal(app.last().words, "");
});

test("a file is asked for again until the editor listens", async () => {
  const app = rig({ answers: ["editor_not_listening", { shown: true }] });
  await show(app, "editor:show:-:0", "a.ts");
  assert.equal(app.seen.actions.length, 2);
  assert.equal(app.last().words, "");
});

test("a file that cannot be shown says why, and a hidden name is never sent", async () => {
  const gone = rig({ answers: ["ide_agent_unknown"] });
  await show(gone, "editor:show:a1:0", "a.ts");
  assert.match(gone.last().words, /copy is no longer there/u);
  const shut = rig({ opened: { code: "editor_server_start_failed" } });
  await show(shut, "editor:show:-:0", "a.ts");
  assert.equal(shut.last().words, "The file was not shown.");
  const app = rig();
  for (const name of ["", "a\u202eb", "a\nb", "x".repeat(1025)]) await show(app, "editor:show:-:0", name);
  assert.equal(await show(app, "editor:show:-:0", "a.ts", "evil-ui"), false);
  assert.equal(await show(app, "editor:show:-:0", "a.ts", "changes-ui", { name: "home" }), true);
  assert.deepEqual(app.seen.actions, []);
});
