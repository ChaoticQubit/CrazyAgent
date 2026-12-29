import assert from "node:assert/strict";
import { execFileSync } from "node:child_process";
import { existsSync, mkdirSync, readFileSync, writeFileSync } from "node:fs";
import { join, resolve } from "node:path";
import { dispose, home, run, settled, start, until } from "./harness.mjs";

/** Starts the installed Claude Code in the real app on a throwaway home: first in a project
 * with no pool, where the Agents tab must name what is missing and try nothing, then once the
 * pool is made and picked on the screens. No terminal is opened by a press: the Agents tab
 * shows the project's session and the Terminals tab a shell. The account is signed in with
 * made-up tokens, so the agent's own answer is that they are refused. macOS only, from a
 * logged-in session, with Claude Code installed:
 * `node apps/desktop-shell/test/live/agents.mjs [folder for pictures]`. */
const CLAUDE = ["/opt/homebrew/bin/claude", "/usr/local/bin/claude"].find((path) => existsSync(path));
assert.ok(CLAUDE, "Claude Code is not installed here");
const NO_POOL = "This project has no account pool";
const PICK_A_POOL = "No pool. Pick a pool to start.";
const shots = process.argv[2] === undefined ? null : resolve(process.argv[2]);
const state = join(home, "Library/Application Support/CrazyAgent/host");
const log = () => readFileSync(join(state, "host.log"), "utf8");

/** Adds the one account a finished sign-in leaves: its row and its record. */
function signIn() {
  const row = "INSERT INTO model_accounts(provider,method,name,model,keyed,signed_in) VALUES('claude','subscription','Claude 1','native-default',0,1)";
  execFileSync("/usr/bin/sqlite3", ["-cmd", ".timeout 5000", join(state, "engine.db"), row]);
  const folder = join(state, "sign-ins/claude-code/1");
  mkdirSync(folder, { recursive: true, mode: 0o700 });
  const claudeAiOauth = { accessToken: "made-up", refreshToken: "made-up", expiresAt: 4102444800000, scopes: ["user:inference"] };
  writeFileSync(join(folder, ".credentials.json"), JSON.stringify({ claudeAiOauth }), { mode: 0o600 });
}

let app = null;

/** The process id and command line of every Claude Code the host runs. */
const running = () => run("ps", ["-ww", "-o", "pid=,command=", "-p", app.pids().join(",")]).split("\n")
  .filter((line) => /^\s*\d+ \S*\/claude /u.test(line));

try {
  if (shots !== null) mkdirSync(shots, { recursive: true });
  const answer = join(home, "answer");
  mkdirSync(join(home, "Projects"));
  writeFileSync(answer, join(home, "Projects"));
  app = await start(shots, { CRAZYAGENT_TEST_FOLDER_ANSWER: answer });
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
  const shot = async (name, down = 0) => {
    for (const theme of ["light", "dark"]) {
      await app.page(`document.documentElement.dataset.theme = ${JSON.stringify(theme)}; return null`);
      await settled(app);
      await app.page(`for (const moving of document.getAnimations()) if (moving.effect.getComputedTiming().endTime !== Infinity) moving.finish(); document.querySelector(".frame-main").scrollTop = ${down}; return null`);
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
  await press("Choose folder", ".frame-main", "Install graphify");
  await press("Skip for now", ".frame-main", "Add an account");
  signIn();
  await press("New project", ".frame-main", "Create project");
  await app.page(`document.querySelector(".frame-main input").focus(); return null`);
  await app.send("key", "Test");
  await press("Create project", ".frame-main", "Make a new project folder");
  await sheetShot("sheet-new-folder");
  await press("Confirm", ".ask-panel", "Created Test");
  await press("Make the first commit", ".frame-main", "Confirm");
  await settled(app);
  await sheetShot("sheet-first-commit");
  await app.tap("Confirm", ".ask-panel");
  await until("the first commit", async () => !(await sees("Make the first commit")));
  await press("Open project", ".frame-main", "Quick info");
  const project = await app.page(`return /^#\\/project\\/([^/]+)\\//.exec(location.hash)?.[1] ?? null`);
  assert.notEqual(project, null, "a project opened");

  const typeTask = async () => {
    await app.page(`const field = document.querySelector(".frame-main textarea"); field.focus(); field.select(); return null`);
    await app.send("key", "say hi");
  };
  const boxes = () => app.page(`return document.querySelectorAll(".frame-main section.terminal-box").length`);
  await go(`#/project/${project}/agents`);
  await until("what is missing, on the first draw", () => sees(PICK_A_POOL));
  assert.equal(await boxes(), 0, "no terminal box");
  await shot("no-pool");
  assert.doesNotMatch(log(), /what=project_session/u, "no session was tried");
  await typeTask();
  await press("Start agent", ".frame-main", NO_POOL);
  assert.match(log(), /agents_start_refused what=agent code=agents_project_no_pool/u);
  assert.deepEqual(running(), []);

  await press("Open Pools", ".frame-main", "New pool");
  await press("New pool", ".frame-main", "Create pool");
  await app.page(`const field = document.querySelector(".frame-main input[type=text], .frame-main input:not([type])"); field.focus(); field.select(); return null`);
  await app.send("key", "Mine");
  await press("Create pool", ".frame-main", "Delete pool");
  await go(`#/project/${project}/agents`);
  await press("Open project settings", ".frame-main", "Save pool");
  await until("the pool, saved again while the page drops presses after a redraw", async () => {
    if (!(await app.text()).includes("No pool. Agents")) return true;
    await pick("Mine");
    await settled(app);
    await app.tap("Save pool", ".frame-main");
    await settled(app);
    return false;
  });
  await go(`#/project/${project}/overview`);
  assert.deepEqual(running(), []);

  const views = async () => (await app.send("views", "")).flatMap((window) => window.views);
  const claudeScreen = () => until("Claude Code's words on the terminal", async () =>
    (await views()).find((view) => !view.hidden && view.height > 100 && /claude/iu.test(view.text)))
    .catch(async (error) => { console.error(JSON.stringify(await views())); throw error; });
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
  assert.ok(!(await sees(PICK_A_POOL)) && !(await sees(NO_POOL)), "the page followed by itself");
  assert.equal(await app.page(`return document.querySelector(".frame-main").scrollTop`), 0, "the page did not scroll");
  const whole = await app.page(`const box = document.querySelector(".terminal-screen").getBoundingClientRect(); return box.height > 100 && box.bottom <= innerHeight`);
  assert.ok(whole, "the whole terminal is in the window");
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

  await typeTask();
  await press("Start agent", ".frame-main", "Running");
  await until("a second Claude Code under the host", () => running().length === 2);
  await until("the agent's answer", async () => {
    await app.tap("Refresh", ".frame-main");
    await settled(app);
    return (await app.text()).includes("Failed to authenticate");
  });
  await shot("with-agent");
  await shot("with-agent-list", 100000);
  await app.size(720, 520);
  await settled(app);
  await shot("small");
  assert.ok(await app.page(`return document.querySelector(".terminal-screen").getBoundingClientRect().height >= 160`), "the box keeps a height");
  await app.size(1200, 800);

  await go(`#/project/${project}/terminals`);
  const shell = await until("a shell with no press", async () =>
    (await views()).find((view) => !view.hidden && view.height > 100 && view.text.trim() !== "" && !/claude code/iu.test(view.text)))
    .catch(async (error) => { console.error(JSON.stringify(await views())); throw error; });
  console.log(`shell by itself:\n${shell.text}`);
  assert.equal(await app.page(`return document.querySelectorAll(".terminal-tabs button").length`), 2);
  console.log("live run passed: no pool named, then the session with the Agents tab, an agent and a shell with no press");
} catch (error) {
  console.log(app === null ? "no app" : await app.text().catch(() => ""));
  console.log(existsSync(join(state, "host.log")) ? log() : "no host log");
  throw error;
} finally {
  await dispose(app);
}
