import assert from "node:assert/strict";
import { mkdirSync, writeFileSync } from "node:fs";
import { join, resolve } from "node:path";
import { close, dispose, home, settled, start, until } from "./harness.mjs";

/** Starts the real desktop shell and its host on a throwaway home, saves the pool order through
 * the Pools screen, closes the window, starts again against the host
 * that stayed, reads it back, then makes a project, opens a shell terminal in it and closes. The app never takes focus. macOS only, from a logged-in session: `node apps/desktop-shell/test/live/app.mjs`,
 * with an optional folder for page snapshots. */
const SAVED = "The account with the least weekly use goes first.";
const shots = process.argv[2] === undefined ? null : resolve(process.argv[2]);

let app = null;
try {
  if (shots !== null) mkdirSync(shots, { recursive: true });
  const answers = { CRAZYAGENT_TEST_FOLDER_ANSWER: join(home, "answer") };
  mkdirSync(join(home, "Projects"));
  writeFileSync(answers.CRAZYAGENT_TEST_FOLDER_ANSWER, join(home, "Projects"));
  app = await start(shots, answers);
  const status = await app.page(`return window.__TAURI__.core.invoke("shell_status")`);
  assert.equal(status.state, "connected");
  await app.page(`location.hash = "#/settings/pools"; return null`);
  await app.shows("How every pool picks an account");
  assert.ok(!(await app.text()).includes(SAVED), "a fresh home has another order");
  await app.tap("Balanced");
  await until("the save, pressed again while the page drops presses after a redraw", async () => {
    await app.tap("Save for every pool");
    return (await app.text()).includes("Every pool now defaults to it.");
  });
  await app.snapshot("saved");
  const served = app.host;
  await close(app);
  app = await start(shots, answers);
  assert.equal(app.host, served, "the reopened window reaches the host that stayed");
  await app.page(`location.hash = "#/settings/pools"; return null`);
  await app.shows(SAVED);
  await app.snapshot("reopened");
  await app.page(`location.hash = "#/home"; return null`);
  await app.shows("Choose your projects folder");
  const sees = async (words) => (await app.page(`return document.body.innerText`)).includes(words);
  const press = async (name, within, then) => {
    await settled(app);
    await app.tap(name, within);
    await until(`"${then}" after ${name}`, () => sees(then))
      .catch(async (error) => { console.error(await app.page(`return document.body.innerText`)); throw error; });
  };
  await press("Choose folder", ".frame-main", "asks you to choose a folder");
  await press("Choose folder", ".ask-panel", "Confirm");
  await press("Confirm", ".ask-panel", "Install graphify");
  await press("Skip for now", ".frame-main", "Add an account");
  await press("New project", ".frame-main", "Create project");
  await app.page(`document.querySelector(".frame-main input").focus(); return null`);
  await app.send("key", "Shells");
  await press("Create project", ".frame-main", "asks you to confirm");
  await press("Confirm", ".ask-panel", "Created Shells");
  await press("Open project", ".frame-main", "Quick info");
  await press("Terminals", undefined, "New shell");
  await press("New shell", ".frame-main", "Close terminal");
  const views = async () => (await app.send("views", "")).flatMap((window) => window.views)
    .filter((view) => view.class === "CrazyAgentNativeTerminalView");
  await until("a shell's prompt on a terminal the owner sees", async () =>
    (await views()).some((view) => !view.hidden && view.text.trim() !== ""))
    .catch(async (error) => { console.error(JSON.stringify(await views())); throw error; });
  await close(app);
  app = null;
  console.log("live run passed: start, read, write, close, reopen, quit with a terminal");
} finally {
  await dispose(app);
}
