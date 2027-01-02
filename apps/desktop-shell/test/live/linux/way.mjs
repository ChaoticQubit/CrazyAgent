import assert from "node:assert/strict";
import { execFileSync } from "node:child_process";
import { mkdirSync, writeFileSync } from "node:fs";
import { join } from "node:path";
import { addClaudeAccount, hands } from "../stand-in.mjs";
import { agree, passProfile, settled, until } from "../steps.mjs";
import { click, coloured, key, screen, type } from "./desk.mjs";
import { home, state } from "./harness.mjs";

/** What a person does on the way to an agent and in its terminal, one function for each part, with
 * the running app as its first input. */
const BAND = { red: [220, 40, 40], blue: [30, 80, 220], green: [20, 200, 60] };
/** How many pixels of a colour or of a change are more than a mark. */
export const LEAST = 2_000;

const git = (folder, ...words) => execFileSync("/usr/bin/git", ["-C", folder, "-c", "init.defaultBranch=main", ...words], {
  env: { HOME: home, PATH: "/usr/bin:/bin", GIT_AUTHOR_NAME: "Made Up", GIT_AUTHOR_EMAIL: "made@up.invalid", GIT_COMMITTER_NAME: "Made Up", GIT_COMMITTER_EMAIL: "made@up.invalid" },
});

/** Makes a folder that holds a repository with one commit. Input: its name. Output: the folder. */
export function repository(name) {
  const folder = join(home, "code", name);
  mkdirSync(folder, { recursive: true });
  writeFileSync(join(folder, "notes.txt"), "a file\n");
  git(folder, "init", "-q");
  git(folder, "add", "notes.txt");
  git(folder, "commit", "-qm", "start");
  return folder;
}

/** Makes the folder projects go in and a repository. Output: the repository. */
export function folders() {
  mkdirSync(join(home, "Projects"));
  return repository("first");
}

/** The names git has staged in a repository. Input: its folder. */
export const staged = (folder) => git(folder, "diff", "--cached", "--name-only").toString().trim();

/** Types a line into the terminal that has the keyboard and waits for its answer. Inputs: the app,
 * the line and the pattern of the answer, which the line itself does not match. Output: the match. */
export async function answers(app, line, pattern) {
  type(`${line}\r`);
  return until(`${pattern} in the terminal`, async () => pattern.exec((await app.terminal())?.text ?? ""));
}

/** A project's shell in front with the keyboard in it, opened by its page when none is open. Inputs:
 * the app and the project's id. */
export async function shell(app, project) {
  await app.go(`#/project/${project}/terminals`);
  await app.terminalSays("$");
  await intoTerminal(app);
}

/** Waits until the page says that it is connected. */
export const connected = (app) => until("the page connected", () => app.page(`return document.body.innerHTML.includes("Background service running")`));

/** Answers the owner's sheet when one is open. */
export async function agreeIfAsked(app) {
  await settled(app);
  if (await app.page(`return document.querySelector(".ask-panel") !== null`)) await agree(app);
}

/** Answers the first start's questions, the projects folder in the system's own window. */
export async function firstQuestions(app) {
  await app.go("#/home");
  await passProfile(app);
  await app.tap("Choose folder", ".frame-main");
  await app.pickFolder(join(home, "Projects"));
  await app.shows("Set up tools");
  await app.press("Skip for now", ".frame-main", "Choose your harnesses");
  await app.press("Skip for now", ".frame-main", "Add an account");
}

/** Makes a project from a folder that is there. Inputs: the app and the folder. Output: the
 * project's id. */
export async function addProject(app, folder) {
  await app.go("#/home");
  await app.press("Add an existing folder", ".frame-main", "Use where it is");
  await app.tap("Use where it is", ".frame-main");
  await app.pickFolder(folder, "Choose");
  await agreeIfAsked(app);
  await app.shows("first is added.");
  await app.press("Open project", ".frame-main", "Quick info");
  const project = await app.page(`return /^#\\/project\\/([^/]+)\\//.exec(location.hash)?.[1] ?? null`);
  assert.notEqual(project, null, "a project opened");
  return project;
}

/** Adds the account the agents run on, which reaches only the stand-in. Inputs: the app and the
 * stand-in's URL. */
export const addAccount = (app, url) => addClaudeAccount({ app, go: app.go, press: app.press, settled, until }, state, url);

/** Presses what an expression of the page finds. Inputs: the app and the expression. */
export const pressOn = (app, found) => hands({ app, settled, until }).click(found);

/** Opens an agent by its row in the list. Inputs: the app and the name the row starts with. */
export const openAgent = (app, name) =>
  pressOn(app, `[...document.querySelectorAll(".frame-main .ui-list-row")].find((each) => each.innerText.startsWith(${JSON.stringify(name)}))`);

/** Writes the task in the page's own form and starts an agent on it. Inputs: the app, the task and
 * what presses the button, a plain press when left out. */
export async function startAgent(app, task, press = () => app.tap("Start agent", ".frame-main")) {
  await pressOn(app, `document.querySelector(".frame-main textarea:not(.terminal-box *)")`);
  key("a", "ctrl");
  type(task);
  await settled(app);
  await press();
}

/** The box on the screen that the page leaves for the terminal, as left, top, width, height. */
export async function box(app) {
  const at = JSON.parse(await until("the terminal's box", () => app.page(`
    const found = document.querySelector("section.terminal-box .terminal-screen");
    if (found === null) return null;
    const { left, top, width, height } = found.getBoundingClientRect();
    return JSON.stringify([left, top, width, height])`)));
  return [...await app.onScreen(at), at[2], at[3]];
}

/** The stand-in's band as the screen shows it, nearly nothing of it outside the terminal's box.
 * Output: the name of its colour and the middle of it. */
export async function bandAt(app) {
  const [left, top, width, height] = await box(app);
  return until("the stand-in's band on the screen", () => {
    const shot = screen();
    for (const [name, rgb] of Object.entries(BAND)) {
      const found = coloured(shot, [0, 0, shot.width, shot.height], rgb);
      if (found === null || found.count < LEAST) continue;
      const held = coloured(shot, [left, top, width, height], rgb);
      assert.ok(held !== null && found.count - held.count < LEAST / 10, `the terminal is drawn over its box: ${JSON.stringify({ found, held, box: [left, top, width, height] })}`);
      return { name, at: [held.left + Math.floor(held.width / 2), held.top + Math.floor(held.height / 2)] };
    }
    return null;
  });
}
export const band = async (app) => (await bandAt(app)).name;

/** Presses in the terminal, as a person does before typing there, and waits until it says that it
 * has the keyboard. */
export async function intoTerminal(app) {
  const [left, top, width, height] = await box(app);
  await click([left + width / 2, top + height - 30]);
  await until("the keyboard in the terminal", async () => (await app.terminal())?.focused);
}

/** Presses Close on the terminal in front once its button no longer shows that it rests. Input: the
 * app. */
export async function closesFront(app) {
  await until("Close to take a press", () => app.page(`
    return [...document.querySelectorAll(".frame-main button")]
      .some((each) => each.innerText.trim() === "Close terminal" && each.getAttribute("aria-disabled") !== "true")`));
  await app.tap("Close terminal", ".frame-main");
}
