import assert from "node:assert/strict";
import test from "node:test";
import "./load-source.mjs";

const client = await import("../src/api-process.ts");

test("the line diff marks removed and added lines and keeps the rest", () => {
  assert.deepEqual(client.lineDiff("a\nb\nc\n", "a\nc\nd\n"), [
    { kind: "same", text: "a" }, { kind: "removed", text: "b" }, { kind: "same", text: "c" }, { kind: "added", text: "d" },
  ]);
  assert.deepEqual(client.lineDiff("a\nb\n", "a\nb"), [{ kind: "same", text: "a" }, { kind: "same", text: "b" }], "a last line break is not a line");
  assert.deepEqual(client.lineDiff("", "a\n"), [{ kind: "added", text: "a" }]);
  assert.deepEqual(client.lineDiff("a\n\nb\n", "b\n"), [{ kind: "removed", text: "a" }, { kind: "removed", text: "" }, { kind: "same", text: "b" }], "a blank line is a line");
  assert.deepEqual(client.lineDiff("x\na\nb\ny\n", "x\nb\na\ny\n").map((row) => row.kind).filter((kind) => kind !== "same").sort(), ["added", "removed"], "a swap is one line out and one in");
  for (const [before, after] of [["a\nb\nc\nd\n", "d\nc\nb\na\n"], ["one\ntwo\n", ""], ["k\nk\nk\n", "k\n"]]) {
    const rows = client.lineDiff(before, after);
    assert.equal(rows.filter((row) => row.kind !== "added").map((row) => `${row.text}\n`).join(""), before, "same and removed rows give the old text");
    assert.equal(rows.filter((row) => row.kind !== "removed").map((row) => `${row.text}\n`).join(""), after, "same and added rows give the new text");
  }
});

test("the line diff gives up past its bound, per side, instead of freezing the page", () => {
  assert.equal(client.DIFF_LINES_MAX, 2000);
  const full = "x\n".repeat(client.DIFF_LINES_MAX);
  assert.equal(client.lineDiff(full, "y\n").length, client.DIFF_LINES_MAX + 1, "the bound itself is diffed");
  assert.equal(client.lineDiff(`${full}x\n`, "y\n"), null);
  assert.equal(client.lineDiff("y\n", `${full}x\n`), null);
  const shared = "s\n".repeat(client.DIFF_LINES_MAX);
  assert.equal(client.lineDiff(`${shared}a\n`, `${shared}b\n`), null, "the bound counts whole texts, not only the changed middle");
});
