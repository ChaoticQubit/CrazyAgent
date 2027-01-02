import assert from "node:assert/strict";
import { existsSync, mkdirSync, rmSync, writeFileSync } from "node:fs";
import { join } from "node:path";
import { standIn } from "../stand-in.mjs";
import { settled, until } from "../steps.mjs";
import { click, copy, differs, inside, key, move, picture, plug, screen, smaller, still, sway, type, unplug } from "./desk.mjs";
import { close, installStandIn, keepMessages, kept, logged, processes, start } from "./harness.mjs";
import { SESSION, account, agent, answered, ask, clear, front, project as projectOf, supervisor } from "./help.mjs";
import { holding } from "./record.mjs";
import { LEAST, addAccount, addProject, agreeIfAsked, answers, band, box, connected, firstQuestions, folders, intoTerminal, openAgent, pressOn, repository, shell, staged, startAgent } from "./way.mjs";

/** The whole way of a person through the installed app on Linux, from the first start to the last
 * process gone, with a stand-in for the harness and for its model. Each step is tried even when
 * one before it failed: what it needs is then made through the host itself, which its line tells. A
 * failed one leaves a picture, the page's words, the accessibility tree, the host's log and the copy
 * of the page's messages. The bar GTK draws itself is looked at under sway alone: on X11 it draws
 * one only where the window manager knows its frames, and the openbox of this desk does not.
 * `desk.sh <x11|sway> <folder> node app.mjs`. */
const MENU_NEAR = 16;
const MENU_ENTRIES = 4;
const PASTE = 2;
const TASK = "count the files";
const TYPED = "hello from the keys";
const PASTED = "a word from the clipboard";
const SHELL_SAYS = "42-is-said";
const LESS = [240, 200];
const said = (words) => [...words].reverse().join("").toUpperCase();

const results = [];
let app = null;
let project = null;
let before = null;
let seen = { task: false, menu: false };
let worded = false;

/** The app open and connected, and nothing that a failed step left over its page. */
async function open() {
  let made = null;
  if (app !== null && !app.ended()) {
    made = before === null ? null : await clear(app);
    if (!app.ended()) return made;
  }
  app = await start({ messages: true });
  seen = { task: false, menu: false };
  await connected(app);
  return made === null ? "the app started anew" : `${made}; the app started anew`;
}
const ownProject = () => {
  const { id, made } = projectOf(folder, "first");
  project = id;
  return made;
};
const ready = [open, answered];
const withProject = [...ready, ownProject];
const withAccount = [...withProject, () => account(model.url), () => supervisor("on")];
const withAgent = [...withAccount, () => agent(project, TASK)];
/** One agent's terminal in front, a line that a failed step left in it taken back. Input: the agent's
 * name. Output: what does it. */
const inFront = (name) => async () => {
  const made = await front(app, project, name);
  if (before !== null) {
    await intoTerminal(app);
    key("c", "ctrl");
  }
  return made;
};
/** The agent's terminal in front with the pasted words in it. */
async function spoken() {
  const made = await inFront(TASK)();
  if ((await app.terminal())?.text.includes(said(`${PASTED}y`))) return made;
  await intoTerminal(app);
  type(`${PASTED}y\r`);
  await app.terminalSays(said(`${PASTED}y`));
  worded = true;
  return "the words typed into the agent's terminal";
}
/** The project's shell in front, which knows a word by a name of its own. */
const withShell = [...withProject, () => supervisor("on"), async () => {
  await shell(app, project);
  await answers(app, "MINE=mine; echo known-$((1+1))", /known-2/u);
  return "a shell of the project";
}];
/** Starts two programs from the shell in front, one of which leaves its session. */
async function leavePrograms() {
  await answers(app, "sleep 4321 & setsid --fork sleep 4322; echo left-$((1+1))", /left-2/u);
  await until("both programs at work", () => sleeping() === 2);
}
const sleeping = () => processes().filter(({ name }) => name === "sleep").length;
/** The window closed over an agent whose terminal has the pasted words. */
async function closed() {
  if (app?.ended() && worded) return null;
  const made = [];
  for (const need of [...withAgent, spoken]) made.push(await need());
  await close(app);
  return [...made.filter((each) => each !== null), "the window closed"].join("; ");
}

/** Tries one step, keeps a picture of its end and, when it failed, all that tells why. Inputs: its
 * name, which names its files, what makes each thing that it needs, which is asked only once a step
 * has failed, and its work. */
async function step(name, needs, work) {
  const helped = [];
  const file = `${String(results.length + 1).padStart(2, "0")}-${name.replaceAll(" ", "-")}`;
  let failed = null;
  try {
    if (results.some((each) => each.failed !== null)) for (const need of needs) helped.push(await need());
  } catch (error) {
    failed = new Error(`not tried, as what it needs could not be made: ${error.message}`, { cause: error });
  }
  const from = Date.now();
  if (failed === null) {
    try {
      await work();
    } catch (error) {
      failed = error;
    }
  }
  before = failed;
  const help = helped.filter((each) => each !== null).join("; ");
  const took = ((Date.now() - from) / 1000).toFixed(1);
  results.push({ name, failed: failed === null ? null : String(failed.message).split("\n")[0], took, file, help });
  console.log(`${failed === null ? "ok  " : "FAIL"} ${name} (${took} s)${help === "" ? "" : `, helped: ${help}`}`);
  try {
    picture(join(kept, `${file}${failed === null ? "" : "-failed"}.png`));
  } catch (error) {
    console.error(`no picture of ${name}: ${error.message}`);
  }
  if (failed === null) return;
  console.error(failed.stack);
  if (app !== null) keepMessages(app);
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

const buttons = async () => JSON.parse(await app.page(`return JSON.stringify([...document.querySelectorAll(".frame-main :is(button, a)")].map((each) => each.innerText.trim()).filter(Boolean))`));

/** Right-presses a point of the screen. Inputs: the point, the box of the screen looked at and
 * whether a menu must come. Output: the part that changed once the box stands still, which is the
 * menu, or null. */
async function rightPress(at, area, comes) {
  await move(at);
  const before = await still(area);
  const changed = () => {
    const found = differs(before, screen(), area);
    return found === null || found.count < LEAST ? null : found;
  };
  await click(at, 3);
  if (comes) await until("a menu", changed);
  await still(area, comes ? 2 : 8);
  return changed();
}

/** Opens the terminal's menu at a point of its box and holds that its corner is there. Input: the
 * picture's name. Output: the menu's box. */
async function menu(name) {
  await intoTerminal(app);
  const area = await box(app);
  const at = [area[0] + 60, area[1] + 40];
  const opened = await rightPress(at, area, true);
  picture(join(kept, `${name}.png`));
  assert.ok(opened, "a right press on the terminal opens a menu");
  const off = [opened.left - at[0], opened.top - at[1]].map(Math.round);
  console.log(`${name}: pressed at ${at.map(Math.round)}, the menu is ${off} from there, ${opened.width}x${opened.height}`);
  assert.ok(off.every((side) => Math.abs(side) <= MENU_NEAR), `the menu opens where it was asked for, not ${off} from there`);
  return opened;
}

/** Sets the Linux call supervisor on the settings page and reads it there anew. Input: "On
 * (recommended)" or "Off". */
async function supervise(choice) {
  const found = `[...document.querySelectorAll('.frame-main .segmented-field')].find((each) => each.innerText.startsWith("Linux call supervisor"))`;
  const radio = `[...(${found}?.querySelectorAll("[role=radio]") ?? [])].find((each) => each.innerText === ${JSON.stringify(choice)})`;
  await app.go("#/settings/service");
  await app.go("#/settings/sandbox");
  await pressOn(app, radio);
  await app.tap("Save changes", ".frame-main");
  await agreeIfAsked(app);
  await app.shows("Sandbox setting saved.");
  await app.go("#/settings/service");
  await app.go("#/settings/sandbox");
  await until(`the supervisor saved as ${choice}`, () => app.page(`return ${radio}?.getAttribute("aria-checked") === "true"`));
}

const model = await standIn();
await plug();
installStandIn();
const folder = folders();

await step("the window opens and its page is connected", [], async () => {
  app = await start({ messages: true });
  await connected(app);
});
await step("the first questions, the projects folder in the system's window", [open], () => firstQuestions(app));
await step("a project is made from a folder", ready, async () => {
  project = await addProject(app, folder);
});
await step("an account whose key goes into the key store", withProject, () => addAccount(app, model.url));
await step("the project's session opens by itself", withAccount, async () => {
  await app.go(`#/project/${project}/overview`);
  await app.tap("Agents", ".frame-body");
  await app.terminalSays("stand-in ready");
  await band(app);
});
await step("real keys in the terminal and their echo on the screen", [...withAccount, inFront(SESSION)], async () => {
  await intoTerminal(app);
  const before = await band(app);
  type("x");
  await until("the band turned by a key", async () => (await band(app)) !== before);
  type(`${TYPED.slice(1)}`);
  await app.terminalSays(`x${TYPED.slice(1)}`);
  key("Return");
  await app.terminalSays(said(`x${TYPED.slice(1)}`));
});
await step("an agent started from the page, its terminal open by itself", [...withAccount, () => app.go(`#/project/${project}/agents`).then(() => null)], async () => {
  await startAgent(app, TASK);
  await until("the agent's terminal in front", async () => (await app.page(`return document.querySelector("section.terminal-box")?.getAttribute("aria-label") ?? ""`)) === TASK);
  const shown = await app.terminalSays(said(TASK));
  console.log(`the agent's terminal, as a screen reader hears it:\n${shown.text}`);
  await band(app);
  await app.shows("Running");
  seen.task = true;
});
await step("the terminal's menu opens at the pointer and its Paste works", [...withAgent, inFront(TASK)], async () => {
  await copy(PASTED);
  await menu("menu-over-terminal");
  key("Escape");
  const again = await menu("menu-over-terminal-again");
  await click([again.left + again.width / 2, again.top + ((PASTE + 0.5) * again.height) / MENU_ENTRIES]);
  await app.terminalSays(PASTED);
  await intoTerminal(app);
  const before = await band(app);
  type("y");
  await until("a key after the menu", async () => (await band(app)) !== before);
  key("Return");
  await app.terminalSays(said(`${PASTED}y`));
  seen.menu = true;
  worded = true;
});
await step("no menu of the web view over the page", withProject, async () => {
  await app.go(`#/project/${project}/overview`);
  const at = await app.onScreen((await app.page(`const { left, top, width } = document.querySelector(".frame-main").getBoundingClientRect(); return [left + width / 2, top + 120].join(" ")`)).split(" ").map(Number));
  const opened = await rightPress(at, [at[0] - 20, at[1] - 20, 360, 320], false);
  key("Escape");
  assert.equal(opened, null, `a right press on the page changed ${JSON.stringify(opened)}`);
});
await step("the Terminals tab opens by itself with a shell", [...withProject, () => supervisor("on")], async () => {
  await app.go(`#/project/${project}/terminals`);
  await app.terminalSays("$");
  const offered = await buttons();
  assert.ok(offered.includes("New shell") && offered.includes("Close terminal") && !offered.includes("Open Agents"), offered.join(", "));
  assert.ok(!await app.sees("macOS"), "the tab names no other system");
});
await step("a command typed in the shell is answered", withShell, async () => {
  await shell(app, project);
  await answers(app, "MINE=mine; echo $((6*7))-is-said", new RegExp(SHELL_SAYS, "u"));
  await answers(app, `[ "$PWD" = '${folder}' ] && echo here-$((1+1)) $TERM`, /here-2 xterm-256color/u);
  assert.ok(!(await app.terminal()).text.includes("no job control"), "the shell stops and resumes programs");
});
await step("a file made and removed at the top of the project", withShell, async () => {
  await shell(app, project);
  await answers(app, "clear; echo hello > made.txt && echo made-$((1+1))", /made-2/u);
  assert.ok(existsSync(join(folder, "made.txt")));
  await answers(app, "rm made.txt && echo gone-$((1+1))", /gone-2/u);
  assert.ok(!existsSync(join(folder, "made.txt")));
});
await step("the shell follows the size of the window", withShell, async () => {
  await shell(app, project);
  const grid = async (name) => (await answers(app, `echo "${name} $(stty size) cells"`, new RegExp(`${name} (\\d+) (\\d+) cells`, "u"))).slice(1).map(Number);
  const first = await grid("first");
  const less = await smaller(app.shell.pid, LESS, async () => {
    const found = await until("fewer cells", async () => {
      const now = await grid(`try${Date.now() % 1000}`);
      return now[0] < first[0] && now[1] < first[1] ? now : null;
    });
    await app.picture("shell-in-a-smaller-window");
    return found;
  });
  const again = await until("the cells of before", async () => {
    const now = await grid(`back${Date.now() % 1000}`);
    return now.join() === first.join() ? now : null;
  });
  console.log(`rows and columns: ${first}, in a smaller window ${less}, then ${again}`);
});
await step("git status works in the shell and git add is refused", withShell, async () => {
  await shell(app, project);
  await answers(app, "clear; echo new > new.txt; git status --short", /\?\? new\.txt/u);
  await answers(app, "git add new.txt || echo unstaged-$((1+1))", /Unable to create[^]*unstaged-2/u);
  assert.equal(staged(folder), "");
});
await step("the shell writes no hook of git", withShell, async () => {
  await shell(app, project);
  await answers(app, "clear; echo x > .git/hooks/pre-commit || echo unhooked-$((1+1))", /unhooked-2/u);
  assert.ok(!existsSync(join(folder, ".git/hooks/pre-commit")));
});
await step("the shell shows a name with accents as it is, and the tab says what git cannot do there", withShell, async () => {
  const accents = join(folder, "Übung é.txt");
  writeFileSync(accents, "one\n");
  await shell(app, project);
  await app.shows("Git can't stage, commit or switch branches in a terminal here. Do that in a terminal outside CrazyAgent.");
  await answers(app, "clear; ls; git status --short", /Übung é\.txt[^]*\?\? "Übung é\.txt"/u);
  await app.picture("shell-names-with-accents");
  rmSync(accents);
});
await step("a hidden folder is closed to a shell, which the tab tells", [...ready, () => supervisor("on")], async () => {
  const closes = repository("second");
  mkdirSync(join(closes, "private"));
  writeFileSync(join(closes, "private/note.txt"), "hidden-value\n");
  const { id } = projectOf(closes, "second");
  await shell(app, id);
  await answers(app, "cat private/note.txt", /hidden-value/u);
  await answers(app, "echo top > top.txt && echo made-$((1+1))", /made-2/u);
  await app.go("#/home");
  const { policy, read_paths, version } = ask("project-ui", "project_policy.get", { project: id });
  ask("project-ui", "project_policy.save", { project: id, policy, read_paths, hidden_paths: [join(closes, "private")], version });
  await app.go(`#/project/${id}/terminals`);
  await app.shows("This terminal has ended. It ends when the project's access settings change");
  await app.terminalSays("this terminal has ended");
  await app.picture("shell-ended-by-a-change-of-settings");
  await app.tap("Close terminal", ".frame-main");
  await app.shows("No terminal is open.");
  await app.tap("New shell", ".frame-main");
  await shell(app, id);
  await app.shows("This project hides a folder, so a terminal can't make, rename or delete anything right beside that folder");
  await answers(app, "clear; cat private/note.txt || echo unread-$((1+1))", /unread-2/u);
  await answers(app, "echo x > beside.txt || echo unmade-$((1+1))", /unmade-2/u);
  await answers(app, "echo more >> top.txt && echo edited-$((1+1))", /edited-2/u);
  assert.ok(!(await app.terminal()).text.includes("hidden-value"));
  assert.ok(!existsSync(join(closes, "beside.txt")));
  await app.picture("shell-beside-a-hidden-folder");
  await app.tap("Close terminal", ".frame-main");
});
await step("a closed terminal ends what it started", withShell, async () => {
  await shell(app, project);
  await answers(app, "clear; echo older-$((1+1))", /older-2/u);
  await app.tap("New shell", ".frame-main");
  await until("a new shell in front", async () => /^(?![^]*older-2)[^]*\$/u.test((await app.terminal())?.text ?? ""));
  await intoTerminal(app);
  await leavePrograms();
  await app.tap("Close terminal", ".frame-main");
  await until("its programs ended", () => sleeping() === 0);
  await shell(app, project);
  await answers(app, "clear; echo first-$MINE", /first-mine/u);
});
await step("an access level that does not run here is not offered", withProject, async () => {
  await app.go(`#/project/${project}/settings-access`);
  await app.shows("On Linux, agents run Sandboxed in this version.");
  const offered = await app.page(`return [...document.querySelectorAll(".frame-main button.ui-card")].map((each) => each.innerText.trim().split("\\n")[0]).join(", ")`);
  assert.ok(!/Own branch|Full access/u.test(offered), offered);
});
await step("a refused sandbox says why and what to do", withAccount, async () => {
  await supervise("Off");
  await app.go(`#/project/${project}/agents`);
  await startAgent(app, "this one is refused");
  await app.shows("Open Settings, Sandbox, set Linux call supervisor to On");
  await app.picture("sandbox-refused");
  await app.go(`#/project/${project}/terminals`);
  await app.tap("New shell", ".frame-main");
  await app.shows("The terminal didn't open.");
  await app.shows("Open Settings, Sandbox, set Linux call supervisor to On");
  await app.picture("shell-refused");
});
await step("the sandbox setting put back", [...ready, () => supervisor("off")], () => supervise("On (recommended)"));
await step("no byte of a terminal in the page's messages", [...withAgent, spoken], async () => {
  keepMessages(app);
  const messages = app.messages();
  const counts = {};
  for (const { way, kind } of messages) counts[`${way} ${kind}`] = (counts[`${way} ${kind}`] ?? 0) + 1;
  console.log(`what passed between the app and its page: ${JSON.stringify(counts)}`);
  for (const way of ["to-page script", "to-page response", "from-page request"]) assert.ok(counts[way] > 0, `the copy of ${way}s is not empty`);
  if (seen.task) assert.notDeepEqual(holding(messages, TASK).filter((each) => each.startsWith("from-page")), [], "the page's own task is found on its way in");
  assert.notDeepEqual(holding(messages, TASK).filter((each) => each.startsWith("to-page")), [], "the task is found on its way to the page");
  if (seen.menu) assert.ok(messages.some(({ way, body }) => way === "to-page" && /type\\?":\\?"menu/u.test(body.toString("latin1"))), "a word on a terminal's own channel is found");
  for (const secret of ["stand-in ready", "bypass permissions on", `x${TYPED.slice(1)}`, said(`x${TYPED.slice(1)}`), said(TASK), PASTED, said(`${PASTED}y`), SHELL_SAYS, "first-mine", "hidden-value"]) {
    assert.deepEqual(holding(messages, secret), [], `"${secret}" passed through the page's messages`);
  }
});
await step("the window closes and only the host and its agents stay", [...withAgent, spoken], async () => {
  await close(app);
  await until("the window's own programs gone", () => !processes().some(({ name }) => /crazyagent-desktop|WebKit/u.test(name)));
  const left = processes().map(({ name }) => name);
  console.log(`still running with no window: ${left.join(", ")}`);
  assert.ok(left.some((name) => name.endsWith("/crazyagent-host")), "the host stays");
  assert.ok(left.some((name) => /perl|claude/u.test(name)), "the agents stay");
});
await step("the window opens again with the terminal still there", [closed], async () => {
  app = await start();
  await connected(app);
  await app.go(`#/project/${project}/agents`);
  await openAgent(app, TASK);
  await app.terminalSays(said(`${PASTED}y`));
  await band(app);
  await intoTerminal(app);
  type("again\r");
  await app.terminalSays(said("again"));
});
await step("the shell is still there in the window that opened again", withShell, async () => {
  await shell(app, project);
  await answers(app, "clear; echo still-$MINE", /still-mine/u);
});
if (sway) await step("the menu's place under a title bar the app draws", withAccount, async () => {
  await close(app);
  app = await start({ bar: true });
  await connected(app);
  const [left, top] = inside(app.windows().find((each) => each.name === "CrazyAgent"));
  const corner = await app.onScreen([0, 0]);
  const bar = corner[1] - top;
  console.log(`the page begins ${corner[0] - left},${bar} into what is seen of its window`);
  await app.go(`#/project/${project}/agents`);
  await app.terminalSays("stand-in ready");
  await band(app);
  assert.ok(bar > 20, `the page begins ${bar} below the window's top, so GTK drew no bar`);
  await menu("menu-under-a-drawn-bar");
  key("Escape");
});
await step("the shell closes from the page", withShell, async () => {
  await shell(app, project);
  await app.tap("Close terminal", ".frame-main");
  await app.shows("No terminal is open.");
});
await step("the agents stop from the page", withAgent, async () => {
  await app.go(`#/project/${project}/agents`);
  await openAgent(app, TASK);
  await app.terminalSays("stand-in ready");
  await app.tap("Stop", ".frame-main");
  await agreeIfAsked(app);
  await openAgent(app, "Interactive session");
  await app.terminalSays("stand-in ready");
  await intoTerminal(app);
  type("/exit\r");
  await until("no agent running", () => !processes().some(({ name }) => /perl|claude|landlock|bwrap/u.test(name)));
});
await step("a killed host leaves no program of its shell", withShell, async () => {
  await shell(app, project);
  await leavePrograms();
  const host = processes().find(({ name }) => name.endsWith("/crazyagent-host"));
  process.kill(host.pid, "SIGKILL");
  await until("the shell and its programs ended", () => !processes().some(({ name }) => /sleep|landlock|bwrap|perl|bash/u.test(name)));
  await close(app);
  app = await start();
  await connected(app);
  assert.equal(sleeping(), 0);
});
await step("a shell with programs it left, open as the app quits", withShell, async () => {
  await shell(app, project);
  await leavePrograms();
});
await step("the app quits and the host ends, with nothing left", [open], async () => {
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
const table = ["| step | result | made for it by the host | seconds | picture |", "|---|---|---|---|---|",
  ...results.map(({ name, failed, took, file, help }) => `| ${name} | ${failed === null ? "ok" : `FAILED: ${failed.replaceAll("|", "/").slice(0, 300)}`} | ${help} | ${took} | ${file} |`)];
writeFileSync(join(kept, "steps.md"), `### The app on ${process.env.CA_DESK}\n\n${table.join("\n")}\n`);
process.exit(results.some(({ failed }) => failed !== null) ? 1 : 0);
