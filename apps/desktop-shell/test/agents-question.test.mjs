import assert from "node:assert/strict";
import test from "node:test";
import { actions, loadPlugin, ok, refused, texts } from "./fake-host.mjs";

const target = { kind: "project", id: "p1" };
const question = (id, extra = {}) => ({
  id: String(id), project: "p1", asker: "agent:ag-1", asker_task: "Build it", question: `Which store for ${id}?`, kind: "multi",
  options: ["SQLite", "Files"], recommended: "SQLite", context: null, status: "pending", version: "3", answer: null,
  created: "1000", settled: null, closed_by: null, ...extra,
});
const only = (...items) => ok({ items, more: false });
const fixtures = (items, over = {}) => ({
  "agent_desk.repository": ok({ state: "ready", files: 0, commit: [], left_out: [], digest: "" }),
  "harness.list": ok([{ id: "claude-code", name: "claude-code", path: "/bin/claude", version: null, chosen: false }]),
  "model.pick": ok({ account: "1", model: "" }),
  "model.accounts": only({ id: "1", provider: "claude", label: "C", limited: false, five_hour: null, weekly: null, signed_in: true }),
  "model.pools": ok({ pools: [] }),
  "model.project_usage": ok({ rows: [], more: false }),
  "agent_desk.list": only(),
  "agent_desk.finished": only(),
  "agent_desk.leftovers": only(),
  "agent_desk.counts": ok({ items: [], places: [], more: false }),
  "questions.list": () => ok({ items: items(), next: null }),
  "questions.answer": ok("settled"),
  "questions.dismiss": ok("settled"),
  ...over,
});
const draw = async (plugin) => plugin.render({ page: "agents", target });
const switches = (page) => page.nodes.map((node) => node.component).filter((component) => component.kind === "switch");
const at = (page, found) => page.nodes.findIndex((node) => found(node.component));
const press = (page, verb) => actions(page).find((id) => id.startsWith(`${verb}:`));

test("the oldest question waiting for an answer is right under the agents, with its choices and Answer", async () => {
  const held = [question(1, { asker: "terminal:ag-2" }), question(2), question(3), question(4, { status: "answered", answer: "x" })];
  const plugin = await loadPlugin("agents-ui", fixtures(() => held));
  const reply = await draw(plugin);
  const page = reply.page;
  assert.ok(texts(page).includes("Which store for 2?"));
  for (const other of ["Which store for 1?", "Which store for 3?", "Which store for 4?"]) assert.ok(!texts(page).includes(other), other);
  assert.equal(switches(page).length, 2);
  assert.equal(press(page, "answer"), "answer:2:3");
  assert.ok(at(page, (each) => each.text === "Which store for 2?") > at(page, (each) => each.text === "Agents"));
  for (const kind of ["questions.QuestionAsked", "questions.QuestionSettled"]) assert.ok(JSON.stringify(reply).includes(kind), kind);
  assert.ok(!page.nodes.some((node) => node.component.focus === true), "the terminal keeps the keyboard");
  assert.ok(texts(page).includes("1 more question waits."));
});

test("a long list of agents says over it that a question waits below", async () => {
  const agent = (at) => ({ id: `ag-${at}`, project: "p1", harness: "claude-code", task: `Task ${at}`, state: "running", branch: null, base: null, target: null, terminal: true, started_ms: "0" });
  const shown = async (count, held) => {
    const items = Array.from({ length: count }, (_, at) => agent(at));
    const plugin = await loadPlugin("agents-ui", fixtures(() => held, { "agent_desk.list": only(...items) }));
    return (await draw(plugin)).page;
  };
  const line = (each) => each.text === "A question waits for you below.";
  const long = await shown(6, [question(1)]);
  assert.ok(at(long, line) !== -1 && at(long, line) < at(long, (each) => each.text === "Agents"));
  assert.equal(at(await shown(2, [question(1)]), line), -1, "a short list leaves the question in sight");
  assert.equal(at(await shown(6, []), line), -1);
});

test("a question that takes one answer is a choice of one here too", async () => {
  const plugin = await loadPlugin("agents-ui", fixtures(() => [question(7, { kind: "single" })]));
  const { page } = await draw(plugin);
  const group = page.nodes.map((node) => node.component).find((component) => component.kind === "radio_group");
  assert.equal(group.selected, null);
  await plugin.act(press(page, "answer"), { [group.id]: "" });
  assert.ok(!plugin.calls.some(([verb]) => verb === "questions.answer"));
  await plugin.act(press(page, "answer"), { [group.id]: group.choices[1].value });
  assert.deepEqual(plugin.calls.filter(([verb]) => verb === "questions.answer"),
    [["questions.answer", { id: "7", version: "3", picks: [1], comment: null }]]);
});

test("an answer goes to the question shown, never to the one that slid into its place", async () => {
  let held = [question(1), question(2)];
  const plugin = await loadPlugin("agents-ui", fixtures(() => held));
  const shown = (await draw(plugin)).page;
  const old = press(shown, "answer");
  const ticked = switches(shown)[1].id;
  held = [question(2)];
  const next = switches((await draw(plugin)).page)[0].id;
  await plugin.act(old, { [ticked]: "true", [next]: "false" });
  assert.deepEqual(plugin.calls.filter(([verb]) => verb === "questions.answer"),
    [["questions.answer", { id: "1", version: "3", picks: [1], comment: null }]]);
});

test("ticks of the question now shown never answer the one that was pressed", async () => {
  let held = [question(1), question(2)];
  const plugin = await loadPlugin("agents-ui", fixtures(() => held));
  const old = press((await draw(plugin)).page, "answer");
  held = [question(2)];
  const next = switches((await draw(plugin)).page)[0].id;
  await plugin.act(old, { [next]: "true" });
  assert.ok(!plugin.calls.some(([verb]) => verb === "questions.answer"));
});

test("Dismiss names the question shown, and the page says what happened", async () => {
  let held = [question(1)];
  const plugin = await loadPlugin("agents-ui", fixtures(() => held, { "questions.dismiss": ok("stale") }));
  await plugin.act(press((await draw(plugin)).page, "dismiss"));
  assert.deepEqual(plugin.calls.at(-1), ["questions.dismiss", { id: "1", version: "3" }]);
  held = [];
  const page = (await draw(plugin)).page;
  assert.equal(press(page, "answer"), undefined);
  assert.ok(page.nodes.some((node) => node.component.kind === "notice"));
});

test("a terminal's own question draws nothing here, and a failed read leaves the page whole", async () => {
  const plugin = await loadPlugin("agents-ui", fixtures(() => [question(1, { asker: "terminal:ag-2" })]));
  const page = (await draw(plugin)).page;
  assert.equal(press(page, "answer"), undefined);
  assert.ok(!texts(page).includes("Which store for 1?"));
  const off = await loadPlugin("agents-ui", fixtures(() => [], { "questions.list": refused("offline") }));
  assert.ok(texts((await draw(off)).page).includes("Agents"));
});
