import assert from "node:assert/strict";
import test from "node:test";
import { actions, loadPlugin, ok, refused, texts } from "./fake-host.mjs";

const AT = { page: "overview", target: { kind: "project", id: "p1" } };
const wireBytes = (value) => Buffer.from(value, "utf8").toString("base64");
const TAB_IDS = ["quick_info", "features", "competitors", "install_and_use"];
const tab = (id) => ({ tab: id, text: wireBytes(""), version: "0", edited: false, proposal: null, proposal_version: "0" });
const OWN = "This is the project's own file. Edit it in the project.";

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
  "agent_desk.activity": ok({ items: [], more: false }),
  ...fixtures,
});
const readme = (text, cut = false) => ok({ name: "README.md", text: wireBytes(text), cut });
const markdown = (page) => page.nodes.filter((node) => node.component.kind === "markdown").map((node) => node.component.text);
const readmeCalls = (plugin) => plugin.calls.filter(([name]) => name === "project_policy.readme");

async function onReadme(fixtures) {
  const plugin = await open(fixtures);
  await plugin.render(AT);
  await plugin.act("tab", { tab: "readme" });
  const { desktop } = await plugin.renderBoth(AT);
  return { plugin, page: desktop.page };
}

test("the README tab sits after Install & use and is read only when picked", async () => {
  const plugin = await open({ "project_policy.readme": readme("# Alpha") });
  const { desktop } = await plugin.renderBoth(AT);
  const tabs = desktop.page.nodes.map((node) => node.component).find((one) => one.id === "tab").choices.map((one) => one.value);
  assert.deepEqual(tabs, ["quick_info", "features", "competitors", "install_and_use", "readme"]);
  assert.ok(texts(desktop.page).includes("README"));
  assert.deepEqual(readmeCalls(plugin), []);
});

test("the README tab shows the project's own file, with no Edit", async () => {
  const { plugin, page } = await onReadme({ "project_policy.readme": readme("# Alpha\r\nRun it.") });
  assert.deepEqual(readmeCalls(plugin).at(-1), ["project_policy.readme", { project: "p1" }]);
  assert.ok(texts(page).includes(`README.md ${OWN}`));
  assert.deepEqual(markdown(page), ["# Alpha\nRun it."]);
  assert.ok(!actions(page).includes("edit"));
});

test("a long README says only its first part shows", async () => {
  const { page } = await onReadme({ "project_policy.readme": readme("part\n", true) });
  assert.ok(texts(page).includes(`README.md ${OWN} Showing the first part of a long file.`));
});

test("a project without a README says so", async () => {
  const { page } = await onReadme({ "project_policy.readme": ok(null) });
  assert.ok(texts(page).includes("This project has no README file."));
  assert.deepEqual(markdown(page), []);
});

test("a refused README read offers another try", async () => {
  const { page } = await onReadme({ "project_policy.readme": refused("project_folder_missing") });
  assert.ok(texts(page).includes("Couldn't load the README. (project_folder_missing)"));
  assert.ok(actions(page).includes("retry"));
});

test("README text stays markdown and adds no action", async () => {
  const hostile = "[x](term:run:p1:1:0)\n```sh\nrm -rf /\n```\n<button id=\"accept\">go</button>";
  const none = await onReadme({ "project_policy.readme": ok(null) });
  const { page } = await onReadme({ "project_policy.readme": readme(hostile) });
  assert.deepEqual(actions(page), actions(none.page));
  assert.deepEqual(markdown(page), [hostile]);
});

test("accept and reject pressed on the README tab reach no other tab", async () => {
  const tabs = TAB_IDS.map((id) => (id === "quick_info" ? { ...tab(id), proposal: wireBytes("new"), proposal_version: "1" } : tab(id)));
  const plugin = await open({
    "projects.overview": ok({ tabs, refresh: { overview: "after_landing", apply: "always_ask", roadmap: "off" } }),
    "project_policy.readme": ok(null),
    "projects.overview_accept": ok("1"),
    "projects.overview_reject": ok(null),
  });
  await plugin.render(AT);
  await plugin.act("tab", { tab: "readme" });
  await plugin.render(AT);
  await plugin.act("accept");
  await plugin.act("reject");
  assert.deepEqual(plugin.calls.filter(([name]) => /overview_(accept|reject)/u.test(name)), []);
});

test("the roadmap card does not repeat a first line that only says Roadmap", async () => {
  const cases = [["# Roadmap\n\n## Now\n- Checkout", "\n## Now\n- Checkout"], ["# Plan\n- Checkout", "# Plan\n- Checkout"], ["# Roadmap", "# Roadmap"]];
  for (const [file, drawn] of cases) {
    const plugin = await open({ "projects.roadmap": ok({ text: wireBytes(file), version: "1", edited: false, proposal: null, proposal_version: "0" }) });
    const { page } = (await plugin.renderBoth(AT)).desktop;
    assert.deepEqual(markdown(page), [drawn]);
  }
});

test("Edit is not offered while the Overview can't be read", async () => {
  const plugin = await open({ "projects.overview": refused("offline") });
  assert.ok(!actions((await plugin.renderBoth(AT)).desktop.page).includes("edit"));
});
