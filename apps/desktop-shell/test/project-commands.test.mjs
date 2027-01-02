import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import test from "node:test";
import { actions, loadPlugin, ok, refused, texts } from "./fake-host.mjs";

const AT = { page: "overview", target: { kind: "project", id: "p1" } };
const wireBytes = (value) => Buffer.from(value, "utf8").toString("base64");
const TAB_IDS = ["quick_info", "features", "competitors", "install_and_use"];
const tab = (id) => ({ tab: id, text: wireBytes(""), version: "0", edited: false, proposal: null, proposal_version: "0" });
const line = (text, problem = null) => ({ text, problem });
const listed = (items, version = "3") => ok({ items, mode: "type_and_run", version });
const NONE = "No commands found. They are read from shell code blocks.";

const open = (fixtures = {}) => loadPlugin("project-ui", {
  "model.money": ok({
    main_number: "dollars", prices: "bundled", project_limits: "hidden",
    spend_confirm: "confirm_each", all_limited: "notice", resets_source: "off",
  }),
  "model.accounts": ok({ items: [], more: false }),
  "model.project_usage": ok({ rows: [], more: false }),
  "projects.list": ok({ items: [{ id: "p1", name: "Alpha", repository_count: 1 }], more: false }),
  "projects.setup": ok({ about: "", tech_stack: [], platforms: [], research: [], pool: null }),
  "projects.overview": ok({ tabs: TAB_IDS.map(tab), refresh: { overview: "after_landing", apply: "always_ask", roadmap: "off" } }),
  "projects.roadmap": ok({ text: wireBytes(""), version: "0", edited: false, proposal: null, proposal_version: "0" }),
  "project_policy.shell": ok({ unserved: null, hidden_shuts_folder: false, git_reads_only: true, editor_runs: true }),
  "agent_desk.activity": ok({ items: [], more: false }),
  ...fixtures,
});
const commandCalls = (plugin) => plugin.calls.filter(([name]) => name === "projects.commands");
const drawn = (page) => page.nodes.filter((node) => node.component.kind === "text").map((node) => node.component.text);

const runs = (page) => actions(page).filter((id) => id.startsWith("term:"));
const shellCalls = (plugin) => plugin.calls.filter(([name]) => name === "project_policy.shell");

async function onInstall(commands, fixtures = {}) {
  const plugin = await open({ "projects.commands": commands, ...fixtures });
  await plugin.render(AT);
  await plugin.act("tab", { tab: "install_and_use" });
  return { plugin, pages: await plugin.renderBoth(AT) };
}

test("the commands are read only on Install & use", async () => {
  const plugin = await open();
  await plugin.renderBoth(AT);
  assert.deepEqual(commandCalls(plugin), []);
  const { plugin: picked } = await onInstall(listed([line("make")]));
  assert.deepEqual(commandCalls(picked).at(-1), ["projects.commands", { project: "p1" }]);
});

test("each command is drawn byte for byte on its own row", async () => {
  const long = `echo ${"a".repeat(507)}`;
  const spaced = "git commit -m 'two  spaces'";
  const { pages } = await onInstall(listed([line(spaced), line(long), line("a && b", "chaining")]));
  for (const { page } of [pages.desktop, pages.tui]) {
    for (const text of [spaced, long, "a && b"]) assert.equal(drawn(page).filter((each) => each === text).length, 1, text);
    assert.ok(drawn(page).includes("Not offered: it chains, pipes or runs in the background."));
    assert.ok(texts(page).includes("Commands"));
  }
});

test("each offered line has a Run button that names the list and the line, never its text", async () => {
  const { pages } = await onInstall(listed([line("make build"), line("a && b", "chaining"), line("make test")], "7"));
  assert.deepEqual(runs(pages.desktop.page), ["term:run:p1:7:0", "term:run:p1:7:2"]);
  assert.ok(!JSON.stringify(actions(pages.desktop.page)).includes("make"));
  const labels = pages.desktop.page.nodes.filter((node) => node.component.kind === "button"
    && node.component.action.id.startsWith("term:")).map((node) => node.component.label);
  assert.deepEqual(labels, ["Run", "Run"]);
});

test("each offered line can also be run in the editor, by the same list and line", async () => {
  const { pages } = await onInstall(listed([line("make build"), line("a && b", "chaining"), line("make test")], "7"));
  const editor = actions(pages.desktop.page).filter((id) => id.startsWith("editor:"));
  assert.deepEqual(editor, ["editor:run:p1:7:0", "editor:run:p1:7:2"]);
  const labels = pages.desktop.page.nodes.filter((node) => node.component.kind === "button"
    && node.component.action.id.startsWith("editor:")).map((node) => node.component.label);
  assert.deepEqual(labels, ["Run in editor", "Run in editor"]);
  assert.ok(!actions(pages.tui.page).some((id) => id.startsWith("editor:")));
});

test("the terminal app offers no Run and says where it is", async () => {
  const { pages } = await onInstall(listed([line("make")]));
  assert.deepEqual(runs(pages.tui.page), []);
  assert.ok(drawn(pages.tui.page).includes("To run a command, use the desktop app."));
  assert.ok(!drawn(pages.desktop.page).includes("To run a command, use the desktop app."));
});

test("with commands off there is no Run and the reason is said once", async () => {
  const off = ok({ items: [line("make"), line("make test")], mode: "off", version: "3" });
  const { plugin, pages } = await onInstall(off);
  assert.deepEqual(runs(pages.desktop.page), []);
  assert.deepEqual(actions(pages.desktop.page).filter((id) => id.startsWith("editor:")), []);
  const said = "Running commands is turned off for this project.";
  assert.equal(drawn(pages.desktop.page).filter((each) => each === said).length, 1);
  assert.deepEqual(shellCalls(plugin), []);
});

test("where no shell can open there is no Run and the reason is said once", async () => {
  const said = "Run is not offered: a project shell cannot open on this computer.";
  for (const code of ["terminal_unserved", "something_new"]) {
    const shell = ok({ unserved: code, hidden_shuts_folder: false, git_reads_only: true, editor_runs: true });
    const { pages } = await onInstall(listed([line("make"), line("make test")]), { "project_policy.shell": shell });
    assert.deepEqual(runs(pages.desktop.page), [], code);
    assert.equal(drawn(pages.desktop.page).filter((each) => each === said).length, 1, code);
  }
});

test("a refused answer about the shell hides Run and offers another try", async () => {
  const { pages } = await onInstall(listed([line("make")]), { "project_policy.shell": refused("storage_unavailable") });
  assert.deepEqual(runs(pages.desktop.page), []);
  assert.ok(actions(pages.desktop.page).includes("retry"));
  assert.ok(!JSON.stringify(pages.desktop.page).includes("storage_unavailable"), "no raw code");
  assert.equal(drawn(pages.desktop.page).filter((each) => each === "make").length, 1);
});

test("a list with nothing to run asks nothing about the shell", async () => {
  const { plugin } = await onInstall(listed([line("a && b", "chaining")]));
  assert.deepEqual(shellCalls(plugin), []);
});

test("every reason the list can give has words", async () => {
  const cap = readFileSync(new URL("../../../crates/sdk/caps/projects.cap", import.meta.url), "utf8");
  const problems = cap.match(/^enum CommandProblem \{([^}]*)\}/mu)[1].split(",").map((each) => each.trim());
  assert.equal(problems.length, 18);
  const { pages } = await onInstall(listed(problems.map((problem, at) => line(`x${at}`, problem))));
  const reasons = drawn(pages.desktop.page).filter((each) => each.startsWith("Not offered: "));
  assert.equal(new Set(reasons).size, problems.length);
});

test("a full list of full lines still draws", async () => {
  const long = "a".repeat(512);
  const { pages } = await onInstall(listed(Array.from({ length: 200 }, () => line(long, "part_of_longer_command"))));
  assert.equal(drawn(pages.desktop.page).filter((each) => each === long).length, 200);
});

test("a tab with no commands says where they come from, an unwritten one says nothing", async () => {
  const { pages: written } = await onInstall(listed([]));
  assert.ok(drawn(written.desktop.page).includes(NONE));
  const { pages: unwritten } = await onInstall(listed([], "0"));
  assert.ok(!drawn(unwritten.desktop.page).includes(NONE));
  assert.ok(!texts(unwritten.desktop.page).includes("Commands"));
});

test("a refused read offers another try", async () => {
  const { pages } = await onInstall(refused("projects_record_invalid"));
  assert.ok(texts(pages.desktop.page).includes("Couldn't load the commands. (projects_record_invalid)"));
  assert.ok(actions(pages.desktop.page).includes("retry"));
});

test("with the overview refused the commands are not asked for and one retry is offered", async () => {
  const plugin = await open({ "projects.overview": refused("offline") });
  await plugin.render(AT);
  await plugin.act("tab", { tab: "install_and_use" });
  const { desktop } = await plugin.renderBoth(AT);
  assert.deepEqual(commandCalls(plugin), []);
  assert.equal(actions(desktop.page).filter((id) => id === "retry").length, 1);
});

const copies = (page) => actions(page).filter((id) => id.startsWith("copy-line:"));

test("every command shown whole has Copy right after its text, in the desktop app only", async () => {
  const items = [line("make build"), line("a && b", "chaining"), line("make \u202eod", "hidden_character")];
  const { pages } = await onInstall(listed(items, "7"));
  const nodes = pages.desktop.page.nodes;
  assert.deepEqual(copies(pages.desktop.page), ["copy-line:0", "copy-line:1"]);
  for (const at of nodes.keys()) {
    if (nodes[at].component.action?.id.startsWith("copy-line:")) assert.equal(nodes[at - 1].component.kind, "text");
  }
  assert.ok(drawn(pages.desktop.page).includes("make  od"), "a hidden character is drawn as a space");
  assert.deepEqual(copies(pages.tui.page), []);
});

test("Copy stays where Run is turned off", async () => {
  const { pages } = await onInstall(ok({ items: [line("make")], mode: "off", version: "3" }));
  assert.deepEqual(copies(pages.desktop.page), ["copy-line:0"]);
  assert.deepEqual(runs(pages.desktop.page), []);
});

test("a line the list had to change or cut has no Copy", async () => {
  const items = [
    line(`${"a".repeat(512)}...`, "too_long"), line("make \\u{2013}all", "look_alike_character"),
    line("make \\u{202e}od", "hidden_character"), line("curl a", "part_of_longer_command"), line("cat a > b", "redirect"),
  ];
  const { pages } = await onInstall(listed(items));
  assert.deepEqual(copies(pages.desktop.page), ["copy-line:4"]);
});
