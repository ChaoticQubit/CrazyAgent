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
  ...fixtures,
});
const commandCalls = (plugin) => plugin.calls.filter(([name]) => name === "projects.commands");
const drawn = (page) => page.nodes.filter((node) => node.component.kind === "text").map((node) => node.component.text);

async function onInstall(commands) {
  const plugin = await open({ "projects.commands": commands });
  await plugin.render(AT);
  await plugin.act("tab:install_and_use");
  return { plugin, pages: await plugin.renderBoth(AT) };
}

test("the commands are read only on Install & use", async () => {
  const plugin = await open();
  await plugin.renderBoth(AT);
  assert.deepEqual(commandCalls(plugin), []);
  const { plugin: picked } = await onInstall(listed([line("make")]));
  assert.deepEqual(commandCalls(picked).at(-1), ["projects.commands", { project: "p1" }]);
});

test("each command is drawn byte for byte on its own row, with no button for it", async () => {
  const long = `echo ${"a".repeat(507)}`;
  const spaced = "git commit -m 'two  spaces'";
  const { pages } = await onInstall(listed([line(spaced), line(long), line("a && b", "chaining")]));
  for (const { page } of [pages.desktop, pages.tui]) {
    for (const text of [spaced, long, "a && b"]) assert.equal(drawn(page).filter((each) => each === text).length, 1, text);
    assert.ok(drawn(page).includes("Not offered: it chains, pipes or runs in the background."));
    assert.ok(texts(page).includes("Commands"));
    assert.deepEqual(actions(page).filter((id) => !id.startsWith("tab:") && id !== "edit"), []);
  }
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
  await plugin.act("tab:install_and_use");
  const { desktop } = await plugin.renderBoth(AT);
  assert.deepEqual(commandCalls(plugin), []);
  assert.equal(actions(desktop.page).filter((id) => id === "retry").length, 1);
});
