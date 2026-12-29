import assert from "node:assert/strict";
import { execFileSync } from "node:child_process";
import { existsSync, mkdirSync, readFileSync, writeFileSync } from "node:fs";
import { join, resolve } from "node:path";
import { dispose, home, run, settled, start, until } from "./harness.mjs";

/** Starts the installed Claude Code in the real app on a throwaway home, as an agent and in a
 * terminal: first in a project with no pool, which must name what is missing, then once the
 * pool is made and picked on the screens. The account is signed in with made-up tokens, so the
 * agent's own answer is that they are refused. macOS only, from a logged-in session, with
 * Claude Code installed: `node apps/desktop-shell/test/live/agents.mjs [folder for pictures]`. */
const CLAUDE = ["/opt/homebrew/bin/claude", "/usr/local/bin/claude"].find((path) => existsSync(path));
assert.ok(CLAUDE, "Claude Code is not installed here");
const NO_POOL = "This project has no account pool";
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

/** The command line of every Claude Code the host runs. */
const running = () => run("ps", ["-ww", "-o", "command=", "-p", app.pids().join(",")]).split("\n")
  .filter((line) => /^\S*\/claude /u.test(line));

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
  await go("#/home");
  await press("Choose folder", ".frame-main", "asks you to choose a folder");
  await press("Choose folder", ".ask-panel", "Confirm");
  await press("Confirm", ".ask-panel", "Install graphify");
  await press("Skip for now", ".frame-main", "Add an account");
  signIn();
  await press("New project", ".frame-main", "Create project");
  await app.page(`document.querySelector(".frame-main input").focus(); return null`);
  await app.send("key", "Test");
  await press("Create project", ".frame-main", "asks you to confirm");
  await press("Confirm", ".ask-panel", "Created Test");
  await press("Make the first commit", ".frame-main", "Confirm");
  await settled(app);
  await app.tap("Confirm", ".ask-panel");
  await until("the first commit", async () => !(await sees("Make the first commit")));
  await press("Open project", ".frame-main", "Quick info");
  const project = await app.page(`return /^#\\/project\\/([^/]+)\\//.exec(location.hash)?.[1] ?? null`);
  assert.notEqual(project, null, "a project opened");

  const typeTask = async () => {
    await app.page(`const field = document.querySelector(".frame-main textarea"); field.focus(); field.select(); return null`);
    await app.send("key", "say hi");
  };
  await go(`#/project/${project}/agents`);
  await typeTask();
  await press("Start agent", ".frame-main", NO_POOL);
  await app.snapshot("no-pool");
  await press("Open Claude Code terminal", ".frame-main", `${NO_POOL}. Make one under Settings, Pools`);
  assert.match(log(), /agents_start_refused what=agent code=agents_project_no_pool/u);
  assert.match(log(), /agents_start_refused what=session code=agents_project_no_pool/u);
  assert.deepEqual(running(), []);

  await press("Open pools", ".frame-main", "New pool");
  await press("New pool", ".frame-main", "Create pool");
  await app.page(`const field = document.querySelector(".frame-main input[type=text], .frame-main input:not([type])"); field.focus(); field.select(); return null`);
  await app.send("key", "Mine");
  await press("Create pool", ".frame-main", "Delete pool");
  await go(`#/project/${project}/settings`);
  await until("the pool, saved again while the page drops presses after a redraw", async () => {
    if (!(await app.text()).includes("No pool. Agents")) return true;
    await pick("Mine");
    await settled(app);
    await app.tap("Save pool", ".frame-main");
    await settled(app);
    return false;
  });
  await go(`#/project/${project}/agents`);
  await until("the old note gone once a pool is picked", async () => !(await sees("This project has no account pool")));
  await typeTask();
  await press("Start agent", ".frame-main", "Running");
  await until("Claude Code under the host", () => running().length === 1);
  assert.ok(!running()[0].includes("native-default"), "the account's own model is not named");
  await until("the agent's answer", async () => {
    await app.tap("Refresh", ".frame-main");
    return (await app.text()).includes("Failed to authenticate");
  });
  await app.snapshot("agent");
  await press("Open Claude Code terminal", ".frame-main", "Close terminal");
  await until("Claude Code's own screen beside the agent", () => running().length === 2);
  const views = async () => (await app.send("views", "")).flatMap((window) => window.views);
  const drawn = await until("Claude Code's words on the terminal", async () =>
    (await views()).find((view) => !view.hidden && view.height > 100 && /claude/iu.test(view.text)))
    .catch(async (error) => { console.error(JSON.stringify(await views())); throw error; });
  console.log(`terminal ${drawn.class} ${drawn.width}x${drawn.height} at ${drawn.x},${drawn.y}\n${drawn.text}`);
  await settled(app);
  assert.equal(running().length, 2, "the terminal's Claude Code stays up");
  await app.snapshot("terminal");
  console.log("live run passed: no pool named, then an agent and a terminal on the installed Claude Code");
} catch (error) {
  console.log(app === null ? "no app" : await app.text().catch(() => ""));
  console.log(existsSync(join(state, "host.log")) ? log() : "no host log");
  throw error;
} finally {
  await dispose(app);
}
