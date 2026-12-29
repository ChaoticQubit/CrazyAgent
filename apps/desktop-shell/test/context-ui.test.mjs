import assert from "node:assert/strict";
import test from "node:test";
import { actions, loadPlugin, ok, refused, texts } from "./fake-host.mjs";

const project = { page: "context", target: { kind: "project", id: "p1" } };
const process = { page: "process", target: { kind: "project", id: "p1" } };
const head = (id, from = "context-ui") => ({ from, id, bytes: 5 });
const contextFixtures = (items) => ({
  "context.bundle": ok({ items: ["first line\n", "second line"], bytes: 22 }),
  "context.items": ok({ items, more: false }),
  "context.item": ({ id }) => ok({ chunks: [`text of ${id}`], cut: false }),
});
const saved = (text, version = "3") => ok({ chunks: text === "" ? [] : [text], version });
const nodes = (page, kind) => page.nodes.map((node) => node.component).filter((component) => component.kind === kind);
const fields = (page) => nodes(page, "field");
const values = (page) => Object.fromEntries(fields(page).map((field) => [field.id, field.value]));

test("the Context tab lists both items of a fake bundle and both context items", async () => {
  const plugin = await loadPlugin("context-ui", contextFixtures([head("notes"), head("a b", "graph")]));
  const { desktop, tui } = await plugin.renderBoth(project);
  for (const page of [desktop.page, tui.page]) {
    const drawn = texts(page).join("");
    assert.ok(drawn.includes("first line\n") && drawn.includes("second line"));
    assert.ok(texts(page).includes("notes") && texts(page).includes("a b"));
    assert.ok(actions(page).includes("pick:1") && actions(page).includes("delete") && actions(page).includes("go:project:process:p1"));
  }
});

test("an empty Context tab and refused reads say so", async () => {
  const empty = await loadPlugin("context-ui", { "context.bundle": ok({ items: [], bytes: 0 }), "context.items": ok({ items: [], more: false }) });
  const page = (await empty.render(project)).page;
  assert.ok(texts(page).includes("Nothing here yet") && texts(page).includes("Agents get no instructions from you now."));
  const broken = await loadPlugin("context-ui", { "context.bundle": refused("x"), "context.items": refused("y") });
  const failed = texts((await broken.render(project)).page);
  assert.ok(failed.includes("What agents get could not be read. The app answered x."));
  assert.ok(failed.includes("Couldn't load the context items. The app answered y."));
});

test("sizes are in words, and another plugin's item says a plugin added it", async () => {
  const plugin = await loadPlugin("context-ui", {
    ...contextFixtures([head("notes"), { ...head("map", "graph"), bytes: 4_096 }]), "context.process_text": saved("a".repeat(2_048)),
  });
  const { desktop, tui } = await plugin.renderBoth(project);
  for (const page of [desktop.page, tui.page]) {
    assert.ok(texts(page).includes("Added by you, 5 bytes") && texts(page).includes("Added by the plugin graph, 4 KB"));
  }
  assert.ok(texts((await plugin.render(process)).page).includes("2 KB of 64 KB used"));
  const empty = await loadPlugin("context-ui", { "context.process_text": saved("") });
  assert.ok(!texts((await empty.render(process)).page).some((words) => words.includes("KB")), "an empty text has no size");
});

test("Delete asks first, then deletes that item", async () => {
  const plugin = await loadPlugin("context-ui", { ...contextFixtures([head("notes"), head("a b", "graph")]), "context.delete_item": ok(true) });
  await plugin.render(project);
  await plugin.act("pick:1");
  await plugin.render(project);
  await plugin.act("delete");
  assert.ok(!plugin.calls.some(([name]) => name === "context.delete_item"));
  const asked = (await plugin.render(project)).page;
  assert.equal(nodes(asked, "dialog")[0].title, "Delete a b?");
  assert.equal(nodes(asked, "dialog")[0].close, "keep");
  await plugin.act("confirm");
  assert.deepEqual(plugin.calls.at(-1), ["context.delete_item", { project: "p1", from: "graph", id: "a b" }]);
});

const marked = (page) => page.nodes.map((node) => node.component)
  .filter((component) => component.kind === "list_row" && component.current === true).map((component) => component.action.id);
const reads = (plugin) => plugin.calls.filter(([name]) => name === "context.item").map(([, input]) => input);

test("the first item is open, and a picked row opens that item", async () => {
  const plugin = await loadPlugin("context-ui", contextFixtures([head("notes"), head("a b", "graph")]));
  const first = await plugin.renderBoth(project);
  for (const page of [first.desktop.page, first.tui.page]) {
    assert.ok(texts(page).includes("text of notes") && !texts(page).includes("text of a b"));
    assert.deepEqual(marked(page), ["pick:0"]);
    assert.ok(texts(page).includes("notes") && texts(page).includes("a b") && !texts(page).some((words) => words.includes("▸")));
    assert.equal(nodes(page, "split").length, 1);
  }
  assert.deepEqual(reads(plugin)[0], { project: "p1", from: "context-ui", id: "notes" });
  await plugin.act("pick:1");
  const page = (await plugin.render(project)).page;
  assert.ok(texts(page).includes("text of a b") && marked(page).join() === "pick:1");
  assert.deepEqual(reads(plugin).at(-1), { project: "p1", from: "graph", id: "a b" });
});

test("an item's markup stays text, a cut one says so, and a failed read keeps the list", async () => {
  const body = "# h\n<b>x</b> [y](https://example.com)\u202e";
  let answer = ok({ chunks: [body], cut: true });
  const plugin = await loadPlugin("context-ui", { ...contextFixtures([head("notes")]), "context.item": () => answer });
  const page = (await plugin.render(project)).page;
  const drawn = page.nodes.map((node) => node.component).find((component) => component.text?.includes("<b>x</b>"));
  assert.deepEqual([drawn.kind, drawn.text], ["text", "# h\n<b>x</b> [y](https://example.com) "]);
  assert.equal(nodes(page, "markdown").length, 0);
  assert.ok(texts(page).includes("This item is long. Only its first 16 KB are shown."));
  answer = refused("context_item_missing");
  const gone = (await plugin.render(project)).page;
  assert.ok(texts(gone).includes("Couldn't open this item. It is no longer there."));
  assert.ok(actions(gone).includes("pick:0"));
});

test("Add item sits in a fold, open only while the list is empty", async () => {
  const listed = await loadPlugin("context-ui", contextFixtures([head("notes")]));
  const closed = (await listed.render(project)).page;
  assert.deepEqual(nodes(closed, "fold").map((fold) => [fold.title, fold.open]), [["Add item", false]]);
  const empty = await loadPlugin("context-ui", contextFixtures([]));
  const open = (await empty.render(project)).page;
  assert.deepEqual(nodes(open, "fold").map((fold) => fold.open), [true]);
  assert.equal(reads(empty).length, 0);
});

test("text typed in Add item survives picking another row", async () => {
  const plugin = await loadPlugin("context-ui", contextFixtures([head("notes"), head("plan")]));
  const inputs = (page) => fields(page).map((field) => ({ id: field.id, first: field.value }));
  const before = inputs((await plugin.render(project)).page);
  await plugin.act("pick:1");
  assert.deepEqual(inputs((await plugin.render(project)).page), before);
});

test("Add saves a new item and refuses a name this screen already used", async () => {
  const plugin = await loadPlugin("context-ui", { ...contextFixtures([head("notes")]), "context.add_item": ok(null) });
  await plugin.render(project);
  await plugin.act("add", { "name.turn0": "notes", "body.turn0": "text" });
  assert.ok(!plugin.calls.some(([name]) => name === "context.add_item"));
  assert.ok(texts((await plugin.render(project)).page).includes("You already added an item with this name."));
  await plugin.act("add", { "name.turn0": "style", "body.turn0": "a\tb" });
  assert.deepEqual(plugin.calls.at(-1), ["context.add_item", { project: "p1", id: "style", text: "a\tb" }]);
  assert.deepEqual(values((await plugin.render(project)).page), { "name.turn1": "", "body.turn1": "" });
});

test("Save on the project's Process tab saves the typed text at the version drawn", async () => {
  const plugin = await loadPlugin("context-ui", { "context.process_text": saved("old"), "context.save_process_text": ok("4") });
  await plugin.render(process);
  await plugin.act("save", { "text-0.turn0": "old" });
  assert.ok(!plugin.calls.some(([name]) => name === "context.save_process_text"));
  await plugin.act("save", { "text-0.turn0": "new" });
  assert.deepEqual(plugin.calls.at(-1), ["context.save_process_text", { project: "p1", agent: null, chunks: ["new"], version: "3" }]);
});

test("a long text is drawn in parts and saved whole in bounded chunks", async () => {
  const long = `${"é".repeat(3_000)}\n`.repeat(4);
  const chunks = [long.slice(0, 3_001 * 1), long.slice(3_001)];
  const plugin = await loadPlugin("context-ui", { "context.process_text": ok({ chunks, version: "1" }), "context.save_process_text": ok("2") });
  const { desktop } = await plugin.renderBoth(process);
  assert.ok(fields(desktop.page).length > 1);
  assert.equal(Object.values(values(desktop.page)).join(""), long);
  await plugin.act("save", { ...values(desktop.page), "text-0.turn0": `x${fields(desktop.page)[0].value}` });
  const sent = plugin.calls.at(-1)[1].chunks;
  assert.equal(sent.join(""), `x${long}`);
  assert.ok(sent.every((chunk) => new TextEncoder().encode(chunk).length <= 8_192));
});

test("tabs and CRLF draw on both clients and an untouched Save changes nothing", async () => {
  const plugin = await loadPlugin("context-ui", { "context.process_text": saved("a\tb\r\nc\u202e"), "context.save_process_text": ok("4") });
  const { desktop } = await plugin.renderBoth(process);
  assert.deepEqual(values(desktop.page), { "text-0.turn0": "a    b\nc " });
  assert.ok(texts(desktop.page).includes("This text holds tabs or control characters. Saving replaces them with spaces."));
  await plugin.act("save", values(desktop.page));
  assert.ok(!plugin.calls.some(([name]) => name === "context.save_process_text"));
});

test("a stale save shows what landed, keeps the draft, and Keep mine saves it", async () => {
  let version = "3";
  const plugin = await loadPlugin("context-ui", {
    "context.process_text": () => saved(version === "3" ? "old" : "theirs", version),
    "context.save_process_text": (input) => input.version === "9" ? ok("10") : { refused: { kind: "rejected", code: "stale_revision" } },
  });
  await plugin.render(process);
  version = "9";
  await plugin.act("save", { "text-0.turn0": "mine" });
  const page = (await plugin.render(process)).page;
  assert.ok(texts(page).includes("theirs"));
  assert.deepEqual(values(page), { "text-0.turn1": "mine" });
  assert.ok(actions(page).includes("reload"));
  await plugin.act("save", values(page));
  assert.deepEqual(plugin.calls.at(-1)[1], { project: "p1", agent: null, chunks: ["mine"], version: "9" });
});

test("Settings > Process reads the app text and seeds the default only after a preview", async () => {
  const plugin = await loadPlugin("context-ui", { "context.process_text": saved(""), "context.default_process": ok(["The ", "process"]), "context.save_process_text": ok("1") });
  const input = { page: "settings" };
  assert.ok(texts((await plugin.render(input)).page).includes("Process"));
  await plugin.act("default", { "text-0.turn0": "" });
  const both = await plugin.renderBoth(input);
  const asked = both.desktop.page;
  assert.deepEqual(nodes(both.tui.page, "markdown").map((node) => node.text), ["The process"]);
  assert.equal(nodes(asked, "dialog")[0].title, "CrazyAgent default process");
  assert.equal(nodes(asked, "dialog")[0].close, "cancel");
  assert.deepEqual(nodes(asked, "markdown").map((node) => node.text), ["The process"]);
  assert.ok(nodes(asked, "text").every((node) => node.text !== "The process"), "the default process is drawn once, as a document");
  await plugin.act("use", {});
  assert.deepEqual(values((await plugin.render(input)).page), { "text-0.turn1": "The process" });
  await plugin.act("save", { "text-0.turn1": "The process" });
  assert.deepEqual(plugin.calls.at(-1), ["context.save_process_text", { project: null, agent: null, chunks: ["The process"], version: "3" }]);
});

test("a refused text read offers to try again", async () => {
  const plugin = await loadPlugin("context-ui", { "context.process_text": refused("down") });
  const page = (await plugin.render(process)).page;
  assert.ok(texts(page).includes("Couldn't load the instructions. The app answered down."));
  assert.deepEqual(actions(page), ["retry"]);
});

test("Import previews the project's files and adds them after the typed text", async () => {
  const found = {
    "CLAUDE.md": { found: true, chunks: ["use tabs"], refused: null },
    "AGENTS.md": { found: true, chunks: [], refused: "process_import_outside" },
  };
  const plugin = await loadPlugin("context-ui", {
    "context.process_text": saved("mine"),
    "project_policy.instruction_file": ({ name }) => ok(found[name] ?? { found: false, chunks: [], refused: null }),
  });
  await plugin.render(process);
  await plugin.act("from-files", { "text-0.turn0": "typed" });
  const asked = (await plugin.render(process)).page;
  assert.equal(nodes(asked, "dialog")[0].title, "Instructions from your project's files");
  assert.equal(nodes(asked, "dialog")[0].close, "cancel");
  assert.ok(texts(asked).includes("AGENTS.md: It links to a file outside the project."));
  await plugin.act("use", values(asked));
  assert.deepEqual(Object.values(values((await plugin.render(process)).page)), ["typed\n\n### Imported from CLAUDE.md\n\nuse tabs"]);
});

test("Import says when the project has no instruction file", async () => {
  const plugin = await loadPlugin("context-ui", {
    "context.process_text": saved(""),
    "project_policy.instruction_file": ok({ found: false, chunks: [], refused: null }),
  });
  await plugin.render(process);
  await plugin.act("from-files", { "text-0.turn0": "" });
  assert.ok(texts((await plugin.render(process)).page).includes("No instruction files found in this project."));
});

test("a held draft keeps the version it was read at, so a save made elsewhere is not overwritten", async () => {
  let version = "3";
  const plugin = await loadPlugin("context-ui", {
    "context.process_text": () => saved("old", version),
    "context.default_process": ok(["seed"]),
    "context.save_process_text": ok("10"),
  });
  await plugin.render(process);
  await plugin.act("default", { "text-0.turn0": "mine" });
  await plugin.render(process);
  version = "9";
  await plugin.act("cancel", {});
  const page = (await plugin.render(process)).page;
  assert.equal(nodes(page, "markdown").length, 0);
  await plugin.act("save", values(page));
  assert.equal(plugin.calls.at(-1)[1].version, "3");
});
