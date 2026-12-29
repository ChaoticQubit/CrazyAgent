import assert from "node:assert/strict";
import { existsSync, mkdirSync, readFileSync, writeFileSync } from "node:fs";
import { join, resolve } from "node:path";
import { fileURLToPath } from "node:url";
import { installStandIn } from "./editor-stand-in.mjs";
import { close, dispose, home, settled, start, until } from "./harness.mjs";
import { waitUntil } from "./wait.mjs";

/** Opens a project's IDE tab in the real app over a stand-in editor, so nothing is downloaded:
 * progress, then the editor in the window, typing, a sheet over it, leaving and returning, and
 * a failed start with its way on:
 * `node apps/desktop-shell/test/live/editor.mjs [folder for pictures]`. */
const shots = process.argv[2] === undefined ? null : resolve(process.argv[2]);
const ROOT = resolve(fileURLToPath(new URL("../../../..", import.meta.url)));
const START_MS = 120_000;

let app = null;
try {
  if (shots !== null) mkdirSync(shots, { recursive: true });
  mkdirSync(join(home, "Projects"));
  writeFileSync(join(home, "answer"), join(home, "Projects"));
  app = await start(shots, { CRAZYAGENT_TEST_FOLDER_ANSWER: join(home, "answer") });
  const page = (body) => app.page(body);
  const text = () => page(`return document.querySelector(".frame-main")?.innerText ?? ""`);
  const sees = async (words) => (await page(`return document.body.innerText`)).includes(words);
  const press = async (name, within, then) => {
    await settled(app);
    await app.tap(name, within);
    await until(`"${then}" after ${name}`, () => sees(then))
      .catch(async (error) => { console.error(await page(`return document.body.innerText`)); throw error; });
  };
  const go = async (hash) => {
    await page(`location.hash = ${JSON.stringify(hash)}; return null`);
    await settled(app);
  };

  await app.size(1100, 760);
  await go("#/home");
  await press("Choose folder", ".frame-main", "Set up tools");
  await press("Skip for now", ".frame-main", "Add an account");
  await press("New project", ".frame-main", "Create project");
  await until("the name focused", () => page(`return document.activeElement?.tagName === "INPUT"`));
  await app.send("key", "Test");
  const publish = await until("the publish switch", () => page(`
    const found = [...document.querySelectorAll(".frame-main [role=switch]")]
      .find((each) => (each.getAttribute("aria-label") ?? each.parentElement.innerText).includes("Publish this project"));
    if (!found) return null;
    found.scrollIntoView({ block: "center" });
    const box = found.getBoundingClientRect();
    return Math.round(box.x + box.width / 2) + " " + Math.round(box.y + box.height / 2);`));
  await app.send("mouse", `${publish} 0`);
  await settled(app);
  await app.tap("Create project", ".frame-main");
  await until("the folder's sheet", () => sees("Make a new project folder"))
    .catch(async (error) => { console.error(await text()); throw error; });
  await press("Confirm", ".ask-panel", "Make this project a git repository");
  await press("Confirm", ".ask-panel", "Open project");
  await press("Open project", ".frame-main", "Quick info");
  const project = await page(`return /^#\\/project\\/([^/]+)\\//.exec(location.hash)?.[1] ?? null`);
  assert.notEqual(project, null, "a project opened");
  const tab = `#/project/${project}/ide`;

  const editor = installStandIn(home, ROOT);
  const found = await page(`return (await window.__TAURI__.core.invoke("editor_ask",
    { project: ${JSON.stringify(project)}, action: "state" })).state`);
  assert.equal(found, "ready", "the stand-in is installed, so the tab asks for no download");
  const data = join(editor.ide, "project", project, "server-data");
  const read = (name) => (existsSync(join(data, name)) ? readFileSync(join(data, name), "utf8") : null);
  const typed = (words) => until(`"${words}" in the editor`, () => read("typed") === words);

  const views = async () => (await app.send("views", "")).flatMap((window) => window.views);
  const web = async (http) => (await views()).find((view) => view.class.includes("WebView") && view.http === http) ?? null;
  const shownEditor = async () => {
    const view = await web(true);
    return view !== null && !view.hidden ? view : null;
  };
  const appears = (what, ms = 30_000) => waitUntil(what, shownEditor, (view) => view !== null, ms)
    .catch(async (error) => { console.error(await text()); throw error; });
  const hides = (what) => until(what, async () => (await shownEditor()) === null);
  const link = async () => (await page(`return window.__TAURI__.core.invoke("shell_status")`)).state;
  const titles = async () => (await app.send("menus", "")).flat();

  const pictures = async (name) => {
    if (shots === null) return;
    for (const [width, height] of [[1100, 760], [760, 560]]) {
      await app.size(width, height);
      for (const theme of ["light", "dark"]) {
        await page(`document.documentElement.dataset.theme = ${JSON.stringify(theme)}; return null`);
        await settled(app);
        if (name === "editor-shown") await until("the editor on its box", matches);
        await app.send("compose", join(shots, `${name}-${theme}-${width}.png`));
      }
    }
    await page(`document.documentElement.removeAttribute("data-theme"); return null`);
    await app.size(1100, 760);
    await settled(app);
  };

  editor.mode("slow");
  const began = Date.now();
  await page(`location.hash = ${JSON.stringify(tab)}; return null`);
  await until("the start shown", () => sees("Starting the editor."));
  assert.ok(await page(`const bar = document.querySelector(".editor-progress"); return !bar.hidden && !bar.hasAttribute("value")`), "a bar moves");
  assert.equal(await shownEditor(), null, "no editor before it listens");
  await pictures("editor-starting");
  await go(`#/project/${project}/overview`);
  assert.equal(await link(), "connected", "a slow start leaves the app's own link up");
  await go(tab);
  await until("the start shown again", () => sees("Starting the editor."));
  await waitUntil("eleven seconds, past what one request may take", () => Date.now() - began, (ms) => ms > 14_000, START_MS);
  assert.equal(await link(), "connected", "the link stays up after the lost answer");
  assert.ok(await sees("Starting the editor."), await text());
  await appears("the editor after a slow start", START_MS);
  console.log(`slow start: editor shown after ${Math.round((Date.now() - began) / 1000)} s`);

  const matches = async () => {
    const [own, main] = [await shownEditor(), await web(false)];
    const box = await page(`const at = document.querySelector(".editor-screen").getBoundingClientRect();
      return [at.left, at.top, at.width, at.height, window.innerHeight]`);
    if (own === null) return null;
    const off = [own.x - main.x - box[0], own.y - main.y - (main.height - box[4]) - box[1], own.width - box[2], own.height - box[3]];
    return off.every((side) => Math.abs(side) <= 1) ? off : null;
  };
  await until("the editor on its box", matches);
  await typed("");
  assert.equal(await app.send("editortype", "hello"), true, "the editor has the keys once shown");
  await typed("hello");
  const mine = await titles();
  assert.ok(mine.includes("Paste") && !mine.includes("Close Window") && !mine.includes("Undo"), `the editor's menu: ${mine}`);
  await pictures("editor-shown");
  await until("the editor on its box after a resize", matches);

  await app.send("key", "x");
  await app.send("stroke", "40 k cmd");
  await until("a sheet", () => page(`return document.querySelector("[role=dialog], dialog[open]") !== null`));
  await hides("the editor hidden under the sheet");
  assert.ok((await titles()).includes("Close Window"), "the default menu is back under a sheet");
  await pictures("editor-covered");
  await app.send("stroke", "53 escape bare");
  await appears("the editor after the sheet");
  assert.equal(await app.send("editortype", " again"), true, "the editor has the keys again");
  await typed("hello again");

  const loads = read("loads");
  await go(`#/project/${project}/agents`);
  await hides("the editor hidden on the Agents tab");
  assert.ok((await titles()).includes("Close Window"), "the default menu is back on another tab");
  await pictures("editor-left");
  await go(tab);
  await appears("the editor again");
  assert.equal(await app.send("editortype", "!"), true);
  await typed("hello again!");
  assert.equal(read("loads"), loads, "the kept editor was not loaded again");

  editor.mode("fail");
  const server = Number(read("pid"));
  assert.ok(Number.isInteger(server) && server > 1, "the stand-in named its process");
  await go(`#/project/${project}/agents`);
  process.kill(server);
  await until("the stand-in to end", () => {
    try {
      process.kill(server, 0);
      return false;
    } catch {
      return true;
    }
  });
  await go(tab);
  await waitUntil("the failure", () => sees("The editor stopped while it was starting."), Boolean, START_MS);
  assert.equal(await shownEditor(), null, "no stale editor is shown");
  assert.ok((await titles()).includes("Close Window"));
  assert.doesNotMatch(await text(), /editor_/u);
  await pictures("editor-failed");
  editor.mode("fast");
  await app.tap("Try again", ".frame-main");
  await appears("the editor after Try again", START_MS);
  await until("the editor on its box", matches);
  await typed("");

  for (const name of ["build/.download", "build-state.json"]) {
    assert.ok(!existsSync(join(editor.ide, name)), `nothing was fetched: ${name}`);
  }
  app.assertThrowaway();
  await close(app);
  console.log("editor: pass");
} finally {
  await dispose(app);
}
