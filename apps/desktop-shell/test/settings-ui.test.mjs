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

const stage = (name, more = {}) => ok({ stage: name, version: null, downloaded: "0", total: null, failure: null, ...more });
const followed = { "update.settings": ok({ current_version: "2.5.0", channel: "stable" }), "update.progress": stage("unavailable") };

test("picking the dev channel calls the served verb, and the followed channel calls nothing", async () => {
  const plugin = await loadPlugin("settings-ui", { ...followed, "app_settings.set_channel": ok(null) });
  const { desktop } = await plugin.renderBoth({ page: "updates" });
  assert.deepEqual(found(desktop.page, "channel").change, { id: "updates:channel", inputs: ["channel"] });
  assert.ok(!texts(desktop.page).includes("Change channel"));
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
  const bare = ["updates:check", "updates:cli"];
  assert.deepEqual(actions((await plugin.render({ page: "updates" })).page), bare);
  await plugin.act("updates:check");
  const { page } = await plugin.render({ page: "updates" });
  assert.ok(texts(page).includes("CrazyAgent 2.6.0 is available. You have 2.5.0."));
  assert.ok(texts(page).includes("a b"));
  assert.deepEqual(actions(page), bare);
});

const release = ok({ version: "2.6.0", current_version: "2.5.0", notes: null });
const app = (name, more = {}, fixtures = {}) =>
  loadPlugin("settings-ui", { ...followed, "update.progress": stage(name, more), "app_settings.check_update": release, ...fixtures });
const drawn = async (plugin) => (await plugin.render({ page: "updates" })).page;
const words = (page) => [texts(page)].flat().join(" ");

test("a found version installs after a check, and only the version the check named", async () => {
  const plugin = await app("idle", {}, { "update.install": ok(null) });
  assert.ok(!actions(await drawn(plugin)).includes("updates:install"));
  await plugin.act("updates:check");
  assert.ok(actions(await drawn(plugin)).includes("updates:install"));
  await plugin.act("updates:install", { version: "9.9.9" });
  assert.deepEqual(plugin.calls.at(-1), ["update.install", { version: "2.6.0" }]);
});

test("the app's Updates page restarts the engine, and a client with no engine of its own offers none", async () => {
  const bare = await loadPlugin("settings-ui", followed);
  assert.ok(!actions((await bare.render({ page: "updates" })).page).includes("updates:restart_engine"));
  const plugin = await app("idle", {}, { "update.restart_engine": ok(null) });
  assert.ok(actions(await drawn(plugin)).includes("updates:restart_engine"));
  await plugin.act("updates:restart_engine");
  assert.deepEqual(plugin.calls.at(-1), ["update.restart_engine", {}]);
  const busy = await app("installed", { version: "2.6.0" });
  assert.ok(!actions(await drawn(busy)).includes("updates:restart_engine"));
  assert.ok(!words(await drawn(plugin)).includes("restarting"), "the window's own line tells how a restart goes");
  const kept = async (failure) => words(await drawn(await app("idle", { failure })));
  assert.match(await kept("agents_stop_unconfirmed"), /couldn't confirm that everything it runs has ended/u);
  assert.match(await kept("engine_not_answering"), /The engine didn't answer/u);
  assert.match(await kept("engine_stop_refused"), /engine_stop_refused/u);
});

test("the Updates page redraws on progress and no other page asks to", async () => {
  const plugin = await app("idle");
  assert.deepEqual((await plugin.render({ page: "updates" })).kinds, ["update.progress"]);
  const quit = await loadPlugin("settings-ui", quitRead());
  assert.deepEqual((await quit.render({ page: "quit" })).kinds, []);
});

test("a running install shows how far it is and offers no update action", async () => {
  const mega = 1024 * 1024;
  const plugin = await app("downloading", { version: "2.6.0", downloaded: String(10 * mega), total: String(40 * mega) });
  const page = await drawn(plugin);
  assert.ok(texts(page).includes("Downloading 10.0 MB of 40.0 MB (25%)"));
  assert.ok(texts(page).includes("Channel: Stable"));
  assert.deepEqual(actions(page), ["updates:cli"]);
  const unsized = await app("downloading", { version: "2.6.0", downloaded: String(mega) });
  assert.ok(texts(await drawn(unsized)).includes("Downloading 1.0 MB"));
  const installing = await drawn(await app("installing", { version: "2.6.0" }));
  assert.ok(texts(installing).includes("Installing CrazyAgent 2.6.0."));
  assert.deepEqual(actions(installing), ["updates:cli"]);
});

test("an installed update offers Restart, which calls update.restart", async () => {
  const plugin = await app("installed", { version: "2.6.0" }, { "update.restart": ok(null) });
  const page = await drawn(plugin);
  assert.ok(texts(page).includes("CrazyAgent 2.6.0 is installed. Restart to finish."));
  assert.deepEqual(actions(page), ["updates:restart", "updates:cli"]);
  await plugin.act("updates:restart");
  assert.deepEqual(plugin.calls.at(-1), ["update.restart", {}]);
});

test("each failure says why, and Try again installs that version again", async () => {
  const reasons = {
    curl_missing: "so install curl and try again.", tar_missing: "so install tar and try again.",
    update_download_failed: "The download didn't finish.", update_too_large: "larger than any CrazyAgent release",
    update_signature_invalid: "release signature", update_signed_version_mismatch: "signed for a different version",
    update_signature_unversioned: "names no version", update_install_failed: "couldn't be installed",
    update_check_failed: "Couldn't reach the update server", update_key_missing: "no release signing key",
    update_no_data_root: "can't find its data folder", update_channel_invalid: "channel isn't valid",
    update_dev_not_published: "No dev release", update_stable_not_published: "No stable release",
    something_new: "(something_new)",
  };
  for (const [failure, reason] of Object.entries(reasons)) {
    const plugin = await app("failed", { version: "2.6.0", failure }, { "update.install": ok(null) });
    const page = await drawn(plugin);
    assert.ok(texts(page).join("\n").includes(reason), failure);
    assert.ok(actions(page).includes("updates:install"), failure);
    await plugin.act("updates:install");
    assert.deepEqual(plugin.calls.at(-1), ["update.install", { version: "2.6.0" }]);
  }
});

test("after a stale version Try again checks, then offers the newer one", async () => {
  for (const failure of ["update_version_changed", "update_not_newer"]) {
    let latest = "2.6.0";
    const plugin = await app("failed", { version: "2.6.0", failure }, {
      "app_settings.check_update": () => ok({ version: latest, current_version: "2.5.0", notes: null }),
      "update.install": ok(null),
    });
    assert.deepEqual(actions(await drawn(plugin)), ["updates:check", "updates:restart_engine", "updates:cli"]);
    latest = "2.7.0";
    await plugin.act("updates:check");
    assert.ok(actions(await drawn(plugin)).includes("updates:install"));
    await plugin.act("updates:install");
    assert.deepEqual(plugin.calls.at(-1), ["update.install", { version: "2.7.0" }]);
  }
});

test("a declined or refused confirmation leaves the page as it was", async () => {
  for (const code of ["owner_declined", "confirm_refused"]) {
    for (const [stageName, verb, id] of [
      ["idle", "update.install", "updates:install"], ["installed", "update.restart", "updates:restart"],
      ["idle", "update.link_cli", "updates:cli"], ["idle", "app_settings.set_channel", "updates:channel"],
    ]) {
      const plugin = await app(stageName, { version: "2.6.0" }, { [verb]: refused(code) });
      await plugin.act("updates:check");
      const before = await drawn(plugin);
      await plugin.act(id, { channel: "dev" });
      assert.equal(plugin.calls.at(-1)[0], verb);
      const after = await drawn(plugin);
      assert.deepEqual(after, before, `${verb} ${code}`);
      if (stageName === "idle") assert.equal(found(after, "channel").selected, 0, "the old channel stays");
    }
  }
});

test("a refused install and the terminal link say what happened", async () => {
  const plugin = await app("idle", {}, { "update.install": refused("busy"), "update.link_cli": ok("/h/.local/bin/crazyagent") });
  await plugin.act("updates:check");
  await plugin.act("updates:install");
  await plugin.act("updates:cli");
  const said = texts(await drawn(plugin)).join("\n");
  assert.ok(said.includes("Another update step is still running."));
  assert.ok(said.includes("The command line tool is installed."));
  const unserved = await app("unavailable", {}, { "update.link_cli": refused("update_link_cli_unserved") });
  await unserved.act("updates:cli");
  assert.ok(texts(await drawn(unserved)).join("\n").includes("can't be installed from this copy"));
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

test("Projects folder shows where your projects are when the host says", async () => {
  const told = await loadPlugin("settings-ui", homeRead(true, true, { "projects.home": ok({ set: true, readable: true, unfinished: false, path: "/Users/ada/Projects" }) }));
  const { desktop } = await told.renderBoth({ page: "home" });
  assert.ok(texts(desktop.page).includes("/Users/ada/Projects"));
});

test("Projects folder says an unreadable folder, a refused move and a refused read", async () => {
  const locked = await loadPlugin("settings-ui", homeRead(true, false, { "projects.move_home": refused("home_move_nested") }));
  assert.ok(texts((await locked.render({ page: "home" })).page)
    .includes("Your projects folder can't be read. Check its permissions."));
  await locked.act("home:move");
  assert.ok(texts((await locked.render({ page: "home" })).page)
    .includes("Choose a projects folder that isn't inside the current one."));
  const open = await loadPlugin("settings-ui", homeRead(true, true, { "projects.move_home": refused("home_move_terminals_open") }));
  await open.act("home:move");
  assert.ok(texts((await open.render({ page: "home" })).page)
    .includes("Close your projects' terminals first, those in their editors too."));
  for (const [code, says] of [
    ["home_move_trashing", "A project's folder is on its way to the Trash, so nothing was moved. Try again in a minute."],
    ["projects_terminals_unended", "A program started in a project's terminal may still be running, so nothing was moved. Restart this computer to end it for sure."],
  ]) {
    const held = await loadPlugin("settings-ui", homeRead(true, true, { "projects.move_home": refused(code) }));
    await held.act("home:move");
    assert.ok(texts((await held.render({ page: "home" })).page).includes(says), code);
  }
  const down = await loadPlugin("settings-ui", { "projects.home": refused() });
  assert.deepEqual(actions((await down.render({ page: "home" })).page), ["retry"]);
});

test("after a stale failure a later check offers even the same version again", async () => {
  const failed = await app("failed", { version: "2.6.0", failure: "update_version_changed" }, { "update.install": ok(null) });
  await failed.act("updates:check");
  assert.ok(actions(await drawn(failed)).includes("updates:install"));
  await failed.act("updates:install");
  assert.ok(!actions(await drawn(failed)).includes("updates:install"), "the accepted order drops the old check");
  await failed.act("updates:check");
  assert.ok(actions(await drawn(failed)).includes("updates:install"));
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

test("notifications shows the saved choices and saves both", async () => {
  const plugin = await loadPlugin("settings-ui", {
    "settings.notify": ok({ questions: true, finished: false }),
    "app_settings.save_notify": ok(null),
  });
  const { desktop, tui } = await plugin.renderBoth({ page: "notify" });
  for (const drawn of [desktop, tui]) assert.ok(texts(drawn.page).includes("Notifications"));
  assert.equal(found(desktop.page, "questions").selected, 0);
  assert.equal(found(desktop.page, "finished").selected, 1);
  const inputs = ["questions", "finished"];
  for (const id of inputs) assert.deepEqual(found(desktop.page, id).change, { id: `notify:save:${id}`, inputs }, id);
  assert.ok(!texts(desktop.page).includes("Save changes"));
  await plugin.act("notify:save:questions", { questions: "off", finished: "on" });
  assert.deepEqual(plugin.calls.at(-1), ["app_settings.save_notify", { settings: { questions: false, finished: true } }]);
});

test("a refused notification choice draws the stored one and says why in one sentence", async () => {
  const plugin = await loadPlugin("settings-ui", {
    "settings.notify": ok({ questions: true, finished: false }),
    "app_settings.save_notify": refused("store_full"),
  });
  await plugin.act("notify:save:finished", { questions: "off", finished: "off" });
  const { page } = await plugin.render({ page: "notify" });
  assert.equal(found(page, "questions").selected, 0);
  assert.ok(texts(page).includes("Couldn't save the notification settings because CrazyAgent couldn't write them."));
});

test("Profile brings the learning guide back on Home", async () => {
  const plugin = await loadPlugin("settings-ui", {
    "settings.profile": ok({ name: "Ada", role: "", bio: "", preferred_stack: [], detail: "terse", initiative: "ask_first" }),
    "app_settings.hide_guide": ok(null),
  });
  const { desktop } = await plugin.renderBoth({ page: "profile" });
  assert.ok(actions(desktop.page).includes("profile:guide"));
  await plugin.act("profile:guide");
  assert.deepEqual(plugin.calls.at(-1), ["app_settings.hide_guide", { hide: false }]);
  assert.ok(texts((await plugin.render({ page: "profile" })).page).includes("The guide is back on Home."));
});
