import assert from "node:assert/strict";
import { execFileSync } from "node:child_process";
import { mkdirSync, mkdtempSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import path from "node:path";
import { test } from "node:test";
import { fileURLToPath } from "node:url";

import { block, workflow } from "../release/workflow-text.mjs";
import { ALLOWLIST, FROZEN, check, frozen, run } from "./engine-freeze.mjs";

const script = fileURLToPath(new URL("./engine-freeze.mjs", import.meta.url));

const SDK = "crates/crazyagent/src/sdk_fs.rs";
const RENDER = "crates/crazyagent/src/tui/render/mod.rs";

/**
 * Text of exactly `count` lines, each ending in a line break.
 * Input: the line count. Output: the text.
 */
function lines(count) {
  return "x\n".repeat(count);
}

/**
 * A throwaway git repository holding the given files, all tracked, and the allowlist.
 * Inputs: a map of relative path to text and the allowlist object. Output: the folder.
 */
function repository(files, allow) {
  const root = mkdtempSync(path.join(tmpdir(), "engine-freeze-"));
  execFileSync("git", ["init", "-q"], { cwd: root });
  const all = { ...files, [ALLOWLIST]: `${JSON.stringify(allow)}\n` };
  for (const [name, text] of Object.entries(all)) {
    const file = path.join(root, name);
    mkdirSync(path.dirname(file), { recursive: true });
    writeFileSync(file, text);
  }
  execFileSync("git", ["add", "-A"], { cwd: root });
  return root;
}

/**
 * Runs the command on a folder. Input: the folder. Output: its exit status and stderr.
 */
function command(root) {
  try {
    execFileSync(process.execPath, [script, root], { stdio: ["ignore", "pipe", "pipe"] });
    return { status: 0, stderr: "" };
  } catch (error) {
    return { status: error.status, stderr: String(error.stderr) };
  }
}

test("a new file in the frozen set fails", () => {
  const problems = check(new Map([[SDK, 10]]), {});
  assert.equal(problems.length, 1);
  assert.match(problems[0], /^crates\/crazyagent\/src\/sdk_fs\.rs: a new file in the frozen engine set; /);

  const root = repository({ [SDK]: lines(10), [RENDER]: lines(5) }, { [RENDER]: 5 });
  try {
    writeFileSync(path.join(root, "crates/crazyagent/src/sdk_untracked.rs"), lines(3));
    assert.deepEqual(run(root), [problems[0]]);
    const ran = command(root);
    assert.equal(ran.status, 1);
    assert.ok(ran.stderr.includes(`${SDK}: a new file in the frozen engine set`), ran.stderr);
  } finally {
    rmSync(root, { recursive: true, force: true });
  }
});

test("a frozen file that grows fails", () => {
  assert.deepEqual(check(new Map([[SDK, 200]]), { [SDK]: 200 }), []);
  const grown = check(new Map([[SDK, 201]]), { [SDK]: 200 });
  assert.equal(grown.length, 1);
  assert.match(grown[0], /^crates\/crazyagent\/src\/sdk_fs\.rs: 201 lines, over its entry 200; frozen files only shrink/);

  const root = repository({ [SDK]: lines(201) }, { [SDK]: 200 });
  try {
    assert.equal(command(root).status, 1);
  } finally {
    rmSync(root, { recursive: true, force: true });
  }
});

test("a shrunk frozen file must lower its entry", () => {
  const shrunk = check(new Map([[SDK, 150]]), { [SDK]: 200 });
  assert.equal(shrunk.length, 1);
  assert.match(shrunk[0], /^crates\/crazyagent\/src\/sdk_fs\.rs: 150 lines; lower its entry from 200 to 150$/);
});

test("a removed frozen file must drop its entry", () => {
  const gone = check(new Map(), { [SDK]: 200 });
  assert.equal(gone.length, 1);
  assert.match(gone[0], /^crates\/crazyagent\/src\/sdk_fs\.rs: not a tracked file; remove its entry$/);
});

test("a file outside the frozen set is free", () => {
  const free = [
    "crates/crazyagent/src/usage.rs",
    "crates/crazyagent/src/launch_context.rs",
    "crates/crazyagent/src/tui/mod.rs",
    "crates/kernel/storage/src/sdk_fs.rs",
    "plugins/t1/context/src/lib.rs",
  ];
  for (const file of free) {
    assert.equal(frozen(file), false, file);
  }
  assert.deepEqual(check(new Map(free.map((file) => [file, 5000])), {}), []);

  const root = repository({ "crates/crazyagent/src/usage.rs": lines(9000), [SDK]: lines(10) }, { [SDK]: 10 });
  try {
    assert.deepEqual(run(root), []);
    assert.equal(command(root).status, 0);
  } finally {
    rmSync(root, { recursive: true, force: true });
  }
});

test("an entry outside the frozen set fails", () => {
  const outside = check(new Map([["crates/crazyagent/src/usage.rs", 700]]), {
    "crates/crazyagent/src/usage.rs": 700,
  });
  assert.equal(outside.length, 1);
  assert.match(outside[0], /^crates\/crazyagent\/src\/usage\.rs: not under a frozen prefix; remove its entry$/);

  for (const bad of [[], null, "x", { [SDK]: -1 }, { [SDK]: 1.5 }, { [SDK]: "200" }]) {
    const problems = check(new Map([[SDK, 200]]), bad);
    assert.equal(problems.length, 1, JSON.stringify(bad));
    assert.ok(problems[0].startsWith(`${ALLOWLIST} must be a JSON object of frozen file to line count`), problems[0]);
  }

  const root = repository({ [SDK]: lines(10) }, "not an object");
  try {
    assert.equal(command(root).status, 1);
  } finally {
    rmSync(root, { recursive: true, force: true });
  }
});

test("a sibling or module folder under a frozen prefix is frozen too", () => {
  assert.deepEqual(FROZEN, [
    "crates/crazyagent/src/sdk_*",
    "crates/crazyagent/src/security_caps*",
    "crates/crazyagent/src/app_plugins*",
    "crates/crazyagent/src/model_access_plugin*",
    "crates/crazyagent/src/generated_served*",
    "crates/crazyagent/src/engine/owner/transport/app_plugins*",
    "crates/crazyagent/src/tui/js_host*",
    "crates/crazyagent/src/tui/render*",
    "crates/crazyagent/src/projects_home*",
    "crates/crazyagent/src/storage/projects_home*",
    "crates/crazyagent/src/engine/owner/transport/projects_home*",
    "crates/crazyagent/src/pools*",
    "crates/crazyagent/src/provider_retry*",
    "crates/crazyagent/src/routing*",
    "crates/crazyagent/src/scheduling*",
    "crates/crazyagent/src/model_gateway*",
    "crates/crazyagent/src/storage/account_keys*",
    "crates/crazyagent/src/agent_home*",
    "crates/crazyagent/src/instruction_files*",
    "crates/crazyagent/src/plugin_sessions*",
    "crates/crazyagent/src/engine/owner/transport/plugin_session*",
    "crates/crazyagent/src/storage/plugin_session*",
  ]);
  for (const file of [
    RENDER,
    "crates/crazyagent/src/tui/render_tests.rs",
    "crates/crazyagent/src/engine/owner/transport/app_plugins_tests.rs",
    "crates/crazyagent/src/app_plugins/yaml.rs",
    "crates/crazyagent/src/sdk_workflow/graphs/fix.toml",
    "crates/crazyagent/src/model_access_plugin/order_tests_base.txt",
  ]) {
    assert.equal(frozen(file), true, file);
  }
  const planted = check(new Map([["crates/crazyagent/src/app_plugins/new.rs", 1]]), {});
  assert.equal(planted.length, 1);
  assert.match(planted[0], /app_plugins\/new\.rs: a new file in the frozen engine set/);
});

test("CI runs the freeze check and its script test on Linux", async () => {
  const ci = await workflow("ci.yml");
  const linux = block(block(ci, 0, "jobs").join("\n"), 2, "linux");
  const at = (line) => linux.indexOf(`        ${line}`);
  for (const line of ["run: make engine-freeze-check", "run: make test-engine-freeze-script"]) {
    assert.equal(linux.filter((item) => item === `        ${line}`).length, 1, line);
    assert(at(line) > at("run: make test-caps-script"), `${line} runs after the caps steps`);
    assert(at(line) < at("run: make sleeps-check"), `${line} runs beside the caps steps`);
  }
});
