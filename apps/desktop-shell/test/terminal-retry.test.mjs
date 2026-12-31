import assert from "node:assert/strict";
import { test } from "node:test";

const { rig } = await import("./terminal-rig.mjs");

const WAITING = "Waiting for the app's service. The terminal opens by itself.";
const STILL = "Still opening the terminal. It appears here by itself.";
const UNSURE = "The app's service did not answer, so this terminal may have started without showing here. It was not tried again, so that nothing starts twice.";
const UNSENT = "terminal_request_unsent";
const UNANSWERED = "terminal_reply_missing";

/** A clock the page reads, moved on a second at a time with one pass after each. */
function clock(context) {
  let time = 1000;
  context.mock.method(Date, "now", () => time);
  return async (page, seconds) => {
    for (let second = 0; second < seconds; second += 1) {
      time += 1000;
      await page.pass(1);
    }
  };
}

/** An `answer` that refuses with `code` while `failing` says so. */
const failing = (code, still) => {
  let asked = 0;
  return (made) => {
    asked += 1;
    if (still(asked)) throw code;
    return made;
  };
};

test("an opening that was not sent is tried again by itself with growing pauses, and no button", async (context) => {
  const wait = clock(context);
  const page = rig({ answer: failing(UNSENT, (asked) => asked <= 3) });
  page.show("session");
  await page.pass(2);
  assert.equal(page.status(), WAITING);
  assert.equal(page.screen().hidden, false, "the box keeps its place");
  assert.deepEqual(page.fix(), []);
  const writes = page.written();
  const at = [];
  for (let second = 1; second <= 8; second += 1) {
    await wait(page, 1);
    if (page.targets().length > at.length + 1) at.push(second);
  }
  assert.deepEqual(at, [1, 3, 7]);
  assert.equal(page.status(), "");
  assert.deepEqual(writes, [""], "the waiting line is not written again at a retry");
  assert.equal(page.asked("focus").length, 1);
});

test("the pause between tries stops growing at half a minute", async (context) => {
  const wait = clock(context);
  const page = rig({ answer: failing(UNSENT, () => true) });
  page.show("session");
  await page.pass(2);
  await wait(page, 60);
  assert.equal(page.targets().length, 6, "after 1, 2, 4, 8 and 16 s");
  await wait(page, 1);
  assert.equal(page.targets().length, 7, "then every 30 s");
});

test("an opening with no reply is tried again only where a second one starts nothing", async (context) => {
  const wait = clock(context);
  for (const handle of ["session", "ag-7"]) {
    const page = rig({ answer: failing(UNANSWERED, (asked) => asked === 1) });
    page.show(handle);
    await page.pass(2);
    assert.equal(page.status(), WAITING, handle);
    await wait(page, 2);
    assert.equal(page.targets().length, 2, handle);
    assert.equal(page.status(), "", handle);
  }
  const shell = rig({ hash: "#/project/p1/terminals", answer: failing(UNANSWERED, () => true) });
  shell.show("shell", "terminals-ui");
  await shell.pass(2);
  await wait(shell, 90);
  assert.equal(shell.targets().length, 1);
  assert.equal(shell.status(), UNSURE);
  assert.deepEqual(shell.fix(), []);
  for (const id of ["term:session:claude:p1", "term:agent:ag-3", "term:shell:p1"]) {
    const page = rig({ answer: failing(UNANSWERED, () => true) });
    page.show("", "agents-ui");
    await page.pass(2);
    page.terminals.open(id);
    await page.pass(2);
    await wait(page, 90);
    assert.equal(page.targets().length, 1, id);
    assert.equal(page.status(), UNSURE, id);
  }
});

test("a session or a shell that was not sent is tried again", async (context) => {
  const wait = clock(context);
  for (const id of ["term:session:claude:p1", "term:agent:ag-3", "term:shell:p1"]) {
    const page = rig({ answer: failing(UNSENT, (asked) => asked === 1) });
    page.show("", "agents-ui");
    await page.pass(2);
    page.terminals.open(id);
    await page.pass(2);
    await wait(page, 2);
    assert.equal(page.targets().length, 2, id);
    assert.deepEqual(page.targets()[1], page.targets()[0], id);
  }
});

test("leaving the place drops its retry", async (context) => {
  const wait = clock(context);
  const page = rig({ answer: failing(UNSENT, (asked) => asked === 1) });
  page.show("session");
  await page.pass(2);
  page.go("#/project/p2/agents");
  page.drop();
  page.show("session");
  await page.pass(2);
  await wait(page, 60);
  assert.deepEqual(page.targets().map((target) => target.project), ["p1", "p2"]);
});

test("a terminal whose connection was lost is closed and opened again by itself", async (context) => {
  const wait = clock(context);
  for (const [handle, plugin, hash] of [["session", "agents-ui", "#/project/p1/agents"], ["shell", "terminals-ui", "#/project/p1/terminals"]]) {
    const page = rig({ hash, answer: failing(UNSENT, (asked) => asked === 2) });
    page.show(handle, plugin);
    await page.pass(2);
    page.channels[0].onmessage({ type: "ended", code: "terminal_connection_lost", closed: false });
    await page.pass(1);
    assert.equal(page.status(), WAITING, handle);
    assert.deepEqual(page.fix(), [], handle);
    assert.deepEqual(page.asked("leave").map((args) => args.view), [1], handle);
    const writes = page.written();
    await wait(page, 1);
    assert.equal(page.targets()[1].kind, "open", handle);
    assert.equal(page.status(), WAITING, handle);
    await wait(page, 2);
    assert.equal(page.targets().length, 3, handle);
    assert.equal(page.status(), "", handle);
    assert.deepEqual(writes, [""], handle);
  }
});

test("a connection lost again and again is tried ever more seldom", async (context) => {
  const wait = clock(context);
  const page = rig();
  page.show("session");
  await page.pass(2);
  const lose = async () => {
    page.channels.at(-1).onmessage({ type: "ended", code: "terminal_connection_lost", closed: false });
    await page.pass(1);
  };
  await lose();
  await wait(page, 1);
  assert.equal(page.targets().length, 2);
  await lose();
  await wait(page, 1);
  assert.equal(page.targets().length, 2, "the second pause is longer");
  await wait(page, 1);
  assert.equal(page.targets().length, 3);
  await wait(page, 60);
  await lose();
  await wait(page, 1);
  assert.equal(page.targets().length, 4, "a connection that held starts over");
});

test("a command that was not sent is tried again and dropped once it is too old", async (context) => {
  const wait = clock(context);
  const page = rig({ hash: "#/project/p1/terminals", answer: failing(UNSENT, () => true) });
  page.show("", "terminals-ui");
  await page.pass(2);
  const said = [];
  const invoked = page.terminals.run("project-ui", "term:run:p1:3:0", {
    ask: async () => ({ approve: true }),
    say: (words) => said.push(words),
    go: () => {},
  });
  assert.equal(invoked, true);
  await page.pass(3);
  assert.equal(page.targets().length, 1);
  await wait(page, 4);
  assert.equal(page.targets().length, 3);
  await wait(page, 20);
  assert.equal(page.status(), "The terminal did not open in time, so nothing ran.");
});

test("a start that takes over a minute says it is still opening, with no button, and is taken", async (context) => {
  const wait = clock(context);
  let answer = null;
  let made = null;
  const page = rig({ answer: (value) => new Promise((done) => { made = value; answer = done; }) });
  page.show("session");
  await page.pass(2);
  assert.equal(page.status(), "Opening the terminal.");
  await wait(page, 59);
  assert.equal(page.status(), "Opening the terminal.");
  await wait(page, 1);
  assert.equal(page.status(), STILL);
  assert.deepEqual(page.fix(), []);
  answer(made);
  await page.pass(2);
  assert.equal(page.status(), "");
  assert.equal(page.targets().length, 1);
  assert.equal(page.asked("focus").length, 1);
});

test("a start that goes on in one project does not hold up another project's terminal", async () => {
  const page = rig({ answer: (made, target) => (target.project === "p1" ? new Promise(() => {}) : made) });
  page.show("session");
  await page.pass(2);
  page.go("#/project/p2/agents");
  page.drop();
  page.show("session");
  await page.pass(3);
  assert.deepEqual(page.targets().map((target) => target.project), ["p1", "p2"]);
});

test("the same start is not asked for twice while it goes on, also after the owner came back", async (context) => {
  const wait = clock(context);
  const answers = [];
  const page = rig({ answer: (made, target) => (target.project === "p1" ? new Promise((done) => answers.push(() => done(made))) : made) });
  const visit = async (project) => {
    page.go(`#/project/${project}/agents`);
    page.drop();
    page.show("session");
    await page.pass(3);
  };
  page.show("session");
  await page.pass(2);
  await visit("p2");
  await visit("p1");
  await wait(page, 61);
  assert.equal(answers.length, 1);
  assert.equal(page.status(), STILL);
  answers[0]();
  await page.pass(3);
  assert.equal(answers.length, 2, "asked again once the first one ended, as its view was for a place left");
});

test("the view of a new opening is placed uncovered before the keyboard is given to it", async () => {
  const page = rig();
  page.show("session");
  await page.pass(3);
  assert.equal(page.sent("terminal_place")[0].covered, false);
  assert.equal(page.asked("focus").length, 1);
});

test("a shell asked for again while its start goes on is that one shell, not a second", async () => {
  const answers = [];
  const page = rig({ answer: (made, target) => (target.kind === "shell" ? new Promise((done) => answers.push(() => done(made))) : made) });
  page.show("shell");
  await page.pass(2);
  page.go("#/settings/pools");
  page.drop();
  await page.pass(2);
  page.go("#/project/p1/terminals");
  page.show("shell");
  await page.pass(3);
  answers[0]();
  await page.pass(4);
  assert.equal(answers.length, 1, "one shell was started");
  assert.deepEqual(page.targets().map((target) => target.kind), ["shell", "open"]);
});

test("an agent attached and its tab pressed at once show that terminal, whichever answers first", async () => {
  for (const order of [[0, 1], [1, 0]]) {
    const live = new Map();
    const answers = [];
    let holding = false;
    const show = (made) => {
      live.set(made.terminal, made.view);
      return made;
    };
    const answer = (made) => (holding ? new Promise((done) => answers.push(() => done(show(made)))) : show(made));
    const page = rig({ answer });
    page.show("ag-1");
    await page.pass(3);
    page.go("#/settings/pools");
    page.drop();
    await page.pass(2);
    holding = true;
    page.go("#/project/p1/agents");
    page.show("ag-1");
    await page.pass(3);
    page.button("Agent ag-1").press();
    await page.pass(3);
    assert.deepEqual(page.targets().map((target) => target.kind), ["attach", "attach", "open"]);
    for (const next of order) {
      answers[next]();
      await page.pass(2);
    }
    const shown = live.get("ag-1");
    const left = page.asked("leave").map((ask) => ask.view);
    assert.ok(!left.includes(shown), `${order}: the view the shell shows was left`);
    assert.equal(page.sent("terminal_place").findLast((place) => place.view === shown)?.covered, false, `${order}`);
    assert.equal(page.asked("focus").at(-1).view, shown, `${order}`);
    assert.deepEqual(page.tabs(), ["Agent ag-1"], `${order}`);
  }
});
