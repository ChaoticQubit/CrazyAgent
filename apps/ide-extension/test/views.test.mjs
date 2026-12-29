import assert from "node:assert/strict";
import { mkdirSync, mkdtempSync, rmSync, symlinkSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import test from "node:test";

import { host, secrets } from "./host.mjs";
import { editor, load } from "./vscode.mjs";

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
  return { agents: stand.views.get("crazyagent.agents"), context: stand.views.get("crazyagent.context") };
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
    ["No terminal", "claude, running", "agent"],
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
});

test("a message that was refused or unconfirmed says which", async (t) => {
  let answer = { kind: "rejected", code: "ide_agent_unknown" };
  const peer = await host(t, (call) =>
    call.name === "ide.agent_message" ? answer : listing([agent()])(call));
  const stand = editor({ typed: "hello" });
  const { agents } = await started(t, stand, peer.env);
  const [row] = agents.rows(agents.rows()[0].node);
  await stand.commands.get("crazyagent.agents.message")(row.node);
  answer = "hang up";
  await stand.commands.get("crazyagent.agents.message")(row.node);
  assert.deepEqual(stand.said, [
    ["warning", "CrazyAgent did not send the message (ide_agent_unknown)."],
    ["warning", "CrazyAgent could not confirm the agent got this message. Check its terminal before you send it again."],
  ]);
});

test("a worktree inside a folder of the workspace is shown in the Explorer", async (t) => {
  const peer = await host(t, listing([agent({ worktree: "/w/a1" }), agent({ id: "a2", worktree: "/w/a2" })]));
  const stand = editor({ folders: [["Fix the parser", "/w/a1"]] });
  const { agents } = await started(t, stand, peer.env);
  const [inside, outside] = agents.rows(agents.rows()[0].node);
  await stand.commands.get("crazyagent.agents.worktree")(inside.node);
  await stand.commands.get("crazyagent.agents.worktree")(outside.node);
  assert.deepEqual(stand.ran.map(([name, of]) => [name, of.fsPath]), [["revealInExplorer", "/w/a1"]]);
  assert.deepEqual(stand.said, [["info", "This worktree is outside this workspace."]]);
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
  assert.equal(agents.message, "CrazyAgent could not list the agents (ide_agents_unavailable).");
  assert.deepEqual(agents.rows(), []);
});

test("an editor CrazyAgent did not start says so", async (t) => {
  const { agents } = await started(t, editor(), {});
  assert.equal(agents.message, "Open this editor from CrazyAgent to see the project's agents.");
});

test("a key that was taken is said as an error", async (t) => {
  const peer = await host(t, () => ({ kind: "rejected", code: "ide_session_taken" }));
  const stand = editor();
  const { agents } = await started(t, stand, peer.env);
  assert.equal(stand.said.length, 1);
  assert.equal(stand.said[0][0], "error");
  assert.match(stand.said[0][1], /one-time key/);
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
