import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import test from "node:test";
import { REFUSED } from "../frontend/terminal-words.js";
import { refusal } from "../../ide-extension/out/words.js";

const PAGES = ["agents-ui", "changes-ui", "project-ui", "projects-ui"];

/** The text of a screen's built bundle. Input: the screen's name. */
const bundle = (name) => readFileSync(new URL(`../../../plugins/t3/${name}/dist/plugin.js`, import.meta.url), "utf8");

/** Asserts that every screen, and the terminal when it can meet the code, and the editor say one sentence. */
function says(code, sentence, terminal) {
  for (const name of PAGES) assert.ok(bundle(name).includes(`${code}: ${JSON.stringify(sentence)}`), `${name} ${code}`);
  assert.equal(refusal(code), sentence, `editor ${code}`);
  if (terminal) assert.equal(REFUSED[code], sentence, `terminal ${code}`);
}

test("a program that could not be set up has its sentence everywhere", () => {
  says("exec_launch_taken", "CrazyAgent couldn't start a program it needs for this, so it stopped before finishing. Try again in a moment. If this stays, check that the disk has room, then restart CrazyAgent.", true);
});

test("a change of files that was not done in time has its sentence on every page", () => {
  says("agents_change_took_long", "This took too long, so it was stopped and nothing was accepted, undone, discarded or restored. Files it had moved were put back, or the project's Activity says where they are. Close other programs that are using the disk, then try again.", false);
});

test("a start that was not done in time has its sentence on every page", () => {
  says("agents_start_took_long", "Checking this agent's copy took too long, so the agent didn't start and the copy is as it was. Close other programs that are using the disk, then start it again.", true);
});
