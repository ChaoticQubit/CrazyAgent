import assert from "node:assert/strict";
import test from "node:test";

import { GO, actsOf, page, place, rendersOf, setup, texts, where } from "./frame-support.mjs";
import { fakeWorker, hostCall, rendered, settled } from "./support.mjs";

const FRONTEND = new URL("../frontend/", import.meta.url);
const {
  HOST_WAIT_MS_MAX, PLUGIN_CALM_MS, PLUGIN_RESTART_WAITS_MS, PLUGIN_UNANSWERED_WAITS_MS,
  PLUGIN_WALL_MS_MAX, openPlugin,
} = await import(new URL("plugin.js", FRONTEND).href);
const { HELD_MS_MAX } = await import(new URL("press.js", FRONTEND).href);

/** A plugin over a clock the test drives, with a new worker for each start. Input: what to add
 * to the opening. Output: the handle, the workers, what was shown and the clock. */
function opened(extra = {}) {
  let at = 0;
  let ids = 0;
  const armed = new Map();
  const workers = [];
  const shown = [];
  const raised = [];
  const handle = openPlugin({
    title: "T",
    modifier: "Cmd",
    name: "demo",
    start: () => {
      workers.push(fakeWorker());
      return workers.at(-1);
    },
    timers: {
      set: (run, ms) => (armed.set(++ids, { run, ms }), ids),
      clear: (id) => armed.delete(id),
      now: () => at,
    },
    show: (state) => shown.push(state),
    uncertain: () => raised.push(true),
    keep: () => ({ open: "tab" }),
    ...extra,
  }, []);
  const waits = () => [...armed.values()].map((timer) => timer.ms);
  const fire = () => {
    assert.equal(armed.size, 1, "one timer");
    const [[id, timer]] = armed;
    armed.delete(id);
    at += timer.ms;
    timer.run();
  };
  const worker = () => workers.at(-1);
  const send = (data) => worker().onmessage({ data });
  const draw = () => send(rendered(worker().posted.findLast((message) => message.type === "render").call));
  const pass = (ms) => { at += ms; };
  return { handle, workers, worker, shown, raised, waits, fire, send, draw, pass };
}

const kinds = (shown) => shown.map((state) => state.kind);

test("a draw stopped for time shows nothing new and is started again after a wait", () => {
  const { workers, worker, shown, waits, fire, draw } = opened();
  assert.deepEqual(waits(), [PLUGIN_WALL_MS_MAX]);
  fire();
  assert.equal(workers[0].ended, 1);
  assert.deepEqual(kinds(shown), ["loading"]);
  assert.deepEqual(waits(), [PLUGIN_RESTART_WAITS_MS[0]]);
  fire();
  assert.equal(workers.length, 2);
  assert.deepEqual(worker().posted, [{ ...workers[0].posted[0], call: 1 }]);
  draw();
  assert.deepEqual(kinds(shown), ["loading", "drawn"]);
});

test("the waits grow, and after the last one the stopped page shows and nothing is armed", () => {
  const { workers, shown, waits, fire, handle } = opened();
  for (const wait of PLUGIN_RESTART_WAITS_MS) {
    fire();
    assert.deepEqual(waits(), [wait]);
    fire();
  }
  assert.deepEqual(kinds(shown), ["loading"]);
  fire();
  assert.deepEqual(kinds(shown), ["loading", "stopped"]);
  assert.deepEqual(shown.at(-1).stop, { kind: "time" });
  assert.deepEqual(waits(), []);
  assert.equal(workers.length, PLUGIN_RESTART_WAITS_MS.length + 1);
  assert.equal(workers.reduce((sum, each) => sum + each.ended, 0), workers.length);
  assert.equal(handle.render([]), false);
});

test("the count starts anew only after a while without a time stop", () => {
  const { shown, waits, fire, draw, pass, handle } = opened();
  draw();
  const stop = () => {
    assert.equal(handle.render([]), true);
    fire();
    const wait = waits()[0];
    if (wait !== undefined) {
      fire();
      draw();
    }
    return wait;
  };
  assert.equal(stop(), PLUGIN_RESTART_WAITS_MS[0]);
  assert.equal(stop(), PLUGIN_RESTART_WAITS_MS[1]);
  pass(PLUGIN_CALM_MS);
  assert.equal(stop(), PLUGIN_RESTART_WAITS_MS[0]);
  for (const wait of PLUGIN_RESTART_WAITS_MS.slice(1)) assert.equal(stop(), wait);
  assert.equal(stop(), undefined);
  assert.equal(shown.at(-1).kind, "stopped");
});

test("a call that acts is never sent again, and is raised as unconfirmed", () => {
  const { workers, raised, fire, draw, handle, shown } = opened();
  draw();
  assert.equal(handle.act("go", {}), true);
  fire();
  assert.equal(raised.length, 1);
  fire();
  assert.deepEqual(workers[1].posted.map((message) => message.type), ["render"]);
  assert.equal(shown.at(-1).kind, "drawn");
});

test("while it waits to start a draw again it takes no call and reads as drawing", () => {
  const { handle, fire, workers } = opened();
  fire();
  assert.equal(handle.running(), "render");
  assert.equal(handle.render([]), false);
  assert.equal(handle.act("go", {}), false);
  assert.equal(workers.length, 1);
});

test("closing it during a wait starts no worker", () => {
  const { handle, fire, waits, workers } = opened();
  fire();
  handle.close();
  assert.deepEqual(waits(), []);
  assert.equal(workers.length, 1);
  assert.equal(workers[0].ended, 1);
});

test("a host answer for the stopped worker reaches no later one", async () => {
  const answers = [];
  const { fire, send, workers } = opened({ answer: () => new Promise((resolve) => answers.push(resolve)) });
  send(hostCall(0));
  fire();
  fire();
  answers[0]({ reply: { ok: 1 }, uncertain: false });
  await settled();
  assert.equal(workers[1].posted.filter((message) => message.type === "host_reply").length, 0);
});

test("every other reason to stop still stops at once", () => {
  for (const message of [{ type: "failed", call: 0 }, rendered(0, {}), { type: "nonsense" }]) {
    const { send, shown, waits, workers } = opened();
    send(message);
    assert.equal(shown.at(-1).kind, "stopped");
    assert.deepEqual(waits(), []);
    assert.equal(workers.length, 1);
  }
});

test("in the frame a slow draw keeps the page, and a press made meanwhile is sent once after it", () => {
  const armed = [];
  const timers = {
    set: (run, ms) => armed.push({ run, ms, live: true }) - 1,
    clear: (at) => { if (armed[at]) armed[at].live = false; },
  };
  const fire = (ms) => {
    for (const timer of armed.filter((each) => each.live && each.ms === ms)) {
      timer.live = false;
      timer.run();
    }
  };
  const { root, workers, frame } = setup({ places: place({}), hash: "#/home", timers });
  workers[0].reply({ ...page("Kept", [GO]), kinds: ["runs"] });
  frame.feed(["runs"]);
  fire(PLUGIN_WALL_MS_MAX);
  assert.ok(texts(root).includes("Kept"));
  where(root, (node) => node.tag === "button" && node.own === "Go")[0].click();
  fire(PLUGIN_RESTART_WAITS_MS[0]);
  assert.equal(workers.length, 2);
  assert.equal(rendersOf(workers[1]), 1);
  assert.equal(actsOf(workers[1]).length, 0);
  workers[1].reply({ ...page("Kept", [GO]), kinds: ["runs"] });
  assert.equal(actsOf(workers[1]).length, 1);
  assert.equal(actsOf(workers[0]).length, 0);
  assert.ok(!texts(root).some((text) => text.includes("stopped")));
});

test("a press made while a stopped act waits to start again is never sent", () => {
  const armed = [];
  const timers = {
    set: (run, ms) => armed.push({ run, ms, live: true }) - 1,
    clear: (at) => { if (armed[at]) armed[at].live = false; },
  };
  const fire = (ms) => {
    for (const timer of armed.filter((each) => each.live && each.ms === ms)) {
      timer.live = false;
      timer.run();
    }
  };
  const { root, workers } = setup({ places: place({}), hash: "#/home", timers });
  const press = () => where(root, (node) => node.tag === "button" && node.own === "Go")[0].click();
  workers[0].reply(page("Kept", [GO]));
  press();
  fire(PLUGIN_WALL_MS_MAX);
  assert.ok(texts(root).some((text) => text.includes("couldn't confirm")));
  press();
  fire(PLUGIN_RESTART_WAITS_MS[0]);
  press();
  workers[1].reply(page("Kept", [GO]));
  assert.equal(actsOf(workers[0]).length, 1);
  assert.equal(actsOf(workers[1]).length, 0);
});

const REFUSED = { reply: { refused: { kind: "rejected", code: "agents_no_account" } }, uncertain: false };

/** Runs one act whose host call gets an answer, then stops the draw after it for time. Input:
 * the answer. Output: how often the change was raised as unconfirmed. */
async function raisedAfter(answer) {
  const { handle, send, draw, fire, raised } = opened({ answer: () => Promise.resolve(answer) });
  draw();
  assert.equal(handle.act("go", {}), true);
  send(hostCall(0, 1));
  await settled();
  send({ type: "acted", call: 1 });
  assert.equal(handle.render([]), true);
  fire();
  return raised.length;
}

test("a refusal the draw never showed is raised after the restart, a change that went through is not", async () => {
  assert.equal(await raisedAfter(REFUSED), 1);
  assert.equal(await raisedAfter({ reply: { ok: 1 }, uncertain: false }), 0);
  const declined = { reply: { refused: { kind: "rejected", code: "owner_declined" } }, uncertain: false };
  assert.equal(await raisedAfter(declined), 0);
});

test("a refusal that was drawn is not raised by a later slow draw", async () => {
  const { handle, send, draw, fire, raised } = opened({ answer: () => Promise.resolve(REFUSED) });
  draw();
  handle.act("go", {});
  send(hostCall(0, 1));
  await settled();
  send({ type: "acted", call: 1 });
  handle.render([]);
  draw();
  handle.render([]);
  fire();
  assert.equal(raised.length, 0);
});

test("a page that uses up its host wait every time stops after the last wait", async () => {
  const { send, fire, shown, workers, waits } = opened({ answer: () => new Promise(() => {}) });
  for (let at = 0; at <= PLUGIN_RESTART_WAITS_MS.length; at += 1) {
    send(hostCall(0, at));
    assert.deepEqual(waits(), [HOST_WAIT_MS_MAX]);
    fire();
    if (at < PLUGIN_RESTART_WAITS_MS.length) fire();
  }
  assert.equal(shown.at(-1).kind, "stopped");
  assert.equal(workers.length, PLUGIN_RESTART_WAITS_MS.length + 1);
});

test("an ended worker's late error stops nothing", () => {
  const { workers, fire, shown, draw } = opened();
  fire();
  fire();
  assert.equal(workers[0].onerror, null);
  assert.equal(workers[0].onmessageerror, null);
  draw();
  assert.equal(shown.at(-1).kind, "drawn");
});

test("in the frame a press held through a very slow draw is not sent, and the page says so", () => {
  let at = 0;
  const armed = [];
  const timers = {
    set: (run, ms) => armed.push({ run, ms, live: true }) - 1,
    clear: (id) => { if (armed[id]) armed[id].live = false; },
    now: () => at,
  };
  const { root, workers, frame } = setup({ places: place({}), hash: "#/home", timers });
  const press = () => where(root, (node) => node.tag === "button" && node.own === "Go")[0].click();
  const drawn = { ...page("Kept", [GO]), kinds: ["runs"] };
  workers[0].reply(drawn);
  frame.feed(["runs"]);
  press();
  at += HELD_MS_MAX + 1;
  workers[0].reply(drawn);
  assert.equal(actsOf(workers[0]).length, 0);
  assert.ok(texts(root).some((text) => text.includes("wasn't sent")));

  frame.feed(["runs"]);
  press();
  at += HELD_MS_MAX;
  workers[0].reply(drawn);
  assert.equal(actsOf(workers[0]).length, 1);
});

const failedWith = (code) => ({ reply: { refused: { kind: "failed", code } }, uncertain: false });
const rendersTo = (worker) => worker().posted.filter((message) => message.type === "render");

/** Draws the running render after one read of it got an answer. Inputs: the plugin and the call's
 * number. */
async function drawnAfterARead({ send, draw }, call) {
  send(hostCall(call, call));
  await settled();
  draw();
}

test("a page whose read the host did not answer is read again by itself", async () => {
  for (const code of ["host_unanswered", "exchange_timed_out"]) {
    const answers = [failedWith(code), { reply: { ok: 1 }, uncertain: false }];
    const plugin = opened({ answer: () => Promise.resolve(answers.shift()) });
    await drawnAfterARead(plugin, 0);
    assert.deepEqual(plugin.waits(), [PLUGIN_UNANSWERED_WAITS_MS[0]], code);
    plugin.fire();
    assert.equal(rendersTo(plugin.worker).length, 2);
    await drawnAfterARead(plugin, 1);
    assert.deepEqual(plugin.waits(), [], "a read that was answered is not asked again");
  }
});

test("a page is read again only so often, and an owner's act gives it that many again", async () => {
  const plugin = opened({ answer: () => Promise.resolve(failedWith("host_unanswered")) });
  let call = 0;
  for (const wait of PLUGIN_UNANSWERED_WAITS_MS) {
    await drawnAfterARead(plugin, call);
    assert.deepEqual(plugin.waits(), [wait]);
    plugin.fire();
    call += 1;
  }
  await drawnAfterARead(plugin, call);
  assert.deepEqual(plugin.waits(), []);
  assert.equal(plugin.handle.act("retry", {}), true);
  plugin.send({ type: "acted", call: call + 1 });
  assert.equal(plugin.handle.render([]), true);
  call += 2;
  await drawnAfterARead(plugin, call);
  assert.deepEqual(plugin.waits(), [PLUGIN_UNANSWERED_WAITS_MS[0]]);
});

test("a wait to read again keeps the page open to the owner and ends with the plugin", async () => {
  const plugin = opened({ answer: () => Promise.resolve(failedWith("host_unanswered")) });
  await drawnAfterARead(plugin, 0);
  assert.equal(plugin.handle.running(), null);
  assert.equal(plugin.handle.act("go", {}), true);
  assert.deepEqual(plugin.waits(), [PLUGIN_WALL_MS_MAX], "the act takes the wait's place");
  plugin.send({ type: "acted", call: 1 });
  plugin.handle.close();
  assert.deepEqual(plugin.waits(), []);
});

test("another refusal, and an act the host did not answer, are not asked again", async () => {
  const refused = opened({ answer: () => Promise.resolve(failedWith("agents_no_account")) });
  await drawnAfterARead(refused, 0);
  assert.deepEqual(refused.waits(), []);
  const acted = opened({ answer: () => Promise.resolve(failedWith("host_unanswered")) });
  acted.draw();
  acted.handle.act("go", {});
  acted.send(hostCall(0, 1));
  await settled();
  acted.send({ type: "acted", call: 1 });
  assert.deepEqual(acted.waits(), []);
});
