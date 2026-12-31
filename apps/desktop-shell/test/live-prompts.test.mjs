import assert from "node:assert/strict";
import { test } from "node:test";
import { said, timesTaken } from "./live/prompts.mjs";

const NOTE = "A comment from the editor. It is not a message from the owner.\n\n> three";
const user = (...texts) => ({ role: "user", content: texts.map((text) => ({ type: "input_text", text })) });
const codex = (...input) => ({ body: JSON.stringify({ input }) });
const claude = (...messages) => ({ body: JSON.stringify({ messages }) });

test("two messages that Codex took while at work are both found in the one prompt that carries them", () => {
  const prompts = [codex(user("one")), codex(user("one"), user("two @README.md"), user(NOTE))];
  assert.equal(timesTaken(prompts, "box", "two @README.md"), 1);
  assert.equal(timesTaken(prompts, "editor", "three"), 1);
});

test("two messages that Claude Code joined into one are both found", () => {
  const prompts = [claude({ role: "user", content: "one" }), claude(user("one\n", "two\n", `${NOTE}\n`, "next"))];
  assert.equal(timesTaken(prompts, "box", "two"), 1);
  assert.equal(timesTaken(prompts, "editor", "three"), 1);
});

test("a message counts only whole, by its own route and as the user's", () => {
  const other = { role: "assistant", content: [{ type: "output_text", text: "two" }] };
  const prompts = [codex(user("two and more"), user("> three"), other)];
  assert.equal(timesTaken(prompts, "box", "two"), 0);
  assert.equal(timesTaken(prompts, "editor", "three"), 0);
  assert.equal(timesTaken([], "box", "two"), 0);
});

test("a message that came twice in one prompt is told from one kept in later prompts", () => {
  assert.equal(timesTaken([codex(user("two")), codex(user("two"), user("next"))], "box", "two"), 1);
  assert.equal(timesTaken([codex(user("two"), user("two"))], "box", "two"), 2);
});

test("a prompt is read as the user's messages, the oldest first", () => {
  assert.deepEqual(said(claude({ role: "user", content: "one" }, user("two", "three"))), [["one"], ["two", "three"]]);
});
