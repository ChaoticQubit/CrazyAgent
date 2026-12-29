import assert from "node:assert/strict";
import test from "node:test";
import { page, place, setup, trusted, withClass } from "./frame-support.mjs";

const line = (text, action) => [
  { component: { kind: "stack", direction: "column", gap: 2 }, children: [1] },
  { component: { kind: "stack", direction: "row", gap: 2 }, children: [2, 3] },
  { component: { kind: "text", text, tone: "normal" } },
  { component: { kind: "button", label: "Copy", action: { id: action, inputs: [] } } },
];
const press = (root) => withClass(root, "btn").find((node) => node.own === "Copy").click(trusted());

function drawn(plugin, row) {
  const written = [];
  const world = setup({ places: place({ plugin }), hash: "#/home" });
  world.doc.defaultView = { navigator: { clipboard: { writeText: async (value) => { written.push(value); } } } };
  world.workers[0].reply({ ...page(plugin), page: { root: 0, nodes: row } });
  return { ...world, written };
}

test("Copy puts the text drawn before the button on the clipboard and asks the page nothing", () => {
  const { root, workers, written } = drawn("project-ui", line("git commit -m 'two  spaces'", "copy-line:3"));
  const asked = workers[0].posted.length;
  press(root);
  assert.deepEqual(written, ["git commit -m 'two  spaces'"]);
  assert.equal(workers[0].posted.length, asked);
});

test("another plugin's button with the same action copies nothing", () => {
  const { root, written } = drawn("settings-ui", line("secret", "copy-line:0"));
  press(root);
  assert.deepEqual(written, []);
});

test("a text holding a character that does not show is not copied", () => {
  for (const text of ["make\nrm x", "a\u200bb"]) {
    const { root, written } = drawn("project-ui", line(text, "copy-line:0"));
    press(root);
    assert.deepEqual(written, [], JSON.stringify(text));
    assert.ok(JSON.stringify(withClass(root, "frame-error").map((node) => node.own)).includes("Couldn't copy"));
  }
});
