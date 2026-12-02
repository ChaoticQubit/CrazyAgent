import assert from "node:assert/strict";
import { execFileSync } from "node:child_process";
import { lstatSync, readFileSync, writeFileSync } from "node:fs";
import path from "node:path";
import { fileURLToPath } from "node:url";

import { lineCount } from "./caps.mjs";

/**
 * The engine code that pods are moving out of `crates/crazyagent`, as repository path
 * prefixes ending in `*`: a tracked file is frozen when its path starts with a prefix, so a
 * prefix covers its file, its module folder and any sibling that shares the name.
 */
export const FROZEN = Object.freeze([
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

/** Each frozen file's line count at the base it was measured on, relative to the repository root. */
export const ALLOWLIST = "scripts/quality/engine-freeze-allow.json";

const PREFIXES = FROZEN.map((pattern) => pattern.slice(0, -1));
assert.ok(FROZEN.every((pattern) => pattern.endsWith("*") && pattern.startsWith("crates/crazyagent/src/")));
assert.equal(new Set(FROZEN).size, FROZEN.length);

const MALFORMED = `${ALLOWLIST} must be a JSON object of frozen file to line count`;

/**
 * Whether a repository path is in the frozen engine set. Input: the path, relative to the
 * repository root. Output: true when it starts with a frozen prefix.
 */
export function frozen(file) {
  return PREFIXES.some((prefix) => file.startsWith(prefix));
}

/**
 * Holds the frozen files to the allowlist, which only shrinks. Inputs: a map of tracked path
 * to line count (paths outside the frozen set are ignored) and the allowlist as parsed.
 * Output: one line per problem, sorted; a malformed allowlist is the only problem reported.
 */
export function check(counts, allow) {
  if (
    allow === null ||
    typeof allow !== "object" ||
    Array.isArray(allow) ||
    !Object.values(allow).every((entry) => Number.isInteger(entry) && entry >= 0)
  ) {
    return [`${MALFORMED}, each a whole count of 0 or more`];
  }
  const problems = [];
  for (const [file, count] of counts) {
    assert.ok(Number.isInteger(count) && count >= 0, file);
    if (frozen(file) && !Object.hasOwn(allow, file)) {
      problems.push(`${file}: a new file in the frozen engine set; put it in its provider's new home`);
    }
  }
  for (const [file, entry] of Object.entries(allow)) {
    const count = counts.get(file);
    if (!frozen(file)) {
      problems.push(`${file}: not under a frozen prefix; remove its entry`);
    } else if (count === undefined) {
      problems.push(`${file}: not a tracked file; remove its entry`);
    } else if (count > entry) {
      problems.push(`${file}: ${count} lines, over its entry ${entry}; frozen files only shrink, so land the change in its provider's new home`);
    } else if (count < entry) {
      problems.push(`${file}: ${count} lines; lower its entry from ${entry} to ${count}`);
    }
  }
  return problems.sort();
}

/**
 * Counts the lines of every tracked regular file in the frozen set; untracked files and
 * files outside the set are never read. Input: the repository root. Output: a map of path to
 * line count.
 */
export function measure(root) {
  const listed = execFileSync("git", ["ls-files", "-z"], { cwd: root, encoding: "utf8", maxBuffer: 64 << 20 })
    .split("\0")
    .filter((file) => file !== "" && frozen(file));
  const counts = new Map();
  for (const file of listed) {
    const full = path.join(root, file);
    let kind;
    try {
      kind = lstatSync(full);
    } catch {
      continue;
    }
    if (kind.isFile()) {
      counts.set(file, lineCount(readFileSync(full, "utf8")));
    }
  }
  return counts;
}

/**
 * Checks the frozen files of a repository against its allowlist. Input: the repository root.
 * Output: the problems of `check`; a missing or unreadable allowlist counts as malformed.
 */
export function run(root) {
  let allow;
  try {
    allow = JSON.parse(readFileSync(path.join(root, ALLOWLIST), "utf8"));
  } catch {
    allow = null;
  }
  return check(measure(root), allow);
}

/**
 * The command: `[--write] [root]`, the root defaulting to the repository holding this script.
 * It checks the frozen set, printing each problem to stderr and exiting 1; `--write` instead
 * writes the allowlist from the counts now. Exits 2 on bad usage.
 */
function main() {
  const args = process.argv.slice(2);
  const write = args[0] === "--write";
  const rest = write ? args.slice(1) : args;
  if (rest.length > 1 || rest.some((arg) => arg.startsWith("--"))) {
    process.stderr.write("usage: node scripts/quality/engine-freeze.mjs [--write] [root]\n");
    process.exit(2);
  }
  const here = path.dirname(fileURLToPath(import.meta.url));
  const root = path.resolve(rest[0] ?? path.join(here, "..", ".."));
  if (write) {
    const counts = measure(root);
    const sorted = Object.fromEntries([...counts].sort(([a], [b]) => (a < b ? -1 : 1)));
    writeFileSync(path.join(root, ALLOWLIST), `${JSON.stringify(sorted, null, 2)}\n`);
    process.stdout.write(`wrote ${counts.size} frozen file(s) to ${ALLOWLIST}\n`);
    return;
  }
  const problems = run(root);
  if (problems.length > 0) {
    for (const line of problems) {
      process.stderr.write(`${line}\n`);
    }
    process.stderr.write(`${problems.length} engine freeze problem(s) (${ALLOWLIST})\n`);
    process.exit(1);
  }
  process.stdout.write("the frozen engine set holds\n");
}

if (process.argv[1] && path.resolve(process.argv[1]) === fileURLToPath(import.meta.url)) {
  main();
}
