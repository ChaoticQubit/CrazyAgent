import assert from "node:assert/strict";
import { test } from "node:test";
import { actions, loadPlugin, ok, refused, texts } from "./fake-host.mjs";

const note = (over = {}) => ({ id: "1", project: null, text: "Use short names.", state: "approved", left_out: false, ...over });
const waiting = (over = {}) => note({ id: "2", project: "p1", text: "Tests need\nthe server.", state: "waiting", ...over });
const settings = { page: "notes", target: { kind: "none" } };
const project = { page: "notes", target: { kind: "project", id: "p1" } };
const PROJECTS = ok({ items: [{ id: "p1", name: "Shop" }, { id: "p2", name: "Site" }], more: false });
const served = (notes, more = {}) => loadPlugin("memory-ui", {
  "memory.notes": () => ok({ notes, next: null, left_out: notes.filter((each) => each.left_out).length }),
  "memory.add": ok(null), "memory.approve": ok(null), "memory.remove": ok(null), "memory.place": ok(null),
  "projects.list": PROJECTS, ...more,
});
const writes = (plugin) => plugin.calls.filter(([name]) => !["memory.notes", "projects.list"].includes(name));

test("a waiting note offers Save, Edit first and Dismiss", async () => {
  const plugin = await served([waiting()]);
  const { desktop, tui } = await plugin.renderBoth(project);
  for (const reply of [desktop, tui]) {
    for (const word of ["Waiting for you", "Tests need\nthe server.", "Agents get this from their next start."]) {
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
  assert.ok(texts(reply.page).includes("Doesn't fit. Agents don't get it."));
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
