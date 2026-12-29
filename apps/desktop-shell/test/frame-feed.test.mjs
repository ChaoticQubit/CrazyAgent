import assert from "node:assert/strict";
import test from "node:test";

import {
  trusted, where, withClass, texts, page, setup, place, GO, rendersOf, actsOf, ACT_DWELL_MS, PULL_MS,
} from "./frame-support.mjs";

function clock() {
  const armed = [];
  return {
    set: (run, ms) => armed.push({ run, ms, live: true }) - 1,
    clear: (at) => { if (armed[at]) armed[at].live = false; },
    fire(ms) {
      const due = armed.filter((timer) => timer.live && timer.ms === ms);
      for (const timer of due) timer.live = false;
      return Promise.all(due.map((timer) => timer.run()));
    },
    waiting: (ms) => armed.filter((timer) => timer.live && timer.ms === ms).length,
  };
}

function fed(pulls) {
  const timers = clock();
  const links = [];
  const watched = [];
  const session = {
    answer: async () => ({ reply: {}, uncertain: false }),
    close() {},
    pull: async (watches) => {
      watched.push(structuredClone(watches));
      return pulls.shift() ?? { link: { state: "connected" }, kinds: [], refused: [] };
    },
  };
  return { timers, links, watched, session, onLink: (link) => links.push(link.state) };
}

test("the feed pulls what placed plugins watch, one pull at a time, and draws what it names", async () => {
  let release;
  const env = fed([]);
  env.session.pull = (watches) => {
    env.watched.push(structuredClone(watches));
    return new Promise((resolve) => { release = resolve; });
  };
  const { workers } = setup({ places: place({}), hash: "#/home", ...env });
  workers[0].reply({ ...page("A"), kinds: ["wf.Ran"] });
  const pulling = env.timers.fire(PULL_MS);
  assert.equal(env.timers.waiting(PULL_MS), 0, "no second pull is armed while one runs");
  assert.equal(rendersOf(workers[0]), 1, "a render followed by a pull starts nothing by itself");
  release({ link: { state: "connected" }, kinds: ["wf.Ran"], refused: [] });
  await pulling;
  assert.deepEqual(env.watched, [[{ plugin: "alpha", kinds: ["wf.Ran"] }]]);
  assert.equal(rendersOf(workers[0]), 2);
  assert.deepEqual(env.links, ["connected"]);
  assert.equal(env.timers.waiting(PULL_MS), 1);
});

test("a burst of events during one draw causes one more draw, not one each", async () => {
  const more = { link: { state: "connected" }, kinds: ["wf.Ran"], refused: [] };
  const env = fed([more, more, more, more]);
  const { workers } = setup({ places: place({}), hash: "#/home", ...env });
  const [alpha] = workers;
  alpha.reply({ ...page("A"), kinds: ["wf.Ran"] });
  for (let at = 0; at < 4; at += 1) await env.timers.fire(PULL_MS);
  assert.equal(rendersOf(alpha), 2, "one draw is running");
  alpha.reply({ ...page("A"), kinds: ["wf.Ran"] });
  assert.equal(rendersOf(alpha), 3, "one more draws what arrived meanwhile");
  alpha.reply({ ...page("A"), kinds: ["wf.Ran"] });
  assert.equal(rendersOf(alpha), 3);
});

test("after one plugin's write, the feed draws the other plugin on the page again", async () => {
  const wrote = { link: { state: "connected" }, kinds: ["projects.ProjectsChanged"], refused: [] };
  const env = fed([wrote]);
  const places = place({}, { plugin: "beta", page: "two", label: "Two" });
  const { root, workers } = setup({ places, hash: "#/home", ...env });
  const [acting, sibling] = workers;
  acting.reply({ ...page("A", [GO]), kinds: ["projects.ProjectsChanged"] });
  sibling.reply({ ...page("B"), kinds: ["projects.ProjectsChanged"] });
  where(root, (node) => node.tag === "button" && node.own === "Go")[0].click();
  assert.equal(actsOf(acting).length, 1);
  assert.equal(rendersOf(sibling), 1);
  await env.timers.fire(PULL_MS);
  assert.equal(rendersOf(sibling), 2);
});

test("a plugin the host refuses to feed says so on its page, until a pull no longer names it", async () => {
  const refused = { link: { state: "connected" }, kinds: [], refused: [{ plugin: "alpha" }] };
  const env = fed([refused]);
  const { root, workers } = setup({ places: place({}), hash: "#/home", ...env });
  workers[0].reply({ ...page("A"), kinds: ["wf.Ran"] });
  const note = () => withClass(root, "frame-error")[0].textContent;
  await env.timers.fire(PULL_MS);
  assert.equal(note(), "This page will not update by itself.");
  await env.timers.fire(PULL_MS);
  assert.equal(note(), "");
});

test("an act just after the draw that follows the page's own act is dropped, and one after a feed draw is taken", async () => {
  const env = fed([]);
  const { root, workers, frame } = setup({ places: place({}), hash: "#/home", ...env });
  const [alpha] = workers;
  const go = () => where(root, (node) => node.tag === "button" && node.own === "Go")[0].click();
  const draw = () => alpha.reply({ ...page("A", [GO]), kinds: ["wf.Ran"] });
  draw();
  frame.feed(["wf.Ran"]);
  draw();
  go();
  assert.equal(actsOf(alpha).length, 1, "a feed draw arms nothing");
  alpha.onmessage({ data: { type: "acted", call: actsOf(alpha)[0].call } });
  frame.feed(["wf.Ran"]);
  draw();
  go();
  assert.equal(actsOf(alpha).length, 1);
  draw();
  await env.timers.fire(ACT_DWELL_MS);
  go();
  assert.equal(actsOf(alpha).length, 2);
});

const act = (worker, root) => {
  where(root, (node) => node.tag === "button" && node.own === "Go")[0].click();
  return actsOf(worker).at(-1).call;
};
const notices = (root) => withClass(root, "frame-notice");
const settled = () => new Promise((resolve) => setImmediate(resolve));

async function uncertainAct() {
  const env = fed([]);
  const asked = [];
  env.session.answer = async (plugin, phase) => (asked.push(phase), { reply: { refused: {} }, uncertain: true });
  const set = setup({ places: place({}), hash: "#/home", ...env });
  const [alpha] = set.workers;
  alpha.reply({ ...page("A", [GO]), kinds: ["wf.Ran"] });
  const call = act(alpha, set.root);
  alpha.onmessage({ data: { type: "host_call", id: 0, call, capability: "a.b", input: {} } });
  await settled();
  alpha.onmessage({ data: { type: "acted", call } });
  return { ...set, env, asked, alpha };
}

test("an uncertain act shows the could-not-confirm notice, which holds no plugin text", async () => {
  const { root } = await uncertainAct();
  assert.equal(notices(root).length, 1);
  assert.deepEqual(texts(notices(root)[0]), [
    "We couldn't confirm that change. The page shows what the app has now.", "Dismiss",
  ]);
});

test("Dismiss closes the notice and invokes nothing, and only a trusted click does", async () => {
  const { root, asked } = await uncertainAct();
  const dismiss = () => where(notices(root)[0], (node) => node.tag === "button")[0];
  dismiss().click({ isTrusted: false });
  assert.equal(notices(root).length, 1);
  dismiss().click();
  assert.equal(notices(root).length, 0);
  assert.deepEqual(asked, ["act"]);
});

test("after an uncertain act the page draws again from the next pull that reaches the host", async () => {
  const { env, alpha } = await uncertainAct();
  env.session.pull = async () => ({ link: { state: "host_silent" }, kinds: [], refused: [] });
  await env.timers.fire(PULL_MS);
  assert.equal(rendersOf(alpha), 1);
  env.session.pull = async () => ({ link: { state: "connected" }, kinds: [], refused: [] });
  await env.timers.fire(PULL_MS);
  assert.equal(rendersOf(alpha), 2);
  alpha.reply({ ...page("A2", [GO]), kinds: ["wf.Ran"] });
  await env.timers.fire(PULL_MS);
  assert.equal(rendersOf(alpha), 2);
});

test("news a sibling page reads while a page is first drawing draws that page again", () => {
  const { workers, frame } = setup({
    places: place({}, { slot: "nav", page: "two" }), hash: "#/home", timers: { set: () => 1, clear() {} },
  });
  const [first, second] = workers;
  first.reply({ ...page("Known"), kinds: ["runs"] });
  frame.feed(["runs"]);
  assert.equal(rendersOf(second), 1);
  second.reply({ ...page("Late"), kinds: ["runs"] });
  assert.equal(rendersOf(second), 2);
  second.reply({ ...page("Late"), kinds: ["runs"] });
  assert.equal(rendersOf(second), 2);
});

test("news a page does not name costs it no further draw", () => {
  const { workers, frame } = setup({ places: place({}), hash: "#/home", timers: { set: () => 1, clear() {} } });
  frame.feed(["other"]);
  workers[0].reply({ ...page("Late"), kinds: ["runs"] });
  assert.equal(rendersOf(workers[0]), 1);
});
