import assert from "node:assert/strict";
import { test } from "node:test";

import { rig, settle } from "./terminals-rig.mjs";

const SHELL = Object.freeze({ project: "p1", tab: "terminals", handle: "shell" });

test("a shell that ended while its tab opened again says why, whatever came first", async () => {
  const early = [];
  const { terminals, sent } = rig({ early });
  terminals.appear(SHELL);
  await settle();
  terminals.appear(null);
  early.push({ type: "behind", behind: true }, { type: "ended", code: "terminal_unknown", closed: false });
  terminals.appear(SHELL);
  await settle();
  const { message, behind } = terminals.state();
  assert.match(message, /^This terminal has ended\. It ends when the project's access settings change/u);
  assert.equal(behind, true);
  assert.equal(sent("terminal_open").length, 2);
  await terminals.close();
  assert.deepEqual(sent("terminal_close"), [{ terminal: "shell-1" }]);
});

test("a service lost while a terminal opens leaves its view, and the terminal opens again by itself", async (context) => {
  context.mock.timers.enable({ apis: ["Date", "setTimeout"] });
  const { terminals, sent } = rig({ early: [{ type: "ended", code: "terminal_connection_lost", closed: false }] });
  terminals.appear(SHELL);
  await settle();
  assert.match(terminals.state().message, /^Waiting for the app's service\./u);
  assert.deepEqual(sent("terminal_ask").filter(({ ask }) => ask === "leave"), [{ view: 1, ask: "leave" }]);
  context.mock.timers.tick(1_000);
  await terminals.moved();
  await settle();
  assert.deepEqual(sent("terminal_open").at(-1).target, { kind: "open", terminal: "shell-1" });
  assert.equal(terminals.state().message, "");
});

test("what a view says of an opening that failed is not said of the next one", async () => {
  const early = [{ type: "ended", code: "terminal_ended", closed: false }];
  const { terminals } = rig({ early, refuse: "terminal_limit" });
  terminals.appear(SHELL);
  await settle();
  assert.equal(terminals.state().message, "Too many terminals are open. Close one first.");
});

test("closing a shell brings the project's next shell to the front, opened, and never an agent's terminal", async (context) => {
  context.mock.timers.enable({ apis: ["Date", "setTimeout"] });
  const { terminals, sent, places } = rig();
  terminals.appear({ project: "p1", tab: "agents", handle: "a1", title: "Agent a1" });
  await settle();
  terminals.appear({ project: "p1", tab: "terminals", handle: "shell" });
  await settle();
  const first = terminals.state().selected;
  terminals.open("term:shell:p1");
  await settle();
  terminals.appear(null);
  terminals.appear({ project: "p1", tab: "terminals", handle: "shell" });
  await settle();
  const second = terminals.state().selected;
  assert.notEqual(second, first);
  const before = sent("terminal_open").length;
  context.mock.timers.tick(1_000);
  await terminals.close();
  await settle();
  assert.equal(terminals.state().selected, first);
  assert.deepEqual(sent("terminal_open").slice(before).map((args) => args.target), [{ kind: "open", terminal: first }], "its view was closed, so it opens again");
  assert.equal(places(sent("terminal_open").length).at(-1).covered, false);
  context.mock.timers.tick(1_000);
  await terminals.close();
  await settle();
  assert.equal(terminals.state().selected, null, "the agent's terminal stays where it is");
  assert.deepEqual(sent("terminal_close").map((args) => args.terminal), [second, first]);
});

test("after the last shell closed none opens by itself, and the owner who comes back to the tab gets a new one", async () => {
  const { terminals, sent } = rig();
  const tab = { project: "p1", tab: "terminals", handle: "shell" };
  terminals.appear(tab);
  await settle();
  await terminals.close();
  terminals.appear(tab);
  await settle();
  assert.deepEqual([terminals.state().items, terminals.state().opening], [[], false]);
  assert.equal(sent("terminal_open").length, 1);
  terminals.appear(null);
  terminals.appear(tab);
  await settle();
  assert.deepEqual(sent("terminal_open").map((args) => args.target), [{ kind: "shell", project: "p1" }, { kind: "shell", project: "p1" }]);
  assert.equal(terminals.state().selected, "shell-2");
});

/** Presses Close twice at once, then twice more within the pause, in a box with two of a project's
 * terminals, and once when the pause is over, which the presses before did not make longer. */
async function closeQuickly(context, place, ids) {
  context.mock.timers.enable({ apis: ["Date", "setTimeout"] });
  const made = rig();
  const { terminals, sent } = made;
  for (const id of ids) {
    terminals.open(id);
    await settle();
  }
  terminals.appear(place);
  await settle();
  const [second, first] = [terminals.state().selected, terminals.state().items.find((item) => item.terminal !== terminals.state().selected).terminal];
  const ended = () => sent("terminal_close").map((args) => args.terminal);
  context.mock.timers.tick(1_000);
  await Promise.all([terminals.close(), terminals.close()]);
  await settle();
  for (const passed of [500, 400]) {
    context.mock.timers.tick(passed);
    assert.equal(terminals.state().rests, true);
    await terminals.close();
  }
  assert.deepEqual(ended(), [second], "only the one the owner saw ends");
  assert.equal(terminals.state().selected, first, "the next is in front and runs on");
  context.mock.timers.tick(100);
  assert.equal(terminals.state().rests, false);
  await terminals.close();
  assert.deepEqual(ended(), [second, first]);
}

test("quick presses on Close in an agent's box end that agent and not the next one", (context) =>
  closeQuickly(context, { project: null, tab: "agents", handle: "" }, ["term:agent:a1", "term:agent:a2"]));

test("quick presses on Close in the Terminals tab end that shell and not the next one", (context) =>
  closeQuickly(context, { project: "p1", tab: "terminals", handle: "shell" }, ["term:shell:p1", "term:shell:p1"]));

test("a terminal that was on its way when Close was pressed is not ended by the same press", async () => {
  const { terminals, sent } = rig();
  terminals.open("term:agent:a1");
  await settle();
  terminals.open("term:agent:a2");
  const pressed = terminals.close();
  await settle();
  await Promise.all([pressed, terminals.close()]);
  assert.deepEqual(sent("terminal_close"), [{ terminal: "a1" }]);
  assert.equal(terminals.state().selected, "a2");
});

test("a terminal the owner opens or picks after a close is closed at once", async (context) => {
  context.mock.timers.enable({ apis: ["Date", "setTimeout"] });
  const { terminals, sent } = rig();
  for (const id of ["term:shell:p1", "term:shell:p1", "term:shell:p1"]) {
    terminals.open(id);
    await settle();
  }
  context.mock.timers.tick(1_000);
  await terminals.close();
  terminals.show("shell-1");
  await terminals.close();
  terminals.show("shell-2");
  await terminals.close();
  terminals.open("term:shell:p1");
  await settle();
  await terminals.close();
  assert.deepEqual(sent("terminal_close").map((args) => args.terminal), ["shell-3", "shell-1", "shell-2", "shell-4"]);
});

/** An opening of an agent's terminal that is answered only once `go` is called, over two shells. */
async function slowAgent() {
  let go = null;
  const answered = new Promise((done) => { go = done; });
  const made = rig({ opens: (target) => (target.kind === "agent" ? answered : null) });
  for (const id of ["term:shell:p1", "term:shell:p1"]) {
    made.terminals.open(id);
    await settle();
  }
  made.terminals.open("term:agent:a1");
  await settle();
  return { ...made, go: async () => { go(); await settle(); await settle(); } };
}

test("a terminal the owner picks stays in front when an older opening ends", async () => {
  const { terminals, sent, go } = await slowAgent();
  terminals.show("shell-1");
  await go();
  assert.equal(terminals.state().selected, "shell-1");
  await terminals.close();
  assert.deepEqual(sent("terminal_close"), [{ terminal: "shell-1" }]);
  assert.ok(terminals.state().items.some((item) => item.terminal === "a1"), "the agent's terminal is listed and runs on");
});

test("a terminal the owner picks again stays in front when an older opening of another ends", async () => {
  const { terminals, go } = await slowAgent();
  terminals.show(terminals.state().selected);
  await go();
  assert.equal(terminals.state().selected, "shell-2");
});

test("a press on Close just after another terminal came to the front by itself ends nothing", async (context) => {
  context.mock.timers.enable({ apis: ["Date", "setTimeout"] });
  const { terminals, sent, go } = await slowAgent();
  context.mock.timers.tick(5_000);
  await go();
  assert.equal(terminals.state().selected, "a1");
  await terminals.close();
  context.mock.timers.tick(900);
  await terminals.close();
  assert.deepEqual(sent("terminal_close"), []);
  context.mock.timers.tick(100);
  await terminals.close();
  assert.deepEqual(sent("terminal_close"), [{ terminal: "a1" }]);
});

test("a shell whose end is not confirmed stays listed until it is closed again, an agent's does not", async (context) => {
  context.mock.timers.enable({ apis: ["Date", "setTimeout"] });
  const { terminals, sent } = rig({ closes: ["agents_stop_unconfirmed", "agents_stop_unconfirmed"] });
  terminals.open("term:agent:a1");
  await settle();
  await terminals.close();
  assert.deepEqual(terminals.state().items, []);
  context.mock.timers.tick(1_000);
  terminals.open("term:shell:p1");
  await settle();
  await terminals.close();
  assert.deepEqual(terminals.state().items.map((item) => item.terminal), ["shell-2"]);
  assert.match(terminals.state().message, /until you close it again/u);
  context.mock.timers.tick(1_000);
  await terminals.close();
  assert.deepEqual(terminals.state().items, []);
  assert.deepEqual(sent("terminal_close").map((args) => args.terminal), ["a1", "shell-2", "shell-2"]);
});

const UNCONFIRMED = "agents_stop_unconfirmed";
const TOLD = /^This terminal has ended\. [^]*until you close it again/u;

/** Two shells of a project in its Terminals tab, the one in front closed with its end unconfirmed, or
 * with what `answer` gives. Output: the rig, with what was closed and a pause that passes. */
async function unconfirmed(context, answer = UNCONFIRMED) {
  context.mock.timers.enable({ apis: ["Date", "setTimeout"] });
  const made = rig({ closes: [answer] });
  const { terminals, sent } = made;
  terminals.appear(SHELL);
  await settle();
  terminals.open("term:shell:p1");
  await settle();
  const pass = () => context.mock.timers.tick(1_000);
  pass();
  const pressed = terminals.close();
  await settle();
  return { ...made, pressed, pass, closed: () => sent("terminal_close").map((args) => args.terminal) };
}

test("a shell whose end is not confirmed stays in front of the next one, and the next Close is its own", async (context) => {
  const { terminals, closed, pass } = await unconfirmed(context);
  const { selected, message, fix } = terminals.state();
  assert.deepEqual([selected, fix], ["shell-2", null]);
  assert.match(message, TOLD);
  await terminals.close();
  assert.deepEqual(closed(), ["shell-2"], "the words are read before a press counts");
  pass();
  await terminals.close();
  assert.deepEqual(closed(), ["shell-2", "shell-2"]);
  assert.deepEqual([terminals.state().selected, terminals.state().message], ["shell-1", ""]);
});

test("whatever comes after an unconfirmed end, its words and its Close stay with that shell", async (context) => {
  const ways = {
    "a pick": ({ terminals }) => terminals.show("shell-1"),
    "a new shell": ({ terminals }) => terminals.open("term:shell:p1"),
    "an agent's tab": ({ terminals }) => terminals.appear({ project: "p1", tab: "agents", handle: "a1", title: "Agent a1" }),
    "another shell ends": ({ channels }) => channels[0].onmessage({ type: "ended", code: "terminal_ended", closed: false }),
    "its own view ends late": ({ channels }) => channels[1].onmessage({ type: "ended", code: "terminal_ended", closed: true }),
    "the tab left and opened again": ({ terminals }) => {
      terminals.appear(null);
      terminals.appear(SHELL);
    },
  };
  for (const [name, happens] of Object.entries(ways)) {
    const made = await unconfirmed(context);
    const { terminals, sent, closed, pass } = made;
    happens(made);
    await settle();
    pass();
    const { selected, message } = terminals.state();
    assert.equal(TOLD.test(message), selected === "shell-2", `${name}: ${selected} says ${message}`);
    terminals.appear(SHELL);
    terminals.show("shell-2");
    await settle();
    assert.match(terminals.state().message, TOLD, name);
    await terminals.close();
    assert.deepEqual(closed(), ["shell-2", "shell-2"], name);
    assert.ok(sent("terminal_open").every(({ target }) => target.terminal !== "shell-2"), `${name}: it is not opened again`);
    assert.ok(terminals.state().items.some((item) => item.terminal === "shell-1"), name);
    context.mock.timers.reset();
  }
});

test("a shell that is still ending holds no Close of another one, and its answer moves no front the owner chose", async (context) => {
  let answer = null;
  const { terminals, closed, pressed } = await unconfirmed(context, new Promise((done) => { answer = done; }));
  assert.deepEqual([terminals.state().selected, terminals.state().rests], ["shell-2", true]);
  await terminals.close();
  assert.deepEqual(closed(), ["shell-2"]);
  terminals.show("shell-1");
  assert.equal(terminals.state().rests, false);
  answer(UNCONFIRMED);
  await pressed;
  assert.deepEqual([terminals.state().selected, terminals.state().message], ["shell-1", ""]);
  await terminals.close();
  assert.deepEqual(closed(), ["shell-2", "shell-1"]);
});

test("a shell that ends after its page was left opens no other one on the next page", async (context) => {
  let answer = null;
  const { terminals, sent, pressed } = await unconfirmed(context, new Promise((done) => { answer = done; }));
  const before = sent("terminal_open").length;
  terminals.appear(null);
  answer(null);
  await pressed;
  terminals.appear({ project: "p2", tab: "agents", handle: "a7", title: "Agent a7" });
  await settle();
  assert.deepEqual(sent("terminal_open").slice(before).map(({ target }) => target.kind), ["attach"]);
  assert.equal(terminals.state().selected, "a7");
});

test("a shell found gone while its tab opens it again comes to the front with its words", async () => {
  const listed = [];
  let answer = null;
  const { terminals, sent } = rig({ listed, opens: ({ kind }) => (kind === "open" ? new Promise((_, fail) => { answer = fail; }) : null) });
  terminals.appear(SHELL);
  await settle();
  terminals.appear(null);
  listed.push({ terminal: "shell-1", title: "Shell", project: "p1", shell: true, unended: true });
  terminals.appear(SHELL);
  await settle();
  answer("terminal_unknown");
  await settle();
  assert.equal(sent("terminal_open").length, 2);
  assert.equal(terminals.state().selected, "shell-1");
  assert.match(terminals.state().message, TOLD);
});

test("a shell the app lists as not confirmed ended says so when it is picked, and is closed without being opened", async () => {
  const left = { terminal: "shell-9", title: "Shell", project: "p1", shell: true, unended: true };
  const { terminals, sent } = rig({ listed: [left] });
  terminals.appear(SHELL);
  await settle();
  assert.equal(terminals.state().selected, "shell-1", "the tab opens a shell that runs");
  terminals.show("shell-9");
  await settle();
  assert.match(terminals.state().message, TOLD);
  assert.equal(sent("terminal_open").length, 1);
  await terminals.close();
  assert.deepEqual(sent("terminal_close"), [{ terminal: "shell-9" }]);
});

test("a shell that did not open says so beside the words of one whose end is not confirmed", async (context) => {
  const made = await unconfirmed(context);
  made.refuse("terminal_limit");
  made.terminals.open("term:shell:p1");
  await settle();
  const { selected, message } = made.terminals.state();
  assert.equal(selected, "shell-2");
  assert.match(message, TOLD);
  assert.match(message, / Too many terminals are open\. Close one first\.$/u);
});

for (const [how, answered] of [["opens", () => null], ["is refused", () => { throw "terminal_unknown"; }]]) {
  for (const picks of [1, 2]) {
    test(`a terminal picked ${picks} times and closed before its view ${how} leaves no box that opens`, async () => {
      const listed = [{ terminal: "shell-9", title: "Shell", project: "p1", shell: true }];
      let answer = null;
      const { terminals, drawn, sent } = rig({ listed, opens: () => new Promise((done) => { answer = done; }).then(answered) });
      await terminals.list();
      for (let pick = 0; pick < picks; pick += 1) terminals.show("shell-9");
      await settle();
      assert.equal(drawn().opening, true);
      await terminals.close();
      answer();
      await settle();
      assert.equal(sent("terminal_open").length, 1);
      assert.deepEqual(drawn().items, []);
      assert.equal(drawn().opening, false);
      await terminals.moved();
      assert.equal(sent("terminal_open").length, 1);
      assert.equal(drawn().message, "");
    });
  }
}
