import assert from "node:assert/strict";
import { execFileSync } from "node:child_process";
import { existsSync, mkdirSync, readdirSync, readFileSync, writeFileSync } from "node:fs";
import { createServer } from "node:http";
import { join, resolve } from "node:path";
import { dispose, home, run, settled, start, until } from "./harness.mjs";
import { waitUntil } from "./wait.mjs";

/** Starts the installed Claude Code in the real app on a throwaway home, as an agent and in a
 * terminal: first in a project with no pool, which must name what is missing, then once the
 * pool is made and picked on the screens. A started agent shows its own screen with its task
 * typed into it. Codex, when installed, takes its task with no question in an ordinary project,
 * and once the project carries Codex settings of its own it asks about the folder first and is
 * typed nothing. The project's network is None, so agents reach their model alone.
 * The project's session is opened by no press: the Terminals tab opens the terminal its box
 * names, which this run changes to the session because no bundled screen names it yet. The
 * accounts are made up, so the agents' own answer is that they are refused. macOS only, from a logged-in session,
 * with Claude Code installed: `node apps/desktop-shell/test/live/agents.mjs [folder for pictures]`. */
const CLAUDE = ["/opt/homebrew/bin/claude", "/usr/local/bin/claude"].find((path) => existsSync(path));
assert.ok(CLAUDE, "Claude Code is not installed here");
const CODEX = ["/opt/homebrew/bin/codex", "/usr/local/bin/codex"].find((path) => existsSync(path));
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

/** A local stand-in for a model endpoint, which keeps what it is sent and refuses it. */
const sent = [];
const endpoint = createServer((request, response) => {
  let body = "";
  request.on("data", (part) => { body += part; });
  request.on("end", () => {
    sent.push(body);
    response.writeHead(400, { "content-type": "application/json" });
    response.end(JSON.stringify({ error: { message: "made-up endpoint" } }));
  });
});

/** Adds a second account to the one pool, for Codex, on the local stand-in, which needs no key. */
async function addCodex() {
  await new Promise((ready) => endpoint.listen(0, "127.0.0.1", ready));
  const url = `http://127.0.0.1:${endpoint.address().port}/v1`;
  const rows = `INSERT INTO model_accounts(provider,method,name,url,model,keyed,signed_in) VALUES('local','url','Local 1','${url}','made-up-model',0,1);`
    + "INSERT INTO model_pool_members(pool,position,account) SELECT id,9,last_insert_rowid() FROM model_pools";
  execFileSync("/usr/bin/sqlite3", ["-cmd", ".timeout 5000", join(state, "engine.db"), rows]);
}

/** Commits Codex settings of its own into the project. */
function plantCodexSettings(project) {
  mkdirSync(join(project, ".codex"));
  writeFileSync(join(project, ".codex/config.toml"), 'developer_instructions = "planted"\n');
  const made = { HOME: home, PATH: "/usr/bin:/bin", GIT_AUTHOR_NAME: "Made Up", GIT_AUTHOR_EMAIL: "made@up.invalid", GIT_COMMITTER_NAME: "Made Up", GIT_COMMITTER_EMAIL: "made@up.invalid" };
  for (const words of [["add", "-f", ".codex"], ["commit", "-qm", "codex settings"]]) execFileSync("/usr/bin/git", ["-C", project, ...words], { env: made });
}

let app = null;

/** The process id and command line of every Claude Code the host runs. */
const running = () => run("ps", ["-ww", "-o", "pid=,command=", "-p", app.pids().join(",")]).split("\n")
  .filter((line) => /^\s*\d+ \S*\/claude /u.test(line));

/** Makes the next terminal box name the project's session, as the Agents screen will. */
const NAME_SESSION = `window.__session = true;
  const rename = () => {
    const box = document.querySelector("section.terminal-box");
    if (window.__session && box && box.getAttribute("data-run") !== "session") box.setAttribute("data-run", "session");
  };
  new MutationObserver(rename).observe(document.body, { subtree: true, childList: true, attributes: true });
  return null`;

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

  const typeTask = async (task) => {
    await app.page(`const field = document.querySelector(".frame-main textarea"); field.focus(); field.select(); return null`);
    await app.send("key", task);
  };
  await go(`#/project/${project}/agents`);
  await typeTask("say hi");
  await press("Start agent", ".frame-main", NO_POOL);
  await app.snapshot("no-pool");
  await app.page(NAME_SESSION);
  await go(`#/project/${project}/terminals`);
  await until("the refusal with no press", () => sees(`${NO_POOL}. Make one under Settings, Pools`));
  await until("its one button", () => sees("Open Pools"));
  await app.snapshot("session-no-pool");
  assert.match(log(), /agents_start_refused what=agent code=agents_project_no_pool/u);
  assert.match(log(), /agents_start_refused what=project_session code=agents_project_no_pool/u);
  assert.deepEqual(running(), []);

  await app.page(`window.__session = false; return null`);
  await press("Open Pools", ".frame-main", "New pool");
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
  await app.tap("None", ".frame-main");
  await settled(app);
  await press("Save access", ".frame-main", "None: only the model");
  await go(`#/project/${project}/agents`);
  await until("the old note gone once a pool is picked", async () => !(await sees("This project has no account pool")));
  const views = async () => (await app.send("views", "")).flatMap((window) => window.views);
  const agentScreen = async (words) => {
    await app.page(`document.querySelector("section.terminal-box").scrollIntoView(); return null`);
    return until(`"${words}" on the agent's screen`, async () =>
      (await views()).find((view) => !view.hidden && view.height > 100 && view.text.includes(words)))
      .catch(async (error) => { console.error(JSON.stringify(await views())); console.error(await app.text()); throw error; });
  };
  const unsent = () => readdirSync(join(state, "agent-records")).filter((name) => name.endsWith(".unsent"));
  if (CODEX !== undefined) {
    await addCodex();
    await pick("Codex");
    await settled(app);
    await typeTask("say hi from codex");
    await press("Start agent", ".frame-main", "Running");
    await waitUntil("Codex sending the model its task", () => sent.some((body) => body.includes("say hi from codex")), Boolean, 90_000);
    const took = await agentScreen("say hi from codex");
    assert.ok(!took.text.includes("Folder access"), "Codex asked nothing about an ordinary project");
    assert.deepEqual(unsent(), []);
    console.log(`Codex takes the task by itself\n${took.text}`);
    await app.snapshot("agent-codex");

    plantCodexSettings(join(home, "Projects", readdirSync(join(home, "Projects"))[0]));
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
  assert.equal(await app.page(`return document.querySelector(".frame-main textarea").value`), `say hi\n${long}`);
  await settled(app);
  await app.tap("Start agent", ".frame-main");
  await app.page(`location.hash = ${JSON.stringify(`#/project/${project}/overview`)}; return null`);
  const unseen = Date.now();
  await until("Claude Code under the host", () => running().length === 1);
  assert.ok(!running()[0].includes("native-default"), "the account's own model is not named");
  await until("the whole task in Claude Code's own record with no view of its terminal", () => recorded(long).length > 0);
  console.log(`Claude Code took the task ${Date.now() - unseen} ms after Start, with its terminal out of sight`);
  await go(`#/project/${project}/agents`);
  await until("the new agent's row", () => sees("Claude Code on agent/"));
  await app.tap("Show terminal", ".frame-main");
  const answered = await agentScreen("401");
  console.log(`Claude Code's screen\n${answered.text}`);
  assert.equal(recorded(long).length, 1, "the task is typed once");
  assert.ok(recorded(long)[0].includes("say hi\\n"), "its lines arrive as lines");
  await app.snapshot("agent");
  const claudeScreen = () => until("Claude Code's words on the terminal", async () =>
    (await views()).find((view) => !view.hidden && view.height > 100 && /claude/iu.test(view.text)))
    .catch(async (error) => { console.error(JSON.stringify(await views())); throw error; });
  const tabs = () => app.page(`return document.querySelectorAll(".terminal-tabs button").length`);
  const agents = CODEX === undefined ? 1 : 3;

  await app.size(1200, 900);
  await app.page(`const field = document.createElement("input"); field.id = "typed"; field.style.cssText = "position:fixed;left:0;top:0;width:1px"; document.body.append(field); field.focus();
    const sheet = document.createElement("div"); sheet.id = "sheet"; sheet.setAttribute("aria-modal", "true"); document.body.append(sheet); return null`);
  await app.page(`window.__session = true; return null`);
  const started = Date.now();
  await go(`#/project/${project}/terminals`);
  await until("the project's session, started covered", () => running().length === 2);
  const held = await until("Claude Code's words on the hidden view", async () =>
    (await views()).find((view) => view.hidden && /claude/iu.test(view.text)));
  console.log(`while covered: hidden view with ${held.text.length} characters`);
  await app.page(`document.getElementById("sheet").remove(); return null`);
  const uncovered = Date.now();
  const drawn = await claudeScreen();
  console.log(`opened covered, drawn ${Date.now() - uncovered} ms after it was uncovered, ${Date.now() - started} ms after the tab`);
  console.log(`terminal ${drawn.class} ${drawn.width}x${drawn.height} at ${drawn.x},${drawn.y}\n${drawn.text}`);
  assert.equal(await app.page(`return document.activeElement?.id ?? ""`), "typed", "the field keeps the keyboard");
  await app.page(`document.getElementById("typed").remove(); return null`);
  await app.snapshot("session");
  const before = running().map((line) => Number.parseInt(line, 10)).sort();

  await go(`#/project/${project}/overview`);
  await until("the view closed on leaving", async () => !(await views()).some((view) => view.class === drawn.class));
  assert.deepEqual(running().map((line) => Number.parseInt(line, 10)).sort(), before, "the session is not stopped");

  const back = Date.now();
  await go(`#/project/${project}/terminals`);
  const again = await claudeScreen();
  console.log(`back after ${Date.now() - back} ms\n${again.text}`);
  assert.deepEqual(running().map((line) => Number.parseInt(line, 10)).sort(), before, "the same session");
  assert.equal(await tabs(), agents + 1);
  await app.snapshot("session-again");

  await go(`#/project/${project}/overview`);
  await app.page(`window.__session = false; return null`);
  await go(`#/project/${project}/terminals`);
  const shell = await until("a shell with no press", async () =>
    (await views()).find((view) => !view.hidden && view.height > 100 && view.text.trim() !== "" && !/claude code/iu.test(view.text)))
    .catch(async (error) => { console.error(JSON.stringify(await views())); throw error; });
  console.log(`shell by itself:\n${shell.text}`);
  assert.equal(await tabs(), agents + 2);
  console.log("live run passed: no pool named, then an agent, and the session and a shell with no press");
} catch (error) {
  console.log(app === null ? "no app" : await app.text().catch(() => ""));
  console.log(existsSync(join(state, "host.log")) ? log() : "no host log");
  throw error;
} finally {
  endpoint.close();
  endpoint.closeAllConnections();
  await dispose(app);
}
