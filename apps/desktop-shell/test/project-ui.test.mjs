import assert from "node:assert/strict";
import test from "node:test";
import { actions, loadPlugin, ok, refused, texts } from "./fake-host.mjs";

const AT = { page: "overview", target: { kind: "project", id: "p1" } };
const wireBytes = (value) => Buffer.from(value, "utf8").toString("base64");
const TAB_IDS = ["quick_info", "features", "competitors", "install_and_use"];
const tab = (id, extra = {}) => ({ tab: id, text: wireBytes(""), version: "0", edited: false, proposal: null, proposal_version: "0", ...extra });
const overviewOf = (tabs, refresh = "after_landing") => ok({
  tabs: TAB_IDS.map((id) => tabs[id] ?? tab(id)),
  refresh: { overview: refresh, apply: "always_ask", roadmap: "off" },
});
const SETUP = ok({ about: "A shop.", tech_stack: ["Rust", "React"], platforms: ["cli", "website"], research: [], pool: null });
const LIST = ok({ items: [{ id: "p1", name: "Alpha", repository_count: 1 }], more: false });

const open = (fixtures = {}) => loadPlugin("project-ui", {
  "projects.list": LIST, "projects.setup": SETUP, "projects.overview": overviewOf({}), ...fixtures,
});
const markdown = (page) => page.nodes.filter((node) => node.component.kind === "markdown").map((node) => node.component.text);
const field = (page) => page.nodes.map((node) => node.component).find((component) => component.kind === "field");

test("overview reads the routed project and draws its name, about and facts", async () => {
  const plugin = await open({ "projects.overview": overviewOf({ quick_info: tab("quick_info", { text: wireBytes("# Héllo"), version: "3" }) }) });
  const { desktop } = await plugin.renderBoth(AT);
  assert.ok(plugin.calls.some(([name, input]) => name === "projects.overview" && input.project === "p1"));
  assert.ok(texts(desktop.page).includes("Alpha"));
  assert.deepEqual(markdown(desktop.page), ["A shop.", "# Héllo"]);
  assert.ok(texts(desktop.page).includes("Rust, React"));
  assert.ok(texts(desktop.page).includes("Website, CLI"));
});

test("an unwritten tab says so, and says off when tabs are off", async () => {
  const plugin = await open();
  await plugin.act("tab:features");
  assert.ok(texts((await plugin.render(AT)).page).includes("Not written yet."));
  const off = await open({ "projects.overview": overviewOf({}, "off") });
  assert.ok(texts((await off.render(AT)).page).includes("Overview tabs are off in Project settings."));
});

test("a refused read shows the failure and offers another try", async () => {
  const plugin = await open({ "projects.overview": refused("offline"), "projects.setup": refused("offline"), "projects.list": refused("offline") });
  const { desktop } = await plugin.renderBoth(AT);
  assert.ok(texts(desktop.page).includes("Couldn't load the Overview tabs. (offline)"));
  assert.ok(texts(desktop.page).includes("Couldn't load project details. (offline)"));
  assert.ok(actions(desktop.page).includes("retry"));
});

test("Save sends the version the editor opened at and keeps the text when the tab changed", async () => {
  let version = "4";
  const plugin = await open({
    "projects.overview": () => overviewOf({ quick_info: tab("quick_info", { text: wireBytes("old"), version }) }),
    "projects.overview_save": refused("overview_tab_changed"),
  });
  await plugin.render(AT);
  await plugin.act("edit");
  assert.equal(field((await plugin.render(AT)).page).value, "old");
  version = "5";
  await plugin.act("save", { "body-quick_info": "mine" });
  const sent = plugin.calls.findLast(([name]) => name === "projects.overview_save")[1];
  assert.equal(sent.version, "4");
  const page = (await plugin.render(AT)).page;
  assert.equal(field(page).value, "mine");
  assert.ok(texts(page).some((line) => line.startsWith("Someone changed this tab")));
  await plugin.act("save", { "body-quick_info": "mine" });
  assert.equal(plugin.calls.findLast(([name]) => name === "projects.overview_save")[1].version, "5");
});

test("a proposal is accepted or rejected with the versions that were shown", async () => {
  const held = tab("quick_info", { text: wireBytes("now"), version: "2", proposal: wireBytes("next"), proposal_version: "7", edited: true });
  const plugin = await open({
    "projects.overview": overviewOf({ quick_info: held }),
    "projects.overview_accept": ok("3"),
    "projects.overview_reject": ok(null),
  });
  await plugin.render(AT);
  await plugin.act("review");
  const { desktop } = await plugin.renderBoth(AT);
  assert.deepEqual(markdown(desktop.page), ["A shop.", "now", "next"]);
  await plugin.act("accept");
  assert.deepEqual(plugin.calls.at(-1), ["projects.overview_accept", { project: "p1", tab: "quick_info", version: "2", proposal_version: "7" }]);
  await plugin.render(AT);
  await plugin.act("reject");
  assert.deepEqual(plugin.calls.at(-1), ["projects.overview_reject", { project: "p1", tab: "quick_info" }]);
});
