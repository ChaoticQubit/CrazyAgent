import assert from "node:assert/strict";
import test from "node:test";
import { actions, loadPlugin, ok, refused, texts } from "./fake-host.mjs";

const QUIT = { on_quit: "keep_running", left_running: "after_hours", hours: 24 };
const quitRead = (more = {}) => ({ "settings.quit": ok(QUIT), "app_settings.save_quit": ok(null), ...more });
const found = (page, id) => page.nodes.map((node) => node.component).find((component) => component.id === id);

test("Quitting shows the stored choices and saves the three picked fields", async () => {
  const plugin = await loadPlugin("settings-ui", quitRead());
  const { desktop, tui } = await plugin.renderBoth({ page: "quit" });
  for (const drawn of [desktop, tui]) assert.ok(texts(drawn.page).includes("Quitting"));
  assert.equal(found(desktop.page, "left_running").choices[0].label, "24 hours after CrazyAgent quits");
  assert.equal(found(desktop.page, "hours").value, "24");
  await plugin.act("quit:save", { on_quit: "stop", left_running: "after_hours", hours: "8" });
  assert.deepEqual(plugin.calls.at(-1),
    ["app_settings.save_quit", { settings: { on_quit: "stop", left_running: "after_hours", hours: 8 } }]);
  assert.ok(texts((await plugin.render({ page: "quit" })).page).includes("Quitting setting saved."));
});

test("bad hours hold a timed save back, and No limit saves the stored hours", async () => {
  const plugin = await loadPlugin("settings-ui", quitRead());
  for (const hours of ["0", "169", "1.5", "", "x"]) {
    await plugin.act("quit:save", { on_quit: "stop", left_running: "after_hours", hours });
  }
  assert.ok(!plugin.calls.some(([name]) => name === "app_settings.save_quit"));
  assert.ok(texts((await plugin.render({ page: "quit" })).page).includes("Enter a whole number of hours from 1 to 168."));
  await plugin.act("quit:save", { on_quit: "stop", left_running: "never", hours: "x" });
  assert.deepEqual(plugin.calls.at(-1)[1], { settings: { on_quit: "stop", left_running: "never", hours: 24 } });
});

test("a refused quit read offers Try again, and a refused save says so", async () => {
  const down = await loadPlugin("settings-ui", { "settings.quit": refused() });
  const { page } = await down.render({ page: "quit" });
  assert.ok(texts(page).includes("Couldn't load the quitting setting."));
  assert.deepEqual(actions(page), ["retry"]);
  await down.act("retry");
  const plugin = await loadPlugin("settings-ui", quitRead({ "app_settings.save_quit": refused("store_failed") }));
  await plugin.act("quit:save", { on_quit: "stop", left_running: "never", hours: "8" });
  assert.ok(texts((await plugin.render({ page: "quit" })).page)
    .includes("Couldn't save the quitting setting. (store_failed)"));
});
