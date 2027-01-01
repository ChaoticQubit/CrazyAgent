import assert from "node:assert/strict";
import { execFileSync } from "node:child_process";
import { existsSync, mkdirSync, writeFileSync } from "node:fs";
import { join } from "node:path";
import { setTimeout as pause } from "node:timers/promises";
import { addClaudeAccount, hands, standIn } from "../stand-in.mjs";
import { agree, passProfile, settled, until } from "../steps.mjs";
import { button, click, coloured, copy, differs, key, move, picture, plug, screen, sway, type, unplug } from "./desk.mjs";
import { close, home, installStandIn, kept, logged, processes, start, state } from "./harness.mjs";
import { holding } from "./record.mjs";

/** The whole way of a person through the installed app on Linux, from the first start to the last
 * process gone, with a stand-in for the harness and for its model. Each step is tried even when
 * one before it failed; a failed one leaves a picture, the page's words, the accessibility tree
 * and the host's log. `desk.sh <x11|sway> <folder> node app.mjs`. */
const BAND = { red: [220, 40, 40], blue: [30, 80, 220] };
const MENU_NEAR = 16;
const LEAST = 2_000;
const MENU_ENTRIES = 4;
const PASTE = 2;
const TASK = "count the files";
const TYPED = "hello from the keys";
const PASTED = "a word from the clipboard";
const said = (words) => [...words].reverse().join("").toUpperCase();

const results = [];
let app = null;
let project = null;

/** Tries one step, keeps a picture of its end and, when it failed, all that tells why. Inputs: its
 * name, which names its files, and its work. */
async function step(name, work) {
  const from = Date.now();
  const file = `${String(results.length + 1).padStart(2, "0")}-${name.replaceAll(" ", "-")}`;
  let failed = null;
  try {
    await work();
  } catch (error) {
    failed = error;
  }
  const took = ((Date.now() - from) / 1000).toFixed(1);
  results.push({ name, failed: failed === null ? null : String(failed.message).split("\n")[0], took, file });
  console.log(`${failed === null ? "ok  " : "FAIL"} ${name} (${took} s)`);
  try {
    picture(join(kept, `${file}${failed === null ? "" : "-failed"}.png`));
  } catch (error) {
    console.error(`no picture of ${name}: ${error.message}`);
  }
  if (failed === null) return;
  console.error(failed.stack);
  const told = [];
  for (const [what, read] of [
    ["page", async () => `${await app.page("return location.hash")}\n${await app.page("return document.body.innerText")}`],
    ["place", async () => JSON.stringify([await app.place(), app.windows()])],
    ["accessibility tree", async () => { const { tree, terminals } = await app.reader().ask("find"); return `${JSON.stringify(terminals, null, 1)}\n${tree.join("\n")}`; }],
    ["processes", async () => processes().map(({ pid, name: program }) => `${pid} ${program}`).join("\n")],
    ["host log", async () => logged()],
  ]) told.push(`== ${what}\n${await read().catch((error) => `not read: ${error.message}`)}\n`);
  writeFileSync(join(kept, `${file}-failed.txt`), told.join("\n"));
}

const git = (folder, ...words) => execFileSync("/usr/bin/git", ["-C", folder, "-c", "init.defaultBranch=main", ...words], {
  env: { HOME: home, PATH: "/usr/bin:/bin", GIT_AUTHOR_NAME: "Made Up", GIT_AUTHOR_EMAIL: "made@up.invalid", GIT_COMMITTER_NAME: "Made Up", GIT_COMMITTER_EMAIL: "made@up.invalid" },
});

const agreeIfAsked = async () => {
  await settled(app);
  if (await app.page(`return document.querySelector(".ask-panel") !== null`)) await agree(app);
};
const connected = () => until("the page connected", () => app.page(`return document.body.innerHTML.includes("Background service running")`));
const buttons = async () => JSON.parse(await app.page(`return JSON.stringify([...document.querySelectorAll(".frame-main :is(button, a)")].map((each) => each.innerText.trim()).filter(Boolean))`));

/** The box on the screen that the page leaves for the terminal. */
async function box() {
  const at = JSON.parse(await until("the terminal's box", () => app.page(`
    const found = document.querySelector("section.terminal-box .terminal-screen");
    if (found === null) return null;
    const { left, top, width, height } = found.getBoundingClientRect();
    return JSON.stringify([left, top, width, height])`)));
  return [...await app.onScreen(at), at[2], at[3]];
}

/** The stand-in's band as the screen shows it, wholly inside the terminal's box. Output: the name of
 * its colour. */
async function band() {
  const [left, top, width, height] = await box();
  return until("the stand-in's band on the screen", () => {
    const shot = screen();
    for (const [name, rgb] of Object.entries(BAND)) {
      const found = coloured(shot, [0, 0, shot.width, shot.height], rgb);
      if (found === null || found.count < LEAST) continue;
      const inside = coloured(shot, [left, top, width, height], rgb)?.count ?? 0;
      assert.ok(found.count - inside < LEAST / 10, `the terminal is drawn over its box: ${JSON.stringify({ found, inside, box: [left, top, width, height] })}`);
      return name;
    }
    return null;
  });
}

/** Presses in the terminal, as a person does before typing there. */
async function intoTerminal() {
  const [left, top, width, height] = await box();
  await click([left + width / 2, top + height - 30]);
  await pause(300);
}

/** Right-presses a point of the screen. Output: the box that changed, which is the menu, or null. */
async function rightPress(at) {
  move(at);
  await pause(400);
  const before = screen();
  button(3, true);
  await pause(60);
  button(3, false);
  await pause(900);
  const changed = differs(before, screen());
  return changed === null || changed.count < LEAST ? null : changed;
}

/** Opens the terminal's menu at a point of its box and holds that its corner is there. Input: the
 * picture's name. Output: the menu's box. */
async function menu(name) {
  await intoTerminal();
  const [left, top] = await box();
  const at = [left + 60, top + 40];
  const opened = await rightPress(at);
  picture(join(kept, `${name}.png`));
  assert.ok(opened, "a right press on the terminal opens a menu");
  const off = [opened.left - at[0], opened.top - at[1]].map(Math.round);
  console.log(`${name}: pressed at ${at.map(Math.round)}, the menu is ${off} from there, ${opened.width}x${opened.height}`);
  assert.ok(off.every((side) => Math.abs(side) <= MENU_NEAR), `the menu opens where it was asked for, not ${off} from there`);
  return opened;
}

/** Writes the task in the page's own form and starts an agent on it. Input: the task. */
async function startAgent(task) {
  await hands({ app, settled, until }).click(`document.querySelector(".frame-main textarea:not(.terminal-box *)")`);
  key("a", "ctrl");
  type(task);
  await settled(app);
  await app.tap("Start agent", ".frame-main");
}

/** Sets the Linux call supervisor on the settings page. Input: "On (recommended)" or "Off". */
async function supervise(choice) {
  await app.go("#/settings/sandbox");
  await hands({ app, settled, until }).click(`[...document.querySelectorAll(".frame-main [role=radio]")].filter((each) => each.innerText === ${JSON.stringify(choice)})[0]`);
  await app.tap("Save changes", ".frame-main");
  await agreeIfAsked();
  await app.shows("Sandbox setting saved.");
}

const model = await standIn();
await plug();
installStandIn();
mkdirSync(join(home, "Projects"));
const folder = join(home, "code/first");
mkdirSync(folder, { recursive: true });
writeFileSync(join(folder, "notes.txt"), "a file\n");
git(folder, "init", "-q");
git(folder, "add", "notes.txt");
git(folder, "commit", "-qm", "start");

await step("the window opens and its page is connected", async () => {
  app = await start({ messages: true });
  await connected();
});
await step("the first questions, the projects folder in the system's window", async () => {
  await app.go("#/home");
  await passProfile(app);
  await app.tap("Choose folder", ".frame-main");
  await app.pickFolder(join(home, "Projects"));
  await app.shows("Set up tools");
  await app.press("Skip for now", ".frame-main", "Add an account");
});
await step("a project is made from a folder", async () => {
  await app.go("#/home");
  await app.press("Add an existing folder", ".frame-main", "Use where it is");
  await app.tap("Use where it is", ".frame-main");
  await app.pickFolder(folder);
  await agreeIfAsked();
  await app.shows("first is added.");
  await app.press("Open project", ".frame-main", "Quick info");
  project = await app.page(`return /^#\\/project\\/([^/]+)\\//.exec(location.hash)?.[1] ?? null`);
  assert.notEqual(project, null, "a project opened");
});
await step("an account whose key goes into the key store", () =>
  addClaudeAccount({ app, go: app.go, press: app.press, settled, until }, state, model.url));
await step("the project's session opens by itself", async () => {
  await app.go(`#/project/${project}/overview`);
  await app.tap("Agents", ".frame-body");
  await app.terminalSays("stand-in ready");
  await band();
});
await step("real keys in the terminal and their echo on the screen", async () => {
  await intoTerminal();
  const before = await band();
  type("x");
  await until("the band turned by a key", async () => (await band()) !== before);
  type(`${TYPED.slice(1)}`);
  await app.terminalSays(`x${TYPED.slice(1)}`);
  key("Return");
  await app.terminalSays(said(`x${TYPED.slice(1)}`));
});
await step("an agent started from the page, its terminal open by itself", async () => {
  await startAgent(TASK);
  await until("the agent's terminal in front", async () => (await app.page(`return document.querySelector("section.terminal-box")?.getAttribute("aria-label") ?? ""`)) === TASK);
  const shown = await app.terminalSays(said(TASK));
  console.log(`the agent's terminal, as a screen reader hears it:\n${shown.text}`);
  await band();
  await app.shows("Running");
});
await step("the terminal's menu opens at the pointer and its Paste works", async () => {
  copy(PASTED);
  await pause(500);
  await menu("menu-over-terminal");
  key("Escape");
  await pause(400);
  const again = await menu("menu-over-terminal-again");
  await click([again.left + again.width / 2, again.top + ((PASTE + 0.5) * again.height) / MENU_ENTRIES]);
  await app.terminalSays(PASTED);
  await intoTerminal();
  const before = await band();
  type("y");
  await until("a key after the menu", async () => (await band()) !== before);
  key("Return");
  await app.terminalSays(said(`${PASTED}y`));
});
await step("no menu of the web view over the page", async () => {
  await app.go(`#/project/${project}/overview`);
  const at = await app.onScreen((await app.page(`const { left, top, width } = document.querySelector(".frame-main").getBoundingClientRect(); return [left + width / 2, top + 120].join(" ")`)).split(" ").map(Number));
  const opened = await rightPress(at);
  key("Escape");
  assert.equal(opened, null, `a right press on the page changed ${JSON.stringify(opened)}`);
});
await step("the Terminals tab says what does not run here and what does", async () => {
  await app.go(`#/project/${project}/terminals`);
  await app.shows("Project terminals run only on macOS in this version.");
  assert.deepEqual(await buttons(), ["Open Agents"]);
  await app.picture("terminals-tab");
  await app.press("Open Agents", ".frame-main", "Start agent");
});
await step("an access level that does not run here is not offered", async () => {
  await app.go(`#/project/${project}/settings-access`);
  await app.shows("On Linux, agents run Sandboxed in this version.");
  const offered = await app.page(`return [...document.querySelectorAll(".frame-main button.ui-card")].map((each) => each.innerText.trim().split("\\n")[0]).join(", ")`);
  assert.ok(!/Own branch|Full access/u.test(offered), offered);
});
await step("a refused sandbox says why and what to do", async () => {
  await supervise("Off");
  await app.go(`#/project/${project}/agents`);
  await startAgent("this one is refused");
  await app.shows("Open Settings, Sandbox, set Linux call supervisor to On");
  await app.picture("sandbox-refused");
});
await step("the sandbox setting put back", () => supervise("On (recommended)"));
await step("no byte of a terminal in the page's messages", async () => {
  const messages = app.messages();
  const counts = {};
  for (const { way, kind } of messages) counts[`${way} ${kind}`] = (counts[`${way} ${kind}`] ?? 0) + 1;
  console.log(`what passed between the app and its page: ${JSON.stringify(counts)}`);
  for (const way of ["to-page script", "to-page response", "from-page request"]) assert.ok(counts[way] > 0, `the copy of ${way}s is not empty`);
  assert.notDeepEqual(holding(messages, TASK).filter((each) => each.startsWith("from-page")), [], "the page's own task is found on its way in");
  assert.notDeepEqual(holding(messages, TASK).filter((each) => each.startsWith("to-page")), [], "and on its way back");
  assert.notDeepEqual(holding(messages, '"menu"').filter((each) => each.startsWith("to-page")), [], "a word on a terminal's own channel is found");
  for (const secret of ["stand-in ready", "bypass permissions on", `x${TYPED.slice(1)}`, said(`x${TYPED.slice(1)}`), said(TASK), PASTED, said(`${PASTED}y`)]) {
    assert.deepEqual(holding(messages, secret), [], `"${secret}" passed through the page's messages`);
  }
});
await step("the window closes and only the host and its agents stay", async () => {
  await close(app);
  await until("the window's own programs gone", () => !processes().some(({ name }) => /crazyagent-desktop|WebKit/u.test(name)));
  const left = processes().map(({ name }) => name);
  console.log(`still running with no window: ${left.join(", ")}`);
  assert.ok(left.some((name) => name.endsWith("/crazyagent-host")), "the host stays");
  assert.ok(left.some((name) => /perl|claude/u.test(name)), "the agents stay");
});
await step("the window opens again with the terminal still there", async () => {
  app = await start();
  await connected();
  await app.go(`#/project/${project}/agents`);
  await hands({ app, settled, until }).click(`[...document.querySelectorAll(".frame-main .ui-list-row")].find((each) => each.innerText.startsWith(${JSON.stringify(TASK)}))`);
  await app.terminalSays(said(`${PASTED}y`));
  await band();
  await intoTerminal();
  type("again\r");
  await app.terminalSays(said("again"));
});
await step("the menu's place under a title bar the app draws", async () => {
  await close(app);
  app = await start({ env: { GTK_CSD: "1" } });
  await connected();
  const { left, top } = await app.place();
  console.log(`the page begins ${left},${top} into its window`);
  await app.go(`#/project/${project}/agents`);
  await app.terminalSays("stand-in ready");
  await band();
  await menu("menu-under-a-drawn-bar");
  key("Escape");
  assert.ok(sway || top > 20, "this desk shows a bar of the app's own");
});
await step("the agents stop from the page", async () => {
  await app.go(`#/project/${project}/agents`);
  await hands({ app, settled, until }).click(`[...document.querySelectorAll(".frame-main .ui-list-row")].find((each) => each.innerText.startsWith(${JSON.stringify(TASK)}))`);
  await app.terminalSays("stand-in ready");
  await app.tap("Stop", ".frame-main");
  await agreeIfAsked();
  await hands({ app, settled, until }).click(`[...document.querySelectorAll(".frame-main .ui-list-row")].find((each) => each.innerText.startsWith("Interactive session"))`);
  await app.terminalSays("stand-in ready");
  await intoTerminal();
  type("/exit\r");
  await until("no agent running", () => !processes().some(({ name }) => /perl|claude|landlock|bwrap/u.test(name)));
});
await step("the app quits and the host ends, with nothing left", async () => {
  await close(app);
  const host = processes().find(({ name }) => name.endsWith("/crazyagent-host"));
  assert.ok(host, "the host stays until it is told to end");
  process.kill(host.pid);
  await until("every process of the app gone", () => processes().length === 0);
}).finally(() => console.log(`left: ${JSON.stringify(processes())}`));

app?.forget();
model.close();
unplug();
writeFileSync(join(kept, "host.log"), logged());
if (app !== null && existsSync(join(app.drive, "ready")) && !app.ended()) app.shell.kill();
const table = ["| step | result | seconds | picture |", "|---|---|---|---|",
  ...results.map(({ name, failed, took, file }) => `| ${name} | ${failed === null ? "ok" : `FAILED: ${failed.replaceAll("|", "/").slice(0, 300)}`} | ${took} | ${file} |`)];
writeFileSync(join(kept, "steps.md"), `### The app on ${process.env.CA_DESK}\n\n${table.join("\n")}\n`);
process.exit(results.some(({ failed }) => failed !== null) ? 1 : 0);
