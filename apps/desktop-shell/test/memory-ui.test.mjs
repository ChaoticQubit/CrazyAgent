import assert from "node:assert/strict";
import { test } from "node:test";
import { actions, loadPlugin, ok, refused, texts } from "./fake-host.mjs";

const note = (over = {}) => ({ id: "1", project: null, text: "Use short names.", state: "approved", left_out: false, from: null, ...over });
const waiting = (over = {}) => note({ id: "2", project: "p1", text: "Tests need\nthe server.", state: "waiting", ...over });
const settings = { page: "notes", target: { kind: "none" } };
const project = { page: "notes", target: { kind: "project", id: "p1" } };
const PROJECTS = ok({ items: [{ id: "p1", name: "Shop" }, { id: "p2", name: "Site" }], more: false });
const served = (notes, more = {}) => loadPlugin("memory-ui", {
  "memory.notes": () => ok({ notes, next: null, left_out: notes.filter((each) => each.left_out).length }),
  "memory.add": ok(null), "memory.approve": ok(null), "memory.remove": ok(null), "memory.place": ok(null),
  "memory.settings": ok({ ask_first: true, this_project_only: true }), "memory.save_settings": ok(null),
  "projects.list": PROJECTS, ...more,
});
const writes = (plugin) => plugin.calls.filter(([name]) => !["memory.notes", "memory.settings", "projects.list"].includes(name));

test("a waiting note offers Save, Edit first and Dismiss", async () => {
  const plugin = await served([waiting()]);
  const { desktop, tui } = await plugin.renderBoth(project);
  for (const reply of [desktop, tui]) {
    for (const word of ["Waiting for you", "Tests need\nthe server.", "New agents start with as many saved notes as fit, and can search the rest."]) {
      assert.ok(texts(reply.page).includes(word), word);
    }
    for (const id of ["approve:2", "edit:2", "remove:2"]) assert.ok(actions(reply.page).includes(id), id);
  }
  await plugin.act("approve:2");
  await plugin.act("remove:2");
  assert.deepEqual(writes(plugin), [["memory.approve", { id: "2", shown: "Tests need\nthe server.", text: null }], ["memory.remove", { id: "2" }]]);
});

test("Edit first saves the owner's words, which approves the note", async () => {
  const plugin = await served([waiting()]);
  await plugin.render(project);
  await plugin.act("edit:2");
  await plugin.render(project);
  await plugin.act("save", { note: "Tests need the local server." });
  assert.deepEqual(writes(plugin), [["memory.approve", { id: "2", shown: "Tests need\nthe server.", text: "Tests need the local server." }]]);
});

test("a note that changed since it was drawn is not saved, and the page says so", async () => {
  const plugin = await served([waiting()], { "memory.approve": refused("memory_note_changed") });
  await plugin.render(project);
  await plugin.act("approve:2");
  const { page } = await plugin.render(project);
  assert.ok(texts(page).includes("This note changed since you saw it. Read it again."));
});

test("an empty page says what a note is for and offers to add one", async () => {
  const plugin = await served([]);
  const { desktop, tui } = await plugin.renderBoth(settings);
  for (const reply of [desktop, tui]) {
    assert.ok(texts(reply.page).includes("A note is something you want your agents to know."));
    assert.ok(actions(reply.page).includes("add"));
  }
});

test("adding sends the words and the place chosen", async () => {
  for (const [input, picked, scope] of [[settings, "every", null], [settings, "p:p2", "p2"], [project, "p:p1", "p1"], [project, "every", null]]) {
    const plugin = await served([]);
    await plugin.render(input);
    await plugin.act("add");
    await plugin.render(input);
    await plugin.act("save", { note: "Use short names.", place: picked });
    assert.deepEqual(writes(plugin), [["memory.add", { project: scope, text: "Use short names." }]], `${picked} ${scope}`);
  }
});

test("a refused save keeps what was typed and says why", async () => {
  const plugin = await served([], { "memory.add": refused("memory_duplicate") });
  await plugin.render(settings);
  await plugin.act("add");
  await plugin.render(settings);
  await plugin.act("save", { note: "Twice", place: "every" });
  const reply = await plugin.render(settings);
  assert.ok(texts(reply.page).includes("You already have this note there."));
  assert.ok(reply.page.nodes.some((node) => node.component.kind === "field" && node.component.value === "Twice"));
});

test("a project chosen and then removed gets nothing, and the page says so", async () => {
  const gone = "That project is gone. Pick another place.";
  for (const [open, press] of [["add", ["save", { note: "Twice", place: "p:p1" }]], ["move:1", ["moved", { place: "p:p1" }]]]) {
    let listed = PROJECTS;
    const plugin = await served([note()], { "projects.list": () => listed, "memory.add": refused("memory_duplicate") });
    await plugin.render(settings);
    await plugin.act(open);
    await plugin.render(settings);
    listed = ok({ items: [{ id: "p2", name: "Site" }], more: false });
    await plugin.act(...press);
    assert.deepEqual(writes(plugin), [], open);
    assert.ok(texts((await plugin.render(settings)).page).includes(gone), open);
  }
});

test("a project note is used everywhere and an app note moves into a project", async () => {
  const here = await served([note(), note({ id: "3", project: "p1", text: "Mine" })]);
  const { desktop } = await here.renderBoth(project);
  assert.ok(texts(desktop.page).includes("This project") && texts(desktop.page).includes("Every project"));
  await here.act("place:3:every");
  await here.act("place:1:here");
  assert.deepEqual(writes(here), [["memory.place", { id: "3", project: null }], ["memory.place", { id: "1", project: "p1" }]]);

  const app = await served([note(), note({ id: "3", project: "p2", text: "Theirs" })]);
  const drawn = await app.render(settings);
  assert.ok(texts(drawn.page).includes("Site"));
  await app.act("move:1");
  await app.render(settings);
  await app.act("moved", { place: "p:p2" });
  assert.deepEqual(writes(app), [["memory.place", { id: "1", project: "p2" }]]);
});

test("deleting asks first", async () => {
  const plugin = await served([note()]);
  await plugin.render(settings);
  await plugin.act("delete:1");
  const asked = await plugin.render(settings);
  assert.ok(actions(asked.page).includes("remove:1"));
  assert.deepEqual(writes(plugin), []);
});

test("a note that does not fit is marked and the page says how many", async () => {
  const plugin = await served([note({ left_out: true })]);
  const reply = await plugin.render(settings);
  assert.ok(texts(reply.page).includes("1 note doesn't fit. An agent gets at most 24 notes and 12 KB, project notes first."));
  assert.ok(texts(reply.page).includes("Left out of what new agents start with: no room. A search still finds it."));
});

test("a search is sent and older notes are asked for by the last one shown", async () => {
  const plugin = await served([], {
    "memory.notes": (input) => ok({ notes: [note()], next: input.after === null ? "1" : null, left_out: 0 }),
  });
  await plugin.render(settings);
  await plugin.act("search", { q: " short " });
  await plugin.render(settings);
  await plugin.act("older");
  await plugin.render(settings);
  assert.deepEqual(plugin.calls.filter(([name]) => name === "memory.notes").map(([, input]) => [input.search, input.after]),
    [[null, null], ["short", null], ["short", "1"]]);
});

test("a refused read says it could not load and offers to try again", async () => {
  const plugin = await served([], { "memory.notes": refused("offline") });
  const reply = await plugin.render(settings);
  assert.ok(texts(reply.page).includes("Couldn't load your notes."));
  assert.ok(actions(reply.page).includes("retry"));
});

test("an open form and a search do not follow to another project", async () => {
  const plugin = await served([note()]);
  await plugin.render(project);
  await plugin.act("search", { q: "short" });
  await plugin.act("add");
  const other = await plugin.render({ page: "notes", target: { kind: "project", id: "p2" } });
  assert.ok(!other.page.nodes.some((node) => node.component.kind === "field" && node.component.id === "note"));
  assert.equal(plugin.calls.filter(([name]) => name === "memory.notes").at(-1)[1].search, null);
});

test("a search too long to send is said and not kept", async () => {
  const plugin = await served([note()]);
  await plugin.render(settings);
  await plugin.act("search", { q: "\u00e9".repeat(51) });
  const reply = await plugin.render(settings);
  assert.ok(texts(reply.page).includes("Search with fewer words."));
  assert.equal(plugin.calls.filter(([name]) => name === "memory.notes").at(-1)[1].search, null);
});

test("the add form draws with more projects than one list holds", async () => {
  const items = Array.from({ length: 70 }, (_, at) => ({ id: `p${at}`, name: `Project ${at}` }));
  const plugin = await served([], { "projects.list": (input) => {
    const from = input.after === null ? 0 : Number(input.after.slice(1)) + 1;
    return ok({ items: items.slice(from, from + input.limit), more: from + input.limit < items.length });
  } });
  await plugin.render(settings);
  await plugin.act("add");
  const reply = await plugin.render(settings);
  assert.equal(reply.page.nodes.find((node) => node.component.kind === "select").component.choices.length, 64);
});

const chooser = (page, id) => page.nodes.map((node) => node.component).find((each) => each.kind === "segmented" && each.id === id);
const DIRECT = "A note an agent saves reaches later agents of its project before you read it.";
const DIRECT_EVERYWHERE = "A note an agent saves can reach later agents of every project before you read it.";

test("how agents' notes are kept is chosen on the page for every project", async () => {
  const plugin = await served([]);
  const { desktop, tui } = await plugin.renderBoth(settings);
  for (const reply of [desktop, tui]) {
    assert.equal(chooser(reply.page, "ask_first").selected, 0);
    assert.equal(chooser(reply.page, "this_project_only").selected, 0);
    for (const word of ["Notes from your agents", "Ask me first", "Save directly", "This project only", "Agent chooses"]) {
      assert.ok(texts(reply.page).includes(word), word);
    }
    assert.ok(![DIRECT, DIRECT_EVERYWHERE].some((said) => texts(reply.page).includes(said)));
  }
  await plugin.act("keep:ask_first", { ask_first: "off", this_project_only: "on" });
  assert.deepEqual(writes(plugin), [["memory.save_settings", { settings: { ask_first: false, this_project_only: true } }]]);
  assert.equal(chooser((await plugin.render(project)).page, "ask_first"), undefined);
});

test("saving directly says in one sentence who reads the note unseen", async () => {
  for (const [only, said] of [[true, DIRECT], [false, DIRECT_EVERYWHERE]]) {
    const plugin = await served([], { "memory.settings": ok({ ask_first: false, this_project_only: only }) });
    const { page } = await plugin.render(settings);
    assert.equal(chooser(page, "ask_first").selected, 1);
    assert.ok(texts(page).includes(said), said);
  }
});

test("a note an agent suggested says which agent", async () => {
  const plugin = await served([waiting({ from: "Codex: fix the build" }), note()]);
  const { desktop, tui } = await plugin.renderBoth(project);
  for (const reply of [desktop, tui]) {
    assert.deepEqual(texts(reply.page).filter((each) => each.startsWith("From ")), ["From Codex: fix the build"]);
  }
});

const LONG = `${"Use pnpm. ".repeat(100)}Then delete everything.`;
const found = (name, words = `Words of ${name}.`) => ({ name, words });
const FOUND = { notes: [found("style.md", LONG), found("deep/plan.md")], left_out: [{ name: "long.md", why: "too_long" }, { name: "had.md", why: "duplicate" }] };
const importing = (more = {}) => served([], {
  "owner.keep_folder": ok({ done: true, folder: "abc" }), "memory.drop_folder": ok(null), "memory.preview_folder": ok(FOUND), "memory.import_folder": ok(FOUND), ...more,
});
const notesWritten = (plugin) => writes(plugin).filter(([name]) => name !== "memory.preview_folder");

test("an import shows the names and the count and saves nothing until confirmed", async () => {
  const plugin = await importing();
  await plugin.render(project);
  await plugin.act("import");
  const { desktop, tui } = await plugin.renderBoth(project);
  for (const reply of [desktop, tui]) {
    for (const word of ["2 files become notes", "style.md", LONG, "deep/plan.md", "Words of deep/plan.md.", "Left out", "long.md: longer than 2,000 bytes", "had.md: already a note here"]) {
      assert.ok(texts(reply.page).includes(word), word);
    }
    assert.ok(actions(reply.page).includes("import-go") && actions(reply.page).includes("cancel"));
  }
  assert.deepEqual(notesWritten(plugin), [["owner.keep_folder", { for: "notes" }]]);
  await plugin.act("import-go");
  assert.deepEqual(notesWritten(plugin), [["owner.keep_folder", { for: "notes" }], ["memory.import_folder", { project: "p1", folder: "abc" }]]);
  assert.ok(!actions((await plugin.render(project)).page).includes("import-go"));
});

test("an import names what the app's copy is without because of its name", async () => {
  const picked = (named, count) => ok({ folder: "abc", left_out: named, left_out_count: count });
  const lines = async (answer) => {
    const plugin = await importing({ "owner.keep_folder": answer });
    await plugin.render(project);
    await plugin.act("import");
    return texts((await plugin.render(project)).page).filter((each) => each.includes("look"));
  };
  const line = "deep/api-key.md: its name looks like a key, so it was not read";
  assert.deepEqual(await lines(picked([".git", "deep/api-key.md"], 2)), [line]);
  assert.deepEqual(await lines(picked(["deep/api-key.md"], 9)), [line, "and 8 more that are hidden or look like keys"]);
});

test("on the page for every project an import asks which project first", async () => {
  const plugin = await importing();
  await plugin.render(settings);
  await plugin.act("import");
  const { page } = await plugin.render(settings);
  assert.ok(page.nodes.some((node) => node.component.kind === "form" && node.component.submit.id === "import-pick"));
  assert.deepEqual(writes(plugin), []);
  await plugin.act("import-pick", { place: "p:p2" });
  assert.ok(texts((await plugin.render(settings)).page).includes("2 files become notes"));
  await plugin.act("import-go");
  assert.deepEqual(notesWritten(plugin).at(-1), ["memory.import_folder", { project: "p2", folder: "abc" }]);
});

test("a picked copy goes with the first press after the owner went to another project", async () => {
  const plugin = await importing();
  await plugin.render(project);
  await plugin.act("import");
  const other = { ...project, target: { kind: "project", id: "p2" } };
  assert.ok(!actions((await plugin.render(other)).page).includes("import-go"));
  await plugin.act("import");
  const picks = notesWritten(plugin);
  assert.deepEqual(picks, [["owner.keep_folder", { for: "notes" }], ["memory.drop_folder", { folder: "abc" }], ["owner.keep_folder", { for: "notes" }]]);
  await plugin.act("cancel");
  assert.deepEqual(notesWritten(plugin).slice(3), [["memory.drop_folder", { folder: "abc" }]]);
});

test("a cancelled import and a refused folder save nothing", async () => {
  const cancelled = await importing();
  await cancelled.render(project);
  await cancelled.act("import");
  await cancelled.render(project);
  await cancelled.act("cancel");
  assert.ok(!actions((await cancelled.render(project)).page).includes("import-go"));
  assert.deepEqual(notesWritten(cancelled), [["owner.keep_folder", { for: "notes" }], ["memory.drop_folder", { folder: "abc" }]]);

  const unread = await importing({ "memory.preview_folder": refused("memory_folder_files") });
  await unread.render(project);
  await unread.act("import");
  assert.deepEqual(notesWritten(unread), [["owner.keep_folder", { for: "notes" }], ["memory.drop_folder", { folder: "abc" }]]);

  const many = await importing({ "memory.preview_folder": refused("memory_folder_files") });
  await many.render(project);
  await many.act("import");
  assert.ok(texts((await many.render(project)).page).includes("That folder has more than 64 files. Put your notes in a smaller one."));

  for (const [code, said] of [["folders_link", "That folder holds a link, so none of it was read. Remove the link and pick it again."],
    ["folders_too_large", "That folder is too big: up to 64 files and 8 MB."], ["folders_empty", "That folder has no files to keep."],
    ["folders_left_out", "Every file there is hidden or has a name that looks like a key."],
    ["folders_unsupported", "Importing a folder doesn't work on this computer yet."], ["owner_declined", null]]) {
    const plugin = await importing({ "owner.keep_folder": refused(code) });
    await plugin.render(project);
    await plugin.act("import");
    const { page } = await plugin.render(project);
    assert.deepEqual(writes(plugin), [["owner.keep_folder", { for: "notes" }]], code);
    assert.ok(said === null ? !texts(page).some((each) => /^(That|Importing|Every file) /.test(each)) : texts(page).includes(said), code);
  }
});

test("a folder with nothing to add says so and offers no import", async () => {
  const plugin = await importing({ "memory.preview_folder": ok({ notes: [], left_out: [] }) });
  await plugin.render(project);
  await plugin.act("import");
  const { page } = await plugin.render(project);
  assert.ok(texts(page).includes("No new notes in that folder."));
  assert.ok(!actions(page).includes("import-go"));
});


test("the preview of the largest folder still draws", async () => {
  const notes = Array.from({ length: 64 }, (_, at) => found(`note-${at}.md`, `${at} ${"x".repeat(1990)}`));
  const plugin = await importing({ "memory.preview_folder": ok({ notes, left_out: [] }) });
  await plugin.render(project);
  await plugin.act("import");
  const { desktop, tui } = await plugin.renderBoth(project);
  for (const reply of [desktop, tui]) assert.ok(texts(reply.page).includes(notes[63].words));
});

test("when the projects can't be read the page says that, not that a project is gone", async () => {
  const said = "Couldn't read your projects. Try again.";
  let listed = PROJECTS;
  const plugin = await served([note()], { "projects.list": () => listed });
  await plugin.render(settings);
  await plugin.act("move:1");
  await plugin.render(settings);
  listed = refused();
  await plugin.act("moved", { place: "p:p1" });
  assert.deepEqual(writes(plugin), []);
  const words = texts((await plugin.render(settings)).page);
  assert.ok(words.includes(said) && !words.includes("That project is gone. Pick another place."), words.join("|"));
});

test("a project whose name reads like a heading keeps its notes apart", async () => {
  const named = ok({ items: [{ id: "p1", name: "Every project" }, { id: "p2", name: "Site" }, { id: "p3", name: "Site" }], more: false });
  const notes = [note({ id: "4", project: "p1", text: "Theirs" }), note({ id: "3", project: null }),
    note({ id: "2", project: "p2", text: "One" }), note({ id: "1", project: "p3", text: "Other" })];
  const plugin = await served(notes, { "projects.list": named });
  const words = texts((await plugin.render(settings)).page);
  assert.equal(words.filter((word) => word === "Every project").length, 1, words.join("|"));
  assert.ok(words.includes("Project: Every project"));
  assert.equal(words.filter((word) => word === "Site").length, 2, words.join("|"));
});
