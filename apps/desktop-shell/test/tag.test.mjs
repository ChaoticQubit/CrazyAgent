import assert from "node:assert/strict";
import test from "node:test";
import { tagPressed } from "../frontend/tag.js";

const world = (took = true) => {
  const typed = [];
  const note = { textContent: "old" };
  const terminals = { tag: (project, words) => { typed.push([project, words]); return took; } };
  const press = (path, { plugin = "agents-ui", id = "tag:terminal:3:0", route = { name: "project", id: "p1" } } = {}) =>
    tagPressed(plugin, id, { previousElementSibling: { textContent: path } }, terminals, route, note);
  return { typed, note, press };
};

test("the file's name before the button is typed as a tag into this project's message box", () => {
  const { typed, note, press } = world();
  assert.equal(press("src/main.rs"), true);
  assert.deepEqual(typed, [["p1", "@src/main.rs"]]);
  assert.equal(note.textContent, "");
});

test("a name that would add a line, an argument or an unseen character types nothing", () => {
  for (const path of ["a b", "a\nb", "a\u2028b", "a\u00a0b", "a\u001b[201~", "a\u202eb", "a\u200bb", "", "x".repeat(513)]) {
    const { typed, note, press } = world();
    assert.equal(press(path), true, JSON.stringify(path));
    assert.deepEqual(typed, [], JSON.stringify(path));
    assert.notEqual(note.textContent, "old");
  }
});

test("only the agents page's own tag press is served, and only on a project's page", () => {
  const { typed, press } = world();
  assert.equal(press("a.rs", { plugin: "project-ui" }), false);
  assert.equal(press("a.rs", { id: "tag:task:3:0" }), false);
  assert.equal(press("a.rs", { route: { name: "home" } }), true);
  assert.deepEqual(typed, []);
});

test("a box that can't take it is said", () => {
  const { note, press } = world(false);
  press("a.rs");
  assert.match(note.textContent, /Couldn't add it/u);
});
