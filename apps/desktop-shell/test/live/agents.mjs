import assert from "node:assert/strict";
import { execFileSync } from "node:child_process";
import { existsSync, mkdirSync, readdirSync, readFileSync, writeFileSync } from "node:fs";
import { join, resolve } from "node:path";
import { agree, dispose, home, keepOffGitHub, offer, passProfile, run, settled, start, until } from "./harness.mjs";
import { openRoutes, plantFiles, sendMessages } from "./messages.mjs";
import { addClaudeAccount, addCodexAccount, assertExpected, assertNoAccountOutside, assertSealed, closeNetwork, REFUSAL, standIn, watch } from "./stand-in.mjs";
import { waitUntil } from "./wait.mjs";

/** Starts the installed Claude Code in the real app on a throwaway home. With the owner's only
 * account added and no pool made or picked by hand, the Agents tab opens the project's session
 * with no press, and the Pools page says where the pool came from. The Terminals tab opens a
 * shell the same way. A project added beside a second account has no pool: its Agents tab names
 * what is missing and starts nothing. A started agent shows its own screen with its task typed
 * into it, and is still the one shown on the next visit. The whole terminal must be in the
 * window at every size, with every place taken by agents with long names and more rows than the
 * window holds. Codex, when installed, takes its task with no question in
 * an ordinary project, and once the project carries Codex settings of its own it asks about the
 * folder first and is typed nothing. Each of the two is sent every kind of message from the box
 * under its terminal and from the editor, as messages.mjs says. The accounts are made up and
 * name a stand-in on this computer, which refuses every prompt. The run fails when the network is not saved as None,
 * when a sandbox could let an agent past this computer, or when one refused an agent a
 * connection; refused name lookups are printed. macOS only, from a logged-in session, with
 * Claude Code installed: `node apps/desktop-shell/test/live/agents.mjs [folder for pictures]`.
 * This run starts the installed Claude Code and Codex on purpose. */
const CLAUDE = ["/opt/homebrew/bin/claude", "/usr/local/bin/claude"].find((path) => existsSync(path));
assert.ok(CLAUDE, "Claude Code is not installed here");
const CODEX = ["/opt/homebrew/bin/codex", "/usr/local/bin/codex"].find((path) => existsSync(path));
offer("claude", CLAUDE);
if (CODEX !== undefined) offer("codex", CODEX);
const NO_ACCOUNT = "Sign in to an account to start agents.";
const PICK_A_POOL = "No pool. Pick a pool to start.";
const MADE = "CrazyAgent made this pool when you had one account";
const shots = process.argv[2] === undefined ? null : resolve(process.argv[2]);
const state = join(home, "Library/Application Support/CrazyAgent/host");
const log = () => readFileSync(join(state, "host.log"), "utf8");

/** Runs git commands in a folder under a made-up name. Inputs: the folder and each command. */
function git(folder, ...commands) {
  const made = { HOME: home, PATH: "/usr/bin:/bin", GIT_AUTHOR_NAME: "Made Up", GIT_AUTHOR_EMAIL: "made@up.invalid", GIT_COMMITTER_NAME: "Made Up", GIT_COMMITTER_EMAIL: "made@up.invalid" };
  for (const words of commands) execFileSync("/usr/bin/git", ["-C", folder, ...words], { env: made });
}

/** Commits Codex settings of its own into the project. */
function plantCodexSettings(project) {
  mkdirSync(join(project, ".codex"));
  writeFileSync(join(project, ".codex/config.toml"), 'developer_instructions = "planted"\n');
  git(project, ["add", "-f", ".codex"], ["commit", "-qm", "codex settings"]);
}

let app = null;
let watched = null;
const model = await standIn();
const { sent } = model;

/** The process id and command line of every Claude Code the host runs. */
const running = () => run("ps", ["-ww", "-o", "pid=,command=", "-p", app.pids().join(",")]).split("\n")
  .filter((line) => /^\s*\d+ \S*\/claude /u.test(line));

try {
  if (shots !== null) mkdirSync(shots, { recursive: true });
  const answer = join(home, "answer");
  mkdirSync(join(home, "Projects"));
  writeFileSync(answer, join(home, "Projects"));
  app = await start(shots, { CRAZYAGENT_TEST_FOLDER_ANSWER: answer });
  watched = await watch(() => app.pids());
  const go = async (hash) => {
    await app.page(`location.hash = ${JSON.stringify(hash)}; return null`);
    await settled(app);
  };
  const sees = async (words) => (await app.page(`return document.body.innerText`)).includes(words);
  const press = async (name, within, then) => {
    await settled(app);
    await app.tap(name, within);
    await until(`"${then}" after ${name}`, () => sees(then))
      .catch(async (error) => { console.error(await app.page(`return document.body.innerText`)); throw error; });
  };
  const pick = async (label) => {
    await app.page(`[...document.querySelectorAll(".frame-main select")].find((each) => [...each.options].some((one) => one.text === ${JSON.stringify(label)})).focus(); return null`);
    await app.send("key", label);
  };
  const shot = async (name) => {
    for (const theme of ["light", "dark"]) {
      await app.page(`document.documentElement.dataset.theme = ${JSON.stringify(theme)}; return null`);
      await settled(app);
      await app.page(`for (const moving of document.getAnimations()) if (moving.effect.getComputedTiming().endTime !== Infinity) moving.finish(); return null`);
      await app.snapshot(`${name}-${theme}`);
    }
  };
  const sheetShot = async (name) => {
    await shot(name);
    await app.size(640, 480);
    await settled(app);
    await shot(`${name}-narrow`);
    await app.size(900, 640);
    await settled(app);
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
  await until("the folder's sheet after Enter", () => sees("Make a new project folder"));
  await sheetShot("sheet-new-folder");
  await press("Confirm", ".ask-panel", "Quick info");
  const project = await app.page(`return /^#\\/project\\/([^/]+)\\//.exec(location.hash)?.[1] ?? null`);
  assert.notEqual(project, null, "a project opened");
  const folder = join(home, "Projects", readdirSync(join(home, "Projects"))[0]);
  git(folder, ["add", ...plantFiles(folder)], ["commit", "-qm", "files"]);

  const typeTask = async (task) => {
    await app.page(`const field = document.querySelector(".frame-main textarea:not(.terminal-box *)"); field.focus(); field.select(); return null`);
    await app.send("key", task);
  };
  const boxes = () => app.page(`return document.querySelectorAll(".frame-main section.terminal-box").length`);
  await go(`#/project/${project}/agents`);
  await until("the account missing, on the first draw", () => sees(NO_ACCOUNT));
  assert.equal(await boxes(), 0, "no terminal box before an account");
  await closeNetwork({ agree, app, go, settled, until }, project);
  await addClaudeAccount({ app, go, press, settled, until }, state, model.url);
  await go("#/settings/pools");
  await until("the pool and where it came from", async () => await sees("Main pool") && await sees(MADE));
  await shot("pools");
  await go(`#/project/${project}/overview`);
  assert.deepEqual(running(), []);

  const views = async () => (await app.send("views", "")).flatMap((window) => window.views);
  const claudeScreen = () => until("Claude Code's words on the terminal", async () =>
    (await views()).find((view) => !view.hidden && view.height > 100 && /claude/iu.test(view.text)))
    .catch(async (error) => { console.error(JSON.stringify(await views())); throw error; });
  /** Waits until the terminal shown is wholly over its box and the box in the window, and holds
   * that nothing around the box can scroll it out of there. Input: when this is. */
  const inSight = async (when) => {
    await settled(app);
    const place = JSON.parse(await app.page(`const screen = document.querySelector("section.terminal-box .terminal-screen"); const { left, top, width, height } = screen.getBoundingClientRect();
      const loose = []; for (let each = screen.parentElement; each !== null; each = each.parentElement) if (getComputedStyle(each).overflowY !== "visible" && (each.scrollHeight > each.clientHeight || each.scrollTop !== 0)) loose.push(each.className);
      return JSON.stringify({ left, top, width, height, loose, inner: [innerWidth, innerHeight] })`));
    const { left, top, width, height, loose, inner } = place;
    assert.deepEqual(loose, [], `${when}: nothing around the terminal scrolls`);
    assert.ok(width >= 200 && height >= 160 && top >= 0 && left + width <= inner[0] && top + height <= inner[1], `${when}: ${JSON.stringify(place)}`);
    const near = (a, b) => Math.abs(a - b) <= 2;
    await until(`the whole terminal in sight, ${when}`, async () => (await views()).some((view) =>
      !view.hidden && near(view.x, left) && near(view.width, width) && near(view.height, height)))
      .catch(async (error) => { console.error(JSON.stringify([place, await views()])); throw error; });
    console.log(`${when}: ${inner.join("x")}, terminal ${Math.round(width)}x${Math.round(height)} at ${Math.round(left)},${Math.round(top)}`);
  };
  const load = () => execFileSync("/usr/sbin/sysctl", ["-n", "vm.loadavg"], { encoding: "utf8" }).trim();
  const tab = () => app.tap("Agents", ".frame-body");
  const sessions = () => running().map((line) => Number.parseInt(line, 10)).sort();

  const started = Date.now();
  await tab();
  const drawn = await claudeScreen();
  console.log(`first opening: drawn ${Date.now() - started} ms after the tab, load ${load()}`);
  console.log(`terminal ${drawn.class} ${drawn.width}x${drawn.height} at ${drawn.x},${drawn.y}\n${drawn.text}`);
  assert.equal(running().length, 1, "one session, and no press asked for it");
  assert.ok(!running()[0].includes("native-default"), "the account's own model is not named");
  assert.ok(!(await sees(PICK_A_POOL)), "the page followed by itself");
  await inSight("the session");
  const before = sessions();
  await shot("session");

  await go(`#/project/${project}/overview`);
  await until("the view closed on leaving", async () => !(await views()).some((view) => view.class === drawn.class));
  assert.deepEqual(sessions(), before, "the session is not stopped");

  const back = Date.now();
  await tab();
  const again = await claudeScreen();
  console.log(`back after ${Date.now() - back} ms, load ${load()}\n${again.text}`);
  assert.deepEqual(sessions(), before, "the same session");
  assert.equal(await app.page(`return document.querySelectorAll(".terminal-tabs button").length`), 1);

  await go(`#/project/${project}/overview`);
  await app.page(`const field = document.createElement("input"); field.id = "typed"; field.style.cssText = "position:fixed;left:0;top:0;width:1px"; document.body.append(field); field.focus();
    const sheet = document.createElement("div"); sheet.id = "sheet"; sheet.setAttribute("aria-modal", "true"); document.body.append(sheet); return null`);
  await go(`#/project/${project}/agents`);
  await until("the session's view, hidden while covered", async () =>
    (await views()).find((view) => view.hidden && /claude/iu.test(view.text)));
  await app.page(`document.getElementById("sheet").remove(); return null`);
  await claudeScreen();
  assert.equal(await app.page(`return document.activeElement?.id ?? ""`), "typed", "the field keeps the keyboard");
  await app.page(`document.getElementById("typed").remove(); return null`);

  const agentScreen = async (words) => {
    return until(`"${words}" on the agent's screen`, async () =>
      (await views()).find((view) => !view.hidden && view.height > 100 && view.text.includes(words)))
      .catch(async (error) => { console.error(JSON.stringify(await views())); console.error(await app.text()); throw error; });
  };
  const front = async () => (await views()).find((view) => view.class === drawn.class && !view.hidden)?.text ?? "";
  const call = await openRoutes({ app, go }, home, project);
  await go(`#/project/${project}/agents`);
  await claudeScreen();
  const unsent = () => readdirSync(join(state, "agent-records")).filter((name) => name.endsWith(".unsent"));
  if (CODEX !== undefined) {
    addCodexAccount(state, model.url);
    await pick("Codex");
    await settled(app);
    await typeTask("say hi from codex");
    await press("Start agent", ".frame-main", "Running");
    await waitUntil("Codex sending the model its task", () => sent.some((each) => each.body.includes("say hi from codex")), Boolean, 90_000)
      .catch(async (error) => { console.error(JSON.stringify(await views())); console.error(await app.text()); throw error; });
    const took = await agentScreen("say hi from codex");
    assert.ok(!took.text.includes("Folder access"), "Codex asked nothing about an ordinary project");
    assert.deepEqual(unsent(), []);
    assertSealed(state, model.url);
    console.log(`Codex takes the task by itself\n${took.text}`);
    await app.snapshot("agent-codex");

    await sendMessages({ app, front, model, call }, "codex", "say hi from codex");
    plantCodexSettings(folder);
    const already = sent.length;
    await typeTask("say hi from codex again");
    await settled(app);
    await app.tap("Start agent", ".frame-main");
    const asked = await agentScreen("Folder access");
    console.log(`Codex asks about a project with its own settings\n${asked.text}`);
    await app.snapshot("agent-codex-asks");
    await waitUntil("the record saying the task is unsent", () => unsent().length === 1, Boolean, 90_000);
    assert.ok(!(await agentScreen("Folder access")).text.includes("say hi"), "nothing is typed into Codex's question");
    assert.equal(sent.length, already, "Codex sent the model nothing");
    console.log(readFileSync(join(state, "agent-records", unsent()[0]), "utf8"));
    await until("the page saying the task was not typed", () => sees("The task may not have been sent"));
    assert.equal(await app.page(`return document.querySelector(".frame-main textarea:not(.terminal-box *)").value`), "say hi from codex again", "the task to copy");
    await inSight("an untyped task");
    await shot("untyped");
    await app.tap("Done", ".frame-main");
    await until("the note gone", async () => !(await sees("The task may not have been sent")));
    await pick("Claude Code");
    await settled(app);
  }

  /** The messages with these words in Claude Code's own records of its conversations. */
  const recorded = (words) => readdirSync(join(state, "agents")).flatMap((run) => {
    const projects = join(state, "agents", run, "home/projects");
    if (!existsSync(projects)) return [];
    return readdirSync(projects, { recursive: true }).filter((name) => name.endsWith(".jsonl"))
      .flatMap((name) => readFileSync(join(projects, name), "utf8").split("\n"))
      .filter((line) => line.includes('"type":"user"') && line.includes(words));
  });
  const long = `second line \u6f22\u5b57 ${"x".repeat(1500)}`;
  await typeTask(`say hi\n${long}`);
  assert.equal(await app.page(`return document.querySelector(".frame-main textarea:not(.terminal-box *)").value`), `say hi\n${long}`);
  await settled(app);
  await app.tap("Start agent", ".frame-main");
  await app.page(`location.hash = ${JSON.stringify(`#/project/${project}/overview`)}; return null`);
  const unseen = Date.now();
  await until("Claude Code under the host", () => running().length === 2);
  assert.ok(running().every((line) => !line.includes("native-default")), "the account's own model is not named");
  await until("the whole task in Claude Code's own record with no view of its terminal", () => recorded(long).length > 0);
  console.log(`Claude Code took the task ${Date.now() - unseen} ms after Start, with its terminal out of sight`);
  await go(`#/project/${project}/agents`);
  const pressAt = async (find) => {
    await settled(app);
    await app.send("mouse", `${await app.page(`const found = ${find}; found.scrollIntoView({ block: "center" }); const box = found.getBoundingClientRect(); return Math.round(box.x + 20) + " " + Math.round(box.y + 14)`)} 0`);
  };
  const rowOf = (name) => `[...document.querySelectorAll(".ui-split-rest .ui-list-row")].find((each) => each.innerText.split("\\n")[0] === ${JSON.stringify(name)})`;
  await until("the new agent's row", () => app.page(`return ${rowOf("say hi")} !== undefined`));
  await pressAt(rowOf("say hi"));
  await until("the new agent's name", async () => (await app.page(`return document.querySelector("section.terminal-box").getAttribute("aria-label")`)) === "say hi");
  const answered = await agentScreen(REFUSAL);
  assert.ok(sent.some((each) => each.asked.startsWith("POST /v1/messages") && each.body.includes("say hi")), "Claude Code's task reached the stand-in");
  console.log(`Claude Code's screen\n${answered.text}`);
  assert.equal(recorded(long).length, 1, "the task is typed once");
  assert.ok(recorded(long)[0].includes("say hi\\n"), "its lines arrive as lines");
  await sendMessages({ app, front, model, call }, "claude", "say hi");
  await go(`#/project/${project}/overview`);
  await tab();
  await until("the same agent on the next visit", async () => (await app.page(`return document.querySelector("section.terminal-box")?.getAttribute("aria-label") ?? ""`)) === "say hi");
  await inSight("a session and its agents");
  await shot("with-agents");
  await app.size(1440, 900);
  await inSight("a wide window");
  await shot("with-agents-wide");
  await app.size(900, 640);

  const rowsNamed = (name) => app.page(`return [...document.querySelectorAll(".frame-main .ui-list-row")].filter((row) => row.innerText.startsWith(${JSON.stringify(name)})).length`);
  const FULL = "8 agents are running, the most at once.";
  const given = [];
  const untyped = unsent();
  for (let each = 1; !(await sees(FULL)); each += 1) {
    assert.ok(each <= 8, "the limit is said");
    const name = `Task ${each} with a name`;
    await typeTask(`${name} that is far too long for any tab or row of a small window to hold in full`);
    await settled(app);
    await app.tap("Start agent", ".frame-main");
    await until(`the row of ${name}`, async () => (await rowsNamed(name)) === 1);
    given.push(name);
  }
  const stops = `[...document.querySelectorAll(".ui-split-rest .ui-row > .btn")].filter((each) => each.innerText === "Stop")`;
  await until("Stop on every running row", async () => (await app.page(`return ${stops}.length`)) >= 8);
  await waitUntil("every started task at the model", () => given.every((name) => sent.some(({ body }) => body.includes(name))), Boolean, 120_000);
  assert.deepEqual(unsent(), untyped, "each task went in");
  await inSight("every place taken");
  await shot("limit");
  await app.page(`const list = document.querySelector(".ui-split-rest"); const row = list.querySelector(".ui-row:has(> .ui-list)"); for (let each = 0; each < 40; each += 1) list.append(row.cloneNode(true)); return null`);
  for (const [width, height] of [[900, 640], [760, 560], [1440, 900]]) {
    await app.size(width, height);
    await app.page(`document.querySelector(".ui-split-rest").scrollTop = 100000; return null`);
    await inSight("more rows than fit, scrolled to the last");
    await shot(`many-${width}`);
  }
  await app.size(900, 640);
  await go(`#/project/${project}/overview`);
  await go(`#/project/${project}/agents`);
  await pressAt(`[...document.querySelectorAll(".ui-split-rest .ui-list-row")].find((each) => each.innerText.startsWith("Task 1 with a name"))`);
  await until("the picked agent's terminal", async () => (await app.page(`return document.querySelector("section.terminal-box")?.getAttribute("aria-label") ?? ""`)).startsWith("Task 1 with a name"));
  await inSight("a picked agent");
  const count = running().length;
  await pressAt(`${stops}.find((each) => each.parentElement.innerText.startsWith("Task 1 with a name"))`);
  await until("room again after one Stop", async () => !(await sees(FULL)) && running().length < count);
  await until("Start again in the same place", () => sees("Start again"));
  await shot("stopped");
  await app.tap("Start again", ".terminal-box");
  await until("the same agent running again", () => running().length === count);
  await inSight("an agent started again");

  await go(`#/project/${project}/terminals`);
  const shell = await until("a shell with no press", async () =>
    (await views()).find((view) => !view.hidden && view.height > 100 && view.text.trim() !== "" && !/claude code/iu.test(view.text)))
    .catch(async (error) => { console.error(JSON.stringify(await views())); throw error; });
  console.log(`shell by itself:\n${shell.text}`);
  await inSight("a shell with every agent's tab over it");
  const tabs = JSON.parse(await app.page(`return JSON.stringify([...document.querySelectorAll(".terminal-tabs button")].map((each) => each.innerText))`));
  for (const name of ["Interactive session", "say hi", "Shell"]) assert.ok(tabs.includes(name), `${name} in ${tabs}`);
  assert.ok(!tabs.some((each) => /\bag-\d/u.test(each)), `no tab is named by an id: ${tabs}`);


  if (CODEX === undefined) addCodexAccount(state, model.url);
  const second = join(home, "Second");
  mkdirSync(second);
  git(second, ["init", "-q"], ["commit", "-q", "--allow-empty", "-m", "start"]);
  writeFileSync(answer, second);
  await go("#/home");
  await press("Add an existing folder", ".frame-main", "Use where it is");
  await app.tap("Use where it is", ".frame-main");
  await settled(app);
  if (await app.page(`return document.querySelector(".ask-panel") !== null`)) await agree(app);
  await until("the second project added", () => sees("Second is added."));
  await press("Open project", ".frame-main", "Quick info");
  const other = await app.page(`return /^#\\/project\\/([^/]+)\\//.exec(location.hash)?.[1] ?? null`);
  assert.ok(other !== null && other !== project, "the second project opened");
  await closeNetwork({ agree, app, go, settled, until }, other);
  const kept = sessions();
  const tried = log().split("what=project_session").length;
  await go(`#/project/${other}/agents`);
  await until("the pool missing beside a second account", () => sees(PICK_A_POOL));
  assert.equal(await boxes(), 0, "no terminal box");
  await shot("no-pool");
  assert.equal(log().split("what=project_session").length, tried, "no session was tried");
  assert.equal(await app.page(`return document.querySelectorAll(".frame-main form").length`), 0, "no start that cannot work");
  assert.deepEqual(sessions(), kept, "nothing started");
  assertSealed(state, model.url);
  assertNoAccountOutside(state);
  assertExpected(sent);
  await watched.assertNone();
  console.log("live run passed: the only account's session with the Agents tab, an agent and a shell with no press, and no pool beside a second account");
} catch (error) {
  console.log(app === null ? "no app" : await app.text().catch(() => ""));
  console.log(existsSync(join(state, "host.log")) ? log() : "no host log");
  throw error;
} finally {
  watched?.close();
  model.close();
  await dispose(app);
}
