import assert from "node:assert/strict";
import test from "node:test";
import { available } from "./prerequisite.mjs";

function context() {
  const skipped = [];
  return { skipped, skip: (line) => skipped.push(line) };
}

test("a test with its prerequisite runs, on GitHub Actions or not", () => {
  for (const env of [{}, { GITHUB_ACTIONS: "true" }]) {
    const t = context();
    assert.equal(available(t, true, "not run: x is missing", env), true);
    assert.deepEqual(t.skipped, []);
  }
});

test("without its prerequisite a test is skipped with one line that says why", () => {
  const t = context();
  assert.equal(available(t, false, "not run: x is missing", {}), false);
  assert.deepEqual(t.skipped, ["not run: x is missing"]);
});

test("on GitHub Actions a missing prerequisite fails the test, never skips it", () => {
  const t = context();
  assert.throws(() => available(t, false, "not run: x is missing", { GITHUB_ACTIONS: "true" }), /not run: x is missing/);
  assert.deepEqual(t.skipped, []);
});
