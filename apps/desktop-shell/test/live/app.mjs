import assert from "node:assert/strict";
import { mkdirSync, writeFileSync } from "node:fs";
import { join, resolve } from "node:path";
import { close, createLocally, dispose, home, settled, start, until } from "./harness.mjs";

/** Starts the real desktop shell and its host on a throwaway home, checks that the page runs
 * while nothing is asked of it, saves the pool order through
 * the Pools screen, closes the window, starts again against the host
 * that stayed, reads it back, opens Clone from GitHub from Home signed out, sees a folder put in
 * the projects folder on coming back to Home, then makes a project, opens a shell terminal in it and closes. The app never takes focus. macOS only, from a logged-in session: `node apps/desktop-shell/test/live/app.mjs`,
 * with an optional folder for page snapshots. */
const UNASKED_MS = 5000;
const BEAT_MS = 100;
const SAVED = "The account with the least weekly use goes first.";
const shots = process.argv[2] === undefined ? null : resolve(process.argv[2]);

let app = null;
try {
  if (shots !== null) mkdirSync(shots, { recursive: true });
  const answers = { CRAZYAGENT_TEST_FOLDER_ANSWER: join(home, "answer") };
  mkdirSync(join(home, "Projects"));
  writeFileSync(answers.CRAZYAGENT_TEST_FOLDER_ANSWER, join(home, "Projects"));
  app = await start(shots, answers);
  assert.equal(await app.send("responder", ""), "page", "the page has the keys as the window opens");
  const status = await app.page(`return window.__TAURI__.core.invoke("shell_status")`);
  assert.equal(status.state, "connected");
  await app.page(`globalThis.beats = 0; globalThis.beating = setInterval(() => { beats += 1; }, ${BEAT_MS}); return null`);
  const left = Date.now();
  await until("the time the page is left alone", () => Date.now() - left >= UNASKED_MS);
  const beats = await app.page(`clearInterval(beating); return beats`);
  console.log(`the page's timer ran ${beats} times in ${UNASKED_MS} ms with nothing asked of the page`);
  assert.ok(beats > UNASKED_MS / BEAT_MS / 2, "the page runs by itself, as one the owner sees does");
  await app.page(`location.hash = "#/settings/pools"; return null`);
  await app.shows("How every pool picks an account");
  assert.ok(!(await app.text()).includes(SAVED), "a fresh home has another order");
  await app.tap("Balanced");
  await app.shows("Every pool now defaults to it.");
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
  await press("Choose folder", ".frame-main", "Set up tools");
  await app.snapshot("set-up-tools");
  await press("Skip for now", ".frame-main", "Add an account");
  await press("Clone from GitHub", ".frame-main", "Sign in to GitHub to see your repositories.");
  await app.snapshot("clone-signed-out");
  await press("Go to GitHub settings", ".frame-main", "Sign in with GitHub");
  mkdirSync(join(home, "Projects", "cloned-by-hand"));
  await app.page(`location.hash = "#/home"; return null`);
  await app.shows("cloned-by-hand");
  await app.snapshot("home-with-folder");
  await press("New project", ".frame-main", "Create project");
  await app.page(`document.querySelector(".frame-main input").focus(); return null`);
  await app.send("key", "Shells");
  await createLocally(app);
  await press("Create project", ".frame-main", "Make a new project folder");
  await press("Confirm", ".ask-panel", "Make this project a git repository");
  await press("Confirm", ".ask-panel", "Quick info");
  await press("Terminals", undefined, "New shell");
  await press("New shell", ".frame-main", "Close terminal");
  const views = async () => (await app.send("views", "")).flatMap((window) => window.views)
    .filter((view) => view.class === "CrazyAgentNativeTerminalView");
  await until("a shell's prompt on a terminal the owner sees", async () =>
    (await views()).some((view) => !view.hidden && view.text.trim() !== ""))
    .catch(async (error) => { console.error(JSON.stringify(await views())); throw error; });
  const seen = async () => (await views()).some((view) => !view.hidden);
  await app.page(`
    const [{ createMount }, { view }] = [await import("./mount.js"), await import("./view.js")];
    const at = document.querySelector(".frame-main").appendChild(document.createElement("div"));
    const page = (nodes) => view({ root: 0, nodes }, "probe");
    const empty = [{ component: { kind: "stack", direction: "column", gap: 2 } }];
    const mount = createMount(document, at, { act: () => { mount.update(page(empty)); return true; }, retry() {} });
    mount.update(page(empty));
    mount.update(page([
      { component: { kind: "drawer", title: "Probe drawer", close: "keep" }, children: [1] },
      { component: { kind: "button", label: "Cancel", action: { id: "keep", inputs: [] } } },
    ]));
    return null`);
  await until("the terminal hidden under a dialog", async () => !await seen());
  assert.equal(await app.page(`return document.activeElement.getAttribute("role")`), "dialog", "the focus moved in");
  await app.snapshot("drawer-over-terminal");
  await app.send("key", "\u001b");
  await until("Esc to close the dialog", () => app.page(`return document.querySelector(".page-overlay") === null`));
  await until("the terminal back once the dialog closed", seen);
  console.log("a dialog hid the native terminal and Esc brought it back");
  await close(app);
  app = null;
  console.log("live run passed: start, read, write, close, reopen, quit with a terminal");
} finally {
  await dispose(app);
}
