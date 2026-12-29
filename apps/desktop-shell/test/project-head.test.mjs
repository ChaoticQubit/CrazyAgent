import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import test from "node:test";
import { actions, loadPlugin, ok, refused, texts } from "./fake-host.mjs";
import { FRONTEND, PLACES, rendersOf, setup, texts as drawnTexts, withClass } from "./frame-support.mjs";

const AT = { page: "head", target: { kind: "project", id: "p1" } };
const agent = (id, state = "running") => ({
  id, project: "p1", harness: "claude-code", task: "t", state, branch: "b", base: "c", target: "main",
  terminal: false, started_ms: "1",
});
const agents = (...items) => ok({ items, more: false });
const working = (running) => ok({ items: [{ project: "p1", running }], more: false });
const counted = (pending, project = "p1") => ok({ counts: [{ project, pending }], next: null });
const CHOICES = {
  access: "sandboxed", network: "open", levels: [{ id: "sandboxed", unavailable: "" }],
  toolchains: [
    { id: "rust", label: "Rust", installed: true, used: true, allowed: true },
    { id: "go", label: "Go", installed: true, used: false, allowed: false },
  ],
};
const POOL = { id: "w", name: "Work", members: ["1", "2"], projects: ["p1"], strategy: null, fallback_allowed: false };
const about = (value) => ok({ about: value, tech_stack: [], platforms: [], research: [], pool: null });

const open = (fixtures = {}) => loadPlugin("project-ui", {
  "projects.list": ok({ items: [{ id: "p1", name: "Alpha", repository_count: 1 }], more: false }),
  "projects.setup": about("A shop."),
  "agent_desk.list": agents(),
  "agent_desk.counts": ok({ items: [], more: false }),
  "questions.counts": ok({ counts: [], next: null }),
  "project_policy.choices": ok(CHOICES),
  "model.pools": ok({ pools: [POOL] }),
  ...fixtures,
});

const components = (page, kind) => page.nodes.map((node) => node.component).filter((component) => component.kind === kind);
const chips = (page) => components(page, "status_chip").map((component) => component.text);
const stops = (plugin) => plugin.calls.filter(([name]) => name === "agent_desk.stop").map(([, input]) => input.id);
const head = async (plugin) => (await plugin.render(AT)).page;

test("the head names the project, its counts, description, access and pool, with its menu", async () => {
  const plugin = await open({
    "agent_desk.list": agents(agent("a"), agent("b", "finished")), "agent_desk.counts": working(1), "questions.counts": counted(2),
  });
  const { desktop, tui } = await plugin.renderBoth(AT);
  for (const page of [desktop.page, tui.page]) {
    assert.ok(texts(page).includes("Alpha"));
    assert.ok(texts(page).includes("A shop."));
    assert.ok(texts(page).includes("Sandboxed · Rust"));
    assert.ok(texts(page).includes("Work, 2 accounts"));
    assert.deepEqual(chips(page), ["1 agent working", "2 questions"]);
    assert.ok(actions(page).includes("go:project:settings:p1"));
    assert.ok(actions(page).includes("head:stop-ask"));
  }
  assert.deepEqual(components(desktop.page, "menu").map((menu) => menu.label), ["Project actions"]);
});

test("the access and the pool in the head open their own sections of Settings", async () => {
  const { desktop, tui } = await (await open()).renderBoth(AT);
  for (const page of [desktop.page, tui.page]) {
    const leads = components(page, "button").filter((each) => each.action.id.startsWith("go:project:settings-"));
    assert.deepEqual(leads.map((each) => [each.label, each.action.id, each.look]), [
      ["Sandboxed · Rust", "go:project:settings-access:p1", "quiet"],
      ["Work, 2 accounts", "go:project:settings-pool:p1", "quiet"],
    ]);
  }
});

test("the head asks to be drawn again for every change it shows", async () => {
  const { kinds } = await (await open()).render(AT);
  assert.deepEqual([...kinds].sort(), [
    "agent_desk.AgentsChanged", "clock.Tick", "model.ModelChanged", "projects.ProjectsChanged",
    "questions.QuestionAsked", "questions.QuestionSettled",
  ]);
});

test("nothing running, nothing waiting, no description and no pool are left out", async () => {
  const plugin = await open({ "projects.setup": about(""), "model.pools": ok({ pools: [] }) });
  const page = await head(plugin);
  assert.deepEqual(chips(page), []);
  assert.deepEqual(texts(page).filter((line) => /unavailable|^0|0 agents|0 questions/iu.test(line)), []);
  assert.deepEqual(components(page, "button").filter((each) => each.look === "quiet").map((each) => each.icon), ["shield-check"]);
  assert.ok(!actions(page).includes("head:stop-ask"));
  assert.ok(actions(page).includes("go:project:settings:p1"));
});

test("a project whose move is on record says so in place of its access", async () => {
  const plugin = await open({ "project_policy.choices": refused("projects_moving") });
  const { desktop } = await plugin.renderBoth(AT);
  const said = texts(desktop.page).concat(JSON.stringify(desktop.page));
  assert.ok(said.join("\n").includes("Move or copy not finished"));
  assert.ok(!said.join("\n").includes("Access unavailable"));
});

test("a value that cannot be read says so and is never zero", async () => {
  const gone = refused("offline");
  const plugin = await open({
    "projects.list": gone, "projects.setup": gone, "agent_desk.list": gone, "agent_desk.counts": gone, "questions.counts": gone,
    "project_policy.choices": gone, "model.pools": gone,
  });
  const { desktop } = await plugin.renderBoth(AT);
  for (const line of [
    "Project name unavailable", "Description unavailable", "Agents unavailable", "Questions unavailable",
    "Access unavailable", "Pool unavailable",
  ]) assert.ok(texts(desktop.page).includes(line), line);
  assert.deepEqual(chips(desktop.page), []);
  assert.ok(!actions(desktop.page).includes("head:stop-ask"));
});

test("a question count past the pages read is unknown, not none", async () => {
  let page = 0;
  const plugin = await open({ "questions.counts": () => ok({ counts: [{ project: `o${page}`, pending: 1 }], next: `o${page++}` }) });
  assert.ok(texts(await head(plugin)).includes("Questions unavailable"));
});

test("a long name, description and fact are cut and keep their full text", async () => {
  const name = "n".repeat(90);
  const long = `${"word ".repeat(60)}end`;
  const pool = "p".repeat(90);
  const plugin = await open({
    "projects.list": ok({ items: [{ id: "p1", name, repository_count: 1 }], more: false }),
    "projects.setup": about(long),
    "model.pools": ok({ pools: [{ ...POOL, name: pool }] }),
  });
  const page = await head(plugin);
  assert.equal([...components(page, "heading")[0].text].length, 48);
  assert.ok(texts(page).includes(name));
  assert.deepEqual(components(page, "markdown").map((each) => each.text), [long]);
  assert.ok(texts(page).includes(`${pool}, 2 accounts`));
  assert.ok(components(page, "fold").every((fold) => fold.open === false && [...fold.title].length <= 122));
  assert.equal(components(page, "fold").length, 3);
});

for (const count of [1, 3]) {
  test(`Stop all asks first, names ${count} and stops exactly those`, async () => {
    const ids = ["a", "b", "c"].slice(0, count);
    const plugin = await open({ "agent_desk.list": agents(...ids.map((id) => agent(id)), agent("z", "stopped")), "agent_desk.stop": ok(null) });
    await plugin.render(AT);
    await plugin.act("head:stop-ask");
    assert.deepEqual(stops(plugin), []);
    const page = await head(plugin);
    const words = count === 1 ? "1 agent" : "3 agents";
    assert.deepEqual(components(page, "dialog").map((dialog) => dialog.close), ["head:stop-cancel"]);
    assert.ok(texts(page).includes(`This stops ${words} in this project, open terminal sessions included. Their changes are kept.`));
    assert.ok(components(page, "button").some((each) => each.label === `Stop ${words}`));
    await plugin.act("head:stop-confirm");
    assert.deepEqual(stops(plugin), ids);
    assert.deepEqual(components(await head(plugin), "dialog"), []);
  });
}

for (const [mine, sentence, label] of [
  [[], "This stops the project's terminal session. Its changes are kept.", "Stop terminal"],
  [[agent("a")], "This stops 1 agent and the project's terminal session. Their changes are kept.", "Stop all"],
]) {
  test(`the terminal session is stopped by ${label} and is not called an agent`, async () => {
    const session = { ...agent("s"), task: "Interactive session", terminal: true, session: true };
    const plugin = await open({
      "agent_desk.list": agents(...mine, session), "agent_desk.counts": working(mine.length), "agent_desk.stop": ok(null),
    });
    assert.deepEqual(chips(await head(plugin)), mine.length === 0 ? [] : ["1 agent working"]);
    await plugin.act("head:stop-ask");
    const page = await head(plugin);
    assert.ok(texts(page).includes(sentence), texts(page).join("|"));
    assert.ok(components(page, "button").some((each) => each.label === label));
    await plugin.act("head:stop-confirm");
    assert.deepEqual(stops(plugin), [...mine.map((each) => each.id), "s"]);
  });
}

test("Cancel stops nothing, and the question leaves when nothing runs any more", async () => {
  let running = [agent("a")];
  const plugin = await open({ "agent_desk.list": () => agents(...running), "agent_desk.stop": ok(null) });
  await plugin.render(AT);
  await plugin.act("head:stop-ask");
  await plugin.render(AT);
  await plugin.act("head:stop-cancel");
  assert.deepEqual(components(await head(plugin), "dialog"), []);
  await plugin.act("head:stop-confirm");
  await plugin.act("head:stop-ask");
  await plugin.render(AT);
  running = [];
  const page = await head(plugin);
  assert.deepEqual([components(page, "dialog"), stops(plugin)], [[], []]);
  assert.ok(!actions(page).includes("head:stop-ask"));
});

test("an agent that started after the question is not stopped, and a refused stop is said", async () => {
  let running = [agent("a"), agent("b")];
  const plugin = await open({
    "agent_desk.list": () => agents(...running),
    "agent_desk.stop": (input) => (input.id === "b" ? refused("agents_busy") : ok(null)),
  });
  await plugin.render(AT);
  await plugin.act("head:stop-ask");
  await plugin.render(AT);
  running = [...running, agent("late")];
  await plugin.act("head:stop-confirm");
  assert.deepEqual(stops(plugin), ["a", "b"]);
  assert.ok(texts(await head(plugin)).includes("1 agent couldn't be stopped (agents_busy)."));
});

test("Stop all reaches agents past the first page", async () => {
  const plugin = await open({
    "agent_desk.list": (input) => ok(input.after === 0 ? { items: [agent("a")], more: true } : { items: [agent("b")], more: false }),
    "agent_desk.stop": ok(null),
  });
  await plugin.render(AT);
  await plugin.act("head:stop-ask");
  await plugin.render(AT);
  await plugin.act("head:stop-confirm");
  assert.deepEqual(stops(plugin), ["a", "b"]);
});

test("the count is the sidebar's, so an untouched session is not work but can be stopped", async () => {
  const plugin = await open({ "agent_desk.list": agents(agent("session")) });
  const page = await head(plugin);
  assert.deepEqual(chips(page), []);
  assert.ok(actions(page).includes("head:stop-ask"));
});

test("a project missing from a partial count is unknown, not none", async () => {
  const plugin = await open({ "agent_desk.counts": ok({ items: [], more: true }) });
  assert.ok(texts(await head(plugin)).includes("Agents unavailable"));
});

test("the shipped frame keeps one head across tabs and draws it again when agents change", async () => {
  let running = 0;
  const plugin = await open({ "agent_desk.counts": () => working(running) });
  const first = await plugin.render(AT);
  const app = setup({ places: PLACES, hash: "#/project/p1/overview" });
  const headWorker = () => app.workers.filter((worker) => worker.posted.some((message) => message.input?.page === "head"));
  const region = () => withClass(app.root, "frame-head")[0];
  assert.equal(headWorker().length, 1);
  const [worker] = headWorker();
  worker.reply(first);
  const wrap = region().childNodes[0];
  assert.ok(drawnTexts(region()).includes("Alpha"));
  app.location.hash = "#/project/p1/changes";
  app.target.emit("hashchange", {});
  assert.deepEqual([headWorker().length, worker.ended, region().childNodes[0] === wrap], [1, 0, true]);
  assert.ok(drawnTexts(region()).includes("Alpha"));
  const before = rendersOf(worker);
  running = 1;
  app.frame.feed(["agent_desk.AgentsChanged"]);
  assert.equal(rendersOf(worker), before + 1);
  worker.reply(await plugin.render(AT));
  assert.ok(drawnTexts(region()).includes("1 agent working"));
  assert.equal(region().childNodes[0], wrap);
});

test("the head reserves its height so its data does not push the page down", () => {
  const css = readFileSync(new URL("page.css", FRONTEND), "utf8");
  assert.match(css, /\.frame-head \.frame-view \{ min-height: \d+px; \}/u);
});

test("the bundle loads where there is no Intl, as in the terminal app", async () => {
  const kept = globalThis.Intl;
  delete globalThis.Intl;
  try {
    assert.ok(texts(await head(await open())).includes("Alpha"));
  } finally {
    globalThis.Intl = kept;
  }
});
