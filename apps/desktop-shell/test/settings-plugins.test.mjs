import assert from "node:assert/strict";
import test from "node:test";
import { actions, loadPlugin, ok, texts } from "./fake-host.mjs";

const plugin = (id, name, more = {}) => ({
  id, name, tier: "t3", origin: "bundled", state: "on", essential: false,
  permissions: [{ name: "model.read", words: "See accounts, pools and usage" }], used_by: [], problem: null, ...more,
});
const LIST = [
  plugin("github", "GitHub", { tier: "t2", used_by: ["GitHub pages", "Project list"] }),
  plugin("projects", "Projects", { tier: "t1", essential: true }),
  plugin("usage-ui", "Metrics page", { state: "off" }),
];
const page = (plugins) => ok({ plugins, more: false, advanced: false, essential_unlocked: false, when_off: "refuse_calls" });
const read = (more = {}) => ({ "settings.plugins": page(LIST), "app_settings.switch_plugin": ok(null), ...more });
const shown = async (loaded) => (await loaded.render({ page: "plugins" })).page;
const kinds = (drawn, kind) => drawn.nodes.map((node) => node.component).filter((one) => one.kind === kind);

test("App plugins names each one, says On or Off, and gives an essential one no button", async () => {
  const loaded = await loadPlugin("settings-ui", read());
  const { desktop, tui } = await loaded.renderBoth({ page: "plugins" });
  for (const drawn of [desktop, tui]) {
    for (const words of ["GitHub", "Metrics page", "Projects", "See accounts, pools and usage"]) {
      assert.ok(texts(drawn.page).includes(words), words);
    }
    assert.ok(!texts(drawn.page).some((line) => line.includes("usage-ui") || line.includes("t2")));
  }
  assert.deepEqual(actions(desktop.page), ["plugins:off:github", "plugins:on:usage-ui"]);
  assert.deepEqual(kinds(desktop.page, "status_chip").map((chip) => chip.text), ["On", "Off"]);
  assert.ok(texts(desktop.page).includes("Used by GitHub pages, Project list."));
});

test("Turn off and Turn on call the owner-confirmed verb", async () => {
  const loaded = await loadPlugin("settings-ui", read());
  await loaded.act("plugins:off:github");
  assert.deepEqual(loaded.calls.at(-1), ["app_settings.switch_plugin", { id: "github", on: false, stop_runs: false }]);
  await loaded.act("plugins:on:usage-ui");
  assert.deepEqual(loaded.calls.at(-1), ["app_settings.switch_plugin", { id: "usage-ui", on: true, stop_runs: false }]);
  assert.ok(texts(await shown(loaded)).includes("Metrics page is on."));
});

test("a declined confirm says nothing, a refused switch says why, a refused read offers Try again", async () => {
  const failed = (code) => ({ refused: { kind: "rejected", code } });
  const declined = await loadPlugin("settings-ui",
    read({ "app_settings.switch_plugin": { refused: { kind: "failed", code: "owner_declined" } } }));
  await declined.act("plugins:off:github");
  assert.ok(!texts(await shown(declined)).some((line) => line.includes("GitHub is") || line.includes("Couldn't")));
  const locked = await loadPlugin("settings-ui", read({ "app_settings.switch_plugin": failed("app_plugin_essential") }));
  await locked.act("plugins:off:github");
  assert.ok(texts(await shown(locked)).includes("The app needs this one, so it stays on."));
  const down = await loadPlugin("settings-ui", { "settings.plugins": failed("x") });
  assert.deepEqual(actions(await shown(down)), ["retry"]);
});
