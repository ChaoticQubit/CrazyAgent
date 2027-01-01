import assert from "node:assert/strict";
import test from "node:test";
import { actions, loadPlugin, ok, refused, texts } from "./fake-host.mjs";

const { PLACES } = await import(new URL("../frontend/places.js", import.meta.url).href);
const RUNS = { page: "runs", target: { kind: "project", id: "p1" } };
const claude = (path) => ok([{ id: "claude-code", path }]);
const PICKED = ok({ account: "1" });
const account = (signed_in) => ({
  id: "1", provider: "claude", label: "Mine", limited: false, signed_in, five_hour: null, weekly: null,
});
const held = (items) => ok({ items, more: false });
const stuck = (reason, retry = true) => ok({ runs: [{ run: "7", project: "p1", workflow: "planning", block: "planner", reason, retry }] });

const open = (more = {}) => loadPlugin("projects-ui", {
  "agent_desk.repository": ok({ state: "ready", files: 1, commit: [], left_out: [], digest: "d" }),
  "workflow.runs": ok({ runs: [], more: false }),
  "workflow.recovery": ok({ runs: [] }),
  "projects.setup": ok({ about: "", tech_stack: [], platforms: [], research: [], pool: null }),
  "harness.list": claude("/bin/claude"),
  "model.pick": PICKED,
  "model.pools": ok({ pools: [] }),
  "model.accounts": held([]),
  ...more,
});
const page = async (plugin) => (await plugin.render(RUNS)).page;
const called = (plugin, name) => plugin.calls.filter(([capability]) => capability === name);

const POOL = "This project has no account pool, so agents and their terminals can't start. Make a pool with your account, then pick it in the project's Settings.";

for (const [reason, sentence, fix] of [
  ["agents_project_no_pool", POOL, "go:settings:pools"],
  ["agents_no_account", "No account in this project's pool is signed in for this harness. Check the pool's accounts.", "go:settings:pools"],
  ["agents_sign_in_expired", "The account's sign-in has expired. Sign it in again under Settings, Accounts.", "go:settings:accounts"],
  ["exec_program_missing", "Claude Code wasn't found on this computer.", "go:settings:harnesses"],
  ["exec_program_replaceable", "Someone else who uses this computer could replace the program that was found, so CrazyAgent didn't start it. Install it again in its usual folder, or let only you and administrators change that folder, then try again.", "go:settings:harnesses"],
  ["exec_program_second_name", "The program that was found has a second name on this disk, and a change made under that name would change it too, so CrazyAgent didn't start it. If you installed it with pnpm, install it again with npm or its own installer. If it is Git, uninstall it, then right-click Git's installer and choose \"Run as administrator\". Then try again.", "go:settings:harnesses"],
  ["shared_folders_link", "A folder chosen for agents is now a link, so nothing started. Make it a real folder or choose the shared folders again.", "go:project:settings-sandbox:p1"],
  ["agents_copy_end_unknown", "The app can't tell whether everything that could change this agent's copy has ended, even after a restart of this computer, so the agent didn't start at Full access. Start a new agent.", null],
  ["agents_copy_nested_repository", "This agent's copy has another Git repository inside it, whose settings could run programs at Full access, so the agent didn't start. Remove that repository from the copy, or start a new agent.", null],
  ["agents_copy_runs_programs", "This agent's copy is in the middle of a rebase or cherry-pick that could run programs at Full access, so the agent didn't start. Finish it at the project's earlier access level, or start a new agent.", null],
  ["agents_copy_still_written", "The app can't tell whether everything this agent started before has ended, so the agent didn't start at Full access. Restart this computer, or start a new agent.", null],
  ["agents_copy_terminal_open", "A terminal of this project, in the app or in the project's editor, runs below Full access, so the agent didn't start at Full access. Close the project's terminals and the editor's, then try again.", null],
  ["agents_copy_terminal_unended", "The app can't tell whether everything a closed terminal of this project started has ended, so the agent didn't start at Full access. Restart this computer, then try again.", null],
  ["agents_copy_unsafe", "This agent's copy has Git files the app can't make safe for Full access, so the agent didn't start. Set the project back to its earlier access level, or start a new agent.", null],
  ["agents_sandbox_refused", "The agent didn't start: the sandbox that limits what agents can reach couldn't be set up. Try again. If this stays, restart this computer, then install CrazyAgent again.", null],
  ["agents_start_unconfirmed", "This didn't start, and the app can't tell whether everything it started on the way has ended, so a program it started may still be running. Restart this computer to end it for sure, then try again.", null],
  ["agents_git_supervisor_off", "The Linux call supervisor is off, so CrazyAgent can't keep this project's Git hooks and settings safe while it works there. Nothing was changed. Turn it on in Settings, Sandbox, then try again.", null],
  ["agents_git_as_root", "CrazyAgent runs as root, where its Linux call supervisor doesn't start, so it can't change this project's Git safely. Nothing was changed. Start CrazyAgent as your own user, then try again.", null],
  ["agents_git_needs_landlock", "This project's Git can't be changed safely: Landlock, the part of Linux needed for that, is missing or turned off. Nothing was changed. It needs Linux 6.7 or newer with Landlock turned on. If your Linux is older, install your system's updates or move to a newer version of your system, such as Ubuntu 24.04. If it is new enough, add landlock to the lsm= list in Linux's startup settings to turn Landlock on. Then restart this computer.", null],
  ["agents_git_supervisor_unavailable", "This Linux won't run the part of CrazyAgent that protects this project's Git. Nothing was changed. Install your system's updates and CrazyAgent's newest version, restart this computer, then try again.", null],
  ["workflow_agent_ended_without_a_result", "The agent stopped before it replied.", null],
  ["workflow_agent_reported_an_error", "Claude Code reported an error instead of a reply.", null],
  ["workflow_reply_has_no_roadmap", "The agent's reply had no roadmap.", null],
  ["workflow_run_failed", "A step of this run failed.", null],
  ["never_heard_of_it", "That didn't work (never_heard_of_it).", null],
]) {
  test(`a run failed with ${reason} says so in words, with what fixes it`, async () => {
    const drawn = await page(await open({ "workflow.recovery": stuck(reason) }));
    assert.ok(texts(drawn).includes(sentence), texts(drawn).join("|"));
    assert.deepEqual(actions(drawn), ["run:retry:7", "run:dismiss:7", ...(fix === null ? [] : [fix])]);
  });
}

for (const [name, fixtures, sentence, fix] of [
  ["no harness", { "harness.list": claude(null) }, "Install Claude Code to run research and planning.", "go:settings:harnesses"],
  ["no account", { "model.pick": refused("model_rows_pool") }, "Sign in to an account to start agents.", "go:settings:accounts"],
  ["no pool", { "model.pick": refused("model_rows_pool"), "model.accounts": held([account(true)]) }, "No pool. Pick a pool to start.", "go:settings:pools"],
  ["a signed-out account", { "model.pick": refused("model_pick_none"), "model.accounts": held([account(false)]) }, "Sign in to an account to start agents.", "go:settings:accounts"],
]) {
  test(`with ${name} nothing offers to start a run, and a stale press starts none`, async () => {
    const plugin = await open({ "workflow.recovery": stuck("workflow_run_failed"), ...fixtures });
    const drawn = await page(plugin);
    assert.ok(texts(drawn).includes(sentence), texts(drawn).join("|"));
    assert.deepEqual(actions(drawn), ["run:dismiss:7", fix]);
    await plugin.act("run:planning:p1");
    await plugin.act("run:retry:7");
    assert.deepEqual([...called(plugin, "workflow.start"), ...called(plugin, "workflow.retry")], []);
  });
}

test("a read that cannot answer leaves the start buttons", async () => {
  const drawn = await page(await open({ "harness.list": refused(), "model.pick": refused("offline") }));
  assert.deepEqual(actions(drawn), ["run:planning:p1"]);
});

test("Research and planning is folded while it only offers a start, and open with a run or a missing step", async () => {
  const folds = (drawn) => drawn.nodes.map(({ component }) => component).filter(({ kind }) => kind === "fold").map(({ title, open }) => [title, open]);
  assert.deepEqual(folds(await page(await open())), [["Research and planning: nothing is running", false]]);
  const failed = await page(await open({ "workflow.recovery": stuck("workflow_run_failed") }));
  assert.deepEqual(folds(failed), []);
  assert.ok(texts(failed).includes("Research and planning"));
  assert.deepEqual(folds(await page(await open({ "harness.list": claude(null) }))), []);
});

test("Overview starts with research and planning, where a failed run is said", () => {
  assert.equal(PLACES.find((row) => row.route === "project/overview" && row.slot === "main").page, "runs");
});

test("Home names a project's failed run, and its Overview says why", async () => {
  const plugin = await open({
    "projects.cards": ok({ cards: [{ id: "p1", name: "Alpha", folder: "Alpha" }], more: false }),
    "projects.found": refused(),
    "agent_desk.counts": held([]),
    "questions.counts": ok({ counts: [], next: null }),
    "workflow.recovery": stuck("agents_project_no_pool"),
  });
  const { page: drawn, kinds } = await plugin.render({ page: "home", target: { kind: "none" } });
  assert.ok(texts(drawn).includes("Roadmap planning failed") && !texts(drawn).join().includes(POOL), texts(drawn).join("|"));
  assert.ok(kinds.includes("workflow.WorkflowRunEnded"), kinds.join());
});

const picked = { "harness.list": ok([{ id: "claude-code", name: "Claude Code", path: null, version: null, chosen: true }]) };
const search = (...candidates) => ok({ id: "claude-code", candidates, path: null, chosen: true });

test("a chosen Claude Code file that is gone holds a run back only when no other copy is found", async () => {
  const none = await page(await open({ "workflow.recovery": stuck("workflow_run_failed"), ...picked, "harness.find": search() }));
  assert.ok(texts(none).includes("The Claude Code file you chose is gone."), texts(none).join("|"));
  assert.deepEqual(actions(none), ["run:dismiss:7", "go:settings:harnesses"]);

  const other = await page(await open({ "workflow.recovery": stuck("workflow_run_failed"), ...picked, "harness.find": search("/bin/claude") }));
  assert.ok(texts(other).includes("The file you chose for Claude Code is gone, so agents run another copy."), texts(other).join("|"));
  const idle = await page(await open({ ...picked, "harness.find": search("/bin/claude") }));
  assert.ok(texts(idle).includes("The file you chose for Claude Code is gone, so agents run another copy."));
  assert.ok(!idle.nodes.some(({ component }) => component.kind === "fold"), "the warning is not folded away");
  assert.deepEqual(actions(other), ["run:retry:7", "run:dismiss:7", "go:settings:harnesses"]);
});
