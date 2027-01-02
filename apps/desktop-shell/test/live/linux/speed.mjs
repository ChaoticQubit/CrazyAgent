import assert from "node:assert/strict";
import { spawn } from "node:child_process";
import { readFileSync, writeFileSync } from "node:fs";
import { availableParallelism } from "node:os";
import { join } from "node:path";
import { createInterface } from "node:readline";
import { once } from "node:events";
import { standIn } from "../stand-in.mjs";
import { settled, until } from "../steps.mjs";
import { coloured, picture, screen, sway, type } from "./desk.mjs";
import { close, installStandIn, keepMessages, kept, logged, processes, start } from "./harness.mjs";
import { account, answered, clear, project as projectOf } from "./help.mjs";
import { addAccount, addProject, agreeIfAsked, bandAt, box, connected, firstQuestions, folders, intoTerminal, openAgent, shell, startAgent } from "./way.mjs";

/** How long the installed app takes, on the runner as it is and with every processor kept busy:
 * from its start to a connected page, from Start agent to the first line drawn in the agent's
 * terminal, from New shell to the first line drawn by a project's shell, from a key to its echo on
 * the screen, and how fast it takes output. `eyes.c` presses
 * and sees by one clock. Nothing is copied from the page's messages here. A login shell of this computer
 * must draw the stand-in's red band first, from `/etc/profile.d`, where a shell of a project reads
 * it as the owner's own does. X11 only, as sway tells no
 * program when a pixel changed. `desk.sh x11 <folder> node speed.mjs`. */
const STARTS = 7;
const AGENTS = 7;
const SHELLS = 7;
const KEYS = 150;
const FLOODS = 5;
const LINES = 200_000;
const GREEN = [20, 200, 60];
const RED = [220, 40, 40];
const LONGEST_MS = 60_000;
const ECHO_MS = 5_000;
const LOAD_TICKS = 50;
const NS_IN_MS = 1e6;
assert.equal(sway, false, "the speed run sits at an X11 desk");

const eyes = spawn(join(process.env.CA_TOOLS, "eyes"), [], { stdio: ["pipe", "pipe", "inherit"] });
const replies = createInterface({ input: eyes.stdout })[Symbol.asyncIterator]();

/** Asks `eyes.c` one question. Output: the time from the press to the sight in ms. */
async function saw(question) {
  eyes.stdin.write(`${question}\n`);
  const { done, value } = await replies.next();
  assert.ok(!done, `no answer to ${question}`);
  const [from, to] = value.split(" ").map(Number);
  assert.ok(to > 0, `nothing came after ${question}`);
  return (to - from) / NS_IN_MS;
}

const numbers = [];
const failed = [];
/** Keeps what was measured, in the words of the report. Inputs: what, how the runner was, the
 * readings, their unit and whether more is better. */
function keep(what, load, readings, unit, more = false) {
  const sorted = [...readings].sort((a, b) => a - b);
  const half = sorted.length / 2;
  const median = sorted.length % 2 === 1 ? sorted[Math.floor(half)] : (sorted[half - 1] + sorted[half]) / 2;
  const row = { what, load, count: readings.length, median, slowest: more ? sorted[0] : sorted.at(-1), unit };
  numbers.push(row);
  console.log(JSON.stringify({ ...row, readings: readings.map((each) => Number(each.toFixed(2))) }));
}

/** How long a process has worked, in the kernel's hundredths of a second. Input: its id. */
const worked = (pid) => Number(readFileSync(`/proc/${pid}/stat`, "utf8").split(") ").at(-1).split(" ")[11]);

/** Keeps every processor busy while the work runs. Input: the work. */
async function busy(work) {
  const loads = Array.from({ length: availableParallelism() }, () => spawn("/bin/sh", ["-c", "while :; do :; done"], { stdio: "ignore" }));
  try {
    await until("every load at work", () => loads.every(({ pid }) => worked(pid) >= LOAD_TICKS));
    return await work();
  } finally {
    const over = loads.map((each) => once(each, "exit"));
    for (const each of loads) each.kill("SIGKILL");
    await Promise.all(over);
  }
}

/** Does one measurement on the quiet runner and then on the busy one; one that fails is told and
 * the next goes on. Inputs: its name and the work, given how the runner is. */
async function both(name, work) {
  for (const load of ["quiet", "busy"]) {
    try {
      await (load === "quiet" ? work(load) : busy(() => work(load)));
    } catch (error) {
      failed.push(`${name}, ${load}`);
      console.error(`FAIL ${name}, ${load}\n${error.stack}`);
      try {
        picture(join(kept, `failed-${name}-${load}.png`));
        console.error(`the terminal in front: ${JSON.stringify({ box: await box(app), ...(await app.terminal()) })}`);
      } catch (unseen) {
        console.error(`nothing more was seen: ${unseen.message}`);
      }
    }
  }
}

const host = () => processes().find(({ name }) => name.endsWith("/crazyagent-host"));

/** Starts the app with no host running and waits for its page. Output: the app and the ms from the
 * start of its program until the page said it is connected. Input: as `start`'s. */
async function fromNothing(how) {
  const left = host();
  if (left !== undefined) {
    process.kill(left.pid);
    await until("the host ended", () => host() === undefined);
  }
  const app = await start(how);
  while (!await app.page(`return document.body.innerHTML.includes("Background service running")`)) {
    assert.ok(process.hrtime.bigint() - app.began < 60_000_000_000n, "the page connected");
  }
  return { app, ms: Number(process.hrtime.bigint() - app.began) / NS_IN_MS };
}

const model = await standIn();
installStandIn();
const folder = folders();
let app = null;
let project = null;
/** Makes one thing that the measurements need on the page and, when that fails, through the host
 * itself. Inputs: what it is, the page's way and the host's. */
async function given(what, onPage, byHost) {
  try {
    await onPage();
  } catch (error) {
    failed.push(`set-up, ${what}`);
    console.error(`FAIL set-up, ${what}, made by the host instead\n${error.stack}`);
    picture(join(kept, `set-up-${what}-failed.png`));
    keepMessages(app);
    await clear(app);
    byHost();
  }
}
try {
  app = (await fromNothing({ messages: true })).app;
  await given("questions", () => firstQuestions(app), answered);
  await given("project", async () => { project = await addProject(app, folder); }, () => { project = projectOf(folder, "first").id; });
  await given("account", () => addAccount(app, model.url), () => account(model.url));
} catch (error) {
  picture(join(kept, "set-up-failed.png"));
  writeFileSync(join(kept, "host.log"), logged());
  console.error(error.stack);
  process.exit(1);
}
await close(app);
app = null;

await both("start", async (load) => {
  const readings = [];
  for (let each = 0; each < STARTS; each += 1) {
    const { app: started, ms } = await fromNothing();
    readings.push(ms);
    await close(started);
  }
  keep("start to a connected page", load, readings, "ms");
});

app = await start();
await connected(app);
await app.go(`#/project/${project}/agents`);
await app.terminalSays("stand-in ready");

/** Types a line into the terminal in front and waits until its answer is heard. */
async function submit(line, answer) {
  await intoTerminal(app);
  type(`${line}\r`);
  await app.terminalSays(answer);
}

await both("key", async (load) => {
  await submit("begin", "NIGEB");
  const { at: [x, y] } = await bandAt(app);
  const readings = [];
  for (let each = 0; each < KEYS; each += 1) {
    readings.push(await saw(`key ${"abcdefgh"[each % 8]} ${x} ${y} ${ECHO_MS}`));
  }
  keep("a key to its echo on the screen", load, readings, "ms");
  await submit("", "said: ");
});

await both("output", async (load) => {
  const line = "the quick brown fox jumps over the lazy dog 0123456789 ";
  const megabytes = Array.from({ length: LINES }, (_, at) => String(at + 1).length + line.length + 3).reduce((sum, each) => sum + each, 0) / 1e6;
  const readings = [];
  for (let each = 0; each < FLOODS; each += 1) {
    await submit("plain", "NIALP");
    const { at: [x, y] } = await bandAt(app);
    type(`flood ${LINES}`);
    await app.terminalSays(`flood ${LINES}`);
    readings.push(megabytes / (await saw(`enter ${x} ${y} ${GREEN.join(" ")} ${LONGEST_MS}`) / 1000));
  }
  keep(`output of ${LINES} lines, ${megabytes.toFixed(1)} MB, until drawn`, load, readings, "MB/s", true);
});

/** Where a button of the page is on the screen. Input: its label. */
async function buttonAt(label) {
  const at = await until(label, () => app.page(`
    const found = [...document.querySelectorAll(".frame-main button")].find((one) => one.innerText.trim() === ${JSON.stringify(label)} && !one.disabled);
    if (found === undefined) return null;
    found.scrollIntoView({ block: "center" });
    const { left, top, width, height } = found.getBoundingClientRect();
    return [left + width / 2, top + height / 2]`));
  return (await app.onScreen(at)).map(Math.round);
}

await both("agent", async (load) => {
  const readings = [];
  for (let each = 0; each < AGENTS; each += 1) {
    await openAgent(app, "Interactive session");
    await until("the session in front", async () => (await app.page(`return document.querySelector("section.terminal-box")?.getAttribute("aria-label")`)) === "Interactive session");
    await submit("flood 1", "1 DOOLF");
    const { name, at: [x, y] } = await bandAt(app);
    assert.equal(name, "green", "the session's band is not the new agent's");
    const task = `time ${load} ${each}`;
    await startAgent(app, task, async () => {
      const [ax, ay] = await buttonAt("Start agent");
      readings.push(await saw(`click ${ax} ${ay} ${x} ${y} ${RED.join(" ")} ${LONGEST_MS}`));
    });
    await app.terminalSays(task.toUpperCase().split("").reverse().join(""));
    await settled(app);
    await app.tap("Stop", ".frame-main");
    await agreeIfAsked(app);
    await until("the agent stopped", async () => !(await app.page(`return [...document.querySelectorAll(".frame-main button")].some((one) => one.innerText.trim() === "Stop")`)));
  }
  keep("Start agent to the first line drawn", load, readings, "ms");
}).finally(() => box(app).then((at) => console.log(`the terminal is ${at.slice(2).map(Math.round).join("x")} points`)).catch(() => {}));

await both("shell", async (load) => {
  await shell(app, project);
  await intoTerminal(app);
  type("clear\r");
  await until("no band of the first shell", async () => coloured(screen(), await box(app), RED) === null);
  await app.tap("New shell", ".frame-main");
  const { at: [x, y] } = await bandAt(app);
  await app.tap("Close terminal", ".frame-main");
  const readings = [];
  for (let each = 0; each < SHELLS; each += 1) {
    await until("no band of the shell before", async () => coloured(screen(), await box(app), RED) === null);
    const [ax, ay] = await buttonAt("New shell");
    readings.push(await saw(`click ${ax} ${ay} ${x} ${y} ${RED.join(" ")} ${LONGEST_MS}`));
    await app.terminalSays("$");
    await app.tap("Close terminal", ".frame-main");
  }
  keep("New shell to its first line drawn", load, readings, "ms");
  await app.tap("Close terminal", ".frame-main");
});

writeFileSync(join(kept, "speed.json"), JSON.stringify({ numbers, failed }, null, 1));
writeFileSync(join(kept, "host.log"), logged());
writeFileSync(join(kept, "speed.md"), `### Speed, X11, no graphics processor, ${availableParallelism()} processors\n\n| what | runner | readings | median | slowest |\n|---|---|---|---|---|\n${numbers
  .map(({ what, load, count, median, slowest, unit }) => `| ${what} | ${load} | ${count} | ${median.toFixed(1)} ${unit} | ${slowest.toFixed(1)} ${unit} |`).join("\n")}\n${failed.length === 0 ? "" : `\nNot measured: ${failed.join("; ")}\n`}`);
app.forget();
app.shell.kill();
const last = host();
if (last !== undefined) process.kill(last.pid);
eyes.kill();
model.close();
process.exit(failed.length === 0 ? 0 : 1);
