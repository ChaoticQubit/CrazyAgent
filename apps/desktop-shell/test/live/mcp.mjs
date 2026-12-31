import assert from "node:assert/strict";
import { existsSync, mkdirSync, readdirSync, readFileSync, writeFileSync } from "node:fs";
import { createServer } from "node:http";
import { join, resolve } from "node:path";
import { agree, dispose, home, keepOffGitHub, passProfile, settled, start, until } from "./harness.mjs";
import { addClaudeAccount, assertNoAccountOutside, assertSealed, closeNetwork, hands, standIn, watch } from "./stand-in.mjs";

/** Adds an MCP server at a web address that wants a key on the pages of the real app, on a
 * throwaway home, approves it and saves its key. The project's network is None, so the
 * installed Claude Code is started without the server and its relay. The run fails when the
 * pages do not say who sees the key, when the server is asked anything, when an agent's file
 * names it, when a file or a prompt outside the key store holds the key, or when a sandbox
 * could let an agent past this computer. macOS only, from a logged-in session, with Claude
 * Code installed: `node apps/desktop-shell/test/live/mcp.mjs [folder for pictures]`. */
const SECRET = "mk-canary-5521-qwerty";
const shots = process.argv[2] === undefined ? null : resolve(process.argv[2]);
const state = join(home, "Library/Application Support/CrazyAgent/host");

/** The files under a folder that hold a text. */
const holding = (folder, text) => readdirSync(folder, { recursive: true, withFileTypes: true })
  .filter((entry) => entry.isFile()).map((entry) => join(entry.parentPath, entry.name))
  .filter((path) => readFileSync(path).includes(text));

const model = await standIn();
let asked = 0;
const docs = createServer((_, response) => { asked += 1; response.writeHead(401).end(); });
await new Promise((ready) => docs.listen(0, "127.0.0.1", ready));
let app = null;
let watched = null;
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
  const { type } = hands({ app, settled, until });
  await go("#/home");
  await passProfile(app);
  await press("Choose folder", ".frame-main", "Set up tools");
  await press("Skip for now", ".frame-main", "Choose your harnesses");
  await press("Skip for now", ".frame-main", "Add an account");
  await press("New project", ".frame-main", "Create project");
  await until("the name focused", () => app.page(`return document.activeElement?.tagName === "INPUT"`));
  await keepOffGitHub(app);
  await app.send("key", "Test");
  await app.send("key", "\r");
  await until("the folder's sheet after Enter", () => sees("Make a new project folder"));
  await press("Confirm", ".ask-panel", "Quick info");
  const project = await app.page(`return /^#\\/project\\/([^/]+)\\//.exec(location.hash)?.[1] ?? null`);
  assert.notEqual(project, null, "a project opened");
  await closeNetwork({ agree, app, go, settled, until }, project);

  await go("#/settings/plugins");
  await press("Add MCP server", ".frame-main", "Command on this computer");
  await app.tap("URL", ".frame-main");
  await until("the key headers", () => app.page(`return document.querySelector("[id$='-field-headers']") !== null`));
  await type("[id$='-field-name']", "docs");
  await type("[id$='-field-url']", `http://127.0.0.1:${docs.address().port}/mcp`);
  await type("[id$='-field-headers']", "Authorization");
  await settled(app);
  await app.snapshot("form");
  await app.tap("Add server", ".frame-main form");
  await until("the server waiting", () => sees("Needs approval"));
  await press("Approve", ".frame-main", "never those of an address");
  await app.snapshot("approve");
  await press("Confirm", ".ask-panel", "Agents never see these keys.");
  await app.tap("Save key", ".frame-main");
  await until("the key sheet", () => app.page(`return document.getElementById("ask-key") !== null`));
  assert.ok(await sees("agents never see it"), "the sheet says who sees the key");
  await app.snapshot("key-sheet");
  await type("#ask-key", SECRET);
  await press("Save key", ".ask-panel", "Key saved");
  await settled(app);
  await app.snapshot("saved");

  await addClaudeAccount({ app, go, press, settled, until }, state, model.url);
  await go(`#/project/${project}/agents`);
  const prompted = () => model.sent.length > 0;
  const files = () => holding(join(state, "agents"), "mcpServers").filter((path) => path.endsWith("crazyagent-mcp.json"));
  await until("Claude Code started", async () => prompted() || files().length > 0
    || (await app.send("views", "")).some((window) => window.views.some((view) => /claude/iu.test(view.text))));
  assert.deepEqual(files().filter((path) => readFileSync(path, "utf8").includes("docs")), [], "None gives no server by address");
  assert.equal(asked, 0, "nothing asked the server");
  const held = holding(home, SECRET).map((path) => path.slice(home.length));
  console.log(`files that hold the key: ${held.join(", ") || "none"}`);
  assert.deepEqual(holding(join(state, "agents"), SECRET), [], "an agent's folder holds the key");
  assert.deepEqual(held.filter((path) => path.startsWith("/Projects") || path.endsWith(".log") || path.includes("engine.db")), []);
  assert.ok(!JSON.stringify(model.sent).includes(SECRET), "the model was told the key");
  assertSealed(state, model.url);
  assertNoAccountOutside(state);
  await watched.assertNone();
  console.log("live run passed: a server's key was saved on the pages, and an agent on the network None got neither");
} catch (error) {
  console.log(app === null ? "no app" : await app.text().catch(() => ""));
  console.log(existsSync(join(state, "host.log")) ? readFileSync(join(state, "host.log"), "utf8").split("\n").slice(-30).join("\n") : "no host log");
  throw error;
} finally {
  watched?.close();
  model.close();
  docs.close();
  docs.closeAllConnections();
  await dispose(app);
}
