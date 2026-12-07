import assert from "node:assert/strict";
import { spawnSync } from "node:child_process";
import { chmodSync, existsSync, mkdirSync, mkdtempSync, readdirSync, readFileSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import test from "node:test";
import { fileURLToPath } from "node:url";

const REPO = fileURLToPath(new URL("../..", import.meta.url));
const SCRIPT = join(REPO, "scripts/ci/farm-windows-ignored-rows.sh");
const JUNIT = "target/nextest/farm/junit.xml";
const REASON = "needs the hosted runner's second drive; hosted windows runs it";
const SOURCES = { "crazyagent-host": "apps/host/src", "crazyagent-kernel-storage": "crates/kernel/storage/src" };
const ROWS = [
  "crazyagent-host sdk_fs::home_tests::a_home_move_to_another_drive_copies_every_folder_on_windows",
  "crazyagent-kernel-storage fs_home::held::tests::a_new_home_on_another_drive_passes_the_scope_check",
  "crazyagent-kernel-storage fs_home::move_home::tests::a_move_to_another_drive_copies_every_folder_and_leaves_no_staging",
  "crazyagent-kernel-storage fs_home::move_home::tests::a_move_to_another_drive_keeps_the_source_folders_access_list",
];

/**
 * Writes the JUnit text nextest writes for a run of the given rows. Input: "package test"
 * entries. Output: the XML.
 */
function junit(rows) {
  const cases = rows.map((row) => {
    const [name, path] = row.split(" ");
    return `        <testcase name="${path}" classname="${name}" timestamp="t" time="0.1"/>\n`;
  });
  return `<testsuites name="farm">\n    <testsuite name="x">\n${cases.join("")}    </testsuite>\n</testsuites>\n`;
}

/**
 * Runs the script in a fresh folder that holds an old report naming every row, with a fake
 * cargo that records its arguments, writes a report and exits. Inputs: the report's rows (null
 * writes none), the exit status, the archive argument and extra environment.
 * Output: { status, text, args }.
 */
function run(rows, { status = 0, archive = "ARCHIVE", extra = {} } = {}) {
  const root = mkdtempSync(join(tmpdir(), "farm-ignored-"));
  try {
    const [bin, record, report, old] = ["bin", "record", "report", JUNIT].map((name) => join(root, name));
    mkdirSync(bin);
    mkdirSync(join(root, "target/nextest/farm"), { recursive: true });
    writeFileSync(old, junit(ROWS));
    if (rows !== null) writeFileSync(report, junit(rows));
    writeFileSync(join(root, "farm-windows.tar.zst"), "");
    writeFileSync(join(bin, "cargo"), `#!/bin/bash\nprintf '%s\\n' "$@" > "${record}"\nif [ -f "${report}" ]; then cp "${report}" "${old}"; fi\nexit ${status}\n`);
    chmodSync(join(bin, "cargo"), 0o755);
    const env = { PATH: `${bin}:/usr/bin:/bin`, RUNNER_OS: "Windows", GITHUB_WORKSPACE: root, NEXTEST_PROFILE: "farm", ...extra };
    const args = archive === null ? [] : [archive.replace("ARCHIVE", join(root, "farm-windows.tar.zst"))];
    const ran = spawnSync("bash", [SCRIPT, ...args], { cwd: root, env, encoding: "utf8" });
    const seen = existsSync(record) ? readFileSync(record, "utf8").replace(/\n$/, "").split("\n") : [];
    return { status: ran.status, text: ran.stdout + ran.stderr, args: seen, root };
  } finally {
    rmSync(root, { recursive: true, force: true });
  }
}

/**
 * Says whether the text has an error line that names a row. Inputs: the text and the row.
 * Output: the answer.
 */
function blames(text, row) {
  return text.split("\n").some((line) => line.startsWith("::error::") && line.endsWith(` ${row.split(" ")[1]}`));
}

test("the script runs only the ignored second-drive rows, by exact package and name, from the farm archive", () => {
  const ran = run(ROWS);
  assert.equal(ran.status, 0, ran.text);
  assert.deepEqual(ran.args.slice(0, 2), ["nextest", "run"]);
  const flag = (name) => ran.args[ran.args.indexOf(name) + 1];
  assert.equal(flag("--archive-file"), join(ran.root, "farm-windows.tar.zst"));
  assert.equal(flag("--workspace-remap"), ran.root);
  assert.equal(flag("--extract-to"), ran.root);
  assert.ok(ran.args.includes("--extract-overwrite"));
  assert.equal(flag("--run-ignored"), "only");
  assert.ok(ran.args.includes("--no-tests=fail"));
  const terms = ROWS.map((row) => `(package(=${row.split(" ")[0]}) & test(=${row.split(" ")[1]}))`);
  assert.deepEqual(flag("-E").split(" | ").sort(), terms.sort());
});

test("a row missing from the new report fails the step and is named, the others are not", () => {
  for (const missing of ROWS) {
    const ran = run(ROWS.filter((row) => row !== missing));
    assert.notEqual(ran.status, 0, missing);
    for (const row of ROWS) assert.equal(blames(ran.text, row), row === missing, `${row} in ${ran.text}`);
  }
});

test("a row under another package or with a longer name is still missing", () => {
  const [first, ...rest] = ROWS;
  for (const other of [first.replace("crazyagent-host", "crazyagent-desktop"), `${first}_too`]) {
    const ran = run([other, ...rest]);
    assert.notEqual(ran.status, 0, other);
    assert(blames(ran.text, first), ran.text);
  }
});

test("an old report never stands in for a run that wrote none", () => {
  const ran = run(null);
  assert.notEqual(ran.status, 0);
  for (const row of ROWS) assert(blames(ran.text, row), row);
});

test("a failing run fails the step with nextest's own status", () => {
  const ran = run(ROWS, { status: 100 });
  assert.equal(ran.status, 100, ran.text);
});

test("another runner OS, no archive or another nextest profile is refused before anything runs", () => {
  for (const [options, message] of [
    [{ extra: { RUNNER_OS: "Linux" } }, /only on Windows/],
    [{ archive: null }, /usage/],
    [{ archive: "/nowhere/farm.tar.zst" }, /no test archive/],
    [{ extra: { NEXTEST_PROFILE: "default" } }, /NEXTEST_PROFILE must be farm/],
    [{ extra: { GITHUB_WORKSPACE: "" } }, /GITHUB_WORKSPACE is not set/],
  ]) {
    const ran = run(ROWS, options);
    assert.notEqual(ran.status, 0, JSON.stringify(options));
    assert.match(ran.text, message);
    assert.deepEqual(ran.args, [], "cargo never ran");
  }
});

test("the script's rows are exactly the tests the tree ignores for the hosted second drive", () => {
  const listed = [...readFileSync(SCRIPT, "utf8").matchAll(/^ {2}"(\S+ \S+)"$/gm)].map((match) => match[1]);
  const found = [];
  for (const [name, folder] of Object.entries(SOURCES)) {
    for (const file of readdirSync(join(REPO, folder), { recursive: true }).filter((path) => path.endsWith(".rs"))) {
      const text = readFileSync(join(REPO, folder, file), "utf8");
      const module = file.replace(/\.rs$/, "").split(/[\\/]/).join("::");
      for (const [, reason, row] of text.matchAll(/^#\[ignore = "([^"]*)"\]\nfn ([a-z0-9_]+)\(/gm)) {
        if (reason === REASON) found.push(`${name} ${module}::${row}`);
      }
    }
  }
  assert.deepEqual(found.sort(), ROWS);
  assert.deepEqual(listed.sort(), ROWS);
});

test("the Windows shard 1 runs the script once, last, after its own JUnit report is uploaded and even after a red shard", () => {
  const action = readFileSync(join(REPO, ".github/actions/rust-shard/action.yml"), "utf8");
  const steps = action.slice(action.indexOf("\n  steps:\n") + "\n  steps:\n".length).split(/^(?= {4}- )/m);
  assert.equal(action.split("farm-windows-ignored-rows.sh").length, 2, "one step calls the script");
  assert.equal(
    steps.at(-1),
    "    - name: Run the rows that need the hosted runner's second drive\n" +
      "      if: always() && inputs.os == 'windows' && inputs.part == '1'\n" +
      "      shell: bash\n" +
      '      run: bash scripts/ci/farm-windows-ignored-rows.sh "$RUNNER_TEMP/archive/farm-windows.tar.zst"\n',
  );
  assert(steps.at(-2).includes("actions/upload-artifact@") && steps.at(-2).includes(`path: ${JUNIT}\n`), "the shard's report is uploaded first");
});
