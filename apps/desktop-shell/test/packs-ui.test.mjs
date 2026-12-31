import assert from "node:assert/strict"; import { readFileSync } from "node:fs";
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
const hook = (over = {}) => ({ event: "PreToolUse", matcher: "Bash", command: "${CLAUDE_PLUGIN_ROOT}/check.sh", timeout: 5, ...over });
const found = (over = {}) => ({ name: "guard", description: "Checks.", hooks: [hook()], claude_only: [], refused: [], ...over });
const group = (over = {}) => ({
  name: "guard", project: null, on: true, on_here: true, claude_only: [], hooks: [{ ...hook(), on: true, on_here: true, problem: null }], ...over,
});
const COPY = "a".repeat(64);
const own = (name, over = {}) => ({ tools: ["claude"], folder: `${name}-folder`, name, description: `Does ${name}.`, ...over });
const mine = (over = {}) => ({ skills: [own("review"), own("deploy", { tools: ["codex"] })], more: 0, left: [], left_more: 0, ...over });
const imported = (over = {}) => ({ name: "review", problem: null, left_out: [], left_out_count: 0, ...over });
const served = (skills, more = {}) => loadPlugin("packs-ui", {
  "packs.skills": () => ok(skills), "packs.add_skill": ok("tidy"), "packs.switch_skill": ok(null),
  "packs.remove_skill": ok(null), "packs.skill": () => ok(detail()), "packs.hooks": () => ok([]),
  "packs.hooks_in": () => ok(found()), "packs.add_hooks": ok(null), "packs.switch_hook": ok(null),
  "packs.remove_hooks": ok(null), "packs.leave_folder": ok(null),
  "packs.find_skills": () => ok(mine()), "packs.import_skills": ({ skills: asked }) => ok(asked.map(({ name }) => imported({ name }))),
  "owner.keep_folder": ok({ done: true, folder: "a".repeat(64) }),
  "projects.list": ok({ items: [{ id: "p1", name: "Shop" }], more: false }), ...more,
});
const writes = (plugin) => plugin.calls.filter(([name]) => !["packs.skills", "packs.skill", "packs.hooks", "packs.hooks_in", "projects.list"].includes(name));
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
    [{ "owner.keep_folder": refused("folders_left_out") }, "Every file there is hidden, or it or its folder has a name that looks like a key."],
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
  await plugin.act("remove-yes");
  assert.deepEqual(writes(plugin), [["packs.remove_skill", { name: "tidy" }]]);
});

test("a refused read says it could not load and offers to try again", async () => {
  const plugin = await served([], { "packs.skills": refused("offline") });
  const reply = await plugin.render(settings);
  assert.ok(texts(reply.page).includes("Couldn't load your skills and hooks."));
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
  assert.ok(texts(reply.page).includes("Skills and hooks are turned off under App plugins."));
});

test("with no hooks the page says what they are, that none run on an API key and where they run", async () => {
  const plugin = await served([]);
  for (const reply of Object.values(await plugin.renderBoth(settings))) {
    const shown = texts(reply.page);
    for (const line of [
      "Hooks are commands that agents run on their own at set moments. Add them from a Claude Code plugin folder.",
      "Claude Code running on an API key runs no hooks.",
      "If Codex does not take a hook, the agent's page says so. In a terminal, Codex asks you there.",
      "An agent can start another Claude Code or Codex of its own, and that one runs without these hooks. The app can't prevent that.",
      "Agents run hooks inside their sandbox. In a project with Full access there is no sandbox, so hooks run with your own permissions. Hooks never run in your own terminal.",
    ]) assert.ok(shown.includes(line), line);
    assert.ok(actions(reply.page).includes("add-hooks"));
  }
});

test("a picked plugin's hooks are shown whole and approved exactly as shown", async () => {
  const long = `${"x".repeat(4000)} the end`;
  const shownHooks = [hook(), hook({ event: "Stop", matcher: null, command: long, timeout: null })];
  for (const [input, scope] of [[settings, null], [project, "p1"]]) {
    const plugin = await served([], {
      "packs.hooks_in": ok(found({ hooks: shownHooks })),
      "owner.keep_folder": ok({ folder: COPY, left_out: [".env"], left_out_count: 1 }),
    });
    await plugin.render(input);
    await plugin.act("add-hooks");
    for (const reply of Object.values(await plugin.renderBoth(input))) {
      const shown = texts(reply.page);
      for (const line of ["guard", "When: PreToolUse", "Matching: Bash", "Runs: ${CLAUDE_PLUGIN_ROOT}/check.sh",
        "Stopped after 5 s", "When: Stop", `Runs: ${long}`, ".env"]) assert.ok(shown.includes(line), line);
      assert.ok(actions(reply.page).includes("approve"));
    }
    assert.deepEqual(writes(plugin), [["owner.keep_folder", { for: "hooks" }]]);
    await plugin.act("approve");
    assert.deepEqual(writes(plugin).at(-1), ["packs.add_hooks", { project: scope, folder: COPY, name: "guard", hooks: shownHooks }]);
    assert.ok(!actions((await plugin.render(input)).page).includes("approve"));
  }
});

test("a cancelled approval keeps the hooks shown and Cancel deletes the copy", async () => {
  const plugin = await served([], { "packs.add_hooks": refused("owner_declined") });
  await plugin.render(settings);
  await plugin.act("add-hooks");
  await plugin.act("approve");
  assert.ok(actions((await plugin.render(settings)).page).includes("approve"));
  await plugin.act("leave");
  assert.deepEqual(writes(plugin).at(-1), ["packs.leave_folder", { folder: COPY }]);
  assert.ok(!actions((await plugin.render(settings)).page).includes("approve"));
});

test("a refused approval says why and leaves no copy", async () => {
  const plugin = await served([], { "packs.add_hooks": refused("packs_hooks_differ") });
  await plugin.render(settings);
  await plugin.act("add-hooks");
  await plugin.act("approve");
  const reply = await plugin.render(settings);
  assert.ok(texts(reply.page).includes("These are not the hooks you were shown, so nothing was added. Add the folder again."));
  assert.ok(!actions(reply.page).includes("approve"));
  assert.deepEqual(writes(plugin).at(-1), ["packs.leave_folder", { folder: COPY }]);
});

test("each part that is not taken is named and there is no way to approve", async () => {
  const cases = [
    ["event", "OnFire", "There is no event called OnFire."],
    ["field", "async", "The field async is not supported."],
    ["type", "prompt", "A hook has the type prompt. Only commands can run."],
    ["type", "none", "A hook has no type."],
    ["timeout", "Stop", "A hook on Stop needs a timeout of 1 to 600 whole seconds."],
    ["no_command", "Stop", "A hook on Stop has no command."],
    ["long", "Stop", "A hook on Stop is too long. A command can have 4096 bytes and a matcher 256."],
    ["hidden", "Stop", "A hook on Stop has a line break, a hidden or right-to-left character, a blank that is not a plain space, or too many marks on one letter."],
    ["matcher", "Stop", "A hook on Stop has a matcher. Claude Code ignores a matcher there, so remove it."],
    ["variable", "CLAUDE_PLUGIN_DATA", "A command uses CLAUDE_PLUGIN_DATA, which would change it after you approve it."],
    ["file", "scripts/x.sh", "scripts/x.sh is named but is not in the app's copy."],
    ["inline", "hooks", "plugin.json holds hooks itself. Move them to hooks/hooks.json."],
    ["more", "9", "And 9 more."],
  ];
  const plugin = await served([], {
    "packs.hooks_in": ok(found({ refused: cases.map(([what, name]) => ({ what, name })) })),
  });
  await plugin.render(settings);
  await plugin.act("add-hooks");
  for (const reply of Object.values(await plugin.renderBoth(settings))) {
    for (const [, , line] of cases) assert.ok(texts(reply.page).includes(line), line);
    assert.ok(!actions(reply.page).includes("approve") && actions(reply.page).includes("leave"));
  }
});

test("a folder without readable hooks is not kept", async () => {
  const plugin = await served([], { "packs.hooks_in": refused("packs_hooks_no_manifest") });
  await plugin.render(settings);
  await plugin.act("add-hooks");
  assert.ok(texts((await plugin.render(settings)).page).includes("That folder has no .claude-plugin/plugin.json file."));
  assert.deepEqual(writes(plugin).at(-1), ["packs.leave_folder", { folder: COPY }]);
});

test("a group and each hook are switched for every project or one", async () => {
  const two = [{ ...hook(), on: true, on_here: true, problem: null }, { ...hook({ event: "Stop", matcher: null }), on: true, on_here: false, problem: null }];
  for (const [input, scope] of [[settings, null], [project, "p1"]]) {
    const plugin = await served([], { "packs.hooks": ok([group({ hooks: two })]) });
    const { desktop } = await plugin.renderBoth(input);
    assert.ok(texts(desktop.page).includes("Partly on"));
    await plugin.act("hook:guard:all", { "hook.all.guard": "false" });
    await plugin.act("hook:guard:1", { "hook.1.guard": "true" });
    assert.deepEqual(writes(plugin), [
      ["packs.switch_hook", { name: "guard", at: null, project: scope, on: false }],
      ["packs.switch_hook", { name: "guard", at: 1, project: scope, on: true }],
    ]);
  }
});

test("where Codex differs is said beside the hooks it is about", async () => {
  const hooks = ["Notification", "Interrupt", "SessionEnd"].map((event) => ({ ...hook({ event }), on: true, on_here: true, problem: null }));
  const plugin = await served([], { "packs.hooks": ok([group({ hooks, claude_only: ["Notification"] })]) });
  const shown = texts((await plugin.render(settings)).page);
  for (const line of [
    "Only Claude Code runs hooks on Notification. Codex does not have that event.", "Codex ignores the matcher on Interrupt.",
    "Codex stops a hook on Interrupt, SessionEnd after 3 seconds at most, or 1 second when it has no timeout.",
  ]) assert.ok(shown.includes(line), line);
});

test("each place that names the events whose matcher Codex ignores names the same ones", () => {
  const source = (path) => readFileSync(new URL(`../../../${path}`, import.meta.url), "utf8");
  const claude = [...source("crates/sdk/rust/src/launch.rs").matchAll(/\("(\w+)", true, true\)/gu)].map(([, event]) => event);
  const codex = new Map([...source("apps/host/src/agents/bundle/codex_hooks.rs")
    .matchAll(/Event::new\("(\w+)", "\w+", (true|false), (?:true|false)\)/gu)].map(([, event, matched]) => [event, matched]));
  const ignored = claude.filter((event) => codex.get(event) === "false");
  assert.ok(claude.length > 5 && codex.size === 12 && ignored.length > 0, `${claude}`);
  const written = `= [${ignored.map((event) => `"${event}"`).join(", ")}];`;
  assert.ok(source("crates/host_client/src/session/owner/parts.rs").includes(`const CODEX_UNMATCHED: [&str; ${ignored.length}] ${written}`));
  assert.ok(source("plugins/t3/packs-ui/src/hooks.ts").includes(`const NO_MATCHER ${written}`));
});

test("a saved hook that may not run says why in place of its switch, and is not counted as on", async () => {
  const hooks = [{ ...hook(), on: true, on_here: true, problem: { what: "hidden", name: "PreToolUse" } },
    { ...hook({ event: "Stop", matcher: null }), on: true, on_here: true, problem: null }];
  const plugin = await served([], { "packs.hooks": ok([group({ hooks })]) });
  for (const { page } of Object.values(await plugin.renderBoth(settings))) {
    const shown = texts(page);
    assert.ok(shown.includes("Partly on"));
    assert.ok(shown.includes("This hook does not run. A hook on PreToolUse has a line break, a hidden or right-to-left character, a blank that is not a plain space, or too many marks on one letter. Remove these hooks and add them again."), JSON.stringify(shown));
    const drawn = JSON.stringify(page);
    assert.ok(!drawn.includes('"hook.0.guard"') && drawn.includes('"hook.1.guard"'));
  }
});

test("hooks whose record cannot be read say so and are removed in Settings", async () => {
  for (const [input, said, removes] of [
    [settings, "What was saved of these hooks can't be read, so none of them runs. Remove them and add them again.", true],
    [project, "What was saved of these hooks can't be read, so none of them runs. Remove them in Settings and add them again.", false],
  ]) {
    const plugin = await served([], { "packs.hooks": ok([group({ hooks: [], on: false, on_here: false })]) });
    for (const { page } of Object.values(await plugin.renderBoth(input))) {
      assert.ok(texts(page).includes(said), JSON.stringify(texts(page)));
      assert.equal(actions(page).includes("hooks-remove:guard"), removes);
    }
  }
});

test("hooks are removed after asking, and those for every project only in Settings", async () => {
  const plugin = await served([], { "packs.hooks": ok([group()]) });
  assert.ok(!actions((await plugin.render(project)).page).includes("hooks-remove:guard"));
  await plugin.render(settings);
  await plugin.act("hooks-remove:guard");
  assert.ok(texts((await plugin.render(settings)).page).includes("Agents stop running the hooks of guard from their next start. The app's copy is deleted."));
  assert.deepEqual(writes(plugin), []);
  await plugin.act("remove-yes");
  assert.deepEqual(writes(plugin), [["packs.remove_hooks", { name: "guard" }]]);
});

test("the most skills and hooks there can be are all drawn", async () => {
  const each = { ...hook({ command: "y".repeat(180) }), on: true, on_here: true, problem: null };
  const groups = [group({ hooks: Array(64).fill(each) }), group({ name: "two", hooks: Array(36).fill(each) })];
  const many = Array.from({ length: 64 }, (_, at) => skill({ name: `s${at}` }));
  const plugin = await served(many, { "packs.hooks": ok(groups), "packs.hooks_in": ok(found({ hooks: Array(64).fill(hook()) })) });
  await plugin.render(settings);
  await plugin.act("add-hooks");
  for (const reply of Object.values(await plugin.renderBoth(settings))) {
    const drawn = JSON.stringify(reply.page);
    assert.ok(drawn.includes('"hook:two:35"') && drawn.includes('"read:s63"') && drawn.includes('"approve"'));
    assert.ok(reply.page.nodes.length <= 2048, `${reply.page.nodes.length} parts`);
  }
});

test("the owner's own skills are looked for only after the button is pressed", async () => {
  for (const [input, scope] of [[settings, null], [project, "p1"]]) {
    const plugin = await served([skill()]);
    for (const reply of Object.values(await plugin.renderBoth(input))) assert.ok(actions(reply.page).includes("bring"));
    assert.deepEqual(writes(plugin), []);
    await plugin.act("bring");
    assert.deepEqual(writes(plugin), [["packs.find_skills", {}]]);
    for (const reply of Object.values(await plugin.renderBoth(input))) {
      const shown = JSON.stringify(reply.page);
      for (const line of ["review (Claude Code)", "deploy (Codex)", "Does review.", "Does deploy."]) assert.ok(shown.includes(line), line);
      assert.ok(actions(reply.page).includes("bring-go") && !actions(reply.page).includes("add"));
      assert.ok(reply.page.nodes.filter(({ component }) => component.kind === "switch").every(({ component }) => component.on === false));
    }
    await plugin.act("bring-go", { "pick-0": "false", "pick-1": "true" });
    assert.deepEqual(writes(plugin).at(-1), ["packs.import_skills", {
      project: scope, skills: [{ tool: "codex", folder: "deploy-folder", name: "deploy", description: "Does deploy." }],
    }]);
    const after = await plugin.render(input);
    assert.ok(texts(after.page).includes("Imported deploy.") && actions(after.page).includes("add"));
  }
});

test("an import with no skill picked says so, and a cancelled one keeps the list and the picks", async () => {
  const plugin = await served([], { "packs.import_skills": refused("owner_declined") });
  await plugin.render(settings);
  await plugin.act("bring");
  await plugin.act("bring-go", { "pick-0": "false", "pick-1": "false" });
  assert.ok(texts((await plugin.render(settings)).page).includes("Pick at least one skill."));
  assert.equal(writes(plugin).length, 1, "nothing is asked");
  await plugin.act("bring-go", { "pick-0": "true", "pick-1": "false" });
  const { page } = await plugin.render(settings);
  assert.deepEqual(page.nodes.filter(({ component }) => component.kind === "switch").map(({ component }) => component.on), [true, false]);
  assert.ok(!texts(page).includes("Pick at least one skill."));
  await plugin.act("bring-leave");
  assert.ok(actions((await plugin.render(settings)).page).includes("add"));
});

test("the list and the import both say which hidden files a copy keeps", async () => {
  const hidden = "Files and folders with names that look like keys are left out, except Markdown files named for keys or tokens, such as api-keys.md. Hidden files are left out too, except the .claude-plugin and .codex-plugin folders at the top.";
  const plugin = await served([]);
  const says = async () => texts((await plugin.render(settings)).page).filter((line) => line.endsWith(hidden)).length;
  assert.equal(await says(), 1);
  await plugin.act("bring");
  assert.equal(await says(), 1);
});

test("each skill that was not imported says why beside what was and what was left out", async () => {
  const cases = [
    ["packs_skill_differs", "It is not the skill you were shown any more, so it was not added. Look again."],
    ["packs_skill_taken", "A skill with this name is already added. Remove it first."],
    ["packs_skill_unlooked", "The app had not looked at its files before you confirmed. Import it again."],
    ["folders_gone", "It is no longer there."],
    ["folders_later", "There was no time left for this one. Import it again."],
    ["folders_link", "That folder holds a link or a second name of a file, so nothing was added."],
    ["folders_unsafe", "It leads to your home folder, the app's data or a place with your keys or sign-ins."],
    ["folders_unknown", "The app can't use it."],
    ["packs_skill_failed", "The app can't use it."],
  ];
  const plugin = await served([], {
    "packs.import_skills": ok([imported({ left_out: [".env"], left_out_count: 3 }),
      ...cases.map(([problem], at) => imported({ name: `s${at}`, problem }))]),
  });
  await plugin.render(settings);
  await plugin.act("bring");
  await plugin.act("bring-go", { "pick-0": "true" });
  for (const reply of Object.values(await plugin.renderBoth(settings))) {
    const shown = texts(reply.page);
    assert.ok(shown.includes("Imported review."));
    assert.ok(shown.includes("review: .env") && shown.includes("review: and 2 more"));
    cases.forEach(([, said], at) => assert.ok(shown.includes(`s${at} was not imported. ${said}`), said));
  }
});

test("what can't be imported is listed with why and no box, and an empty find says where it looked", async () => {
  const cases = [
    ["packs_skill_taken", "one (Claude Code): already added"],
    ["packs_skill_twice", "one (Claude Code): another skill above has the same name"],
    ["packs_skill_header", "one (Claude Code): SKILL.md has no header between two --- lines at its top"],
    ["packs_skill_name", "one (Claude Code): the name in SKILL.md can't be used"],
    ["packs_skill_description", "one (Claude Code): SKILL.md has no description, or one that can't be used"],
    ["packs_skill_hidden", "one (Claude Code): SKILL.md has hidden or right-to-left characters, or too many marks on one letter"],
    ["folders_hidden", "one (Claude Code): SKILL.md has hidden or right-to-left characters"],
    ["folders_link", "one (Claude Code): SKILL.md is a link"],
    ["folders_special", "one (Claude Code): SKILL.md is not a file"],
    ["folders_name", "one (Claude Code): the folder's name has hidden characters"],
    ["folders_unsafe", "one (Claude Code): it leads to your home folder, the app's data or a place with your keys or sign-ins"],
    ["folders_gone", "one (Claude Code): it leads to a folder that is not there"],
    ["folders_failed", "one (Claude Code): it can't be read"],
    ["something_else", "one (Claude Code): it can't be read"],
  ];
  const left = cases.map(([why]) => ({ tool: "claude", folder: "one", why }));
  const whole = [["folders_failed", "Your Codex skills folder can't be read."],
    ["folders_too_many", "Your Codex skills folder holds more than 1024 things, so it was not read."],
    ["folders_unsafe", "Your Codex skills folder leads to your home folder, the app's data or a place with your keys or sign-ins, so it was not read."]];
  left.push(...whole.map(([why]) => ({ tool: "codex", folder: "", why })));
  const plugin = await served([], { "packs.find_skills": ok(mine({ skills: [], left, left_more: 5 })) });
  await plugin.render(settings);
  await plugin.act("bring");
  for (const reply of Object.values(await plugin.renderBoth(settings))) {
    const shown = texts(reply.page);
    for (const [, line] of [...cases, ...whole]) assert.ok(shown.includes(line), line);
    assert.ok(shown.includes("None of your own skills can be imported.") && shown.includes("and 5 more"));
    assert.ok(!actions(reply.page).includes("bring-go") && actions(reply.page).includes("bring-leave"));
  }
  const none = await served([], { "packs.find_skills": ok(mine({ skills: [] })) });
  await none.render(settings);
  await none.act("bring");
  assert.ok(texts((await none.render(settings)).page).includes("No skills found. Claude Code keeps yours in .claude/skills and Codex in .codex/skills, in your home folder."));
});

test("a refused look says why and stays on the page", async () => {
  const plugin = await served([], { "packs.find_skills": refused("folders_unsupported") });
  await plugin.render(settings);
  await plugin.act("bring");
  const { page } = await plugin.render(settings);
  assert.ok(texts(page).includes("Skills and hooks can't be added on Windows yet.") && actions(page).includes("add"));
});

test("the most skills there can be are all offered in one press, and a list opened elsewhere is not shown", async () => {
  const skills = Array.from({ length: 64 }, (_, at) => own(`s${at}`, { tools: ["claude", "codex"], description: "y".repeat(1024) }));
  const plugin = await served([], { "packs.find_skills": ok(mine({ skills, more: 7 })) });
  await plugin.render(settings);
  await plugin.act("bring");
  for (const reply of Object.values(await plugin.renderBoth(settings))) {
    assert.ok(JSON.stringify(reply.page).includes("s63 (Claude Code and Codex)"));
    assert.ok(texts(reply.page).includes("7 more are not shown. Import some of these first, then look again."));
    assert.ok(reply.page.nodes.length <= 2048);
  }
  assert.ok(actions((await plugin.render(project)).page).includes("add"));
});

test("an import for a project removed meanwhile says that nothing was imported", async () => {
  const plugin = await served([], { "packs.import_skills": refused("packs_project_gone") });
  await plugin.render(settings);
  await plugin.act("bring");
  await plugin.act("bring-go", { "pick-0": "true" });
  const shown = texts((await plugin.render(settings)).page);
  assert.ok(shown.includes("This project was removed, so nothing was imported."), shown.join("|"));
});
