import assert from "node:assert/strict";
import { existsSync, readFileSync } from "node:fs";
import { loadavg } from "node:os";
import { join } from "node:path";
import { marked, probeSwitches, steps } from "./editor-switch-probe.mjs";
import { frontPid, until } from "./harness.mjs";

const ROUNDS = 5;
const SWITCHES = 30;
/** What a return may take. A closed window is held to it by the middle round, a switch back by
 * every one. Each is printed with the load, a switch with its steps. */
const BACK_MS_MAX = 50;
const middle = (times) => times.toSorted((one, other) => one - other)[Math.floor(times.length / 2)];
const PLACE = "{{120, 160}, {900, 620}}";

/** The numbers of a rectangle as AppKit writes it. */
const numbers = (text) => text.match(/-?[\d.]+/gu).map(Number);

/** Moves the editor of a project to a window of its own and back in the real app: typing there,
 * its size and place, its title, light and dark, a page that tries to close it, a second one
 * beside it, a quit the owner stops, the ways back with the time each takes, and a project
 * removed while its editor is out. Inputs: the running app and `editor`, its stand-in; `first`
 * and `second`, two projects with an open editor as `{id, name}`; how to `go` to an address and
 * `press` a button until words show; `asked`, the questions so far; `answer`, which sets the
 * next one's; `pictures`, which draws the main window, and the folder `shots` or null. It ends
 * in the first project's tab, its editor there. */
export async function editorWindow({ app, editor, first, second, go, press, asked, answer, pictures, shots }) {
  const tab = ({ id }) => `#/project/${id}/ide`;
  const title = ({ name }) => `${name} IDE`;
  const kept = ({ id }, name) => {
    const file = join(editor.ide, "project", id, "server-data", name);
    return existsSync(file) ? readFileSync(file, "utf8") : null;
  };
  const windows = () => app.send("views", "");
  const isEditor = (view) => view.http === true && !view.hidden;
  const own = async (project) => (await windows()).find((each) => each.visible && each.title === title(project) && each.views.some(isEditor)) ?? null;
  const inTab = async () => (await windows()).some((each) => each.views.some((view) => view.http === false) && each.views.some(isEditor));
  const stays = () => {
    assert.notEqual(frontPid(), app.shell.pid, "the app took the front");
    assert.equal(app.shell.exitCode, null);
  };
  const out = async (project) => {
    await app.tap("Open in its own window", ".frame-main");
    const found = await until(`the window of ${project.name}`, () => own(project));
    assert.equal(found.alpha, 0, "the test shows no window");
    assert.equal(found.views.filter((view) => view.class.includes("WebView")).length, 1, "it holds the editor and no page");
    await until("word of it in the tab", () => app.page(`return document.querySelector(".editor-away:not([hidden])") !== null`));
    assert.equal(await inTab(), false, "the tab shows no editor");
    stays();
    return found;
  };
  const types = async (project, words, all) => {
    assert.equal(await app.send("owntype", `${title(project)} | ${words}`), true, "its window has the keys");
    await until(`"${all}" in the editor`, () => kept(project, "typed") === all);
  };
  const load = () => loadavg()[0].toFixed(0);

  await go(tab(first));
  await until("the editor in its tab", inTab);
  const [loads, text] = [kept(first, "loads"), kept(first, "typed")];
  const opened = await out(first);
  console.log(`own window: first opened at ${opened.frame}, its bar ${opened.bar}`);
  await types(first, "+", `${text}+`);
  assert.ok(!(await app.send("menus", "")).flat().includes("Close Window"), "the editor's menu stays");

  await app.send("ownframe", `${title(first)} | ${PLACE}`);
  const fills = async () => {
    const found = await own(first);
    const view = found.views.find(isEditor);
    const [, , width, height] = numbers(found.frame);
    return view.x === 0 && Math.abs(view.y - found.bar) <= 1 && view.width === width && Math.abs(view.height - (height - found.bar)) <= 1;
  };
  await until("the editor to fill its resized window", fills);
  for (const theme of ["light", "dark"]) {
    await app.page(`await window.__TAURI__.core.invoke("window_theme", { choice: "${theme}" }); return null`);
    if (shots !== null) await app.send("ownpicture", `${title(first)} | ${join(shots, `editor-own-${theme}.png`)}`);
  }
  await app.page(`await window.__TAURI__.core.invoke("window_theme", { choice: "system" }); return null`);
  await pictures("editor-away");

  const count = (await windows()).length;
  await app.send("ownjs", `${title(first)} | window.close(); self.close(); document.title = "Not yours"; moveTo(0, 0); resizeTo(300, 300); return null`);
  assert.equal(await app.send("ownjs", `${title(first)} | return window.open("about:blank") === null`), true, "its page opens no window");
  await app.tap("Bring it forward", ".frame-main");
  assert.equal((await windows()).length, count);
  assert.deepEqual(numbers((await own(first)).frame), numbers(PLACE), "its page neither closes, moves nor names the window");
  stays();

  await go(tab(second));
  await until("the second editor in its tab", inTab);
  await out(second);
  assert.notEqual(await own(first), null, "both have a window");
  await app.tap("Show it here", ".frame-main");
  await until("the second editor in its tab again", inTab);
  assert.equal(await own(second), null);

  answer("Keep working");
  const questions = asked().length;
  await app.send("close", "");
  await until("the question before the main window closes", () => asked().length === questions + 1);
  assert.notEqual(await own(first), null, "the window stays when the owner keeps working");
  stays();
  answer("Close anyway");

  await go(tab(first));
  await until("word of the window in its tab", () => app.page(`return document.querySelector(".editor-away:not([hidden])") !== null`));
  const closes = [];
  for (let round = 0; round < ROUNDS; round += 1) {
    if (round > 0) assert.deepEqual(numbers((await out(first)).frame), numbers(PLACE), "it opens where it was");
    const ms = await app.send("back", title(first));
    assert.notEqual(ms, null, "the editor returned to the tab");
    closes.push(ms);
    await until("the bar over the editor", () => app.page(`return document.querySelector(".editor-away[hidden]") !== null`));
    assert.equal(await own(first), null, "its window is gone");
  }
  console.log(`own window closed to editor in the tab: ${closes.map((ms) => ms.toFixed(1)).join(", ")} ms at load ${load()}`);
  assert.equal(await app.send("editortype", "-"), true, "the editor has the keys back");
  await until("the text typed after the return", () => kept(first, "typed") === `${text}+-`);
  assert.equal(kept(first, "loads"), loads, "it was never loaded again");

  const switches = [];
  await probeSwitches(app);
  for (let round = 0; round < SWITCHES; round += 1) {
    await go(`#/project/${first.id}/agents`);
    await until("the editor hidden", async () => !(await inTab()));
    const ms = await app.send("back", `js ${marked(tab(first))}`);
    assert.notEqual(ms, null, "the editor returned with its tab");
    switches.push(ms);
    await until("the editor's place answered", async () => (await steps(app)).includes("editor_place<"));
    console.log(`switch ${round + 1}: shown ${ms.toFixed(1)} ms; ${await steps(app)}`);
  }
  console.log(`another tab back to the editor: ${switches.map((ms) => ms.toFixed(1)).join(", ")} ms at load ${load()}`);
  assert.equal(kept(first, "loads"), loads);

  await go(tab(second));
  await until("the second editor in its tab", inTab);
  await out(second);
  await go(`#/project/${second.id}/settings-remove`);
  await press("Remove from dashboard (keep files)", ".frame-main", "Remove a project from CrazyAgent");
  await until("the sheet's button", () => app.page(`return document.querySelector(".ask-panel .btn.primary:not(:disabled)") !== null`));
  const removed = Date.now();
  await app.tap("Confirm", ".ask-panel");
  await until("the window of a removed project to go", async () => (await own(second)) === null);
  console.log(`the window of a removed project went after ${Date.now() - removed} ms`);
  await go(tab(first));
  await until("the first editor in its tab", inTab);
  assert.ok(middle(closes) <= BACK_MS_MAX, "a closed window's editor is back in time");
  assert.ok(Math.max(...switches) <= BACK_MS_MAX, "every switch back is in time");
}
