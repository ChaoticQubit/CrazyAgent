import assert from "node:assert/strict";
import test from "node:test";
import { page, place, setup, trusted, withClass } from "./frame-support.mjs";
import { codeForAction } from "../frontend/go.js";

test("only a short code of capitals, digits and dashes can reach the clipboard", () => {
  assert.equal(codeForAction("copy:WDJB-MJHT"), "WDJB-MJHT");
  for (const id of ["copy:", "copy:rm -rf", "copy:ABCD\n", "copy:abcd-efgh", `copy:${"A".repeat(17)}`, "go:home", 7]) {
    assert.equal(codeForAction(id), null, String(id));
  }
});

test("a press on Copy code writes the code to the clipboard and still tells the page", async () => {
  const written = [];
  const { doc, root, workers } = setup({ places: place({}), hash: "#/home" });
  doc.defaultView = { navigator: { clipboard: { writeText: async (value) => { written.push(value); } } } };
  workers[0].reply(page("A", [{ kind: "button", label: "Copy code", action: { id: "copy:WDJB-MJHT", inputs: [] } }]));
  withClass(root, "btn").find((node) => node.own === "Copy code").click(trusted());
  assert.deepEqual(written, ["WDJB-MJHT"]);
  assert.equal(workers[0].posted.at(-1).id, "copy:WDJB-MJHT");
});
