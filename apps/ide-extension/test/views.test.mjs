import assert from "node:assert/strict";
import { mkdirSync, mkdtempSync, readdirSync, readFileSync, rmSync, symlinkSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import test from "node:test";

import { host, secrets } from "./host.mjs";
import { editor, load, part } from "./vscode.mjs";

const agent = (over) => ({
  id: "a1", name: "Fix the parser", harness: "claude", state: "running", terminal: true, worktree: null, ...over,
});

async function started(t, stand, env) {
  const before = { ...process.env };
  Object.assign(process.env, env);
  const context = { subscriptions: [], secrets: secrets() };
  t.after(() => {
    for (const held of context.subscriptions) held.dispose();
    process.env = before;
  });
  const extension = load(stand);
  const first = new Map();
  const create = stand.vscode.window.createTreeView;
  stand.vscode.window.createTreeView = (id, options) => {
    const made = create(id, options);
    first.set(id, made.next());
    return made;
  };
  extension.activate(context);
  await Promise.all(first.values());
  return { agents: stand.views.get("crazyagent.agents"), changes: stand.views.get("crazyagent.changes"), context: stand.views.get("crazyagent.context") };
}

function project(t, files) {
  const root = mkdtempSync(join(tmpdir(), "ca-p-"));
  t.after(() => rmSync(root, { recursive: true, force: true }));
  for (const file of files) {
    mkdirSync(join(root, file, ".."), { recursive: true });
    writeFileSync(join(root, file), "x");
  }
  return root;
}

const listing = (rows) => (call) => (call.name === "ide.agents" ? { kind: "ok", data: rows } : undefined);

test("running agents stand apart from the rest, each with what can be done with it", async (t) => {
  const rows = [
    agent({ worktree: "/w/a1" }),
    agent({ id: "a2", name: "Old\u202e\u0007 work", state: "finished", terminal: false }),
    agent({ id: "a3", name: "No terminal", terminal: false }),
  ];
  const peer = await host(t, listing(rows));
  const { agents } = await started(t, editor(), peer.env);
  const groups = agents.rows();
  assert.deepEqual(groups.map(({ item }) => item.label), ["Running", "Ended"]);
  const [running, ended] = groups.map(({ node }) => agents.rows(node));
  assert.deepEqual(running.map(({ item }) => [item.label, item.description, item.contextValue]), [
    ["Fix the parser", "claude, running", "agent message worktree"],
    ["No terminal", "claude, running", "agent message"],
  ]);
  assert.deepEqual(ended.map(({ item }) => [item.label, item.contextValue]), [["Old work", "agent"]]);
  assert.equal(agents.message, undefined);
});

test("a message goes to its agent and says it went", async (t) => {
  const peer = await host(t, listing([agent()]));
  const stand = editor({ typed: "Look at line 3" });
  const { agents } = await started(t, stand, peer.env);
  const [row] = agents.rows(agents.rows()[0].node);
  await stand.commands.get("crazyagent.agents.message")(row.node);
  const sent = peer.calls.find((call) => call.name === "ide.agent_message");
  assert.deepEqual(sent.args, { agent: "a1", text: "Look at line 3" });
  assert.deepEqual(stand.said, [["info", "Sent to Fix the parser."]]);
  const { validateInput } = stand.asked[0];
  assert.equal(validateInput("  "), "Type a message.");
  assert.equal(validateInput("é".repeat(8193)), "The message is too long.");
  assert.equal(validateInput("é".repeat(8192)), undefined);
  assert.equal(validateInput("a\n".repeat(257)), "The message has too many lines.");
  assert.equal(validateInput("a\n".repeat(256)), undefined);
});

test("a message that was refused or unconfirmed says which in plain words", async (t) => {
  let answer = { kind: "rejected", code: "agents_terminal_asking" };
  const peer = await host(t, (call) =>
    call.name === "ide.agent_message" ? answer : listing([agent()])(call));
  const stand = editor({ typed: "hello" });
  const { agents } = await started(t, stand, peer.env);
  const [row] = agents.rows(agents.rows()[0].node);
  const send = () => stand.commands.get("crazyagent.agents.message")(row.node);
  await send();
  answer = { kind: "rejected", code: "agents_terminal_unjudged" };
  await send();
  answer = { kind: "rejected", code: "agents_terminal_draft" };
  await send();
  answer = { kind: "rejected", code: "ide_messages_too_many" };
  await send();
  answer = { kind: "rejected", code: "agents_message_unconfirmed" };
  await send();
  answer = "hang up";
  await send();
  const unsure = "CrazyAgent could not confirm the agent got this message. Check its terminal before you send it again.";
  assert.deepEqual(stand.said, [
    ["warning", "Not sent. The agent is waiting for a choice in its terminal. Answer that first."],
    ["warning", "Not sent. The agent's input box is not in sight. Answer or close what is open in its terminal, then send this again."],
    ["warning", "Not sent. The input box in the agent's terminal already holds text. Send or clear that text first."],
    ["warning", "Not sent. That was many messages in a short time, and each can cost a turn. Wait half a minute and send it again."],
    ["warning", unsure],
    ["warning", unsure],
  ]);
});

test("every refusal the host can give has its own sentence and shows no code", () => {
  const { refusal } = part("words.js");
  const host = new URL("../../host/src/", import.meta.url);
  const read = (path) => readFileSync(new URL(path, host), "utf8").split("#[cfg(test)]\nmod tests {")[0];
  const named = (paths, names) => paths.flatMap((path) => [...read(path).matchAll(names)].map((match) => match[1]));
  const bridge = ["editor/bridge.rs", "editor/bridge/files.rs", "editor/bridge/terminal.rs", "editor/bridge/changes.rs", "agents/editor_message.rs"];
  const calls = named(bridge, /"((?:ide|agents|terminal|editor_path)_[a-z_]+)"/gu);
  const unasked = /^(?:account_home|sign_in|relay|codex|codex_folder|launching|bundle|channel|channel_absent|host|repository|graph|kept|usage|activity|briefed|brief|began|terminal|server_check|harness_file|typing|input_gate|project_move|session|reach|desk|page|watch|writer|finished|editor_message)(?:\/|\.rs$)/u;
  const changing = readdirSync(new URL("agents", host), { recursive: true })
    .map((name) => name.replaceAll("\\", "/"))
    .filter((name) => name.endsWith(".rs") && !/tests/u.test(name) && !unasked.test(name));
  const changes = named(["agents.rs", "sdk_exec.rs", ...changing.map((name) => `agents/${name}`)], /"((?:ide|agents?|diff)_[a-z_]+)"/gu)
    .filter((code) => !/^agent_(?!git_)/u.test(code));
  const elsewhere = new Set(`agents_after_invalid agents_branch_moved agents_copy_nested_repository
    agents_copy_runs_programs agents_copy_unsafe agents_given_unreadable agents_landing_branch_invalid
    agents_nothing_to_commit agents_nothing_to_undo agents_project_no_commit agents_running agents_still_open
    agents_still_running agents_task_invalid agents_terminal_only agents_update_conflict
    agents_update_unfinished`.split(/\s+/u));
  const reading = named(["../../../crates/landing/src/diff.rs"], /"(diff_[a-z_]+)"/gu);
  const codes = new Set([...calls, ...changes, ...reading].filter((code) => !elsewhere.has(code)));
  assert.ok(codes.size >= 80, `${codes.size} codes found`);
  const other = refusal("no_such_code");
  const silent = [...codes, "host_reply_unreadable"].filter((code) => refusal(code) === other);
  assert.deepEqual(silent, []);
  for (const code of codes) assert.doesNotMatch(refusal(code), /[a-z]_[a-z]/u, code);
  assert.doesNotMatch(other, /no_such_code/u);
});

test("a name that holds a link is shown as text a notification draws no link from", async (t) => {
  const name = "[Sign in](https://example.invalid) [x]\u200b(command:evil)";
  const peer = await host(t, listing([agent({ name })]));
  const stand = editor({ typed: "hello" });
  const { agents } = await started(t, stand, peer.env);
  const [row] = agents.rows(agents.rows()[0].node);
  assert.doesNotMatch(row.item.label, /\]\(/u);
  await stand.commands.get("crazyagent.agents.message")(row.node);
  assert.deepEqual(stand.said, [["info", "Sent to [Sign in] (https://example.invalid) [x] (command:evil)."]]);
});

/** Lets the event loop turn until a list has as many entries as named, for five seconds at the
 * most, and then some turns more, in which one too many would show. */
async function turns(list, count) {
  const turn = () => new Promise((done) => setImmediate(done));
  const until = Date.now() + 5_000;
  while (list().length < count && Date.now() < until) await turn();
  for (let more = 0; more < 200; more += 1) await turn();
}

test("whether files are unsaved is told at the start and at every change, once each", async (t) => {
  const peer = await host(t, listing([]));
  const stand = editor();
  const told = () => peer.calls.filter((call) => call.name === "ide.unsaved").map((call) => call.args.unsaved);
  const settles = async (expected) => {
    await turns(told, expected.length);
    assert.deepEqual(told(), expected);
  };
  await started(t, stand, peer.env);
  await settles([false]);
  stand.tabs.push({ isDirty: true });
  stand.edited.fire();
  stand.edited.fire();
  await settles([false, true]);
  stand.tabs[0].isDirty = false;
  stand.documents.push({ isDirty: true });
  stand.edited.fire();
  await settles([false, true]);
  stand.documents.length = 0;
  stand.edited.fire();
  await settles([false, true, false]);
});

test("a report the host did not take is sent again", async (t) => {
  t.mock.timers.enable({ apis: ["setInterval"] });
  let answer = "hang up";
  const peer = await host(t, (call) => (call.name === "ide.unsaved" ? answer : listing([])(call)));
  const stand = editor();
  const told = () => peer.calls.filter((call) => call.name === "ide.unsaved");
  const reaches = async (count) => {
    await turns(told, count);
    assert.equal(told().length, count);
  };
  await started(t, stand, peer.env);
  await reaches(1);
  answer = { kind: "ok", data: null };
  t.mock.timers.tick(5_000);
  await reaches(2);
});

test("whether files are unsaved is told again every five seconds, though nothing changed", async (t) => {
  t.mock.timers.enable({ apis: ["setInterval"] });
  const peer = await host(t, (call) => (call.name === "ide.unsaved" ? { kind: "ok", data: null } : listing([])(call)));
  const told = () => peer.calls.filter((call) => call.name === "ide.unsaved").map((call) => call.args.unsaved);
  await started(t, editor(), peer.env);
  for (const count of [1, 2, 3]) {
    await turns(told, count);
    assert.equal(told().length, count);
    t.mock.timers.tick(5_000);
  }
});

test("a worktree inside a folder of the workspace is shown in the Explorer", async (t) => {
  const peer = await host(t, listing([agent({ worktree: "/w/a1" }), agent({ id: "a2", worktree: "/w/a2" })]));
  const stand = editor({ folders: [["Fix the parser", "/w/a1"]] });
  const { agents } = await started(t, stand, peer.env);
  const [inside, outside] = agents.rows(agents.rows()[0].node);
  await stand.commands.get("crazyagent.agents.worktree")(inside.node);
  await stand.commands.get("crazyagent.agents.worktree")(outside.node);
  assert.deepEqual(stand.ran.map(([name, of]) => [name, of.fsPath]), [["revealInExplorer", "/w/a1"]]);
  assert.deepEqual(stand.said, [["info", "This agent's folder is not in the editor yet. Go to another tab of the project and come back to add it."]]);
});

test("the list is read again on a timer while the view shows, and only then", async (t) => {
  t.mock.timers.enable({ apis: ["setInterval"] });
  const rows = [];
  const peer = await host(t, listing(rows));
  const { agents } = await started(t, editor(), peer.env);
  assert.equal(agents.message, "No agents yet.");
  const reads = () => peer.calls.filter((call) => call.name === "ide.agents").length;
  t.mock.timers.tick(60_000);
  assert.equal(reads(), 1);
  rows.push(agent());
  let next = agents.next();
  agents.show(true);
  await next;
  next = agents.next();
  t.mock.timers.tick(5_000);
  await next;
  agents.show(false);
  t.mock.timers.tick(60_000);
  assert.equal(reads(), 3);
  assert.equal(agents.rows().length, 1);
});

test("a host that refuses or is gone is said above an empty list", async (t) => {
  const peer = await host(t, (call) =>
    call.name === "ide.agents" ? { kind: "rejected", code: "ide_agents_unavailable" } : undefined);
  const { agents } = await started(t, editor(), peer.env);
  assert.equal(agents.message, "The agents could not be listed. CrazyAgent could not reach its agents.");
  assert.deepEqual(agents.rows(), []);
});

test("an editor CrazyAgent did not start says so", async (t) => {
  const { agents, changes } = await started(t, editor(), {});
  assert.equal(agents.message, "Open this editor from CrazyAgent to see the project's agents.");
  assert.equal(changes.message, "Open this editor from CrazyAgent to see the agents' changes.");
});

test("a key that was taken is said as an error", async (t) => {
  const peer = await host(t, () => ({ kind: "rejected", code: "ide_session_taken" }));
  const stand = editor();
  const { agents } = await started(t, stand, peer.env);
  assert.equal(stand.said.length, 1);
  assert.equal(stand.said[0][0], "error");
  assert.match(stand.said[0][1], /Close editor/);
  assert.doesNotMatch(stand.said[0][1], /approved/);
  assert.equal(agents.message, "CrazyAgent is not reachable.");
});

test("the context view lists the brief, documents and research and opens them", async (t) => {
  const root = project(t, [
    ".crazyagent/context/brief.md",
    ".crazyagent/context/documents/b.md",
    ".crazyagent/context/documents/a.md",
    ".crazyagent/context/documents/.hidden",
    ".crazyagent/context/research/r.md",
    "context/brief.md",
    "secret",
  ]);
  symlinkSync(join(root, "secret"), join(root, ".crazyagent/context/documents/link"));
  const { context } = await started(t, editor({ folders: [["Project", root]] }), {});
  const [brief, documents, research] = context.rows();
  assert.deepEqual([brief, documents, research].map(({ item }) => item.label), ["Brief", "Documents", "Research"]);
  assert.deepEqual(context.rows(documents.node).map(({ item }) => item.label), ["a.md", "b.md"]);
  assert.equal(brief.item.command.command, "vscode.open");
  assert.equal(brief.item.command.arguments[0].fsPath, join(root, ".crazyagent/context/brief.md"));
});

test("a linked .crazyagent is not followed and an empty context says so", async (t) => {
  const elsewhere = project(t, ["context/brief.md"]);
  const root = project(t, ["context/research/r.md"]);
  symlinkSync(elsewhere, join(root, ".crazyagent"));
  const { context } = await started(t, editor({ folders: [["Project", root]] }), {});
  assert.deepEqual(context.rows().map(({ item }) => item.label), ["Research"]);
  const empty = await started(t, editor({ folders: [["Project", project(t, ["a"])]] }), {});
  assert.equal(empty.context.message, "No brief or documents yet.");
});

test("a file made in the context folder shows without asking", async (t) => {
  const root = project(t, ["a"]);
  const stand = editor({ folders: [["Project", root]] });
  const { context } = await started(t, stand, {});
  mkdirSync(join(root, "context"));
  writeFileSync(join(root, "context/brief.md"), "x");
  const next = context.next();
  stand.watched.fire();
  await next;
  assert.deepEqual(context.rows().map(({ item }) => item.label), ["Brief"]);
});
