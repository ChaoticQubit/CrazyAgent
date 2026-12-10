import { execFileSync } from "node:child_process";
import { lstatSync, readFileSync } from "node:fs";
import path from "node:path";
import { fileURLToPath } from "node:url";

/**
 * The line cap of each capped file kind, by extension: Rust 1,500 lines; TypeScript and
 * JavaScript, `.mjs` included, 600 lines (2.5 plan section 9 item 2).
 */
export const CAPS = new Map([
  [".rs", 1500],
  [".ts", 600],
  [".tsx", 600],
  [".js", 600],
  [".mjs", 600],
]);

/** The ratchet allowlist, relative to the repository root. */
export const ALLOWLIST = "scripts/quality/caps-allow.json";

/** The only file that may mark a path generated, relative to the repository root. */
export const ATTRIBUTES = ".gitattributes";

/** The Makefile whose `capgen-check` recipe drift-checks the capgen outputs. */
export const MAKEFILE = "Makefile";

/** The folder of the capgen drift rows, whose outputs `make capgen-check` must also name. */
const CAPGEN_TESTS = "crates/sdk/capgen/";

/** The two spellings of a `linguist-generated` attribute this guard reads as a mark. */
const MARKS = new Set(["linguist-generated", "linguist-generated=true"]);

/**
 * Each generated path and the test that fails when it is not what its script writes now.
 * An entry is a file by its exact path or a folder with a trailing slash marked `<folder>/**`,
 * whose test is a capgen drift row written `<test file>::<test name>` reporting every extra,
 * missing or changed file. Only these paths may carry a `linguist-generated` mark, only in
 * the root `.gitattributes`, and a capgen-tested path also needs a `make capgen-check` line.
 */
export const GENERATED = new Map([
  ["apps/desktop/src-tauri/e2e_bridge/routes.rs", "apps/desktop/test/native/bridge-routes.test.mjs"],
  ["crates/sdk/rust/src/generated/", "crates/sdk/capgen/src/tests.rs::settings_cap_generates_the_checked_in_files"],
  ["crates/sdk/host/src/generated/", "crates/sdk/capgen/src/binding_tests.rs::host_mod_rs_equals_capgen_output"],
  ["crates/sdk/ts/src/generated/", "crates/sdk/capgen/src/ts_tests.rs::ts_caps_generate_the_checked_in_files"],
  ["crates/sdk/wit/sdk.wit", "crates/sdk/capgen/src/wit_tests.rs::wit_caps_generate_the_checked_in_file"],
  [
    "crates/kernel/plugin_host/src/generated/permissions.rs",
    "crates/sdk/capgen/src/permissions_tests.rs::permissions_rs_equals_capgen_output",
  ],
  [
    "apps/host/src/generated_served/served.rs",
    "crates/sdk/capgen/src/permissions_tests.rs::the_host_served_wiring_equals_capgen_output",
  ],
  ["crates/sdk/rust/src/fixture_generated.rs", "crates/sdk/capgen/src/tests.rs::the_fixture_generates_the_checked_in_test_module"],
  ["crates/sdk/rust/src/fixture_served/", "crates/sdk/capgen/src/tests.rs::fixture_served_generates_the_checked_in_rust"],
  ["crates/sdk/rust/src/fixture_two/", "crates/sdk/capgen/src/tests.rs::a_two_file_fixture_shares_one_handle_type"],
  ["crates/sdk/rust/src/fixture_wire/", "crates/sdk/capgen/src/wire_tests.rs::fixture_wire_generates_the_checked_in_rust"],
  ["crates/sdk/host/src/fixture_served/", "crates/sdk/capgen/src/binding_tests.rs::the_fixture_binding_equals_capgen_output"],
  ["crates/sdk/ts/src/fixture/", "crates/sdk/capgen/src/ts_tests.rs::ts_fixtures_generate_the_checked_in_goldens"],
  ["crates/sdk/ts/src/fixture_two/", "crates/sdk/capgen/src/ts_tests.rs::ts_fixtures_generate_the_checked_in_goldens"],
  ["crates/sdk/ts/src/fixture_wire/", "crates/sdk/capgen/src/ts_tests.rs::ts_fixtures_generate_the_checked_in_goldens"],
]);

/**
 * The line cap of one file. Input: its repository-relative path.
 * Output: the cap, or null when no cap applies to its kind.
 */
export function capOf(file) {
  return CAPS.get(path.extname(file)) ?? null;
}

/**
 * The lines of a text as an editor shows them: one per line break, plus a last line
 * without one. Input: the text. Output: the count.
 */
export function lineCount(text) {
  let count = 0;
  for (const char of text) {
    if (char === "\n") {
      count += 1;
    }
  }
  return text.length > 0 && !text.endsWith("\n") ? count + 1 : count;
}

/**
 * Whether an attribute word names `linguist-generated` in any spelling: set, `=<value>`,
 * unset with `-`, or unspecified with `!`. Input: the word. Output: whether it names it.
 */
function namesGenerated(word) {
  return word.replace(/^[-!]/, "").split("=", 1)[0] === "linguist-generated";
}

/**
 * Reads a `.gitattributes` text: the patterns it marks `linguist-generated` bare or `=true`,
 * in order, and one `<pattern> <word>` per other spelling of the attribute, which this guard
 * does not model and so refuses, because GitHub collapses whatever it sets.
 * Input: the text. Output: the marked patterns and the refused spellings.
 */
export function generatedMarks(text) {
  const marks = [];
  const refused = [];
  for (const line of text.split("\n")) {
    const [pattern, ...attributes] = line.trim().split(/\s+/);
    if (pattern === "" || pattern.startsWith("#")) {
      continue;
    }
    const named = attributes.filter((word) => namesGenerated(word));
    if (named.some((word) => MARKS.has(word))) {
      marks.push(pattern);
    }
    for (const word of named) {
      if (!MARKS.has(word)) {
        refused.push(`${pattern} ${word}`);
      }
    }
  }
  return { marks, refused };
}

/**
 * The recipe body of one Makefile target, its leading tab dropped.
 * Inputs: the Makefile text and the target name. Output: its lines, empty when it has none.
 */
function recipeOf(text, target) {
  const lines = text.split("\n");
  const start = lines.findIndex((line) => line.startsWith(`${target}:`));
  const body = [];
  for (const line of start < 0 ? [] : lines.slice(start + 1)) {
    if (!line.startsWith("\t")) {
      break;
    }
    body.push(line.slice(1));
  }
  return body;
}

/**
 * The repository-relative paths a `capgen-check` recipe names, with `$(SDK)` and every
 * `for <name> in <values>;` value expanded, and every word holding `$`, `*` or no `/` left
 * out. Input: the Makefile text. Output: the paths, empty when it has no such recipe.
 */
function capgenCheckPaths(text) {
  const sdk = /^SDK\s*:?=\s*(\S+)/m.exec(text)?.[1] ?? "$(SDK)";
  const recipe = recipeOf(text, "capgen-check").join("\n").replaceAll("$(SDK)", sdk);
  const texts = [recipe];
  for (const [, name, values] of recipe.matchAll(/\bfor\s+(\w+)\s+in\s+([^;]+);/g)) {
    for (const value of values.trim().split(/\s+/)) {
      texts.push(recipe.replaceAll(`$$${name}`, value));
    }
  }
  const paths = new Set();
  for (const word of texts.join(" ").split(/\s+/)) {
    const token = word.replace(/^["']+/, "").replace(/["';]+$/, "");
    if (token.includes("/") && !token.startsWith("/") && !/[$*]/.test(token)) {
      paths.add(token);
    }
  }
  return paths;
}

/**
 * The generated paths whose drift test is a capgen row and which no `capgen-check` line
 * names, by its exact path or, for a file, by its folder. A path left here is drift-checked
 * by no CI step, so its mark is refused and its files stay capped.
 * Inputs: the Makefile text and the tests by path. Output: the set of unchecked paths.
 */
export function uncheckedGenerated(makefile, tests = GENERATED) {
  const named = capgenCheckPaths(makefile);
  const unchecked = new Set();
  for (const [key, test] of tests) {
    if (!test.startsWith(CAPGEN_TESTS)) {
      continue;
    }
    const folder = key.endsWith("/");
    const entry = folder ? key.slice(0, -1) : key;
    const covered = named.has(entry) || (!folder && named.has(path.posix.dirname(entry)));
    if (!covered) {
      unchecked.add(key);
    }
  }
  return unchecked;
}

/**
 * Judges the generated marks: each names one tracked file by its exact path, or a listed
 * folder as `<folder>/**`, never another pattern; its test is tracked, holds `fn <name>(`
 * when written `<file>::<name>`, and a capgen test also needs a `capgen-check` line. A
 * refused mark leaves its files capped. Inputs: the marked patterns, the tracked paths, the
 * tests by path and a reader of a tracked file's text. Output: the exempt files and problems.
 */
export function generated(marks, tracked, tests = GENERATED, read = () => "") {
  const exempt = new Set();
  const problems = [];
  const unchecked = uncheckedGenerated(tracked.has(MAKEFILE) ? read(MAKEFILE) : "", tests);
  for (const mark of marks) {
    const folder = mark.endsWith("/**") && tests.has(mark.slice(0, -2)) ? mark.slice(0, -2) : null;
    const key = folder ?? mark;
    const test = tests.get(key);
    if (folder === null && /[*?[\]\\]/.test(mark)) {
      problems.push(`.gitattributes: ${mark} marks linguist-generated by a pattern; mark each generated file by its exact path`);
      continue;
    }
    const under = folder === null ? [] : [...tracked].filter((file) => file.startsWith(folder));
    if (folder === null ? !tracked.has(mark) : under.length === 0) {
      problems.push(`.gitattributes: ${mark} is marked linguist-generated but is not a tracked ${folder === null ? "file" : "folder"}; remove its mark`);
    } else if (test === undefined) {
      problems.push(`${mark}: marked linguist-generated with no generator staleness test in GENERATED (caps.mjs); remove its mark`);
    } else {
      const [testFile, name] = test.split("::");
      if (!tracked.has(testFile)) {
        problems.push(`${mark}: its staleness test ${testFile} is not a tracked file`);
      } else if (name !== undefined && !read(testFile).includes(`fn ${name}(`)) {
        problems.push(`${mark}: its drift row ${name} is not in ${testFile}`);
      } else if (unchecked.has(key)) {
        problems.push(`${mark}: no make capgen-check line names it; add one or remove its mark`);
      } else if (folder === null) {
        exempt.add(mark);
      } else {
        for (const file of under) {
          exempt.add(file);
        }
      }
    }
  }
  return { exempt, problems };
}

/**
 * Judges line counts against the caps and the ratchet allowlist, which may only shrink: a
 * file over its cap needs an entry, never grows past it, and an entry that is larger than
 * its file, names a file within its cap, an uncapped kind, a generated file or no tracked
 * file must go down. Inputs: a map of tracked path to line count, the allowlist object of
 * path to count, and the generated files left out of the caps. Output: one line per problem,
 * sorted by path; empty when the tree holds the caps.
 */
export function check(counts, allow, exempt = new Set()) {
  const problems = [];
  for (const [file, count] of counts) {
    const cap = capOf(file);
    if (cap !== null && count > cap && !exempt.has(file) && !Object.hasOwn(allow, file)) {
      problems.push(`${file}: ${count} lines, over the ${cap}-line cap; split it`);
    }
  }
  for (const [file, allowed] of Object.entries(allow)) {
    const cap = capOf(file);
    const count = counts.get(file);
    if (exempt.has(file)) {
      problems.push(`${file}: generated, so not capped; remove its entry`);
    } else if (cap === null) {
      problems.push(`${file}: no line cap applies; remove its entry`);
    } else if (!Number.isInteger(allowed) || allowed <= cap) {
      problems.push(`${file}: entry ${JSON.stringify(allowed)} is not a line count over the cap`);
    } else if (count === undefined) {
      problems.push(`${file}: not a tracked file; remove its entry`);
    } else if (count > allowed) {
      problems.push(`${file}: ${count} lines, allowed at most ${allowed}; the allowlist only shrinks`);
    } else if (count <= cap) {
      problems.push(`${file}: ${count} lines is within the ${cap}-line cap; remove its entry`);
    } else if (count < allowed) {
      problems.push(`${file}: ${count} lines; lower its entry from ${allowed} to ${count}`);
    }
  }
  return problems.sort();
}

/**
 * Reads the allowlist of a repository. Input: the repository root.
 * Output: the object of path to count; throws when it is not a JSON object.
 */
function readAllowlist(root) {
  const allow = JSON.parse(readFileSync(path.join(root, ALLOWLIST), "utf8"));
  if (allow === null || typeof allow !== "object" || Array.isArray(allow)) {
    throw new Error(`${ALLOWLIST} must be a JSON object of path to line count`);
  }
  return allow;
}

/**
 * The text of a tracked file, or null when it is not a readable regular file.
 * Inputs: the repository root and the file. Output: the text or null.
 */
function textOf(root, file) {
  const full = path.join(root, file);
  try {
    return lstatSync(full).isFile() ? readFileSync(full, "utf8") : null;
  } catch {
    return null;
  }
}

/**
 * Checks every tracked, capped, regular file of a repository against the caps and its
 * allowlist, leaving out the files the root `.gitattributes` marks generated as `generated`
 * allows; a mark in any other tracked `.gitattributes` is refused, and untracked files are
 * never read. Input: the repository root. Output: the problems of `generated` and `check`,
 * sorted.
 */
export function run(root) {
  const listed = execFileSync("git", ["ls-files", "-z"], { cwd: root, encoding: "utf8" })
    .split("\0")
    .filter((file) => file !== "");
  const tracked = new Set(listed);
  const marks = [];
  const refusals = [];
  for (const file of listed.filter((name) => name === ATTRIBUTES || name.endsWith(`/${ATTRIBUTES}`))) {
    const text = textOf(root, file);
    if (text === null) {
      refusals.push(`${file}: is tracked but is not a readable regular file; a .gitattributes must be readable text`);
      continue;
    }
    const found = generatedMarks(text);
    for (const spelling of found.refused) {
      refusals.push(`${file}: ${spelling} is not a plain linguist-generated mark; write the attribute bare or =true`);
    }
    for (const pattern of found.marks) {
      if (file === ATTRIBUTES) {
        marks.push(pattern);
      } else {
        refusals.push(
          `${file}: ${pattern} is marked linguist-generated outside the root ${ATTRIBUTES}; mark every generated path in the root ${ATTRIBUTES}`,
        );
      }
    }
  }
  const { exempt, problems } = generated(marks, tracked, GENERATED, (file) =>
    readFileSync(path.join(root, file), "utf8"),
  );
  problems.push(...refusals);
  const counts = new Map();
  for (const file of listed) {
    if (capOf(file) === null || exempt.has(file)) {
      continue;
    }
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
  return [...problems, ...check(counts, readAllowlist(root), exempt)].sort();
}

/**
 * The command: checks the repository named by the first argument, or the one holding this
 * script. Prints each problem to stderr and exits 1, or prints one line and exits 0.
 */
function main() {
  const here = path.dirname(fileURLToPath(import.meta.url));
  const root = path.resolve(process.argv[2] ?? path.join(here, "..", ".."));
  const problems = run(root);
  if (problems.length > 0) {
    for (const line of problems) {
      process.stderr.write(`${line}\n`);
    }
    process.stderr.write(
      `${problems.length} file line cap problem(s); caps: Rust 1500, TS/JS/MJS 600 (${ALLOWLIST})\n`,
    );
    process.exit(1);
  }
  process.stdout.write("file line caps hold\n");
}

if (process.argv[1] && path.resolve(process.argv[1]) === fileURLToPath(import.meta.url)) {
  main();
}
