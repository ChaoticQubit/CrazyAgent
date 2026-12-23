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

const SANDBOX = { linux_sockets: "tcp_only", linux_supervisor: "on", linux_strict: "off" };

test("Sandbox saves the picked choices against the version it drew", async () => {
  const plugin = await loadPlugin("settings-ui", {
    "sandbox.settings": ok({ settings: SANDBOX, version: "7" }),
    "sandbox.save_settings": ok(null),
  });
  const { page } = (await plugin.renderBoth({ page: "sandbox" })).desktop;
  assert.equal(found(page, "linux_sockets").selected, 0);
  await plugin.act("sandbox:save", { ...SANDBOX });
  await plugin.act("sandbox:save", { ...SANDBOX, linux_strict: "maybe" });
  assert.ok(!plugin.calls.some(([name]) => name === "sandbox.save_settings"));
  await plugin.act("sandbox:save", { ...SANDBOX, linux_strict: "on" });
  assert.deepEqual(plugin.calls.at(-1),
    ["sandbox.save_settings", { settings: { ...SANDBOX, linux_strict: "on" }, version: "7" }]);
});

test("a stale sandbox save says to check again, and a refused read offers Try again", async () => {
  const plugin = await loadPlugin("settings-ui", {
    "sandbox.settings": ok({ settings: SANDBOX, version: "1" }),
    "sandbox.save_settings": { refused: { kind: "rejected", code: "stale_revision" } },
  });
  await plugin.render({ page: "sandbox" });
  await plugin.act("sandbox:save", { ...SANDBOX, linux_sockets: "refuse" });
  assert.ok(texts((await plugin.render({ page: "sandbox" })).page)
    .includes("The sandbox settings changed elsewhere. Check them and save again."));
  const down = await loadPlugin("settings-ui", { "sandbox.settings": refused() });
  assert.deepEqual(actions((await down.render({ page: "sandbox" })).page), ["retry"]);
});

const followed = { "update.settings": ok({ current_version: "2.5.0", channel: "stable" }) };

test("picking the dev channel calls the served verb, and the followed channel calls nothing", async () => {
  const plugin = await loadPlugin("settings-ui", { ...followed, "app_settings.set_channel": ok(null) });
  await plugin.renderBoth({ page: "updates" });
  await plugin.act("updates:channel", { channel: "stable" });
  await plugin.act("updates:channel", { channel: "nightly" });
  assert.ok(!plugin.calls.some(([name]) => name === "app_settings.set_channel"));
  await plugin.act("updates:channel", { channel: "dev" });
  assert.deepEqual(plugin.calls.at(-1), ["app_settings.set_channel", { channel: "dev" }]);
});

test("Check now shows a found version with no install action", async () => {
  const plugin = await loadPlugin("settings-ui", {
    ...followed,
    "app_settings.check_update": ok({ version: "2.6.0", current_version: "2.5.0", notes: "a\u202eb" }),
  });
  assert.deepEqual(actions((await plugin.render({ page: "updates" })).page), ["updates:channel", "updates:check"]);
  await plugin.act("updates:check");
  const { page } = await plugin.render({ page: "updates" });
  assert.ok(texts(page).includes("CrazyAgent 2.6.0 is available. You have 2.5.0."));
  assert.ok(texts(page).includes("a b"));
  assert.deepEqual(actions(page), ["updates:channel", "updates:check"]);
});

test("a check with no newer version or no feed says so", async () => {
  const current = await loadPlugin("settings-ui", { ...followed, "app_settings.check_update": ok(null) });
  await current.act("updates:check");
  assert.ok(texts((await current.render({ page: "updates" })).page).includes("CrazyAgent is up to date."));
  const down = await loadPlugin("settings-ui", { ...followed, "app_settings.check_update": refused("update_check_failed") });
  await down.act("updates:check");
  assert.ok(texts((await down.render({ page: "updates" })).page)
    .includes("Couldn't reach the update server. Check your connection and try again."));
});

test("Service shows the state and Repair calls service.repair", async () => {
  const plugin = await loadPlugin("settings-ui", {
    "service.status": ok({ installed: true, running: false, current: true }),
    "service.repair": refused("host_newer_than_app"),
  });
  const { page } = (await plugin.renderBoth({ page: "service" })).desktop;
  assert.ok(texts(page).includes("Running") && texts(page).includes("No"));
  await plugin.act("service:repair");
  assert.deepEqual(plugin.calls.at(-1), ["service.repair", {}]);
  assert.ok(texts((await plugin.render({ page: "service" })).page)
    .includes("The engine is newer than this app. Update CrazyAgent first."));
});

const homeRead = (set, readable = true, more = {}, unfinished = false) => ({
  "projects.home": ok({ set, readable, unfinished }), "owner.set_projects_folder": ok({}), "projects.move_home": ok({ folders: 2 }), ...more,
});

test("Projects folder offers to choose one when none is set and to move it once set", async () => {
  const unset = await loadPlugin("settings-ui", homeRead(false));
  const first = await unset.renderBoth({ page: "home" });
  assert.ok(texts(first.desktop.page).includes("No projects folder yet. Choose one to start."));
  assert.deepEqual(actions(first.desktop.page), ["home:set"]);
  await unset.act("home:set");
  assert.deepEqual(unset.calls.at(-1), ["owner.set_projects_folder", {}]);
  const set = await loadPlugin("settings-ui", homeRead(true));
  const { page } = await set.render({ page: "home" });
  assert.deepEqual(actions(page), ["home:move"]);
  await set.act("home:move");
  assert.deepEqual(set.calls.at(-1), ["projects.move_home", {}]);
  assert.ok(texts((await set.render({ page: "home" })).page).includes("Your projects moved to the new folder."));
});

test("Projects folder says an unreadable folder, a refused move and a refused read", async () => {
  const locked = await loadPlugin("settings-ui", homeRead(true, false, { "projects.move_home": refused("home_move_nested") }));
  assert.ok(texts((await locked.render({ page: "home" })).page)
    .includes("Your projects folder can't be read. Check its permissions."));
  await locked.act("home:move");
  assert.ok(texts((await locked.render({ page: "home" })).page)
    .includes("Choose a projects folder that isn't inside the current one."));
  const down = await loadPlugin("settings-ui", { "projects.home": refused() });
  assert.deepEqual(actions((await down.render({ page: "home" })).page), ["retry"]);
});

test("Projects folder offers to finish or undo a move that stopped part way, and no new move", async () => {
  const split = await loadPlugin("settings-ui", homeRead(true, true, { "projects.end_move": ok({}) }, true));
  const { page } = await split.render({ page: "home" });
  assert.deepEqual(actions(page), ["home:finish", "home:undo"]);
  assert.ok(texts(page).includes("A move of your projects folder stopped part way, so projects may be in both folders."));
  await split.act("home:finish");
  assert.deepEqual(split.calls.at(-1), ["projects.end_move", { finish: true }]);
  await split.act("home:undo");
  assert.deepEqual(split.calls.at(-1), ["projects.end_move", { finish: false }]);
  assert.ok(texts((await split.render({ page: "home" })).page).includes("The move was undone."));
  const stuck = await loadPlugin("settings-ui",
    homeRead(true, true, { "projects.end_move": refused("home_move_folder_missing") }, true));
  await stuck.act("home:undo");
  assert.ok(texts((await stuck.render({ page: "home" })).page)
    .includes("A project folder is in neither place. Put it back into one of the two folders, then try again."));
});
