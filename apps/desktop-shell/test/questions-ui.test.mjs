import assert from "node:assert/strict";
import { test } from "node:test";
import { actions, loadPlugin, ok, refused, texts } from "./fake-host.mjs";

const PROJECT = { page: "questions", target: { kind: "project", id: "p1" } };

const question = (id, extra = {}) => ({
  id: String(id), project: "p1", asker: "agent:7", asker_task: "", question: `Which store for ${id}?`, kind: "single", options: ["SQLite", "Postgres"],
  recommended: "SQLite", context: null, status: "pending", version: "3", answer: null, created: "1000", settled: null,
  closed_by: null, ...extra,
});

const page = (items, next = null) => ok({ items, next });
const drawn = async (plugin) => (await plugin.render(PROJECT)).page;
const components = (shown, kind) => shown.nodes.map((node) => node.component).filter((component) => component.kind === kind);
const under = (shown, node) => (node.children ?? []).map((at) => shown.nodes[at]);
const said = (shown, node) => [node.component.text, ...under(shown, node).flatMap((kid) => said(shown, kid))].filter(Boolean);
const choices = (shown) => shown.nodes.filter((node) => node.component.kind === "list_row").map((node) => ({
  words: under(shown, node).map((kid) => kid.component.label), on: under(shown, node)[0].component.on,
}));
const switches = (shown) => components(shown, "switch");
const group = (shown) => components(shown, "radio_group")[0];
const button = (shown, label) => components(shown, "button").find((each) => each.label === label);
/** The inputs an Answer press sends with the switches at these places on. */
const turned = (shown, ...places) => Object.fromEntries(switches(shown).map((part, at) => [part.id, String(places.includes(at))]));
/** The input an Answer press sends with the choice at this place picked, or none. */
const picked = (shown, at = -1) => ({ [group(shown).id]: group(shown).choices[at]?.value ?? "" });
const titles = (shown) => components(shown, "heading").map((heading) => heading.text).slice(1);

test("a pending question shows who asked, its text, its context and its options", async () => {
  const plugin = await loadPlugin("questions-ui", { "questions.list": page([question(5, { context: "line one\nline two" })]) });
  const { desktop, tui } = await plugin.renderBoth(PROJECT);
  for (const shown of [desktop.page, tui.page]) {
    for (const words of ["Agent 7", "Which store for 5?", "Waiting for you", "line one\nline two"]) {
      assert.ok(texts(shown).includes(words), words);
    }
    const { label, choices: offered, selected } = group(shown);
    assert.deepEqual([label, offered.map((choice) => choice.label), selected], ["Pick one", ["SQLite (recommended)", "Postgres"], null]);
    assert.deepEqual(switches(shown), [], "one answer is no row of switches");
  }
  assert.deepEqual(actions(desktop.page), ["comment:5.3", "answer:5:3", "dismiss:5:3"]);
  const answer = button(desktop.page, "Answer");
  assert.deepEqual(answer.action.inputs, [group(desktop.page).id]);
  assert.deepEqual(components(desktop.page, "field"), []);
  assert.equal(answer.look, "primary");
  assert.deepEqual(plugin.calls[0], ["questions.list", { project: "p1", after: null }]);
});

test("Answer sends the pick and the typed comment at the version read", async () => {
  const plugin = await loadPlugin("questions-ui", {
    "questions.list": page([question(5)]), "questions.answer": ok("settled"),
  });
  const shown = await drawn(plugin);
  await plugin.act("comment:5.3");
  assert.equal(components(await drawn(plugin), "field")[0].label, "Your comment");
  await plugin.act("answer:5:3", { ...picked(shown, 1), "note-5.3": "  because of scale  " });
  assert.deepEqual(plugin.calls.at(-1), ["questions.answer", { id: "5", version: "3", picks: [1], comment: "because of scale" }]);
  assert.ok(texts(await drawn(plugin)).includes("Answered. The agent that asked gets your answer once."));
});

test("Answer waits for a pick or a comment, and says so in the words of the question", async () => {
  const ways = [
    [{}, "Pick one, or add a comment."],
    [{ kind: "multi" }, "Pick at least one, or add a comment."],
    [{ kind: "text", options: [], recommended: null }, "Write your answer first."],
    [{ options: [] }, "Write your answer first."],
  ];
  for (const [extra, why] of ways) {
    const plugin = await loadPlugin("questions-ui", { "questions.list": page([question(5, extra)]) });
    const before = button(await drawn(plugin), "Answer");
    assert.deepEqual(before.needs, { any: before.action.inputs, why });
    if (extra.options !== undefined) continue;
    await plugin.act("comment:5.3");
    const after = button(await drawn(plugin), "Answer");
    assert.deepEqual(after.needs, { any: [...before.action.inputs, "note-5.3"], why });
    assert.deepEqual(after.action.inputs, after.needs.any);
  }
});

test("a multi question sends every picked option in order", async () => {
  const plugin = await loadPlugin("questions-ui", {
    "questions.list": page([question(5, { kind: "multi", options: ["a", "b", "c"] })]), "questions.answer": ok("stale"),
  });
  const shown = await drawn(plugin);
  assert.equal(choices(shown).length, 3);
  await plugin.act("answer:5:3", turned(shown, 2, 0));
  assert.deepEqual(plugin.calls.at(-1), ["questions.answer", { id: "5", version: "3", picks: [0, 2], comment: null }]);
  assert.ok(texts(await drawn(plugin)).includes("This question changed. Review it again."));
});

test("an empty or over-long answer is not sent", async () => {
  const plugin = await loadPlugin("questions-ui", { "questions.list": page([question(5)]) });
  const shown = await drawn(plugin);
  await plugin.act("answer:5:3", { ...picked(shown), "note-5.3": "   " });
  assert.ok(texts(await drawn(plugin)).some((words) => words.startsWith("Pick an option or add a comment.")));
  await plugin.act("answer:5:3", { ...picked(shown, 0), "note-5.3": "é".repeat(1025) });
  assert.ok(texts(await drawn(plugin)).includes("Write at most 2048 bytes."));
  assert.ok(plugin.calls.every(([capability]) => capability === "questions.list"));
});

test("a text question offers its suggestion and a terminal question only Dismiss", async () => {
  const plugin = await loadPlugin("questions-ui", {
    "questions.list": page([
      question(5, { kind: "text", options: [], recommended: "Use SQLite" }),
      question(6, { asker: "terminal:9" }),
    ]),
  });
  const before = await drawn(plugin);
  assert.equal(components(before, "field")[0].value, "");
  assert.ok(actions(before).includes("dismiss:6:3"));
  assert.ok(!actions(before).includes("answer:6:3"));
  await plugin.act("suggest:5");
  assert.equal(components(await drawn(plugin), "field")[0].value, "Use SQLite");
});

test("Dismiss names the version read and says what the asker hears", async () => {
  const plugin = await loadPlugin("questions-ui", {
    "questions.list": page([question(5, { asker: "terminal:9" })]), "questions.dismiss": ok("settled"),
  });
  await drawn(plugin);
  await plugin.act("dismiss:5:3");
  assert.deepEqual(plugin.calls.at(-1), ["questions.dismiss", { id: "5", version: "3" }]);
  assert.ok(texts(await drawn(plugin)).includes("Dismissed. Nothing is sent to the agent's terminal."));
});

test("Dismiss all sends the waiting questions shown and reports each outcome", async () => {
  const plugin = await loadPlugin("questions-ui", {
    "questions.list": page([question(5), question(6), question(7, { status: "answered", answer: "SQLite" })]),
    "questions.dismiss_many": ok({ settled: ["5"], stale: [], refused: [{ id: "6", code: "questions_in_terminal" }] }),
  });
  const shown = await drawn(plugin);
  assert.ok(texts(shown).includes("2 questions wait for you."));
  assert.ok(texts(shown).includes("Answer: SQLite"));
  await plugin.act("dismiss-all");
  assert.deepEqual(plugin.calls.at(-1), ["questions.dismiss_many", { items: [{ id: "5", version: "3" }, { id: "6", version: "3" }] }]);
  assert.ok(texts(await drawn(plugin)).includes(
    "Dismissed 1 question. 1 could not be dismissed: This question was asked in an agent's terminal. Answer it there.",
  ));
});

test("older pages are read from the cursor and the newest page comes back", async () => {
  const plugin = await loadPlugin("questions-ui", { "questions.list": page([question(5)], "5") });
  assert.ok(actions(await drawn(plugin)).includes("older:5"));
  await plugin.act("older:5");
  assert.ok(actions(await drawn(plugin)).includes("newest"));
  assert.deepEqual(plugin.calls.at(-1), ["questions.list", { project: "p1", after: "5" }]);
  await plugin.act("newest");
  await drawn(plugin);
  assert.deepEqual(plugin.calls.at(-1), ["questions.list", { project: "p1", after: null }]);
});

test("an empty list, a refused read and a declined confirmation each say so", async () => {
  const empty = await loadPlugin("questions-ui", { "questions.list": page([]) });
  assert.ok(texts(await drawn(empty)).includes("No questions yet"));
  const failed = await loadPlugin("questions-ui", { "questions.list": refused("questions_unavailable") });
  const { desktop } = await failed.renderBoth(PROJECT);
  assert.ok(texts(desktop.page).includes("Couldn't load questions. Questions aren't ready in this engine yet."));
  assert.deepEqual(actions(desktop.page), ["retry"]);
  const declined = await loadPlugin("questions-ui", {
    "questions.list": page([question(5)]), "questions.dismiss": refused("confirm_refused"),
  });
  await drawn(declined);
  await declined.act("dismiss:5:3");
  assert.ok(texts(await drawn(declined)).includes("Nothing was sent."));
});

test("direction marks in a question are not drawn", async () => {
  const plugin = await loadPlugin("questions-ui", {
    "questions.list": page([question(5, { question: "safe‮evil\u0007" })]),
  });
  assert.ok(texts(await drawn(plugin)).includes("safe evil "));
});

test("an agent's question is titled by its task, on one line and cleaned", async () => {
  const task = "\n  Fix the\u202e login\u0007 page " + "x".repeat(80) + "\nthen rest";
  const plugin = await loadPlugin("questions-ui", {
    "questions.list": page([
      question(5, { asker_task: task }),
      question(6, { asker_task: "  \n " }),
      question(7, { asker: "workflow:1.fix", asker_task: "Not an agent" }),
    ]),
  });
  const [named, blank, other] = titles(await drawn(plugin));
  assert.ok(named.startsWith("Fix the  login  page xx"), named);
  assert.ok(named.endsWith("\u2026") && [...named].length === 60, named);
  assert.equal(blank, "Agent 7");
  assert.equal(other, "workflow:1.fix");
});

test("context is folded away and a text question shows its answer field at once", async () => {
  const plugin = await loadPlugin("questions-ui", {
    "questions.list": page([question(5, { kind: "text", options: [], recommended: null, context: "why" })]),
  });
  const shown = await drawn(plugin);
  assert.deepEqual(components(shown, "fold").map((fold) => [fold.title, fold.open]), [["Context", false]]);
  assert.equal(components(shown, "field")[0].label, "Your answer");
  assert.deepEqual(actions(shown), ["answer:5:3", "dismiss:5:3"]);
});
