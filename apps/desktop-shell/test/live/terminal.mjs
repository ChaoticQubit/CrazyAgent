import assert from "node:assert/strict";
import { execFileSync } from "node:child_process";
import { mkdirSync, writeFileSync } from "node:fs";
import { join, resolve } from "node:path";
import { close, dispose, home, keepOffGitHub, passProfile, settled, start, until } from "./harness.mjs";

/** Shows in the real app that the chosen terminal size, colours, typing place and window theme
 * reach an open shell and survive a restart:
 * `node apps/desktop-shell/test/live/terminal.mjs [folder for pictures]`. */
const shots = process.argv[2] === undefined ? null : resolve(process.argv[2]);

/** Whether the Mac's screen is locked, when macOS hands out black pictures of native views. */
const locked = () => /ScreenIsLocked<\/key>\s*<true\/>/u.test(execFileSync("ioreg", ["-n", "Root", "-d1", "-a"], { encoding: "utf8" }));

let app = null;
try {
  if (shots !== null) mkdirSync(shots, { recursive: true });
  mkdirSync(join(home, "Projects"));
  writeFileSync(join(home, "answer"), join(home, "Projects"));
  const env = { CRAZYAGENT_TEST_FOLDER_ANSWER: join(home, "answer") };
  app = await start(shots, env);
  const page = (body) => app.page(body);
  const go = async (hash) => {
    await page(`location.hash = ${JSON.stringify(hash)}; return null`);
    await settled(app);
  };
  const sees = async (words) => (await page(`return document.body.innerText`)).includes(words);
  const press = async (name, within, then) => {
    await settled(app);
    await app.tap(name, within);
    await until(`"${then}" after ${name}`, () => sees(then))
      .catch(async (error) => { console.error(await page(`return document.body.innerText`)); throw error; });
  };
  const screen = async () => (await app.send("views", "")).flatMap((window) => window.views)
    .filter((view) => view.class === "CrazyAgentNativeTerminalView" && !view.hidden).map((view) => view.text).join("\n");
  const shows = (what, pattern) => until(what, async () => pattern.exec(await screen()))
    .catch(async (error) => { console.error(await screen()); throw error; });
  const keys = async (text) => assert.equal(await app.send("type", text), true, "no terminal view to type in");
  const grid = async (mark) => {
    await keys(`echo ${mark} $(stty size)\r`);
    const [, rows, cols] = await shows(`the grid at ${mark}`, new RegExp(`${mark} (\\d+) (\\d+)`, "u"));
    return { rows: Number(rows), cols: Number(cols) };
  };
  const colour = async (name) => {
    const path = shots === null ? join(home, `${name}.png`) : join(shots, `${name}.png`);
    return until(`a picture of the terminal at ${name}`, () => app.send("picture", path));
  };
  const choose = async (group, words) => {
    await until(`the ${group} choices`, () => page(`return document.querySelector('.settings-terminal [aria-label=${JSON.stringify(group)}]') !== null`));
    await app.tap(words, `.settings-terminal [aria-label=${JSON.stringify(group)}]`);
    await settled(app);
  };
  const picked = () => page(`return [...document.querySelectorAll('.settings-terminal [aria-checked="true"]')].map((each) => each.textContent).join(", ")`);
  const darkWindow = () => page(`return matchMedia("(prefers-color-scheme: dark)").matches`);
  const pictures = async (name) => {
    for (const [width, height] of [[1100, 760], [760, 560]]) {
      await app.size(width, height);
      for (const theme of ["light", "dark"]) {
        await page(`document.documentElement.dataset.theme = ${JSON.stringify(theme)}; return null`);
        await settled(app);
        await app.snapshot(`${name}-${theme}-${width}`);
      }
    }
    await page(`document.documentElement.removeAttribute("data-theme"); return null`);
    await app.size(1100, 760);
    await settled(app);
  };
  const composer = async (text) => {
    await page(`const field = document.querySelector(".terminal-composer textarea"); field.focus(); return null`);
    await app.send("key", text);
    await app.send("key", "\r");
  };

  await app.size(1100, 760);
  const system = await darkWindow();
  await go("#/home");
  await passProfile(app);
  await press("Choose folder", ".frame-main", "Set up tools");
  await press("Skip for now", ".frame-main", "Choose your harnesses");
  await press("Skip for now", ".frame-main", "Add an account");
  await press("New project", ".frame-main", "Create project");
  await until("the name focused", () => page(`return document.activeElement?.tagName === "INPUT"`));
  await keepOffGitHub(app);
  await app.send("key", "Test");
  await app.page(`document.querySelector(".frame-main input").focus(); return null`);
  await app.send("key", "\r");
  await until("the folder's sheet", () => sees("Make a new project folder"));
  await press("Confirm", ".ask-panel", "Quick info");
  const project = await page(`return /^#\\/project\\/([^/]+)\\//.exec(location.hash)?.[1] ?? null`);
  assert.notEqual(project, null, "a project opened");
  const terminalPage = `#/project/${project}/terminals`;

  await go(terminalPage);
  await shows("a shell prompt", /\$/u);
  const before = await grid("first");
  const dark = await colour("shell-default");
  console.log(`default: ${before.cols}x${before.rows}, background ${dark}`);

  await go("#/settings/terminal");
  await choose("Size", "18");
  await choose("Colours", "Light");
  await pictures("settings-terminal");
  await app.size(760, 560);
  await page(`document.querySelector(".settings-terminal .ui-card:last-of-type").scrollIntoView({ block: "end" }); return null`);
  await settled(app);
  await app.snapshot("settings-terminal-end-760");
  await app.size(1100, 760);
  await settled(app);
  await go(terminalPage);
  await shows("the shell again", /first \d+ \d+/u);
  const after = await grid("second");
  const light = await colour("shell-light-18");
  console.log(`size 18, light: ${after.cols}x${after.rows}, background ${light}`);
  assert.ok(after.cols < before.cols, "a larger font gives fewer columns");
  const unseen = locked();
  if (unseen) console.log("NOT CHECKED: the screen is locked, so the terminal's colours cannot be seen");
  else assert.ok(light.split(" ").every((part) => Number(part) > 240), "the terminal is drawn light");

  await go("#/settings/terminal");
  await choose("Typing", "Message box only");
  await go(terminalPage);
  await until("the message box", () => page(`return document.querySelector(".terminal-composer")?.hidden === false`));
  await shows("the shell again", /second \d+ \d+/u);
  await keys("echo from-the-keys\r");
  await composer("echo from-the-box $((6*7))");
  await shows("the box's command run", /from-the-box 42/u);
  assert.ok(!(await screen()).includes("from-the-keys"), "keys on the view reached the shell");
  assert.equal(await page(`return document.querySelector(".terminal-composer textarea").value`), "");
  await pictures("shell-box");
  await colour("shell-box-window");
  await app.size(760, 560);
  await settled(app);
  await page(`document.querySelector(".terminal-composer").scrollIntoView({ block: "end" }); return null`);
  await settled(app);
  await until("the whole terminal and the box in a small window", () => page(`const at = (name) => document.querySelector(name).getBoundingClientRect();
    return at(".terminal-screen").top >= 0 && at(".terminal-composer").bottom <= innerHeight`));
  await colour("shell-box-window-760");
  await app.size(1100, 760);
  await settled(app);

  await go("#/settings/terminal");
  await choose("Typing", "Both");
  await go(terminalPage);
  await until("the message box", () => page(`return document.querySelector(".terminal-composer")?.hidden === false`));
  await shows("the shell again", /from-the-box 42/u);
  await keys("echo keys-$((2+3))\r");
  await composer("echo box-$((3+4))");
  await shows("both ways", /keys-5[\s\S]*box-7/u);
  const boxed = await grid("fourth");

  await go("#/settings/theme");
  const other = system ? "Light" : "Dark";
  const same = system ? "Dark" : "Light";
  const windowIs = (dark) => until(`a ${dark ? "dark" : "light"} window`, async () => (await darkWindow()) === dark);
  await app.tap(other, ".settings-theme");
  await windowIs(!system);
  await app.tap(same, ".settings-theme");
  await windowIs(system);
  await app.tap(other, ".settings-theme");
  await windowIs(!system);

  const cancelled = (selector) => page(`const press = new MouseEvent("contextmenu", { bubbles: true, cancelable: true });
    document.querySelector(${JSON.stringify(selector)}).dispatchEvent(press); return press.defaultPrevented`);
  assert.equal(await cancelled(".settings-theme"), true, "the web view's menu is kept out of the page");
  await go(terminalPage);
  await until("the message box", () => page(`return document.querySelector(".terminal-composer")?.hidden === false`));
  assert.equal(await cancelled(".terminal-composer textarea"), false, "a text field keeps the system menu");

  await close(app);
  app = await start(shots, env);
  await app.size(1100, 760);
  assert.equal(await darkWindow(), !system, "the window holds the pick after a restart");
  await go("#/settings/terminal");
  await until("the fonts", () => page(`return document.querySelector('.settings-terminal [aria-label="Font"]') !== null`));
  assert.equal(await picked(), "JetBrains Mono, 18, Light, Both");
  await go(terminalPage);
  await until("the message box", () => page(`return document.querySelector(".terminal-composer")?.hidden === false`));
  await shows("a shell prompt after the restart", /\$/u);
  const again = await grid("third");
  const still = await colour("shell-restarted");
  console.log(`after a restart: ${again.cols}x${again.rows}, background ${still}`);
  assert.deepEqual(again, boxed, "the size holds after a restart");
  assert.equal(still, light, "the colours hold after a restart");
  await close(app);
  app = null;
  console.log("live run passed: size, colours, typing and theme reach the shell and survive a restart");
} finally {
  await dispose(app);
}
