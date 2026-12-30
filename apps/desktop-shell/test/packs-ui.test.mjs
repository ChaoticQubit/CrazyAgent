import assert from "node:assert/strict";
import { test } from "node:test";
import { actions, loadPlugin, ok, refused, texts } from "./fake-host.mjs";

const skill = (over = {}) => ({
  name: "tidy", description: "Tidies the tree.", project: null, on: true, on_here: true, ...over,
});
const settings = { page: "skills", target: { kind: "none" } };
const project = { page: "skills", target: { kind: "project", id: "p1" } };
const detail = (over = {}) => ({
  name: "tidy", description: "Tidies the tree.", header: ["name: tidy", "license: MIT"],
  text: "# Tidy\n\n\tFirst.\r\n<!-- a note -->", next: null, files: [{ path: "SKILL.md", bytes: "81" }], ...over,
});
const served = (skills, more = {}) => loadPlugin("packs-ui", {
  "packs.skills": () => ok(skills), "packs.add_skill": ok("tidy"), "packs.switch_skill": ok(null),
  "packs.remove_skill": ok(null), "packs.skill": () => ok(detail()),
  "owner.keep_folder": ok({ done: true, folder: "a".repeat(64) }),
  "projects.list": ok({ items: [{ id: "p1", name: "Shop" }], more: false }), ...more,
});
const writes = (plugin) => plugin.calls.filter(([name]) => !["packs.skills", "packs.skill", "projects.list"].includes(name));
const NEXT = "Agents get this from their next start.";
const WHAT = "A skill is a folder with a SKILL.md file that teaches agents how to do one thing.";

test("an empty page says what a skill is and offers to add one", async () => {
  const plugin = await served([]);
  for (const reply of Object.values(await plugin.renderBoth(settings))) {
    assert.ok(texts(reply.page).includes(WHAT));
    assert.ok(texts(reply.page).includes(NEXT));
    assert.ok(texts(reply.page).includes("Claude Code running on an API key gets no skills."));
    assert.ok(actions(reply.page).includes("add"));
    assert.deepEqual(reply.kinds, ["packs.PacksChanged"]);
  }
});

test("a list shows each skill, where it is for and whether it is on", async () => {
  const plugin = await served([skill(), skill({ name: "shop", project: "p1", on: false })]);
  for (const reply of Object.values(await plugin.renderBoth(settings))) {
    const shown = texts(reply.page);
    for (const word of ["tidy", "Tidies the tree.", "Every project", "Shop", "On", "Turned off"]) {
      assert.ok(shown.includes(word), word);
    }
    assert.ok(!shown.includes(WHAT), "no explanation beside skills");
    for (const id of ["read:tidy", "remove:tidy", "read:shop", "remove:shop"]) {
      assert.ok(actions(reply.page).includes(id), id);
    }
  }
});

test("a project cannot remove a skill that is for every project", async () => {
  const plugin = await served([skill(), skill({ name: "shop", project: "p1" })]);
  const { desktop } = await plugin.renderBoth(project);
  const offered = actions(desktop.page);
  assert.ok(offered.includes("remove:shop") && !offered.includes("remove:tidy"));
  await plugin.act("toggle:tidy", { "on.tidy": "false" });
  assert.deepEqual(writes(plugin), [["packs.switch_skill", { name: "tidy", project: "p1", on: false }]]);
});

test("a skill off for every project says where it is switched", async () => {
  const plugin = await served([skill({ on: false })]);
  const { desktop } = await plugin.renderBoth(project);
  assert.ok(texts(desktop.page).includes("Turned off for every project in Settings."));
});

test("Add a skill asks for a folder and adds the copy for the page's place", async () => {
  for (const [input, scope] of [[settings, null], [project, "p1"]]) {
    const plugin = await served([]);
    await plugin.render(input);
    await plugin.act("add");
    assert.deepEqual(writes(plugin), [
      ["owner.keep_folder", { for: "skill" }],
      ["packs.add_skill", { project: scope, folder: "a".repeat(64) }],
    ]);
  }
});

test("after a skill is added the page lists what was left out of the copy", async () => {
  const left = Array.from({ length: 32 }, (_, at) => `.hidden${at}`);
  const plugin = await served([], {
    "owner.keep_folder": ok({ folder: "a".repeat(64), left_out: left, left_out_count: 40 }),
  });
  await plugin.render(settings);
  await plugin.act("add");
  for (const reply of Object.values(await plugin.renderBoth(settings))) {
    const shown = texts(reply.page);
    for (const line of ["Left out of the app's copy", left[0], left[31], "and 8 more"]) assert.ok(shown.includes(line), line);
  }
  await plugin.act("read:tidy");
  await plugin.act("close");
  assert.ok(!texts((await plugin.render(settings)).page).includes("Left out of the app's copy"));
});

test("a refused pick or skill says why, and a cancelled one says nothing", async () => {
  const cases = [
    [{ "owner.keep_folder": refused("folders_link") }, "That folder holds a link or a second name of a file, so nothing was added."],
    [{ "packs.add_skill": refused("packs_skill_no_file") }, "That folder has no SKILL.md file."],
    [{ "packs.add_skill": refused("packs_skill_files") }, "A skill can have up to 64 files."],
    [{ "packs.add_skill": refused("something_else") }, "That did not work. Try again."],
  ];
  for (const [fixtures, said] of cases) {
    const plugin = await served([], fixtures);
    await plugin.render(settings);
    await plugin.act("add");
    assert.ok(texts((await plugin.render(settings)).page).includes(said), said);
  }
  const plugin = await served([], { "owner.keep_folder": refused("owner_declined") });
  await plugin.render(settings);
  const before = texts((await plugin.render(settings)).page);
  await plugin.act("add");
  assert.deepEqual(texts((await plugin.render(settings)).page), before);
  assert.deepEqual(writes(plugin), [["owner.keep_folder", { for: "skill" }]]);
});

test("Read shows the header, the text as written and the files, then closes", async () => {
  let asked = [];
  const plugin = await served([skill()], {
    "packs.skill": ({ name, from }) => {
      asked.push([name, from]);
      return ok(from === "0" || from === 0 ? detail({ next: "8000" }) : detail({ text: "the rest" }));
    },
  });
  await plugin.render(settings);
  await plugin.act("read:tidy");
  for (const reply of Object.values(await plugin.renderBoth(settings))) {
    const shown = texts(reply.page);
    assert.ok(shown.includes("name: tidy") && shown.includes("license: MIT"));
    assert.ok(shown.includes("# Tidy\n\n First.\n<!-- a note -->"));
    assert.ok(shown.includes("Of these lines, agents get the name, the description and disable-model-invocation. The others are not used."));
    assert.ok(shown.some((line) => line.includes("SKILL.md")));
    assert.ok(actions(reply.page).includes("more:8000") && actions(reply.page).includes("close"));
  }
  await plugin.act("more:8000");
  assert.ok(texts((await plugin.render(settings)).page).includes("the rest"));
  assert.equal(String(asked.at(-1)[1]), "8000");
  await plugin.act("close");
  assert.ok(actions((await plugin.render(settings)).page).includes("read:tidy"));
});

test("Remove asks first", async () => {
  const plugin = await served([skill()]);
  await plugin.render(settings);
  await plugin.act("remove:tidy");
  const asking = await plugin.render(settings);
  assert.ok(texts(asking.page).includes("Agents stop getting tidy from their next start. The app's copy is deleted."));
  assert.deepEqual(writes(plugin), []);
  await plugin.act("remove-yes:tidy");
  assert.deepEqual(writes(plugin), [["packs.remove_skill", { name: "tidy" }]]);
});

test("a refused read says it could not load and offers to try again", async () => {
  const plugin = await served([], { "packs.skills": refused("offline") });
  const reply = await plugin.render(settings);
  assert.ok(texts(reply.page).includes("Couldn't load your skills."));
  assert.ok(actions(reply.page).includes("retry"));
});

test("a long header, a full part and many files are all drawn whole", async () => {
  const header = Array.from({ length: 40 }, (_, at) => `field${at}: ${"v".repeat(200)}`);
  const body = "é".repeat(4000);
  const files = Array.from({ length: 64 }, (_, at) => ({ path: `${"d".repeat(60)}/file-${at}`, bytes: "1" }));
  const plugin = await served([skill()], { "packs.skill": () => ok(detail({ header, text: body, files })) });
  await plugin.render(settings);
  await plugin.act("read:tidy");
  for (const reply of Object.values(await plugin.renderBoth(settings))) {
    const shown = texts(reply.page);
    for (const line of [header[0], header[39], body]) assert.ok(shown.includes(line), line.slice(0, 20));
    assert.ok(shown.some((each) => each.includes("file-63 (1 bytes)")));
  }
});

test("with skills switched off the page says where to switch them on", async () => {
  const plugin = await served([], { "packs.skills": refused("plugin_off") });
  const reply = await plugin.render(settings);
  assert.ok(texts(reply.page).includes("Skills are turned off under App plugins."));
});
