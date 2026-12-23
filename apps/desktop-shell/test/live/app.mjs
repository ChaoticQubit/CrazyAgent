import assert from "node:assert/strict";
import { mkdirSync } from "node:fs";
import { resolve } from "node:path";
import { close, dispose, start, until } from "./harness.mjs";

/** Starts the real desktop shell and its host on a throwaway home, saves the pool order through
 * the Pools screen, closes the window, starts again against the host
 * that stayed and reads it back. The app never takes focus. macOS only, from a logged-in session: `node apps/desktop-shell/test/live/app.mjs`,
 * with an optional folder for page snapshots. */
const SAVED = "The account with the least weekly use goes first.";
const shots = process.argv[2] === undefined ? null : resolve(process.argv[2]);

let app = null;
try {
  if (shots !== null) mkdirSync(shots, { recursive: true });
  app = await start(shots);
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
  app = await start(shots);
  assert.equal(app.host, served, "the reopened window reaches the host that stayed");
  await app.page(`location.hash = "#/settings/pools"; return null`);
  await app.shows(SAVED);
  await app.snapshot("reopened");
  await close(app);
  app = null;
  console.log("live run passed: start, read, write, close, reopen");
} finally {
  await dispose(app);
}
