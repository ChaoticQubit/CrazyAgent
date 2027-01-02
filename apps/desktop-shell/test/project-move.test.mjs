import assert from "node:assert/strict";
import test from "node:test";
import { actions, loadPlugin, ok, refused, texts } from "./fake-host.mjs";

const AT = { page: "settings", target: { kind: "project", id: "p1" } };
const open = (fixtures = {}) => loadPlugin("project-ui", {
  "projects.list": ok({ items: [{ id: "p1", name: "Alpha", repository_count: 1 }], more: false }),
  "projects.setup": ok({ about: "", tech_stack: [], platforms: [], research: [], pool: null }),
  "agent_desk.landing": ok({ branch: null, mode: "squash" }), "agent_desk.graph": ok({ state: "waiting", built_ms: null, commit: null, reason: null }),
  "project_policy.placed_outside": ok(true),
  "project_policy.move_state": ok(null),
  "owner.move_project": ok({}),
  "owner.copy_project": ok({}),
  "projects.overview": ok({ tabs: [], refresh: { overview: "off", apply: "always_ask", roadmap: "off" } }),
  ...fixtures,
});
const moving = refused("projects_moving");
const page = async (plugin) => (await plugin.renderBoth(AT)).desktop.page;
const owner = (plugin) => plugin.calls.filter(([name]) => name.startsWith("owner."));

test("a project outside the projects folder offers Move and Copy", async () => {
  const drawn = await page(await open());
  assert.ok(actions(drawn).includes("move-project"));
  assert.ok(actions(drawn).includes("copy-project"));
  assert.ok(texts(drawn).includes("Move into your projects folder"));
});

test("a project inside it offers neither", async () => {
  for (const placed of [ok(false), refused("fs_home_unset")]) {
    const drawn = await page(await open({ "project_policy.placed_outside": placed }));
    assert.ok(!actions(drawn).includes("move-project"));
    assert.ok(!actions(drawn).includes("copy-project"));
  }
});

test("with the projects folder away a project says why it offers no Move", async () => {
  const away = "No projects folder can be found, so nothing can be moved into it now. If yours is on a disk, connect the disk. If you have none yet, choose one first.";
  const drawn = await page(await open({ "project_policy.placed_outside": refused("fs_home_unset") }));
  assert.ok(texts(drawn).includes(away));
  for (const placed of [ok(true), ok(false), moving]) {
    assert.ok(!texts(await page(await open({ "project_policy.placed_outside": placed }))).includes(away));
  }
});

test("a refused Copy says that nothing was copied", async () => {
  for (const code of ["projects_move_exists", "projects_move_changed", "projects_move_agents_unknown"]) {
    const plugin = await open({ "owner.copy_project": refused(code), "owner.move_project": refused(code) });
    await page(plugin);
    await plugin.act("copy-project");
    const copied = texts(await page(plugin)).join("\n");
    assert.match(copied, /nothing was copied/i);
    assert.doesNotMatch(copied, /nothing was moved/i);
    await plugin.act("move-project");
    assert.match(texts(await page(plugin)).join("\n"), /nothing was moved/i);
    const ended = texts(await page(await open({ "project_policy.move_state": ok(code) }))).join("\n");
    assert.doesNotMatch(ended, /nothing was copied/i, "what ended may have been a move");
  }
});

test("Move and Copy name the project and no path", async () => {
  const plugin = await open();
  await page(plugin);
  await plugin.act("move-project");
  await plugin.act("copy-project");
  assert.deepEqual(owner(plugin), [["owner.move_project", { project: "p1" }], ["owner.copy_project", { project: "p1" }]]);
});

test("a refused move says why, and a declined one says nothing", async () => {
  const busy = await open({ "owner.move_project": refused("projects_move_terminals") });
  await page(busy);
  await busy.act("move-project");
  assert.ok(texts(await page(busy)).includes("Close this project's terminals first, those in its editor too."));
  const leaving = await open({ "owner.move_project": refused("projects_move_trashing") });
  await page(leaving);
  await leaving.act("move-project");
  assert.ok(texts(await page(leaving)).includes("This project's folder is on its way to the Trash. Try again in a minute."));
  const declined = await open({ "owner.move_project": refused("owner_declined") });
  await page(declined);
  const before = texts(await page(declined));
  await declined.act("move-project");
  assert.deepEqual(texts(await page(declined)), before);
});

test("a copy that goes on says so, and how it ended once it has", async () => {
  let state = "projects_move_copying";
  let outside = moving;
  const plugin = await open({
    "owner.copy_project": ok({ copying: true }),
    "project_policy.move_state": () => ok(state),
    "project_policy.placed_outside": () => outside,
  });
  await page(plugin);
  await plugin.act("copy-project");
  assert.ok(texts(await page(plugin)).includes("Still copying. The project switches to the copy once it has been checked."));
  assert.ok(!actions(await page(plugin)).includes("copy-project"));

  state = "home_copy_failed";
  outside = ok(true);
  const failed = await page(plugin);
  assert.ok(texts(failed).includes("Couldn't copy the folder. The project stays where it was. Try again."));
  assert.ok(!texts(failed).join("\n").includes("Still copying"));
  assert.ok(actions(failed).includes("copy-project"));

  state = "projects_move_finished";
  outside = ok(false);
  assert.match(JSON.stringify(await page(plugin)), /"text":"This project is in your projects folder now\.","tone":"success"/u);
});

test("a folder that moved but is not finished says so and offers to finish", async () => {
  let state = "projects_move_unfinished";
  const plugin = await open({
    "owner.move_project": () => refused(state === null ? "projects_move_inside" : "projects_move_unfinished"),
    "project_policy.move_state": () => ok(state),
    "project_policy.placed_outside": () => (state === null ? ok(false) : moving),
  });
  await page(plugin);
  await plugin.act("move-project");
  const drawn = await page(plugin);
  const seen = texts(drawn).join("\n");
  assert.ok(seen.includes("The folder is in its new place, but CrazyAgent couldn't finish"), seen);
  assert.ok(!seen.includes("wasn't moved"), seen);
  assert.deepEqual(actions(drawn).filter((id) => id.endsWith("-project")), ["move-project"]);
  state = null;
  await plugin.act("move-project");
  assert.match(JSON.stringify(await page(plugin)), /"text":"This project is in your projects folder now\.","tone":"success"/u);
});

test("no reason a copy may fail for is shown as a code", async () => {
  const codes = [
    "home_copy_failed", "home_copy_unverified", "home_copy_too_large", "home_copy_special_file", "home_copy_entry_swapped",
    "home_copy_names_fold", "home_copy_linked_checkout", "home_permission_denied", "home_icloud_not_downloaded",
    "home_destination_exists", "projects_home_missing", "projects_move_stopped", "home_source_missing", "home_source_owner",
  ];
  for (const code of codes) {
    const shown = texts(await page(await open({ "project_policy.move_state": ok(code) }))).join("\n");
    assert.ok(!shown.includes("home_") && !shown.includes("projects_"), `${code}: ${shown}`);
    assert.ok(!shown.includes("wasn't moved or copied ("), `${code}: ${shown}`);
  }
  const other = texts(await page(await open({ "project_policy.move_state": ok("something_new") }))).join("\n");
  assert.ok(other.includes("The folder wasn't moved or copied (something_new)."), other);
});

test("what a move said stays with its project, and a done one is no warning", async () => {
  const plugin = await open({
    "projects.list": ok({ items: [{ id: "p1", name: "Alpha", repository_count: 1 }, { id: "p2", name: "Beta", repository_count: 1 }], more: false }),
  });
  await page(plugin);
  await plugin.act("move-project");
  const said = "Moved into your projects folder.";
  assert.match(JSON.stringify(await page(plugin)), /"text":"Moved into your projects folder\.","tone":"success"/u);
  const other = (await plugin.renderBoth({ page: "settings", target: { kind: "project", id: "p2" } })).desktop.page;
  assert.ok(!texts(other).includes(said));
});

test("a move that left an agent copy with its old git link says so in place of a plain success", async () => {
  let state = null;
  let outside = ok(true);
  const plugin = await open({ "project_policy.move_state": () => ok(state), "project_policy.placed_outside": () => outside });
  await page(plugin);
  state = "projects_move_unlinked";
  outside = ok(false);
  await plugin.act("move-project");
  const drawn = JSON.stringify(await page(plugin));
  assert.match(drawn, /but Git may not work in some agent copies.*Activity/u);
  assert.doesNotMatch(drawn, /Moved into your projects folder\.|projects_move_unlinked|"tone":"success"/u);
});

test("a refusal after such a move is still shown", async () => {
  const plugin = await open({ "project_policy.move_state": ok("projects_move_unlinked"), "owner.move_project": refused("projects_move_terminals") });
  await page(plugin);
  await plugin.act("move-project");
  assert.ok(texts(await page(plugin)).includes("Close this project's terminals first, those in its editor too."));
});

test("a move that cannot go on says what stands in the way and offers no dead button", async () => {
  const said = {
    projects_move_disk_away: "The disk with this project is not there. Connect it and the move finishes by itself.",
    projects_move_lost: "This project's folder is neither where it was nor in your projects folder. Put it in your projects folder to finish the move, or put it back where it was to cancel it.",
    projects_copy_disk_away: "The disk with your projects folder is not there. Connect it and the copy is finished or cleaned up by itself.",
    projects_move_interrupted: "The copy stopped before it was done. CrazyAgent tidies up within a minute, and the project stays where it was.",
  };
  for (const [code, words] of Object.entries(said)) {
    const drawn = await page(await open({
      "project_policy.move_state": ok(code),
      "project_policy.placed_outside": refused("projects_moving"),
    }));
    assert.ok(texts(drawn).includes(words), `${code}: ${texts(drawn).join("\n")}`);
    assert.deepEqual(actions(drawn).filter((id) => id.endsWith("-project")), []);
    assert.equal(actions(drawn).includes("find-folder"), code !== "projects_move_interrupted", code);
  }
});

const lost = {
  "project_policy.move_state": ok("projects_move_lost"),
  "project_policy.placed_outside": moving,
};

test("the owner says which folder a lost project is, and the page names the project only", async () => {
  const plugin = await open({ ...lost, "owner.choose_project_folder": ok({}) });
  await page(plugin);
  await plugin.act("find-folder");
  assert.deepEqual(owner(plugin), [["owner.choose_project_folder", { project: "p1" }]]);
  assert.match(JSON.stringify(await page(plugin)), /"text":"This project uses the folder you chose\.","tone":"success"/u);
});

test("no reason a chosen folder may be refused for is shown as a code", async () => {
  const codes = [
    "projects_move_settled", "projects_folder_renamed", "projects_move_changed", "projects_move_busy", "home_source_missing",
    "home_source_not_folder", "home_source_invalid", "home_source_unsafe", "home_source_owner", "home_source_hidden",
    "home_source_added",
  ];
  for (const code of codes) {
    const plugin = await open({ ...lost, "owner.choose_project_folder": refused(code) });
    await page(plugin);
    await plugin.act("find-folder");
    const drawn = await page(plugin);
    const seen = texts(drawn).join("\n");
    assert.ok(!seen.includes("home_") && !seen.includes("projects_"), `${code}: ${seen}`);
    assert.ok(!/wasn't chosen|Nothing was (moved|copied)/u.test(seen), `${code}: ${seen}`);
    assert.ok(actions(drawn).includes("find-folder"), code);
  }
});

test("a move and the Trash say what a terminal of an earlier start may have left running", async () => {
  const says = "A program started in one of this project's terminals may still be running, so the project stays as it is. Restart this computer to end it for sure.";
  const moves = await open({ "owner.move_project": refused("projects_terminals_unended") });
  await page(moves);
  await moves.act("move-project");
  assert.ok(texts(await page(moves)).includes(says));
  const at = { page: "settings-remove", target: AT.target };
  const goes = await open({ "owner.trash_project": refused("projects_terminals_unended") });
  await goes.render(at);
  await goes.act("trash");
  assert.ok(texts((await goes.render(at)).page).includes(says));
});

test("a project with an open terminal stays when its folder should go to the Trash", async () => {
  const at = { page: "settings-remove", target: AT.target };
  const busy = await open({ "owner.trash_project": refused("projects_trash_terminals") });
  await busy.render(at);
  await busy.act("trash");
  assert.ok(!busy.calls.some(([name]) => name === "projects.remove"));
  assert.ok(texts((await busy.render(at)).page).includes("Close this project's terminals first, those in its editor too."));
});

test("a folder still on its way to the Trash keeps its project, and the page says so", async () => {
  const remove = { ...AT, page: "settings-remove" };
  const plugin = await open({ "owner.trash_project": refused("projects_trash_unfinished") });
  await plugin.render(remove);
  await plugin.act("trash");
  assert.ok(!plugin.calls.some(([name]) => name === "projects.remove"));
  assert.ok(texts((await plugin.render(remove)).page).includes(
    "The folder isn't in the Trash yet. The move goes on by itself, and nothing starts in this project until it ends. Look again in a minute."));
});
