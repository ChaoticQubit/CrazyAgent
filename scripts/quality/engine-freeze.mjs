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
 * Whether a parsed allowlist has the allowlist's shape. Input: the parsed value. Output: true
 * for a plain object whose every entry is a whole count of 0 or more.
 */
function wellFormed(allow) {
  return (
    allow !== null &&
    typeof allow === "object" &&
    !Array.isArray(allow) &&
    Object.values(allow).every((entry) => Number.isInteger(entry) && entry >= 0)
  );
}

/**
 * Compares the counts with a well formed allowlist, entry by entry. Inputs: a map of tracked
 * path to line count and the allowlist. Output: the growth (new frozen files and raises), the
 * kept entries with their counts, and the stale entries (lowered, untracked, not frozen).
 */
function compare(counts, allow) {
  assert.ok(wellFormed(allow));
  const growth = [];
  const kept = new Map();
  const stale = [];
  for (const [file, count] of counts) {
    assert.ok(Number.isInteger(count) && count >= 0, file);
    if (frozen(file) && !Object.hasOwn(allow, file)) {
      growth.push(`${file}: a new file in the frozen engine set; put it in its provider's new home`);
    }
  }
  for (const [file, entry] of Object.entries(allow)) {
    const count = counts.get(file);
    if (!frozen(file)) {
      stale.push({ file, problem: "not under a frozen prefix; remove its entry", done: "dropped, not under a frozen prefix" });
    } else if (count === undefined) {
      stale.push({ file, problem: "not a tracked file; remove its entry", done: "dropped, not a tracked file" });
    } else if (count > entry) {
      growth.push(`${file}: ${count} lines, over its entry ${entry}; frozen files only shrink, so land the change in its provider's new home`);
    } else {
      kept.set(file, count);
      if (count < entry) {
        stale.push({ file, problem: `${count} lines; lower its entry from ${entry} to ${count}`, done: `lowered from ${entry} to ${count}` });
      }
    }
  }
  return { growth, kept, stale };
}

/**
 * Holds the frozen files to the allowlist, which only shrinks. Inputs: a map of tracked path
 * to line count (paths outside the frozen set are ignored) and the allowlist as parsed.
 * Output: one line per problem, sorted; a malformed allowlist is the only problem reported.
 */
export function check(counts, allow) {
  if (!wellFormed(allow)) {
    return [`${MALFORMED}, each a whole count of 0 or more`];
  }
  const { growth, stale } = compare(counts, allow);
  return [...growth, ...stale.map(({ file, problem }) => `${file}: ${problem}`)].sort();
}

/**
 * The allowlist a write leaves: each entry lowered to its count, stale entries dropped, and
 * nothing raised or added. Inputs: the counts and the allowlist as parsed. Output: `refused`,
 * the sorted growth or malformed lines (then `next` is null), else `next`, the new allowlist
 * sorted by path, and `changes`, one sorted line per lowered or dropped entry.
 */
export function shrink(counts, allow) {
  if (!wellFormed(allow)) {
    return { refused: [`${MALFORMED}, each a whole count of 0 or more`], next: null, changes: [] };
  }
  const { growth, kept, stale } = compare(counts, allow);
  if (growth.length > 0) {
    return { refused: growth.sort(), next: null, changes: [] };
  }
  const next = sorted(kept);
  assert.ok(Object.entries(next).every(([file, count]) => count <= allow[file]));
  return { refused: [], next, changes: stale.map(({ file, done }) => `${file}: ${done}`).sort() };
}

/**
 * A map of path to count as an object sorted by path. Input: the map. Output: the object.
 */
function sorted(counts) {
  return Object.fromEntries([...counts].sort(([a], [b]) => (a < b ? -1 : 1)));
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
 * Reads a repository's allowlist. Input: the repository root. Output: the parsed value,
 * `undefined` when the file is absent, or null when it is unreadable or not JSON.
 */
function readAllow(root) {
  try {
    return JSON.parse(readFileSync(path.join(root, ALLOWLIST), "utf8"));
  } catch (error) {
    return error.code === "ENOENT" ? undefined : null;
  }
}

/**
 * Checks the frozen files of a repository against its allowlist. Input: the repository root.
 * Output: the problems of `check`; a missing or unreadable allowlist counts as malformed.
 */
export function run(root) {
  return check(measure(root), readAllow(root) ?? null);
}

/**
 * Writes a repository's allowlist: a full measure when it is absent, else only lowered and
 * dropped entries, refusing growth with the file left byte for byte. Input: the repository
 * root. Output: the lines to print and the exit status.
 */
function write(root) {
  const counts = measure(root);
  const allow = readAllow(root);
  const file = path.join(root, ALLOWLIST);
  if (allow === undefined) {
    writeFileSync(file, `${JSON.stringify(sorted(counts), null, 2)}\n`);
    return { out: [`measured ${counts.size} frozen file(s) into ${ALLOWLIST}`], err: [], status: 0 };
  }
  const { refused, next, changes } = shrink(counts, allow);
  if (refused.length > 0) {
    const tail = `${refused.length} raise(s) or new file(s) refused; ${ALLOWLIST} left unchanged`;
    return { out: [], err: [...refused, tail], status: 1 };
  }
  writeFileSync(file, `${JSON.stringify(next, null, 2)}\n`);
  return { out: [...changes, `wrote ${Object.keys(next).length} frozen file(s) to ${ALLOWLIST}`], err: [], status: 0 };
}

/**
 * The command: `[--write] [root]`, the root defaulting to the repository holding this script.
 * It checks the frozen set, printing each problem to stderr and exiting 1; `--write` instead
 * lowers and drops entries ([`write`]), exiting 1 on growth. Exits 2 on bad usage.
 */
function main() {
  const args = process.argv.slice(2);
  const writing = args[0] === "--write";
  const rest = writing ? args.slice(1) : args;
  if (rest.length > 1 || rest.some((arg) => arg.startsWith("--"))) {
    process.stderr.write("usage: node scripts/quality/engine-freeze.mjs [--write] [root]\n");
    process.exit(2);
  }
  const here = path.dirname(fileURLToPath(import.meta.url));
  const root = path.resolve(rest[0] ?? path.join(here, "..", ".."));
  if (writing) {
    const { out, err, status } = write(root);
    for (const line of out) {
      process.stdout.write(`${line}\n`);
    }
    for (const line of err) {
      process.stderr.write(`${line}\n`);
    }
    process.exit(status);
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
