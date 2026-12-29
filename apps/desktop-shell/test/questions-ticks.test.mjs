import assert from "node:assert/strict";
import test from "node:test";

import { loadPlugin, ok } from "./fake-host.mjs";
import { FRONTEND, place, setup, trusted, where } from "./frame-support.mjs";

const { PLUGIN_RESTART_WAITS_MS, PLUGIN_WALL_MS_MAX } = await import(new URL("plugin.js", FRONTEND).href);
const PROJECT = { page: "questions", target: { kind: "project", id: "p1" } };

const question = (extra = {}) => ({
  id: "5", project: "p1", asker: "agent:7", asker_task: "", question: "Which parts?", kind: "multi",
  options: ["SQLite", "Postgres", "Redis"], recommended: null, context: null, status: "pending", version: "3",
  answer: null, created: "1000", settled: null, closed_by: null, ...extra,
});

/** What a newly started page worker draws for one question. */
async function drawn(extra) {
  const plugin = await loadPlugin("questions-ui", { "questions.list": ok({ items: [question(extra)], next: null }) });
  return plugin.render(PROJECT);
}

/** A frame over the Questions page whose worker the test drives. Input: the first reply. */
function world(first) {
  const armed = [];
  const timers = {
    set: (run, ms) => armed.push({ run, ms, live: true }) - 1,
    clear: (id) => { if (armed[id]) armed[id].live = false; },
  };
  const fire = (ms) => {
    for (const timer of armed.filter((each) => each.live && each.ms === ms)) {
      timer.live = false;
      timer.run();
    }
  };
  const session = { answer: () => Promise.resolve({ reply: { ok: 1 }, uncertain: false }), close() {} };
  const { root, workers, frame } = setup({ places: place({}), hash: "#/home", timers, session });
  const switches = () => where(root, (node) => node.attrs.get("role") === "switch");
  const worker = () => workers.at(-1);
  let stops = 0;
  worker().reply(first);
  return {
    frame,
    on: () => switches().map((node) => node.getAttribute("aria-checked") === "true"),
    flip: (at) => switches()[at].click(trusted({ target: switches()[at] })),
    restart: (next) => {
      frame.feed(["questions.QuestionAsked"]);
      fire(PLUGIN_WALL_MS_MAX);
      fire(PLUGIN_RESTART_WAITS_MS[stops]);
      stops += 1;
      worker().reply(next);
    },
  };
}

test("ticks are on again after the page is started again", async () => {
  const page = world(await drawn());
  page.flip(0);
  page.flip(2);
  page.restart(await drawn());
  assert.deepEqual(page.on(), [true, false, true]);
  page.restart(await drawn());
  assert.deepEqual(page.on(), [true, false, true], "and after the next one");
});

test("no option is ticked that the owner did not tick when the options changed in between", async () => {
  for (const [options, expected] of [
    [["MySQL", "Postgres", "Redis"], [false, false, true]],
    [["Redis", "SQLite", "Postgres"], [false, false, false]],
    [["SQLite", "Postgres", "Redis", "Files"], [true, false, true, false]],
  ]) {
    const page = world(await drawn());
    page.flip(0);
    page.flip(2);
    page.restart(await drawn({ options }));
    assert.deepEqual(page.on(), expected, String(options));
  }
});

test("a tick for one version of a question is not on in the next", async () => {
  const page = world(await drawn());
  page.flip(1);
  page.restart(await drawn({ version: "4" }));
  assert.deepEqual(page.on(), [false, false, false]);
});
