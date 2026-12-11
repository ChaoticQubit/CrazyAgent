import assert from "node:assert/strict";
import { execFileSync, spawnSync } from "node:child_process";
import { mkdtempSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import path from "node:path";
import { test } from "node:test";
import { fileURLToPath } from "node:url";

import { CHECKED, checkedPaths, coverage, markedPaths, run } from "./capgen-coverage.mjs";
import { CAPGEN_TESTS, GENERATED } from "./caps.mjs";

const script = fileURLToPath(import.meta.url);
const ROOT = path.resolve(path.dirname(script), "..", "..");
const COVERAGE = path.join(ROOT, "scripts", "quality", "capgen-coverage.mjs");

/** The folder of the real repository's biggest marked set, dropped by one row below. */
const RUST_GENERATED = "crates/sdk/rust/src/generated";

/** One marked path whose drift test is not a capgen row, so no checked line need name it. */
const OWN_TEST = "apps/desktop/src-tauri/e2e_bridge/routes.rs";

/**
 * The log a `make capgen-check` run prints when every capgen-tested path compares equal: one
 * `capgen-checked` line per such path. Input: the tests by path. Output: the log text.
 */
function fullLog(tests = GENERATED) {
  const lines = [];
  for (const [key, row] of tests) {
    if (row.startsWith(CAPGEN_TESTS)) {
      lines.push(`${CHECKED} ${key.endsWith("/") ? key.slice(0, -1) : key}`);
    }
  }
  return `${lines.join("\n")}\n`;
}

/**
 * Runs the coverage command over the real repository. Input: the log file.
 * Output: its status, stdout and stderr.
 */
function command(log) {
  const run = spawnSync("node", [COVERAGE, log, ROOT], { encoding: "utf8" });
  return { status: run.status, stdout: run.stdout, stderr: run.stderr };
}

/** Makes a repository holding one file per mark spelling. Output: its root. */
function marksRepo() {
  const root = mkdtempSync(path.join(tmpdir(), "capgen-coverage-"));
  for (const name of ["bare.rs", "true.rs", "unset.rs", "plain.rs"]) {
    writeFileSync(path.join(root, name), "fn main() {}\n");
  }
  writeFileSync(
    path.join(root, ".gitattributes"),
    "bare.rs linguist-generated\ntrue.rs linguist-generated=true\nunset.rs -linguist-generated\n",
  );
  execFileSync("git", ["init", "-q"], { cwd: root });
  execFileSync("git", ["add", "-A"], { cwd: root });
  return root;
}

test("every linguist-generated path of the real tree is covered by a log naming each capgen-tested path", () => {
  const marked = markedPaths(ROOT);
  assert.ok(marked.size > 50, `${marked.size} marked paths, so the row is not vacuous`);
  assert.ok(marked.has(`${RUST_GENERATED}/mod.rs`), "the rust generated folder is marked");
  assert.deepEqual(coverage(marked, checkedPaths(fullLog())), []);
});

test("a log missing one checked folder fails and names that folder with the count of its marked files", () => {
  const log = fullLog()
    .split("\n")
    .filter((line) => line !== `${CHECKED} ${RUST_GENERATED}`)
    .join("\n");
  assert.ok(!checkedPaths(log).has(RUST_GENERATED), "the folder's line is gone");
  const problems = coverage(markedPaths(ROOT), checkedPaths(log));
  assert.equal(problems.length, 1, problems.join("\n"));
  assert.match(problems[0], new RegExp(`^${RUST_GENERATED}/: [1-9][0-9]* file`));
});

test("a run that compared nothing, as a CAPGEN := true swap makes it, fails with every marked path", () => {
  const swapped = `true --check crates/sdk/caps ${RUST_GENERATED}\ntrue --check-wit crates/sdk/caps crates/sdk/wit\n`;
  assert.deepEqual([...checkedPaths(swapped)], [], "a recipe line names no checked path");
  const problems = coverage(markedPaths(ROOT), checkedPaths(swapped));
  assert.ok(
    problems.some((line) => line.startsWith(`the run printed no ${CHECKED} line`)),
    problems.join("\n"),
  );
  assert.ok(problems.length > 10, `${problems.length} problems`);
  assert.ok(!problems.some((line) => line.startsWith(OWN_TEST)), `${OWN_TEST} has its own drift test`);
});

test("a marked path no capgen folder and no GENERATED entry covers is named", () => {
  const planted = "crates/kernel/hand/written.rs";
  const problems = coverage(new Set([...markedPaths(ROOT), planted]), checkedPaths(fullLog()));
  assert.equal(problems.length, 1, problems.join("\n"));
  assert.match(problems[0], new RegExp(`^${planted}: 1 file`));
});

test("a mark is exempt only when its GENERATED drift test is not a capgen row", () => {
  const tests = new Map([
    ["apps/desktop/src-tauri/e2e_bridge/routes.rs", "apps/desktop/test/native/bridge-routes.test.mjs"],
    ["crates/sdk/rust/src/generated/", `${CAPGEN_TESTS}src/tests.rs::settings_cap_generates_the_checked_in_files`],
  ]);
  const marked = new Set(["apps/desktop/src-tauri/e2e_bridge/routes.rs", "crates/sdk/rust/src/generated/mod.rs"]);
  const problems = coverage(marked, checkedPaths(`${CHECKED} crates/sdk/wit\n`), tests);
  assert.equal(problems.length, 1, problems.join("\n"));
  assert.match(problems[0], /^crates\/sdk\/rust\/src\/generated\/: 1 file/);
  assert.deepEqual(coverage(marked, checkedPaths(`${CHECKED} crates/sdk/rust/src/generated\n`), tests), []);
});

test("a checked folder covers only whole path segments", () => {
  const tests = new Map([
    ["crates/sdk/ts/src/fixture_two/", `${CAPGEN_TESTS}src/ts_tests.rs::ts_fixtures`],
    ["apps/host/src/generated_served/served.rs", `${CAPGEN_TESTS}src/permissions_tests.rs::served`],
  ]);
  const marked = new Set(["crates/sdk/ts/src/fixture_two/one.ts", "apps/host/src/generated_served/served.rs"]);
  const sibling = `${CHECKED} crates/sdk/ts/src/fixture\n${CHECKED} apps/host/src/generated\n`;
  assert.equal(coverage(marked, checkedPaths(sibling), tests).length, 2);
  const whole = `${CHECKED} crates/sdk/ts/src/fixture_two\n${CHECKED} apps/host/src/generated_served\n`;
  assert.deepEqual(coverage(marked, checkedPaths(whole), tests), []);
});

test("a tree with no mark at all is refused, so an unread tree never passes", () => {
  assert.ok(
    coverage(new Set(), checkedPaths(fullLog())).some((line) => line.startsWith("git reports no linguist-generated path")),
  );
});

test("git reports the bare and the =true mark spellings and neither the unset nor the unmarked file", () => {
  const root = marksRepo();
  try {
    assert.deepEqual([...markedPaths(root)].sort(), ["bare.rs", "true.rs"]);
  } finally {
    rmSync(root, { recursive: true, force: true });
  }
});

test("the command exits 0 on a covering log and 1 with the problems on an empty one", () => {
  const folder = mkdtempSync(path.join(tmpdir(), "capgen-coverage-log-"));
  try {
    const covering = path.join(folder, "full.log");
    writeFileSync(covering, fullLog());
    const ok = command(covering);
    assert.equal(ok.status, 0, ok.stderr);
    assert.match(ok.stdout, /^every generated path was drift-checked\n$/);
    const empty = path.join(folder, "empty.log");
    writeFileSync(empty, "");
    const failed = command(empty);
    assert.equal(failed.status, 1, failed.stdout);
    assert.match(failed.stderr, new RegExp(`the run printed no ${CHECKED} line`));
    assert.match(failed.stderr, /crates\/sdk\/rust\/src\/generated\/: [1-9][0-9]* file/);
    assert.equal(command(path.join(folder, "absent.log")).status, 1, "an unreadable log fails");
  } finally {
    rmSync(folder, { recursive: true, force: true });
  }
});
