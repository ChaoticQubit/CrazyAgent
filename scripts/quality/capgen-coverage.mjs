import { execFileSync } from "node:child_process";
import { readFileSync } from "node:fs";
import path from "node:path";
import { fileURLToPath } from "node:url";

import { CAPGEN_TESTS, GENERATED } from "./caps.mjs";

/** The prefix capgen prints before each path a passing drift check compared and found equal. */
export const CHECKED = "capgen-checked";

/** The attribute whose marked paths every `capgen-checked` line of a run must cover. */
export const ATTRIBUTE = "linguist-generated";

/** The two values git reports for the mark spellings `caps.mjs` reads, bare and `=true`. */
const MARKED = new Set(["set", "true"]);

/**
 * The paths a run of `make capgen-check` compared and found equal, from its log: the word
 * after the `capgen-checked` prefix of a whole line, without its trailing slashes, so a
 * recipe line, a cargo line or a differing path the same log holds names nothing.
 * Input: the log text. Output: the paths, repository-relative as the recipe passes them.
 */
export function checkedPaths(log) {
  const paths = new Set();
  for (const raw of log.split("\n")) {
    const line = raw.endsWith("\r") ? raw.slice(0, -1) : raw;
    if (!line.startsWith(`${CHECKED} `)) {
      continue;
    }
    const named = line.slice(CHECKED.length + 1).trim().replace(/\/+$/, "");
    if (named !== "") {
      paths.add(named);
    }
  }
  return paths;
}

/**
 * The tracked paths git reports `linguist-generated`, whatever file sets the attribute, read
 * as `git ls-files` piped into `git check-attr`. Input: the repository root.
 * Output: the marked paths; throws when git fails or its stream is not whole triples.
 */
export function markedPaths(root) {
  const run = (args, input) =>
    execFileSync("git", args, { cwd: root, encoding: "utf8", input, maxBuffer: 1 << 26 });
  const fields = run(["check-attr", "--stdin", "-z", ATTRIBUTE], run(["ls-files", "-z"])).split("\0");
  if (fields.pop() !== "") {
    throw new Error(`git check-attr ${ATTRIBUTE} ended mid-record`);
  }
  if (fields.length % 3 !== 0) {
    throw new Error(`git check-attr ${ATTRIBUTE} reported ${fields.length} fields, not whole triples`);
  }
  const marked = new Set();
  for (let at = 0; at < fields.length; at += 3) {
    if (fields[at + 1] !== ATTRIBUTE) {
      throw new Error(`git check-attr reported ${fields[at + 1]}, not ${ATTRIBUTE}`);
    }
    if (MARKED.has(fields[at + 2])) {
      marked.add(fields[at]);
    }
  }
  return marked;
}

/**
 * Whether a checked path names a file: the file itself, or a folder the file lies under by
 * whole segments, so a checked `fixture` never covers `fixture_two`.
 * Inputs: the checked path and the file. Output: whether it names it.
 */
function covers(named, file) {
  return file === named || file.startsWith(`${named}/`);
}

/**
 * The `GENERATED` key that holds a file: its exact path, or a folder key it lies under.
 * Inputs: the file and the tests by path. Output: the key, or null when none holds it.
 */
function keyOf(file, tests) {
  if (tests.has(file)) {
    return file;
  }
  for (const key of tests.keys()) {
    if (key.endsWith("/") && file.startsWith(key)) {
      return key;
    }
  }
  return null;
}

/**
 * Judges a run of `make capgen-check` by what it printed: every marked path needs a
 * `capgen-checked` line naming it or its folder, unless its `GENERATED` drift test is no
 * capgen row, and a run that printed nothing or a tree with no mark is refused.
 * Inputs: the marked paths, the checked paths and the tests by path.
 * Output: one line per problem, sorted; empty when the run covered every mark.
 */
export function coverage(marked, checked, tests = GENERATED) {
  const problems = [];
  if (marked.size === 0) {
    problems.push(`git reports no ${ATTRIBUTE} path; a tree with no mark proves no drift check ran`);
  }
  if (checked.size === 0) {
    problems.push(`the run printed no ${CHECKED} line; make capgen-check compared nothing`);
  }
  const uncovered = new Map();
  for (const file of marked) {
    const key = keyOf(file, tests);
    const row = key === null ? undefined : tests.get(key);
    if (row !== undefined && !row.startsWith(CAPGEN_TESTS)) {
      continue;
    }
    if ([...checked].some((named) => covers(named, file))) {
      continue;
    }
    const named = key ?? file;
    uncovered.set(named, (uncovered.get(named) ?? 0) + 1);
  }
  for (const [named, count] of uncovered) {
    problems.push(
      `${named}: ${count} file(s) marked ${ATTRIBUTE}, no ${CHECKED} line names them; make capgen-check must compare it`,
    );
  }
  return problems.sort();
}

/**
 * Judges the log of a `make capgen-check` run against a repository's marks.
 * Inputs: the repository root and the log file. Output: the problems of `coverage`;
 * throws when the log or git cannot be read.
 */
export function run(root, log) {
  return coverage(markedPaths(root), checkedPaths(readFileSync(log, "utf8")));
}

/**
 * The command: judges the log named by the first argument against the repository named by the
 * second, or the one holding this script. Prints each problem to stderr and exits 1, or prints
 * one line and exits 0; exits 2 with the usage line when no log is named.
 */
function main() {
  const here = path.dirname(fileURLToPath(import.meta.url));
  const log = process.argv[2];
  if (log === undefined) {
    process.stderr.write("usage: capgen-coverage.mjs <make capgen-check log> [repository root]\n");
    process.exit(2);
  }
  const root = path.resolve(process.argv[3] ?? path.join(here, "..", ".."));
  let problems;
  try {
    problems = run(root, log);
  } catch (error) {
    process.stderr.write(`${log}: ${error.message}\n`);
    process.exit(1);
  }
  if (problems.length > 0) {
    for (const line of problems) {
      process.stderr.write(`${line}\n`);
    }
    process.stderr.write(
      `${problems.length} generated path(s) no capgen-checked line covers; see ${CAPGEN_TESTS} and the GENERATED map in caps.mjs\n`,
    );
    process.exit(1);
  }
  process.stdout.write("every generated path was drift-checked\n");
}

if (process.argv[1] && path.resolve(process.argv[1]) === fileURLToPath(import.meta.url)) {
  main();
}
