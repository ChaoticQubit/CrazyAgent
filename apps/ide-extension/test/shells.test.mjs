import assert from "node:assert/strict";
import { spawn } from "node:child_process";
import { once } from "node:events";
import test from "node:test";

import { editor, load, part } from "./vscode.mjs";

const pid = (value) => ({ processId: Promise.resolve(value) });
const settled = () => new Promise((done) => setImmediate(done));

test("a shell of the editor ends with its window", async (t) => {
  const sleeper = () => {
    const child = spawn("/bin/sleep", ["60"]);
    t.after(() => child.kill());
    return child;
  };
  const [before, later] = [sleeper(), sleeper()];
  const stand = editor();
  stand.shells.shown.push(pid(before.pid));
  const context = { subscriptions: [] };
  load(stand).activate(context);
  stand.shells.opened.fire(pid(later.pid));
  await settled();
  const ended = Promise.all([once(before, "exit"), once(later, "exit")]);
  for (const held of context.subscriptions) held.dispose();
  assert.deepEqual(await ended, [[null, "SIGHUP"], [null, "SIGHUP"]]);
});

test("a shell the window lets go of is ended unless it ended by itself, and never a number that is no process", async () => {
  const stand = editor();
  const told = [];
  const held = part("shells").endShells(stand.vscode.window, (...args) => {
    told.push(args);
    throw new Error("ESRCH");
  });
  const [left, early, over] = [pid(4001), pid(4002), pid(4003)];
  for (const each of [left, early, over, pid(-1), pid(0), pid(1), pid(undefined), pid(4004)]) stand.shells.opened.fire(each);
  stand.shells.closed.fire(early);
  await settled();
  stand.shells.closed.fire(left);
  stand.shells.closed.fire(Object.assign(over, { exitStatus: { code: 0 } }));
  assert.deepEqual(told, [[4002, "SIGHUP"], [4001, "SIGHUP"]]);
  for (const each of [...held, ...held]) each.dispose();
  assert.deepEqual(told.slice(2), [[4004, "SIGHUP"]]);
});
