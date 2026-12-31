import assert from "node:assert/strict";
import { execFileSync } from "node:child_process";
import { copyFileSync, existsSync, mkdirSync, readFileSync, writeFileSync } from "node:fs";
import { join, resolve } from "node:path";
import { agree, dispose, home, keepOffGitHub, offer, passProfile, run, settled, start, until } from "./harness.mjs";
import { addClaudeAccount, assertSealed, closeNetwork, standIn } from "./stand-in.mjs";
import { waitUntil } from "./wait.mjs";

/** Shows in the real app that a terminal whose start takes long opens by itself, for the
 * project's session on the Agents tab and the project shell on the Terminals tab, with the host
 * of a test build holding each start for the named time. It fails at the end with every fault
 * it saw. macOS only, from a logged-in session, with Claude Code installed:
 * `node apps/desktop-shell/test/live/slow-start.mjs <folder for pictures and logs> [seconds]`.
 * Zero seconds is the quick start to compare with. */
const CLAUDE = ["/opt/homebrew/bin/claude", "/usr/local/bin/claude"].find((path) => existsSync(path));
assert.ok(CLAUDE, "Claude Code is not installed here");
offer("claude", CLAUDE);
const CODEX = ["/opt/homebrew/bin/codex", "/usr/local/bin/codex"].find((path) => existsSync(path));
if (CODEX !== undefined) offer("codex", CODEX);
assert.ok(process.argv[2], "name a folder for the pictures and logs");
const shots = resolve(process.argv[2]);
const seconds = Number(process.argv[3] ?? 15);
assert.ok(Number.isInteger(seconds) && seconds >= 0 && seconds <= 100, "whole seconds, at most 100");
const slow = seconds * 1000;
const LIMIT_MS = 2 * slow + 90_000;
const VIEW = "CrazyAgentNativeTerminalView";
const BAD = /host_unanswered|could not open|did not answer|Try again|Start again|Waiting for the app/u;
const state = join(home, "Library/Application Support/CrazyAgent/host");
const hostLog = () => readFileSync(join(state, "host.log"), "utf8");
const load = () => execFileSync("/usr/sbin/sysctl", ["-n", "vm.loadavg"], { encoding: "utf8" }).trim();
const faults = [];
const holds = () => [...shellLog().matchAll(/test_start_held/gu)].length;
const shellLog = () => [join(home, "shell.log"), join(state, "host.log")]
  .filter((path) => existsSync(path)).map((path) => readFileSync(path, "utf8")).join("\n");

let app = null;
const model = await standIn();
try {
  mkdirSync(shots, { recursive: true });
  mkdirSync(join(home, "Projects"));
  writeFileSync(join(home, "answer"), join(home, "Projects"));
  const hold = join(home, "hold");
  app = await start(shots, { CRAZYAGENT_TEST_FOLDER_ANSWER: join(home, "answer"), CRAZYAGENT_TEST_START_HOLD: hold });
  const hash = (to) => app.page(`location.hash = ${JSON.stringify(to)}; return null`);
  const go = async (to) => {
    await hash(to);
    await settled(app);
  };
  const sees = async (words) => (await app.page(`return document.body.innerText`)).includes(words);
  const press = async (name, within, then) => {
    await settled(app);
    await app.tap(name, within);
    await until(`"${then}" after ${name}`, () => sees(then));
  };
  await go("#/home");
  await passProfile(app);
  await press("Choose folder", ".frame-main", "Set up tools");
  await press("Skip for now", ".frame-main", "Add an account");
  await press("New project", ".frame-main", "Create project");
  await until("the name focused", () => app.page(`return document.activeElement?.tagName === "INPUT"`));
  await keepOffGitHub(app);
  await app.send("key", "Test");
  await app.send("key", "\r");
  await until("the folder's sheet", () => sees("Make a new project folder"));
  await press("Confirm", ".ask-panel", "Quick info");
  const project = await app.page(`return /^#\\/project\\/([^/]+)\\//.exec(location.hash)?.[1] ?? null`);
  assert.notEqual(project, null, "a project opened");
  await closeNetwork({ agree, app, go, settled, until }, project);
  await addClaudeAccount({ app, go, press, settled, until }, state, model.url);
  await go(`#/project/${project}/overview`);
  writeFileSync(hold, String(slow));

  const view = async () => (await app.send("views", "")).flatMap((window) => window.views)
    .find((each) => each.class === VIEW && !each.hidden && each.height > 100);
  const started = () => run("ps", ["-ww", "-o", "pid=,command=", "-p", app.pids().join(",")]).split("\n")
    .map((line) => line.trim());
  const agents = () => started().filter((line) => /^\d+ \S*\/claude /u.test(line)).map((line) => Number.parseInt(line, 10));
  const shells = () => started().filter((line) => /^\d+ \/bin\/sh -l$/u.test(line)).map((line) => Number.parseInt(line, 10));
  const fault = async (what) => {
    console.log(`FAULT ${what}\n${await app.text()}`);
    faults.push(what);
    await app.snapshot(`fault-${faults.length}`);
  };
  /** Goes to a page and says how long its words took to show. */
  const visit = async (to, words) => {
    const from = Date.now();
    await hash(to);
    await waitUntil(`"${words}" at ${to}`, () => app.text(), (text) => text.includes(words), LIMIT_MS);
    return Date.now() - from;
  };

  /** Opens a tab whose terminal starts slowly, leaves it and comes back while it does, and
   * holds that one program was started and draws by itself and takes what is typed. */
  const opens = async ({ name, running, listed, away, types, expects }) => {
    const before = holds();
    const from = Date.now();
    console.log(`${name}: pressed, load ${load()}`);
    await app.tap(name, ".frame-body");
    const seen = new Set();
    let drawn = null;
    let left = false;
    const sample = async () => {
      const text = await app.text();
      if (!seen.has(text)) {
        seen.add(text);
        console.log(`${name} at ${Date.now() - from} ms the page says: ${JSON.stringify(text)}`);
        if (BAD.test(text)) await fault(`${name}: the page asks for something or names a failure`);
      }
      if (await app.page(`return document.querySelector(".ask-panel") !== null`)) await fault(`${name}: a sheet is open`);
      drawn = await view() ?? null;
      return drawn;
    };
    const firstWait = Math.min(slow / 4, 3000);
    await waitUntil(`${name}: the page meanwhile`, sample, () => drawn !== null || Date.now() - from >= firstWait, LIMIT_MS);
    if (slow > 0 && drawn === null) {
      await app.snapshot(`${name}-meanwhile`);
      for (const [to, words] of away) console.log(`${name}: ${to} showed "${words}" after ${await visit(to, words)} ms, ${Date.now() - from} ms into the start`);
      console.log(`${name}: back after ${await visit(`#/project/${project}/${name.toLowerCase()}`, name === "Agents" ? "Start agent" : "New shell")} ms, ${Date.now() - from} ms into the start`);
      await app.snapshot(`${name}-back`);
      left = true;
    }
    await waitUntil(`${name}: the terminal drawn by itself`, sample, () => drawn !== null, LIMIT_MS)
      .catch(async (error) => { await fault(`${name}: no terminal: ${error.message.slice(0, 200)}`); });
    if (drawn === null) return;
    console.log(`${name}: drawn ${Date.now() - from} ms after the press, left and came back ${left}, load ${load()}`);
    await waitUntil(`${name}: the program's words`, view, (each) => each !== undefined && expects.test(each.text), LIMIT_MS);
    await settled(app);
    const responder = await app.send("responder", "");
    console.log(`${name}: the keys are with ${responder}`);
    await types();
    console.log(`${name}: typed text on the terminal ${Date.now() - from} ms after the press`);
    const path = join(shots, `${name}-terminal.png`);
    await until("a picture of the terminal", () => app.send("picture", path));
    await app.snapshot(`${name}-drawn`);
    const first = running();
    const settledAt = Date.now() + slow + 5000;
    await waitUntil(`${name}: a late second start`, () => Date.now(), (now) => now >= settledAt, LIMIT_MS);
    const tabs = await app.page(`return document.querySelectorAll(".terminal-tabs button").length`);
    const held = holds() - before;
    console.log(`${name}: programs ${JSON.stringify(running())} (first ${JSON.stringify(first)}), starts held ${held}, tabs ${tabs}, shown ${(await view()) !== undefined}`);
    if (running().length !== 1 || agents().length !== 1 || (slow > 0 && held !== 1) || tabs !== listed) await fault(`${name}: ${running().length} programs, ${held} starts, ${tabs} tabs`);
    if ((await view()) === undefined) await fault(`${name}: the terminal left the page`);
  };
  const typed = (text, pattern) => async () => {
    assert.equal(await app.send("type", text), true, "no terminal view to type in");
    await waitUntil("the typed text", view, (each) => each !== undefined && pattern.test(each.text), LIMIT_MS);
  };

  await opens({
    name: "Agents",
    running: agents,
    listed: 1,
    away: [[`#/project/${project}/overview`, "Quick info"], ["#/settings/pools", "Main pool"]],
    expects: /claude/iu,
    types: typed("zzping", /zzping/u),
  });
  await go(`#/project/${project}/overview`);
  await opens({
    name: "Terminals",
    running: shells,
    listed: 2,
    away: [["#/settings/pools", "Main pool"], [`#/project/${project}/agents`, "Start agent"]],
    expects: /\$/u,
    types: typed("echo typed-$((40+2))\r", /typed-42/u),
  });
  assertSealed(state, model.url);
  if (/host_unanswered/u.test(shellLog())) faults.push("a log names host_unanswered");
  assert.deepEqual(faults, []);
  console.log(`slow start of ${seconds} s passed`);
} catch (error) {
  console.log(app === null ? "no app" : await app.text().catch(() => ""));
  throw error;
} finally {
  for (const [from, name] of [[join(state, "host.log"), "host.log"], [join(home, "shell.log"), "shell.log"]]) {
    if (existsSync(from)) copyFileSync(from, join(shots, name));
  }
  model.close();
  await dispose(app);
}
