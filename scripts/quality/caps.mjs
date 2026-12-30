import { execFileSync, spawnSync } from "node:child_process";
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

/** The makefile names GNU make reads, in its own order; each tracked one is read. */
const MAKEFILES = ["GNUmakefile", "makefile", "Makefile"];

/** Each makefile form that lets a failed `capgen-check` command pass, and what it does. */
const IGNORED_FAILURES = [
  [/\.IGNORE\b/, ".IGNORE makes make ignore a failed command"],
  [/\.ONESHELL\b/, ".ONESHELL runs a whole recipe in one shell, where only its last command's status counts"],
  [/\b(GNU)?MAKEFLAGS\b/, "a MAKEFLAGS assignment can hold -i, which makes make ignore a failed command"],
  [/\$[({]info\b/, "$(info) prints into a dry run as if its text were a command make runs"],
  [/\bSHELL\w*[ \t]*[:+?!]*=/, "a SHELL or .SHELLFLAGS assignment chooses the program that reports a command's failure"],
  [/^[ \t]*[-s]?include\b/m, "an include directive reads makefile text this guard does not, whose recipe lines can ignore a failure"],
  [/\$[({]eval\b/, "$(eval) adds makefile text after this guard has read the file, and that text can ignore a failure"],
  [/^[ \t]*((override|export|private)[ \t]+)*define\b/m, "a define body holds recipe text whose - prefix this guard does not read"],
  [/^[^\t#\n]*:[^=\n]*;/m, "a recipe written after ; on its rule line is a recipe line whose - prefix this guard does not read"],
  [/\.RECIPEPREFIX\b/, ".RECIPEPREFIX replaces the tab this guard reads a recipe line by"],
];

/** Each recipe-line prefix that lets a failed `capgen-check` command pass, and what it does. */
const PREFIXES = new Map([
  ["-", "a recipe line that starts with - makes make ignore its failure"],
  ["+", "a recipe line that starts with + runs the command even in a dry run"],
]);

/** The blanks git splits a `.gitattributes` line on, and the only ones this guard splits on. */
const BLANKS = /[ \t]+/;

/** The characters a `.gitattributes` line may hold, so git and this guard read it alike. */
const ASCII = /^[\t\x20-\x7e]*$/;

/** The program a make is, the first word of a printed recipe line that starts a sub-make. */
const MAKE_PROGRAM = /(^|\/)g?make(\.exe)?$/;

/** A shell that fails, so a probe of a dry run fails every command make runs through it. */
const NO_SHELL = "SHELL=/usr/bin/false";

/** The capgen flag of a drift check, the only command whose words name a checked path. */
const CHECK_FLAG = /^--check(-[a-z-]+)?$/;

/** The word that runs capgen itself, by its path, its binary name or its package name. */
const CAPGEN = /(^|[-/])capgen$/;

/** The first word of a command that can fail on drift: capgen, cargo, a compare, a loop. */
const RUNNER = /^(cargo|cmp|for|[\w./-]*capgen)$/;

/** The shell forms that drop a command's failure, so its line proves no check ran. */
const SWALLOWED = /\|\|[ \t]*(true|:|exit[ \t]+0)|;[ \t]*(true|:)[ \t]*(;|$)|\bexit[ \t]+0\b|\bset[ \t]+\+e\b/;

/** A loop stops at its first failing command only when a non-zero exit follows the body. */
const STOPS = /\|\|[ \t]*exit[ \t]+[1-9]/;

/** The folder of the capgen drift rows, whose outputs `make capgen-check` must also name. */
export const CAPGEN_TESTS = "crates/sdk/capgen/";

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
  ["apps/ide-extension/out/", "apps/ide-extension/test/build.test.mjs"],
  ["plugins/t3/agents-ui/dist/", "apps/desktop-shell/test/plugins-build.test.mjs"],
  ["plugins/t3/changes-ui/dist/", "apps/desktop-shell/test/plugins-build.test.mjs"],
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
  ["plugins/t3/models-ui/dist/", "apps/desktop-shell/test/plugins-build.test.mjs"],
  ["crates/sdk/rust/src/fixture_served/", "crates/sdk/capgen/src/tests.rs::fixture_served_generates_the_checked_in_rust"],
  ["crates/sdk/rust/src/fixture_two/", "crates/sdk/capgen/src/tests.rs::a_two_file_fixture_shares_one_handle_type"],
  ["crates/sdk/rust/src/fixture_wire/", "crates/sdk/capgen/src/wire_tests.rs::fixture_wire_generates_the_checked_in_rust"],
  ["crates/sdk/host/src/fixture_served/", "crates/sdk/capgen/src/binding_tests.rs::the_fixture_binding_equals_capgen_output"],
  ["crates/sdk/ts/src/fixture/", "crates/sdk/capgen/src/ts_tests.rs::ts_fixtures_generate_the_checked_in_goldens"],
  ["crates/sdk/ts/src/fixture_two/", "crates/sdk/capgen/src/ts_tests.rs::ts_fixtures_generate_the_checked_in_goldens"],
  ["crates/sdk/ts/src/fixture_wire/", "crates/sdk/capgen/src/ts_tests.rs::ts_fixtures_generate_the_checked_in_goldens"],
  ["apps/desktop-shell/frontend/sdk/", "apps/desktop-shell/test/sdk-js.test.mjs"],
  ["plugins/t3/context-ui/dist/", "apps/desktop-shell/test/plugins-build.test.mjs"],
  ["plugins/t3/settings-ui/dist/", "apps/desktop-shell/test/plugins-build.test.mjs"],
  ["plugins/t3/usage-ui/dist/", "apps/desktop-shell/test/plugins-build.test.mjs"],
  ["plugins/t3/mcp-ui/dist/", "apps/desktop-shell/test/plugins-build.test.mjs"],
  ["plugins/t3/packs-ui/dist/", "apps/desktop-shell/test/plugins-build.test.mjs"],
  ["plugins/t3/memory-ui/dist/", "apps/desktop-shell/test/plugins-build.test.mjs"],
  ["plugins/t3/project-ui/dist/", "apps/desktop-shell/test/plugins-build.test.mjs"],
  ["plugins/t3/dashboard-ui/dist/", "apps/desktop-shell/test/plugins-build.test.mjs"],
  ["plugins/t3/github-ui/dist/", "apps/desktop-shell/test/plugins-build.test.mjs"],
  ["plugins/t3/keys-help/dist/", "apps/desktop-shell/test/plugins-build.test.mjs"],
  ["plugins/t3/projects-ui/dist/", "apps/desktop-shell/test/plugins-build.test.mjs"],
  ["plugins/t3/questions-ui/dist/", "apps/desktop-shell/test/plugins-build.test.mjs"],
  ["plugins/t3/installers-ui/dist/", "apps/desktop-shell/test/plugins-build.test.mjs"],
  ["plugins/t3/first-run-ui/dist/", "apps/desktop-shell/test/plugins-build.test.mjs"],
  ["plugins/t3/guide-ui/dist/", "apps/desktop-shell/test/plugins-build.test.mjs"],
  ["plugins/t3/terminals-ui/dist/", "apps/desktop-shell/test/plugins-build.test.mjs"],
  ["plugins/t3/ide-ui/dist/", "apps/desktop-shell/test/plugins-build.test.mjs"],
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
 * Reads a `.gitattributes` text as git tokenizes it: a line loses one trailing carriage
 * return, then splits on spaces and tabs only, never on the other characters JavaScript
 * reads as whitespace. Output: the patterns marked `linguist-generated` bare or `=true`, in
 * order; one `<pattern> <word>` per other spelling of the attribute, which this guard does
 * not model and so refuses, because GitHub collapses whatever it sets; and the number of
 * each line holding a character outside printable ASCII, which git and this guard could
 * split apart, so it is refused unread. Input: the text.
 */
export function generatedMarks(text) {
  const marks = [];
  const refused = [];
  const foreign = [];
  let number = 0;
  for (const raw of text.split("\n")) {
    number += 1;
    const line = raw.endsWith("\r") ? raw.slice(0, -1) : raw;
    if (!ASCII.test(line)) {
      foreign.push(number);
      continue;
    }
    const [pattern, ...attributes] = line.replace(/^[ \t]+/, "").replace(/[ \t]+$/, "").split(BLANKS);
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
  return { marks, refused, foreign };
}

/**
 * A dry run of `capgen-check` in a repository, with PATH as its whole environment so no make
 * flag or make level of this process reaches it. Inputs: the repository root and the make
 * arguments to add. Output: the finished process.
 */
function dryRun(root, ...args) {
  return spawnSync("make", ["-n", "--no-print-directory", "capgen-check", ...args], {
    cwd: root,
    encoding: "utf8",
    env: { PATH: process.env.PATH ?? "" },
    maxBuffer: 1 << 22,
    timeout: 60_000,
  });
}

/**
 * The commands make would run for `capgen-check`, from `make -n` in a repository: make
 * expands every variable, reads the makefile it would read and prints the recipe that wins,
 * and runs no command of its own. Input: the repository root.
 * Output: the printed commands, or null when make will not print them.
 */
export function capgenCheckCommands(root) {
  const shown = dryRun(root);
  return shown.status === 0 ? shown.stdout : null;
}

/**
 * Whether `capgen-check` starts another make, whose recipe text this guard never reads and
 * which can ignore a failure the printed commands no longer show: a printed command whose
 * program is a make, or a second dry run whose shell fails, which make reports only when the
 * target ran a command of its own, as in a dry run only a recursive recipe line does.
 * Inputs: the repository root and the printed commands. Output: whether a sub-make runs.
 */
export function subMake(root, commands) {
  for (const printed of commands.split("\n")) {
    const [word] = printed.replace(/^[ \t]+/, "").split(BLANKS);
    if (MAKE_PROGRAM.test(word)) {
      return true;
    }
  }
  return dryRun(root, NO_SHELL).status !== 0;
}

/**
 * The repository-relative paths a run of `capgen-check` drift-checks, with every
 * `for <name> in <values>;` value expanded. A path counts only from a command that fails on
 * drift: a run of capgen with a `--check` flag or a `cmp`, past the line's shell comment, on
 * a line that swallows no failure and, for a loop, leaves the loop at its first one. Every
 * word holding `$`, `*` or no `/` is left out. Input: the printed commands.
 * Output: the paths.
 */
function capgenCheckPaths(commands) {
  const texts = [commands];
  for (const [, name, values] of commands.matchAll(/\bfor[ \t]+(\w+)[ \t]+in[ \t]+([^;]+);/g)) {
    for (const value of values.trim().split(BLANKS)) {
      texts.push(commands.replaceAll(`\${${name}}`, value).replaceAll(`$${name}`, value));
    }
  }
  const paths = new Set();
  for (const printed of texts.join("\n").split("\n")) {
    const line = printed.replace(/(^|[ \t])#.*$/, "$1");
    const words = line
      .split(BLANKS)
      .filter((word) => word !== "")
      .map((word) => word.replace(/^["']+/, "").replace(/["';]+$/, ""));
    const checks = words.some((word) => CHECK_FLAG.test(word)) && words.some((word) => CAPGEN.test(word));
    if (SWALLOWED.test(line) || (words[0] === "for" && !STOPS.test(line))) {
      continue;
    }
    if (!RUNNER.test(words[0] ?? "") || !(checks || words[0] === "cmp")) {
      continue;
    }
    for (const word of words) {
      if (word.includes("/") && !word.startsWith("/") && !/[$*]/.test(word)) {
        paths.add(word);
      }
    }
  }
  return paths;
}

/**
 * The generated paths whose drift test is a capgen row and which no `capgen-check` command
 * names, by its exact path or, for a file, by its folder. A path left here is drift-checked
 * by no CI step, so its mark is refused and its files stay capped.
 * Inputs: the printed `capgen-check` commands and the tests by path.
 * Output: the set of unchecked paths.
 */
export function uncheckedGenerated(commands, tests = GENERATED) {
  const named = capgenCheckPaths(commands);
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
 * tests by path, a reader of a tracked file's text and the generated paths no `capgen-check`
 * command drift-checks. Output: the exempt files and problems.
 */
export function generated(marks, tracked, tests = GENERATED, read = () => "", unchecked = new Set()) {
  const exempt = new Set();
  const problems = [];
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
 * Every reason a makefile text lets a failed command pass: a form that makes make ignore a
 * failure, print into a dry run, bring in makefile text this guard never reads, replace the
 * shell that reports a failure, or write a recipe line whose prefix this guard does not read,
 * or a tab-led recipe line whose own prefix ignores its failure or runs the command anyway, a
 * continuation line left out. Input: the text. Output: the reasons, in order without repeats.
 */
function ignoredFailures(text) {
  const reasons = new Set();
  for (const [form, reason] of IGNORED_FAILURES) {
    if (form.test(text)) {
      reasons.add(reason);
    }
  }
  const lines = text.split("\n");
  for (const [index, line] of lines.entries()) {
    const prefix = /^\t[ \t@]*([-+])/.exec(line);
    if (prefix !== null && !(index > 0 && lines[index - 1].endsWith("\\"))) {
      reasons.add(PREFIXES.get(prefix[1]));
    }
  }
  return [...reasons];
}

/**
 * The refusals of a repository's tracked makefiles and the commands its `capgen-check`
 * target runs, which are read only when every tracked makefile is readable text and holds no
 * form that lets a failed command pass, and the target starts no other make.
 * Inputs: the repository root and the tracked paths. Output: the refusals and the printed
 * commands, empty when there are refusals or no tracked makefile.
 */
function capgenCheck(root, tracked) {
  const refusals = [];
  const makefiles = MAKEFILES.filter((name) => tracked.has(name));
  for (const name of makefiles) {
    const text = textOf(root, name);
    if (text === null) {
      refusals.push(`${name}: is tracked but is not a readable regular file; a makefile must be readable text`);
      continue;
    }
    for (const reason of ignoredFailures(text)) {
      refusals.push(`${name}: ${reason}; the capgen-check step must fail on drift`);
    }
  }
  if (makefiles.length === 0 || refusals.length > 0) {
    return { refusals, commands: "" };
  }
  const commands = capgenCheckCommands(root);
  if (commands === null) {
    refusals.push(
      `${makefiles[0]}: make -n capgen-check printed no commands; the target must drift-check every marked capgen path`,
    );
    return { refusals, commands: "" };
  }
  if (subMake(root, commands)) {
    refusals.push(`${makefiles[0]}: capgen-check runs a sub-make; its checks must run in the target itself`);
    return { refusals, commands: "" };
  }
  return { refusals, commands };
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
    for (const number of found.foreign) {
      refusals.push(
        `${file}: line ${number} holds a character outside printable ASCII; write every pattern and attribute in plain ASCII`,
      );
    }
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
  const capgen = capgenCheck(root, tracked);
  const { exempt, problems } = generated(
    marks,
    tracked,
    GENERATED,
    (file) => textOf(root, file) ?? "",
    uncheckedGenerated(capgen.commands, GENERATED),
  );
  problems.push(...refusals, ...capgen.refusals);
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
