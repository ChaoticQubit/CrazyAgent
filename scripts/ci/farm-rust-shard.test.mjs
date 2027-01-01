import assert from "node:assert/strict";
import { spawnSync } from "node:child_process";
import { chmodSync, mkdirSync, mkdtempSync, readFileSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { dirname, join } from "node:path";
import test from "node:test";
import { fileURLToPath } from "node:url";

const REPO = fileURLToPath(new URL("../..", import.meta.url));
const SCRIPT = join(REPO, "scripts/ci/farm-rust-shard.sh");

function recorded(path) {
  try {
    return readFileSync(path, "utf8").replace(/\n$/, "").split("\n");
  } catch {
    return [];
  }
}

/**
 * Runs farm-rust-shard.sh with a fake cargo that records its argv, the native-auth host and
 * the farm real-store flag. Inputs: the script arguments, extra environment and more fake
 * programs by name, each a script that finds the record's folder in "$RECORDS". Output:
 * { status, stderr, args, host, store, calls }, the calls being what the fakes recorded.
 */
function shard(args, extra = {}, programs = {}) {
  const root = mkdtempSync(join(tmpdir(), "farm-shard-"));
  try {
    const bin = join(root, "bin");
    mkdirSync(bin);
    const record = join(root, "record");
    writeFileSync(join(bin, "cargo"), `printf '%s\\n' "$@" > "${record}"\nprintf '%s\\n' "$CRAZYAGENT_FARM_REAL_STORE" >> "${record}"\n`);
    chmodSync(join(bin, "cargo"), 0o755);
    for (const [name, body] of Object.entries(programs)) {
      writeFileSync(join(bin, name), `#!/bin/sh\n${body}\n`);
      chmodSync(join(bin, name), 0o755);
    }
    const archive = join(root, "farm-linux.tar.zst");
    writeFileSync(archive, "");
    const env = {
      PATH: `${bin}:${dirname(process.execPath)}:/usr/bin:/bin`,
      GITHUB_WORKSPACE: "/work/repo",
      NEXTEST_PROFILE: "farm",
      RECORDS: root,
      ...extra,
    };
    const run = spawnSync("bash", [SCRIPT, ...args.map((arg) => arg.replace("ARCHIVE", archive))], { cwd: REPO, env, encoding: "utf8" });
    let lines = [];
    try {
      lines = readFileSync(record, "utf8").replace(/\n$/, "").split("\n");
    } catch {
      lines = [];
    }
    return { status: run.status, stderr: run.stderr + run.stdout, args: lines.slice(0, -1), store: lines.at(-1), calls: recorded(join(root, "calls")) };
  } finally {
    rmSync(root, { recursive: true, force: true });
  }
}

test("a shard extracts the archive over the checkout, runs every row of its slice and sets the farm real-store flag", () => {
  const run = shard(["ARCHIVE", "2", "4"]);
  assert.equal(run.status, 0, run.stderr);
  assert.deepEqual(run.args.slice(0, 2), ["nextest", "run"]);
  const flag = (name) => run.args[run.args.indexOf(name) + 1];
  assert.equal(flag("--workspace-remap"), "/work/repo");
  assert.equal(flag("--extract-to"), "/work/repo");
  assert.ok(run.args.includes("--extract-overwrite"));
  assert.equal(flag("--partition"), "slice:2/4");
  assert.ok(!run.args.includes("-E"));
  assert.equal(run.store, "1");
});

test("a Linux shard runs its rows in a control group of this user's", () => {
  const programs = {
    sudo: 'printf "%s\\n" "$*" >> "$RECORDS/calls"\n[ "$1" != tee ] || printf "moved %s\\n" "$(cat)" >> "$RECORDS/calls"',
    "dbus-run-session": 'shift\nprintf "rows of %s\\n" "$PPID" >> "$RECORDS/calls"\nexec "$@"',
    "gnome-keyring-daemon": "cat >/dev/null",
  };
  const run = shard(["ARCHIVE", "1", "4"], { RUNNER_OS: "Linux" }, programs);
  assert.equal(run.status, 0, run.stderr);
  const group = "/sys/fs/cgroup/crazyagent-rows";
  const moved = run.calls.at(-2).replace("moved ", "");
  assert.match(moved, /^[1-9][0-9]*$/);
  assert.deepEqual(run.calls, [
    `mkdir -p ${group}`,
    `chown ${process.getuid()} ${group} ${group}/cgroup.procs`,
    `tee ${group}/cgroup.procs`,
    `moved ${moved}`,
    `rows of ${moved}`,
  ]);
  assert.deepEqual(run.args.slice(0, 2), ["nextest", "run"]);
});

test("a shard refuses a bad k/N, a missing archive or another nextest profile before running anything", () => {
  for (const [args, extra, message] of [
    [["ARCHIVE", "5", "4"], {}, /no k\/N/],
    [["ARCHIVE", "0", "4"], {}, /no k\/N/],
    [["ARCHIVE", "x", "4"], {}, /no k\/N/],
    [["/nowhere/farm.tar.zst", "1", "4"], {}, /no test archive/],
    [["ARCHIVE", "1", "4"], { NEXTEST_PROFILE: "default" }, /NEXTEST_PROFILE must be farm/],
  ]) {
    const run = shard(args, extra);
    assert.notEqual(run.status, 0, `${args} ${JSON.stringify(extra)}`);
    assert.match(run.stderr, message);
    assert.deepEqual(run.args, [], "cargo never ran");
  }
});

test("the shard action marks the target folder as cargo's before it unpacks the archive there, for rows that look for that folder, and Linux has the program that shows a notification", () => {
  const action = readFileSync(join(REPO, ".github/actions/rust-shard/action.yml"), "utf8").split(/^(?= {4}- )/m);
  const mark = action.findIndex((step) => step.startsWith("    - name: Mark the target folder as cargo's\n"));
  const rows = action.findIndex((step) => step.includes("bash scripts/ci/farm-rust-shard.sh "));
  assert(mark >= 0 && mark < rows, "the mark is there before the rows run");
  const command = action[mark].split("      run: |\n")[1].replace(/^ {8}/gm, "");
  const folder = mkdtempSync(join(tmpdir(), "farm-mark-"));
  try {
    for (let times = 0; times < 2; times += 1) assert.equal(spawnSync("bash", ["-c", command], { cwd: folder }).status, 0);
    assert.equal(readFileSync(join(folder, "target/CACHEDIR.TAG"), "utf8"), "Signature: 8a477f597d28d172789f06886806bc55\n");
  } finally {
    rmSync(folder, { recursive: true, force: true });
  }
  const packages = readFileSync(join(REPO, "scripts/ci/linux-packages.sh"), "utf8");
  assert.match(packages, /^packages=\(.*\blibnotify-bin\b.*\)$/m);
});
