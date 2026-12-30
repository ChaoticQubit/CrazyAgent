import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import test from "node:test";

import { waitUntil } from "../../desktop-shell/test/live/wait.mjs";
import { host, secrets } from "./host.mjs";
import { editor, load } from "./vscode.mjs";

const hex = (text) => Buffer.from(text, "utf8").toString("hex");
const ok = (data = null) => ({ kind: "ok", data });
const refused = (code) => ({ kind: "rejected", code });

/** A shell of the host: what it shows next, and what it was told. */
function shell({ level = "sandboxed" } = {}) {
  const shows = [];
  const asks = [];
  const order = ["sandboxed", "own_branch", "full"];
  let ended = false;
  const answer = ({ name, args }) => {
    if (name === "ide.next") return ok(asks.shift() ?? null);
    if (name === "ide.terminal_open") {
      return order.indexOf(args.level) > order.indexOf(level) ? refused("terminal_level_above") : ok({ terminal: "shell-7" });
    }
    if (name === "ide.terminal_read") {
      const data_hex = shows.shift() ?? "";
      return ok({ data_hex, next: args.from + data_hex.length / 2, dropped: 0, ended: ended && shows.length === 0 });
    }
    return undefined;
  };
  return { shows, asks, answer, end: () => (ended = true) };
}

async function begun(t, answer, access) {
  const peer = await host(t, answer);
  const before = { ...process.env };
  Object.assign(process.env, peer.env, access && { CRAZYAGENT_IDE_ACCESS: access });
  const stand = editor();
  const context = { subscriptions: [], secrets: secrets() };
  t.after(() => {
    for (const { pty } of stand.terminals) pty.close();
    for (const held of context.subscriptions) held.dispose();
    process.env = before;
  });
  load(stand).activate(context);
  const heard = (name) => peer.calls.filter((call) => call.name === name).map(({ args }) => args);
  return { stand, heard };
}

const until = (holds, what) => waitUntil(what, holds, Boolean, 5_000);

test("a terminal shows its shell, takes keys in order and follows its size", async (t) => {
  const one = shell();
  const { stand, heard } = await begun(t, one.answer);
  const euro = hex("\u20ac");
  one.shows.push(hex("$ ") + euro.slice(0, 2), euro.slice(2));
  await stand.commands.get("crazyagent.terminal.sandboxed")();
  const [shown] = stand.terminals;
  assert.equal(shown.name, "Sandboxed");
  assert.equal(shown.revealed, true);
  await until(() => shown.text() === "$ \u20ac", "a character split over two reads");
  assert.deepEqual(heard("ide.terminal_open"), [{ level: "sandboxed", rows: 30, cols: 100 }]);
  for (const key of ["l", "s", "\r"]) shown.pty.handleInput(key);
  shown.pty.setDimensions({ rows: 9, columns: 40 });
  const typed = () => heard("ide.terminal_input").map(({ data_hex }) => data_hex).join("");
  await until(() => typed() === hex("ls\r") && heard("ide.terminal_resize").length === 1, "the keys and the size");
  assert.deepEqual(heard("ide.terminal_resize"), [{ terminal: "shell-7", rows: 9, cols: 40 }]);
  one.end();
  await until(() => shown.closed, "the end of the shell closes the terminal");
});

test("a long paste goes in parts that the host takes", async (t) => {
  const one = shell();
  const { stand, heard } = await begun(t, one.answer);
  await stand.commands.get("crazyagent.terminal.sandboxed")();
  await until(() => heard("ide.terminal_read").length > 0, "a read");
  const paste = "0123456789".repeat(5_000);
  stand.terminals[0].pty.handleInput(paste);
  const parts = () => heard("ide.terminal_input").map(({ data_hex }) => data_hex);
  await until(() => parts().join("") === hex(paste), "the whole paste");
  assert.ok(parts().every((part) => part.length <= 32 * 1024), "a part over the host's limit");
});

test("a level the host refuses says to raise the project's access and closes on a key", async (t) => {
  const { stand, heard } = await begun(t, shell().answer);
  const profile = await stand.profiles.get("crazyagent.full").provideTerminalProfile();
  const shown = stand.open(profile.options);
  await until(() => shown.text().includes("Raise project access"), "the refusal");
  assert.deepEqual(heard("ide.terminal_read"), []);
  shown.pty.handleInput("x");
  assert.equal(shown.closed, true);
});

test("a shell the host could not keep account of says why it is not open", async (t) => {
  for (const [code, says] of [
    ["agents_record_write_failed", "Check that the disk has room"],
    ["agents_stop_unconfirmed", "could not confirm that everything it started has ended"],
  ]) {
    const one = shell();
    const { stand } = await begun(t, (call) => (call.name === "ide.terminal_open" ? refused(code) : one.answer(call)));
    const profile = await stand.profiles.get("crazyagent.sandboxed").provideTerminalProfile();
    const shown = stand.open(profile.options);
    await until(() => shown.text().includes(says), code);
  }
});

test("a shell the host ended says so and what is typed goes nowhere", async (t) => {
  const one = shell();
  let gone = false;
  const answer = (call) => (gone && call.name === "ide.terminal_read" ? refused("terminal_unknown") : one.answer(call));
  const { stand, heard } = await begun(t, answer);
  await stand.commands.get("crazyagent.terminal.sandboxed")();
  const [shown] = stand.terminals;
  await until(() => heard("ide.terminal_read").length > 0, "a read");
  gone = true;
  await until(() => shown.text().includes("CrazyAgent ended this terminal"), "why it ended");
  shown.pty.handleInput("x");
  assert.deepEqual(heard("ide.terminal_input"), []);
});

test("closing a terminal ends its shell", async (t) => {
  const { stand, heard } = await begun(t, shell().answer);
  await stand.commands.get("crazyagent.terminal.sandboxed")();
  await until(() => heard("ide.terminal_read").length > 0, "a read");
  stand.terminals[0].pty.close();
  await until(() => heard("ide.terminal_close").length === 1, "the close");
  assert.deepEqual(heard("ide.terminal_close"), [{ terminal: "shell-7" }]);
});

test("a command's terminal is shown before the host hears it is", async (t) => {
  const one = shell();
  one.asks.push({ ask: 4, kind: "terminal", terminal: "shell-9" });
  const { stand, heard } = await begun(t, one.answer);
  await until(() => heard("ide.answered").length === 1, "the answer");
  assert.deepEqual(heard("ide.answered"), [{ ask: 4, done: true }]);
  assert.equal(stand.terminals[0].name, "Project command");
  assert.deepEqual(heard("ide.terminal_read")[0], { terminal: "shell-9", from: 0 });
  assert.deepEqual(heard("ide.terminal_open"), []);
});

test("a command's terminal the host no longer has is not said to be shown", async (t) => {
  const one = shell();
  one.asks.push({ ask: 5, kind: "terminal", terminal: "shell-9" }, { ask: 6, kind: "terminal", terminal: "../x" });
  const answer = (call) => (call.name === "ide.terminal_read" ? refused("ide_terminal_unknown") : one.answer(call));
  const { heard } = await begun(t, answer);
  await until(() => heard("ide.answered").length === 2, "the answers");
  assert.deepEqual(heard("ide.answered").map(({ done }) => done), [false, false]);
});

test("the menu greys the levels above the project's and names what to do", async (t) => {
  for (const [access, level] of [["own_branch", "own_branch"], ["anything", "sandboxed"], [undefined, "sandboxed"]]) {
    const { stand } = await begun(t, shell().answer, access);
    assert.equal(stand.contexts.get("crazyagent.ideAccess"), level);
    stand.commands.get("crazyagent.terminal.fullAbove")();
    assert.deepEqual(stand.said, [["info", "Raise project access to use this."]]);
    delete process.env.CRAZYAGENT_IDE_ACCESS;
  }
});

test("every command and profile the manifest names is one the extension serves", async (t) => {
  const manifest = JSON.parse(readFileSync(new URL("../package.json", import.meta.url), "utf8")).contributes;
  const { stand } = await begun(t, shell().answer);
  const greyed = manifest.commands.filter(({ enablement }) => enablement === "false").map(({ command }) => command);
  assert.equal(greyed.length, 2);
  for (const { command } of manifest.commands) {
    assert.equal(stand.commands.has(command), !greyed.includes(command), command);
  }
  assert.deepEqual(manifest.terminal.profiles.map(({ id }) => id), [...stand.profiles.keys()]);
});
