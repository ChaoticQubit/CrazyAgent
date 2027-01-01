import assert from "node:assert/strict";
import { execFileSync, spawn } from "node:child_process";
import { mkdirSync, writeFileSync } from "node:fs";
import { join } from "node:path";
import { dispose, home, settled, start, until } from "./harness.mjs";

/** Counts presses in the real app on a throwaway home: 40 on the Pools page while a setting above
 * the button changes every 3 s, which draws the page again and moves the button. Each keeps the
 * button down for 90 ms as a hand does, and is followed from the pointer to the page's program.
 * Every fourth is released while another button is down, so its page gets no pointer up.
 * One that is lost or sent twice fails the run. The host can be made to answer late, as on a
 * loaded machine. macOS only: `node apps/desktop-shell/test/live/presses.mjs
 * [busy processes, at most 8] [ms between changes] [ms each answer is late]`. */
const BUSY_MAX = 8;
const BUSY_MS_MAX = 120_000;
const PRESSES = 40;
const HELD_MS = 90;
const OTHER_EVERY = 4;
const TURN_MS = 6_000;
const busy = Number(process.argv[2] ?? 0);
const every = Number(process.argv[3] ?? 3_000);
assert.ok(Number.isInteger(busy) && busy >= 0 && busy <= BUSY_MAX, `at most ${BUSY_MAX} busy processes`);
const late = Number(process.argv[4] ?? 0);
assert.ok(every >= 100 && late >= 0, "the page rests between changes");

const load = () => execFileSync("/usr/sbin/sysctl", ["-n", "vm.loadavg"], { encoding: "utf8" }).trim();

/** Follows each press in the page: what the pointer hit, what was sent to the page's program and
 * what the program was doing. Turns the live master setting to its other choice every so often. */
const FOLLOW = `
  const trace = window.trace = { log: [], renders: 0, running: new Map() };
  const note = (kind, detail) => trace.log.push({ at: Math.round(performance.now()), kind, detail });
  for (const kind of ["pointerdown", "mousedown", "pointerup", "click"]) {
    document.addEventListener(kind, (event) => {
      const button = event.target.closest?.("button");
      note(kind, { on: button?.innerText.trim() ?? event.target.className, running: [...trace.running.values()].join() });
    }, true);
  }
  const seen = new WeakSet();
  const post = Worker.prototype.postMessage;
  Worker.prototype.postMessage = function (message, ...rest) {
    if (!seen.has(this)) {
      seen.add(this);
      this.addEventListener("message", ({ data }) => {
        if (data.type !== "acted" && data.type !== "rendered") return;
        trace.running.delete(this);
        if (data.type === "rendered") trace.renders += 1;
        note(data.type, null);
      });
    }
    if (message.type === "act" || message.type === "render") {
      trace.running.set(this, message.type);
      note(message.type, message.id ?? null);
    }
    if (message.type === "host_reply" && ${late} > 0) setTimeout(() => post.call(this, message, ...rest), ${late});
    else post.call(this, message, ...rest);
  };
  const save = () => window.__TAURI__.core.invoke("host_call", {
    plugin: "models-ui", phase: "act", capability: "model.set_live_master", input: { choice: (trace.moved = !trace.moved) ? "move_when_idle" : "keep" }, page: 0,
  }).then((answer) => { trace.saved = answer; }, (error) => { trace.saved = String(error); });
  setInterval(save, ${every});
  return null`;

let app = null;
let burning = [];
try {
  mkdirSync(join(home, "Projects"));
  writeFileSync(join(home, "answer"), join(home, "Projects"));
  app = await start(null, { CRAZYAGENT_TEST_FOLDER_ANSWER: join(home, "answer") });
  await app.page(`location.hash = "#/settings/pools"; return null`);
  await app.shows("New pool");
  await settled(app);
  await app.page(FOLLOW);
  burning = Array.from({ length: busy }, () => spawn("/usr/bin/yes", [], { stdio: "ignore", timeout: BUSY_MS_MAX }));
  const buttons = () => app.page(`return [...document.querySelectorAll(".frame-main button")].map((each) => each.innerText.trim())`);
  const lost = [];
  const times = [];
  let twice = 0;
  let missed = 0;
  const began = Date.now();
  for (let at = 0; at < PRESSES; at += 1) {
    const next = Date.now() + 400 + (at * 137) % 900;
    await until("the time between two presses", () => Date.now() >= next);
    const label = (await buttons()).includes("Cancel") ? "Cancel" : "New pool";
    const wanted = label === "Cancel" ? "New pool" : "Cancel";
    await app.page(`trace.log.length = 0; return null`);
    await app.tap(label, ".frame-main", HELD_MS, at % OTHER_EVERY === 0 ? "other" : "");
    const deadline = Date.now() + TURN_MS;
    const ended = await until("the press to show, or its time to pass", async () =>
      (await buttons()).includes(wanted) ? "turned" : Date.now() >= deadline && "late");
    const turned = ended === "turned";
    const log = await app.page(`return trace.log`);
    if (log.find(({ kind }) => kind === "mousedown")?.detail.on !== label) {
      missed += 1;
      assert.ok(missed < PRESSES, "the driver finds the button");
      at -= 1;
      continue;
    }
    if (log.filter(({ kind }) => kind === "act").length > 1) twice += 1;
    if (turned) times.push(log.findLast(({ kind }) => kind === "rendered").at - log.find(({ kind }) => kind === "mousedown").at);
    else lost.push({ at, label, log: log.slice(0, 9) });
  }
  const seconds = Math.round((Date.now() - began) / 1000);
  times.sort((one, two) => one - two);
  const { renders, saved } = await app.page(`return { renders: trace.renders, saved: trace.saved }`);
  for (const each of lost) console.log("lost", JSON.stringify(each));
  console.log(`landed ${PRESSES - lost.length} of ${PRESSES}, sent twice ${twice}, ${renders} draws, median ${times[times.length >> 1]} ms, slowest ${times.at(-1)} ms, ${busy} busy, ${seconds} s, ${missed} aimed beside a button that had moved, load ${load()}`);
  assert.deepEqual(saved?.reply, { ok: null }, "the setting was saved");
  assert.ok(renders > PRESSES, "the page drew by itself");
  assert.deepEqual([lost.length, twice], [0, 0], "every press lands once");
} finally {
  for (const each of burning) each.kill();
  await dispose(app);
}
