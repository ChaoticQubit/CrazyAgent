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
  context.mock.timers.enable({ apis: ["Date"] });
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
  context.mock.timers.enable({ apis: ["Date"] });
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

/** Presses Close twice at once, then again and again with less than the pause between, in a box with
 * two of a project's terminals, and once more after the pause. */
async function closeQuickly(context, place, ids) {
  context.mock.timers.enable({ apis: ["Date"] });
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
  await Promise.all([terminals.close(), terminals.close()]);
  await settle();
  for (let press = 0; press < 3; press += 1) {
    context.mock.timers.tick(900);
    await terminals.close();
  }
  assert.deepEqual(ended(), [second], "only the one the owner saw ends");
  assert.equal(terminals.state().selected, first, "the next is in front and runs on");
  context.mock.timers.tick(1_000);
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

test("a terminal the owner opens or picks after a close is closed at once", async () => {
  const { terminals, sent } = rig();
  for (const id of ["term:shell:p1", "term:shell:p1", "term:shell:p1"]) {
    terminals.open(id);
    await settle();
  }
  await terminals.close();
  terminals.show("shell-1");
  await terminals.close();
  terminals.open("term:shell:p1");
  await settle();
  await terminals.close();
  assert.deepEqual(sent("terminal_close").map((args) => args.terminal), ["shell-3", "shell-1", "shell-4"]);
});
