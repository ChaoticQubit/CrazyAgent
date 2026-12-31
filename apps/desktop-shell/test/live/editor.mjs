import assert from "node:assert/strict";
import { existsSync, mkdirSync, readFileSync, writeFileSync } from "node:fs";
import { join, resolve } from "node:path";
import { fileURLToPath } from "node:url";
import { installStandIn } from "./editor-stand-in.mjs";
import { editorWindow } from "./editor-window.mjs";
import { dispose, home, keepOffGitHub, passProfile, settled, start, until } from "./harness.mjs";
import { waitUntil } from "./wait.mjs";

/** Opens a project's IDE tab in the real app over a stand-in editor, so nothing is downloaded:
 * progress, then the editor in the window, typing, a sheet over it, leaving and returning, a
 * second project beside it, the questions before an end, its web process killed, a failed start
 * with its way on, a project kept because of its unsaved text, and the editor in a window of its
 * own (`editor-window.mjs`):
 * `node apps/desktop-shell/test/live/editor.mjs [folder for pictures]`. */
const shots = process.argv[2] === undefined ? null : resolve(process.argv[2]);
const ROOT = resolve(fileURLToPath(new URL("../../../..", import.meta.url)));
const START_MS = 120_000;

let app = null;
try {
  if (shots !== null) mkdirSync(shots, { recursive: true });
  mkdirSync(join(home, "Projects"));
  writeFileSync(join(home, "answer"), join(home, "Projects"));
  const [dialog, links] = [join(home, "dialog"), join(home, "links")];
  const answer = (button) => writeFileSync(dialog, button);
  const asked = () => (existsSync(`${dialog}.asked`) ? readFileSync(`${dialog}.asked`, "utf8").trim().split("\n") : []);
  answer("Keep working");
  app = await start(shots, {
    CRAZYAGENT_TEST_FOLDER_ANSWER: join(home, "answer"),
    CRAZYAGENT_TEST_DIALOG_ANSWER: dialog,
    CRAZYAGENT_TEST_LINKS: links,
  });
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
  await passProfile(app);
  await press("Choose folder", ".frame-main", "Set up tools");
  await press("Skip for now", ".frame-main", "Choose your harnesses");
  await press("Skip for now", ".frame-main", "Add an account");
  const create = async (name) => {
    await press("New project", ".frame-main", "Create project");
    await until("the name focused", () => page(`return document.activeElement?.tagName === "INPUT"`));
    await app.send("key", name);
    await keepOffGitHub(app);
    await press("Create project", ".frame-main", "Make a new project folder");
    await press("Confirm", ".ask-panel", "Quick info");
    const id = await page(`return /^#\\/project\\/([^/]+)\\//.exec(location.hash)?.[1] ?? null`);
    assert.notEqual(id, null, "a project opened");
    return id;
  };
  const project = await create("Test");
  const tab = `#/project/${project}/ide`;

  const editor = installStandIn(home, ROOT);
  const found = await page(`return (await window.__TAURI__.core.invoke("editor_ask",
    { project: ${JSON.stringify(project)}, action: "state" })).state`);
  assert.equal(found, "ready", "the stand-in is installed, so the tab asks for no download");
  const data = join(editor.ide, "project", project, "server-data");
  const kept = (folder, name) => (existsSync(join(folder, name)) ? readFileSync(join(folder, name), "utf8") : null);
  const read = (name) => kept(data, name);
  const typed = (words) => until(`"${words}" in the editor`, () => read("typed") === words);

  const views = async () => (await app.send("views", "")).flatMap((window) => window.views);
  const web = async (http) => (await views()).filter((view) => view.class.includes("WebView") && view.http === http);
  const shownEditor = async () => (await web(true)).find((view) => !view.hidden) ?? null;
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
  assert.equal(read("starts"), "slow\n", "leaving and returning made no second server");

  const matches = async () => {
    const [own, [main]] = [await shownEditor(), await web(false)];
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

  await go(`#/project/${project}/overview`);
  await press("Install & use", ".frame-main", "Edit");
  await press("Edit", ".frame-main", "Save");
  await page(`const field = document.querySelector(".frame-main textarea");
    field.focus();
    field.value = ["\x60\x60\x60sh", "echo ran-in-the-editor", "\x60\x60\x60"].join(String.fromCharCode(10));
    field.setSelectionRange(field.value.length, field.value.length);
    return null`);
  await app.send("key", " ");
  await settled(app);
  await press("Save", ".frame-main", "Run in editor");
  await pictures("overview-run");
  await app.tap("Run in editor", ".frame-main");
  await until("the sheet of the run", () => page(`return document.querySelector(".ask-panel .btn.primary:not(:disabled)") !== null`));
  assert.ok(await sees("new terminal of the project's editor"), "the sheet says where it runs");
  await pictures("run-sheet");
  await app.tap("Run", ".ask-panel");
  await until("the line in the editor's terminal", () => /^ran-in-the-editor/mu.test(read("ran") ?? ""));
  await until("word of the run", () => sees("Typed into a new terminal in the editor."));
  await until("the editor on its box", matches);
  await pictures("editor-ran");

  writeFileSync(join(home, "Projects", "Test", "notes.txt"), "one\ntwo\n");
  await until("the file shown", () => page(`return window.__TAURI__.core.invoke("editor_ask",
    { project: ${JSON.stringify(project)}, action: { reveal: { path: "notes.txt", line: 2 } } })
    .then((told) => told.shown === true, () => false)`));
  const asks = () => (read("asked") ?? "").trim().split("\n").map((line) => JSON.parse(line));
  const revealed = asks().find((ask) => ask.kind === "reveal");
  assert.equal(revealed.line, 2);
  assert.ok(revealed.path.endsWith("/Projects/Test/notes.txt"), revealed.path);
  assert.equal(asks().filter((ask) => ask.kind === "terminal").length, 1, "the line ran once");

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

  writeFileSync(join(data, "press-changes"), "");
  await until("an answer to the press", () => read("pressed") !== "");
  assert.notEqual(read("pressed"), "ok\n", "an app that is not in front is not brought there by its editor");
  assert.ok(await page(`return location.hash.startsWith(${JSON.stringify(tab)})`), "the page stays on the editor");

  await go("#/home");
  const other = await create("Other");
  const second = join(editor.ide, "project", other, "server-data");
  await go(`#/project/${other}/ide`);
  await waitUntil("the second editor", () => kept(second, "typed") === "", Boolean, START_MS);
  await appears("the second editor in the window");
  assert.equal(await app.send("editortype", "other"), true);
  await until("the text in the second editor", () => kept(second, "typed") === "other");
  assert.equal((await web(true)).length, 2, "the first editor stays loaded");
  await go(tab);
  await appears("the first editor again");
  assert.equal(await app.send("editortype", "?"), true);
  await typed("hello again!?");
  assert.equal(read("loads"), loads, "the first editor kept its unsaved text");
  await go(`#/project/${project}/agents`);
  await hides("the first editor hidden on the Agents tab");
  const late = await page(`const at = { project: ${JSON.stringify(project)}, rect: [10, 100, 300, 300], viewport: window.innerHeight, covered: false };
    return window.__TAURI__.core.invoke("editor_place", at).then(() => "placed", String)`);
  assert.equal(late, "editor_view_missing", "a place that lands late is refused");
  assert.equal(await shownEditor(), null, "and shows no editor over another tab");
  await go(tab);
  await appears("the first editor after a late place");
  assert.deepEqual(await app.send("capture", ""), [2, 2, 2], "no camera and no microphone");

  await app.send("quit", "");
  await until("the question before a quit", () => asked().length === 1);
  await app.send("close", "");
  await until("the question before the window closes", () => asked().length === 2);
  assert.match(asked()[0], /files that are not saved/u);
  await settled(app);
  assert.equal(app.shell.exitCode, null, "the app stays when the owner keeps working");
  await app.tap("Close editor", ".frame-main");
  await until("the question before one editor closes", () => asked().length === 3);
  assert.equal(await app.send("editortype", "."), true);
  await typed("hello again!?.");
  await pictures("editor-bar");
  answer("Close anyway");
  await app.tap("Close editor", ".frame-main");
  await until("the closed editor", () => sees("The editor is closed."));
  assert.equal((await web(true)).length, 1, "only the closed editor's view is gone");
  await pictures("editor-closed");
  editor.probe(true);
  await app.tap("Open the editor", ".frame-main");
  await appears("the editor opened again", START_MS);
  await until("the page's own tries", () => read("probed") !== null);
  console.log(`links opened with no press: ${JSON.stringify(kept(home, "links"))}; clipboard: ${read("probed")}`);
  assert.equal(kept(home, "links"), null, "a page opens no browser link by itself");
  assert.equal(read("pasted"), null);
  assert.doesNotMatch(read("probed"), /private clipboard/u, "a page reads no clipboard by itself");
  editor.probe(false);
  assert.equal(await app.send("editortype", "@"), true);
  await until("the link of a press in the browser", () => kept(home, "links") === "https://pressed.example.invalid/\n");

  const [before, ownLoads] = [(await shownEditor()).pid, read("loads")];
  assert.ok(before > 1, "the editor's web process is known");
  process.kill(before, "SIGKILL");
  await until("the editor loaded again", () => Number(read("loads")) === Number(ownLoads) + 1);
  await until("word of it", () => sees("text that was not saved may be gone"));
  await pictures("editor-lost");
  await waitUntil("the new web process", async () => (await shownEditor())?.pid ?? 0, (pid) => pid > 1 && pid !== before, 30_000);
  process.kill((await shownEditor()).pid, "SIGKILL");
  await until("the sentence after a second end", () => sees("stopped working more than once"));
  assert.equal(await shownEditor(), null, "no blank view stays");
  await pictures("editor-crashed");
  await app.tap("Try again", ".frame-main");
  await appears("the editor after its page stopped", START_MS);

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
  const failing = Date.now();
  await go(tab);
  await waitUntil("the failure", () => sees("The editor stopped while it was starting."), Boolean, START_MS);
  const waited = Math.round((Date.now() - failing) / 1000);
  console.log(`late failure: its sentence shown after ${waited} s`);
  assert.ok(waited >= 14, "the failure came after the limit of one request");
  assert.equal(await link(), "connected", "a start that fails late leaves the app's link up");
  assert.equal(await shownEditor(), null, "no stale editor is shown");
  assert.ok((await titles()).includes("Close Window"));
  assert.doesNotMatch(await text(), /editor_/u);
  await pictures("editor-failed");
  editor.mode("fast");
  await app.tap("Try again", ".frame-main");
  await appears("the editor after Try again", START_MS);
  await until("the editor on its box", matches);
  await typed("");

  assert.equal(await app.send("editortype", "kept"), true);
  await typed("kept");
  answer("Keep working");
  const questions = asked().length;
  await go(`#/project/${project}/settings-remove`);
  await press("Remove from dashboard (keep files)", ".frame-main", "Remove a project from CrazyAgent");
  await until("the sheet's button", () => page(`return document.querySelector(".ask-panel .btn.primary:not(:disabled)") !== null`));
  await app.tap("Confirm", ".ask-panel");
  await until("the question before a project goes", () => asked().length === questions + 1);
  assert.match(asked().at(-1), /the editor of \u{201c}Test\u{201d}, which has files that are not saved/u);
  await until("the sheet to close", () => page(`return document.querySelector(".ask-panel") === null`));
  await go(tab);
  await appears("the editor of the project the owner kept");
  await typed("kept");
  answer("Close anyway");

  const [first, twin] = [{ id: project, name: "Test" }, { id: other, name: "Other" }];
  await editorWindow({ app, editor, first, second: twin, go, press, asked, answer, pictures, shots });
  await app.tap("Open in its own window", ".frame-main");
  await until("the editor in its own window at the end", async () => (await app.send("views", "")).some((each) => each.visible && each.title === "Test IDE"));

  for (const name of ["build/.download", "build-state.json"]) {
    assert.ok(!existsSync(join(editor.ide, name)), `nothing was fetched: ${name}`);
  }
  app.assertThrowaway();
  await app.send("quit", "");
  await until("the app to end", () => app.shell.exitCode !== null || app.shell.signalCode !== null);
  assert.equal(app.shell.exitCode, 0, "a quit the owner agreed to ends the app");
  console.log("editor: pass");
} finally {
  await dispose(app);
}
