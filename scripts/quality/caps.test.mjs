import assert from "node:assert/strict";
import { execFileSync } from "node:child_process";
import { mkdirSync, mkdtempSync, readFileSync, rmSync, symlinkSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import path from "node:path";
import { test } from "node:test";
import { fileURLToPath } from "node:url";

import { GENERATED, capOf, capgenCheckCommands, check, generatedMarks, lineCount, run, subMake, uncheckedGenerated } from "./caps.mjs";

const script = fileURLToPath(new URL("./caps.mjs", import.meta.url));

/**
 * Text of exactly `count` lines, each ending in a line break.
 * Input: the line count. Output: the text.
 */
function lines(count) {
  return "x\n".repeat(count);
}

/**
 * A throwaway git repository holding the given files, all tracked.
 * Input: a map of relative path to text. Output: the repository folder.
 */
function repository(files) {
  const root = mkdtempSync(path.join(tmpdir(), "caps-"));
  execFileSync("git", ["init", "-q"], { cwd: root });
  for (const [name, text] of Object.entries(files)) {
    const file = path.join(root, name);
    mkdirSync(path.dirname(file), { recursive: true });
    writeFileSync(file, text);
  }
  execFileSync("git", ["add", "-A"], { cwd: root });
  return root;
}

/**
 * The problems of a throwaway git repository holding the given files, which is removed again.
 * Input: a map of relative path to text. Output: the problems the check reports.
 */
function problemsOf(files) {
  const root = repository(files);
  try {
    return run(root);
  } finally {
    rmSync(root, { recursive: true, force: true });
  }
}

test("a planted 1,501-line Rust file fails and 1,500 lines pass", () => {
  assert.deepEqual(check(new Map([["src/a.rs", 1500]]), {}), []);
  const problems = check(new Map([["src/a.rs", 1501]]), {});
  assert.equal(problems.length, 1);
  assert.match(problems[0], /^src\/a\.rs: 1501 lines, over the 1500-line cap/);
});

test("a TS, TSX, JS or MJS file over 600 lines fails and a CJS file is not capped", () => {
  for (const name of ["a.ts", "a.tsx", "a.js", "a.mjs"]) {
    assert.deepEqual(check(new Map([[name, 600]]), {}), [], name);
    assert.equal(check(new Map([[name, 601]]), {}).length, 1, name);
  }
  assert.equal(capOf("a.cjs"), null);
  assert.deepEqual(check(new Map([["a.cjs", 5000]]), {}), []);
});

test("an allowlisted file may stay at its count but never grow", () => {
  const allow = { "src/big.rs": 2000 };
  assert.deepEqual(check(new Map([["src/big.rs", 2000]]), allow), []);
  const grown = check(new Map([["src/big.rs", 2001]]), allow);
  assert.equal(grown.length, 1);
  assert.match(grown[0], /allowed at most 2000/);
});

test("the allowlist only shrinks: a smaller, capped, missing or uncapped entry fails", () => {
  const allow = { "src/big.rs": 2000 };
  assert.match(check(new Map([["src/big.rs", 1800]]), allow)[0], /lower its entry from 2000 to 1800/);
  assert.match(check(new Map([["src/big.rs", 1500]]), allow)[0], /within the 1500-line cap; remove its entry/);
  assert.match(check(new Map(), allow)[0], /^src\/big\.rs: not a tracked file; remove its entry/);
  assert.match(check(new Map([["a.cjs", 900]]), { "a.cjs": 900 })[0], /no line cap applies/);
});

test("an allowlist entry must be a whole count over the cap", () => {
  for (const count of [0, -1, 1.5, "2000", 1500]) {
    const problems = check(new Map([["src/big.rs", 2000]]), { "src/big.rs": count });
    assert.ok(problems.some((line) => line.includes("not a line count over the cap")), String(count));
  }
});

test("lines are counted as an editor shows them", () => {
  assert.equal(lineCount(""), 0);
  assert.equal(lineCount("a"), 1);
  assert.equal(lineCount("a\n"), 1);
  assert.equal(lineCount("a\nb"), 2);
  assert.equal(lineCount("a\r\nb\r\n"), 2);
});

test("the check reads every tracked file of a repository and fails on a planted file", () => {
  const root = repository({
    "crates/a/src/lib.rs": lines(1501),
    "apps/desktop/src/ok.ts": lines(600),
    "scripts/quality/caps-allow.json": "{}\n",
  });
  try {
    writeFileSync(path.join(root, "untracked.rs"), lines(5000));
    const report = run(root);
    assert.deepEqual(report, ["crates/a/src/lib.rs: 1501 lines, over the 1500-line cap; split it"]);
  } finally {
    rmSync(root, { recursive: true, force: true });
  }
});

test("the command exits 1 with the problems on a planted file and 0 on a clean tree", () => {
  const planted = repository({ "a.mjs": lines(601), "scripts/quality/caps-allow.json": "{}\n" });
  const clean = repository({ "a.mjs": lines(600), "scripts/quality/caps-allow.json": "{}\n" });
  try {
    assert.throws(
      () => execFileSync(process.execPath, [script, planted], { stdio: ["ignore", "pipe", "pipe"] }),
      (error) => error.status === 1 && String(error.stderr).includes("a.mjs: 601 lines"),
    );
    execFileSync(process.execPath, [script, clean], { stdio: ["ignore", "pipe", "pipe"] });
  } finally {
    rmSync(planted, { recursive: true, force: true });
    rmSync(clean, { recursive: true, force: true });
  }
});

const ROUTES = "apps/host/src/generated_served/served.rs";
const STALENESS = "crates/sdk/capgen/src/permissions_tests.rs";
const DRIFT_MAKE = "capgen-check:\n\t@cargo run -p crazyagent-capgen --bin capgen -- --check-served a apps/host/src/generated_served\n";
const DRIFT_ROW = "#[test]\nfn the_host_served_wiring_equals_capgen_output() {}\n";

test("a file marked generated by its exact path skips the caps and takes no entry", () => {
  const root = repository({
    ".gitattributes": `* text=auto eol=lf\n${ROUTES} linguist-generated\n`,
    [ROUTES]: lines(4149),
    [STALENESS]: DRIFT_ROW,
    Makefile: DRIFT_MAKE,
    "scripts/quality/caps-allow.json": "{}\n",
  });
  try {
    assert.deepEqual(run(root), []);
    writeFileSync(path.join(root, "scripts/quality/caps-allow.json"), `{"${ROUTES}": 4149}\n`);
    assert.deepEqual(run(root), [`${ROUTES}: generated, so not capped; remove its entry`]);
  } finally {
    rmSync(root, { recursive: true, force: true });
  }
});

test("a generated mark by a pattern is refused and the file it covers stays capped", () => {
  const root = repository({
    ".gitattributes": "apps/**/served.rs linguist-generated\n",
    [ROUTES]: lines(1501),
    [STALENESS]: DRIFT_ROW,
    Makefile: DRIFT_MAKE,
    "scripts/quality/caps-allow.json": "{}\n",
  });
  try {
    assert.deepEqual(run(root), [
      ".gitattributes: apps/**/served.rs marks linguist-generated by a pattern; mark each generated file by its exact path",
      `${ROUTES}: 1501 lines, over the 1500-line cap; split it`,
    ]);
  } finally {
    rmSync(root, { recursive: true, force: true });
  }
});

test("an unmarked file over its cap still fails next to a marked one", () => {
  const root = repository({
    ".gitattributes": `${ROUTES} linguist-generated\n`,
    [ROUTES]: lines(4149),
    [STALENESS]: DRIFT_ROW,
    Makefile: DRIFT_MAKE,
    "crates/a/src/lib.rs": lines(1501),
    "scripts/quality/caps-allow.json": "{}\n",
  });
  try {
    assert.deepEqual(run(root), ["crates/a/src/lib.rs: 1501 lines, over the 1500-line cap; split it"]);
  } finally {
    rmSync(root, { recursive: true, force: true });
  }
});

test("a generated mark with no tracked staleness test is refused and the file stays capped", () => {
  const root = repository({
    ".gitattributes": `crates/a/src/lib.rs linguist-generated\n${ROUTES} linguist-generated\n`,
    [ROUTES]: lines(4149),
    "crates/a/src/lib.rs": lines(1501),
    "scripts/quality/caps-allow.json": "{}\n",
  });
  try {
    assert.deepEqual(run(root), [
      `${ROUTES}: 4149 lines, over the 1500-line cap; split it`,
      `${ROUTES}: its staleness test ${STALENESS} is not a tracked file`,
      "crates/a/src/lib.rs: 1501 lines, over the 1500-line cap; split it",
      "crates/a/src/lib.rs: marked linguist-generated with no generator staleness test in GENERATED (caps.mjs); remove its mark",
    ]);
  } finally {
    rmSync(root, { recursive: true, force: true });
  }
});

test("a nested .gitattributes that marks anything generated is refused and its files stay capped", () => {
  const root = repository({
    ".gitattributes": "* text=auto eol=lf\n",
    "crates/foo/.gitattributes": "* linguist-generated\n",
    "crates/foo/big.rs": lines(1501),
    "scripts/quality/caps-allow.json": "{}\n",
  });
  try {
    assert.deepEqual(run(root), [
      "crates/foo/.gitattributes: * is marked linguist-generated outside the root .gitattributes; mark every generated path in the root .gitattributes",
      "crates/foo/big.rs: 1501 lines, over the 1500-line cap; split it",
    ]);
  } finally {
    rmSync(root, { recursive: true, force: true });
  }
});

test("a linguist-generated spelling other than bare or =true is refused and its file stays capped", () => {
  const valued = ["=1", "=yes", "=false", "="].map((tail) => `linguist-generated${tail}`);
  for (const spelling of [...valued, "-linguist-generated", "!linguist-generated"]) {
    const files = {
      ".gitattributes": `${ROUTES} ${spelling}\n`,
      [ROUTES]: lines(4149),
      [STALENESS]: DRIFT_ROW,
    Makefile: DRIFT_MAKE,
      "scripts/quality/caps-allow.json": "{}\n",
    };
    assert.deepEqual(
      problemsOf(files),
      [
        `.gitattributes: ${ROUTES} ${spelling} is not a plain linguist-generated mark; write the attribute bare or =true`,
        `${ROUTES}: 4149 lines, over the 1500-line cap; split it`,
      ],
      spelling,
    );
  }
});

test("a .gitattributes line holding a character outside printable ASCII is refused and its files stay capped", () => {
  const capped = "crates/a/src/lib.rs: 1501 lines, over the 1500-line cap; split it";
  for (const line of [`  linguist-generated`, ` #g/** linguist-generated`]) {
    assert.deepEqual(generatedMarks(`${line}\n`), { marks: [], refused: [], foreign: [1] }, line);
    const files = {
      ".gitattributes": `* text=auto eol=lf\n${line}\n`,
      "crates/a/src/lib.rs": lines(1501),
      "scripts/quality/caps-allow.json": "{}\n",
    };
    assert.deepEqual(
      problemsOf(files),
      [".gitattributes: line 2 holds a character outside printable ASCII; write every pattern and attribute in plain ASCII", capped],
      line,
    );
  }
});

test("a .gitattributes line keeps its mark through a trailing carriage return, which git drops", () => {
  assert.deepEqual(generatedMarks(`${ROUTES} linguist-generated\r\n`), { marks: [ROUTES], refused: [], foreign: [] });
  assert.deepEqual(generatedMarks(`  ${ROUTES}\tlinguist-generated\t\n`), { marks: [ROUTES], refused: [], foreign: [] });
});

const RUST_FOLDER = "crates/sdk/rust/src/generated";
const RUST_ROW = "crates/sdk/capgen/src/tests.rs";
const RUST_ROW_TEXT = "fn settings_cap_generates_the_checked_in_files() {}\n";
const MAKEFILE =
  "CAPGEN := capgen\nSDK := crates/sdk\n\ncapgen-check:\n\t$(CAPGEN) --check $(SDK)/caps $(SDK)/rust/src/generated\n";
const MARKED = {
  ".gitattributes": `${RUST_FOLDER}/** linguist-generated\n`,
  [`${RUST_FOLDER}/host.rs`]: lines(1501),
  [RUST_ROW]: RUST_ROW_TEXT,
  "scripts/quality/caps-allow.json": "{}\n",
};
const UNCHECKED = `${RUST_FOLDER}/**: no make capgen-check line names it; add one or remove its mark`;
const CAPPED = `${RUST_FOLDER}/host.rs: 1501 lines, over the 1500-line cap; split it`;

test("a marked capgen folder over the cap is exempt and its files take no entry", () => {
  const root = repository({
    ".gitattributes": `${RUST_FOLDER}/** linguist-generated\n`,
    [`${RUST_FOLDER}/host.rs`]: lines(1501),
    [`${RUST_FOLDER}/envelope/big.rs`]: lines(3000),
    [RUST_ROW]: RUST_ROW_TEXT,
    Makefile: MAKEFILE,
    "scripts/quality/caps-allow.json": "{}\n",
  });
  try {
    assert.deepEqual(run(root), []);
    writeFileSync(path.join(root, "scripts/quality/caps-allow.json"), `{"${RUST_FOLDER}/host.rs": 1501}\n`);
    assert.deepEqual(run(root), [`${RUST_FOLDER}/host.rs: generated, so not capped; remove its entry`]);
  } finally {
    rmSync(root, { recursive: true, force: true });
  }
});

test("a marked capgen folder with no drift row named in its test file is refused and stays capped", () => {
  assert.deepEqual(problemsOf({ ...MARKED, [RUST_ROW]: "fn another_test() {}\n" }), [
    `${RUST_FOLDER}/**: its drift row settings_cap_generates_the_checked_in_files is not in ${RUST_ROW}`,
    CAPPED,
  ]);
});

test("a marked capgen folder whose drift row file is not tracked is refused and stays capped", () => {
  const root = repository({
    ".gitattributes": `${RUST_FOLDER}/** linguist-generated\n`,
    [`${RUST_FOLDER}/host.rs`]: lines(1501),
    "scripts/quality/caps-allow.json": "{}\n",
  });
  try {
    assert.deepEqual(run(root), [
      `${RUST_FOLDER}/**: its staleness test ${RUST_ROW} is not a tracked file`,
      `${RUST_FOLDER}/host.rs: 1501 lines, over the 1500-line cap; split it`,
    ]);
  } finally {
    rmSync(root, { recursive: true, force: true });
  }
});

test("a folder mark with no tracked file under it is refused", () => {
  const root = repository({
    ".gitattributes": `${RUST_FOLDER}/** linguist-generated\n`,
    [RUST_ROW]: RUST_ROW_TEXT,
    "scripts/quality/caps-allow.json": "{}\n",
  });
  try {
    assert.deepEqual(run(root), [
      `.gitattributes: ${RUST_FOLDER}/** is marked linguist-generated but is not a tracked folder; remove its mark`,
    ]);
  } finally {
    rmSync(root, { recursive: true, force: true });
  }
});

test("a pattern mark on a folder that is not listed is still refused and the folder stays capped", () => {
  const root = repository({
    ".gitattributes": "crates/other/src/** linguist-generated\n",
    "crates/other/src/big.rs": lines(1501),
    "scripts/quality/caps-allow.json": "{}\n",
  });
  try {
    assert.deepEqual(run(root), [
      ".gitattributes: crates/other/src/** marks linguist-generated by a pattern; mark each generated file by its exact path",
      "crates/other/src/big.rs: 1501 lines, over the 1500-line cap; split it",
    ]);
  } finally {
    rmSync(root, { recursive: true, force: true });
  }
});

test("a listed capgen folder marked by another pattern is refused", () => {
  const root = repository({ ...MARKED, ".gitattributes": `${RUST_FOLDER}/*.rs linguist-generated\n` });
  try {
    assert.deepEqual(run(root), [
      `.gitattributes: ${RUST_FOLDER}/*.rs marks linguist-generated by a pattern; mark each generated file by its exact path`,
      CAPPED,
    ]);
  } finally {
    rmSync(root, { recursive: true, force: true });
  }
});

test("a file outside a marked capgen folder stays capped", () => {
  const root = repository({ ...MARKED, "crates/sdk/rust/src/lib.rs": lines(1501), Makefile: MAKEFILE });
  try {
    assert.deepEqual(run(root), ["crates/sdk/rust/src/lib.rs: 1501 lines, over the 1500-line cap; split it"]);
  } finally {
    rmSync(root, { recursive: true, force: true });
  }
});

test("a listed capgen folder marked in a nested .gitattributes is refused and stays capped", () => {
  const root = repository({
    "crates/sdk/rust/.gitattributes": "src/generated/** linguist-generated\n",
    [`${RUST_FOLDER}/host.rs`]: lines(1501),
    [RUST_ROW]: RUST_ROW_TEXT,
    Makefile: MAKEFILE,
    "scripts/quality/caps-allow.json": "{}\n",
  });
  try {
    assert.deepEqual(run(root), [
      "crates/sdk/rust/.gitattributes: src/generated/** is marked linguist-generated outside the root .gitattributes; mark every generated path in the root .gitattributes",
      `${RUST_FOLDER}/host.rs: 1501 lines, over the 1500-line cap; split it`,
    ]);
  } finally {
    rmSync(root, { recursive: true, force: true });
  }
});

test("a marked capgen folder the capgen-check recipe does not name is refused and stays capped", () => {
  const root = repository({
    ...MARKED,
    Makefile:
      "SDK := crates/sdk\n\ncapgen:\n\t$(CAPGEN) --write $(SDK)/caps $(SDK)/rust/src/generated\n\ncapgen-check:\n\t$(CAPGEN) --check-ts $(SDK)/caps $(SDK)/ts/src/generated\n",
  });
  try {
    assert.deepEqual(run(root), [UNCHECKED, CAPPED]);
  } finally {
    rmSync(root, { recursive: true, force: true });
  }
});

test("a marked capgen folder is refused when no Makefile is tracked", () => {
  assert.deepEqual(problemsOf(MARKED), [UNCHECKED, CAPPED]);
});

test("a capgen-check recipe make would not run as written refuses the mark", () => {
  for (const [form, files] of [
    ["a commented check line", { Makefile: MAKEFILE.replace("\t$(CAPGEN)", "\t# $(CAPGEN)") }],
    ["a second capgen-check rule", { Makefile: `${MAKEFILE}\ncapgen-check:\n\t@true\n` }],
    ["an echo in the command's place", { Makefile: MAKEFILE.replace("$(CAPGEN) --check", "echo") }],
    ["a swallowed failure", { Makefile: MAKEFILE.replace("generated\n", "generated || true\n") }],
    ["a later SDK assignment", { Makefile: `${MAKEFILE}\nSDK := elsewhere\n` }],
    ["an empty CAPGEN, which makes the flag make's own - prefix", { Makefile: `${MAKEFILE}\nCAPGEN :=\n` }],
    ["a GNUmakefile make reads first", { Makefile: MAKEFILE, GNUmakefile: "capgen-check:\n\t@true\n" }],
    ["a lowercase makefile make reads first", { Makefile: MAKEFILE, makefile: "capgen-check:\n\t@true\n" }],
  ]) {
    assert.deepEqual(problemsOf({ ...MARKED, ...files }), [UNCHECKED, CAPPED], form);
  }
});

test("a Makefile whose capgen-check make cannot print is refused", () => {
  const root = repository({ ...MARKED, Makefile: "SDK := crates/sdk\n\nother:\n\t@true\n" });
  try {
    assert.deepEqual(run(root), [
      "Makefile: make -n capgen-check printed no commands; the target must drift-check every marked capgen path",
      UNCHECKED,
      CAPPED,
    ]);
  } finally {
    rmSync(root, { recursive: true, force: true });
  }
});

const VARS = "CAPGEN := capgen\nSDK := crates/sdk\n";
const INCLUDED = "an include directive reads makefile text this guard does not, whose recipe lines can ignore a failure";
const EVALLED = "$(eval) adds makefile text after this guard has read the file, and that text can ignore a failure";
const DEFINED = "a define body holds recipe text whose - prefix this guard does not read";
const INLINE = "a recipe written after ; on its rule line is a recipe line whose - prefix this guard does not read";
const SHELLED = "a SHELL or .SHELLFLAGS assignment chooses the program that reports a command's failure";
const PREFIXED = ".RECIPEPREFIX replaces the tab this guard reads a recipe line by";
const EXTRA = { "extra.mk": MAKEFILE.replace("\t$(CAPGEN)", "\t-$(CAPGEN)") };

test("a makefile form that makes make ignore a failed command refuses the mark", () => {
  for (const [text, reason, files = {}] of [
    [`.IGNORE: capgen-check\n${MAKEFILE}`, ".IGNORE makes make ignore a failed command"],
    [`MAKEFLAGS += -i\n${MAKEFILE}`, "a MAKEFLAGS assignment can hold -i, which makes make ignore a failed command"],
    [`export GNUMAKEFLAGS += -i\n${MAKEFILE}`, "a MAKEFLAGS assignment can hold -i, which makes make ignore a failed command"],
    [`.ONESHELL:\n${MAKEFILE}`, ".ONESHELL runs a whole recipe in one shell, where only its last command's status counts"],
    [
      `${MAKEFILE}\n$(info capgen --check crates/sdk/caps crates/sdk/rust/src/generated)\n`,
      "$(info) prints into a dry run as if its text were a command make runs",
    ],
    [MAKEFILE.replace("\t$(CAPGEN)", "\t-$(CAPGEN)"), "a recipe line that starts with - makes make ignore its failure"],
    [MAKEFILE.replace("\t$(CAPGEN)", "\t @ -$(CAPGEN)"), "a recipe line that starts with - makes make ignore its failure"],
    [MAKEFILE.replace("\t$(CAPGEN)", "\t+$(CAPGEN)"), "a recipe line that starts with + runs the command even in a dry run"],
    ["include extra.mk\n", INCLUDED, EXTRA],
    ["-include extra.mk\n", INCLUDED, EXTRA],
    ["sinclude extra.mk\n", INCLUDED, EXTRA],
    [`${VARS}\tinclude extra.mk\n`, INCLUDED, EXTRA],
    [`${VARS}include\\\n extra.mk\n`, INCLUDED, EXTRA],
    [`${MAKEFILE}D := .\n$(eval $(D)IGNORE: capgen-check)\n`, EVALLED],
    [`${VARS}\ndefine body\n-$(CAPGEN) --check $(SDK)/caps $(SDK)/rust/src/generated\nendef\n\ncapgen-check:\n\t$(body)\n`, DEFINED],
    [`${VARS}\noverride define body\n-$(CAPGEN) --check $(SDK)/caps $(SDK)/rust/src/generated\nendef\n\ncapgen-check:\n\t$(body)\n`, DEFINED],
    [`${VARS}\ncapgen-check: ; -$(CAPGEN) --check $(SDK)/caps $(SDK)/rust/src/generated\n`, INLINE],
    [`${MAKEFILE}SHELL := /usr/bin/true\n`, SHELLED],
    [`${MAKEFILE}SHELL ::= /usr/bin/true\n`, SHELLED],
    [`${MAKEFILE}.SHELLFLAGS := -c true\n`, SHELLED],
    [`${VARS}\nexport define body\n-$(CAPGEN) --check $(SDK)/caps $(SDK)/rust/src/generated\nendef\n\ncapgen-check:\n\t$(body)\n`, DEFINED],
    [`${VARS}.RECIPEPREFIX := >\n\ncapgen-check:\n>-$(CAPGEN) --check $(SDK)/caps $(SDK)/rust/src/generated\n`, PREFIXED],
  ]) {
    assert.deepEqual(
      problemsOf({ ...MARKED, Makefile: text, ...files }),
      [`Makefile: ${reason}; the capgen-check step must fail on drift`, UNCHECKED, CAPPED],
      reason,
    );
  }
});

test("a capgen-check that runs a sub-make is refused and its marked folder stays capped", () => {
  const refusal = "Makefile: capgen-check runs a sub-make; its checks must run in the target itself";
  const recursing = (line) => ({ ...MARKED, ...EXTRA, Makefile: `${VARS}\ncapgen-check:\n\t${line}\n` });
  const ownTarget = MAKEFILE.replace("capgen-check:", "capgen-check:\n\t$(MAKE) -i real-check\n\nreal-check:");
  for (const [form, files] of [
    ["a sub-make on another makefile", recursing("$(MAKE) -f extra.mk capgen-check")],
    ["a sub-make under -i on a target of its own", { ...MARKED, Makefile: ownTarget }],
    ["a sub-make behind a shell command, printing no directory", recursing("@cd . && $(MAKE) --no-print-directory -f extra.mk capgen-check")],
  ]) {
    assert.deepEqual(problemsOf(files), [refusal, UNCHECKED, CAPPED], form);
  }
});

test("a tracked Makefile that is not a readable regular file is refused, not read through", () => {
  const refusal = "Makefile: is tracked but is not a readable regular file; a makefile must be readable text";
  const root = repository({ ...MARKED, Makefile: MAKEFILE });
  try {
    rmSync(path.join(root, "Makefile"));
    assert.deepEqual(run(root), [refusal, UNCHECKED, CAPPED], "deleted");
    if (process.platform !== "win32") {
      symlinkSync("absent", path.join(root, "Makefile"));
      assert.deepEqual(run(root), [refusal, UNCHECKED, CAPPED], "dangling symlink");
    }
  } finally {
    rmSync(root, { recursive: true, force: true });
  }
});

test("a tracked staleness test missing from the working tree is refused, not read through", () => {
  const root = repository({ ...MARKED, Makefile: MAKEFILE });
  try {
    rmSync(path.join(root, RUST_ROW));
    assert.deepEqual(run(root), [
      `${RUST_FOLDER}/**: its drift row settings_cap_generates_the_checked_in_files is not in ${RUST_ROW}`,
      CAPPED,
    ]);
  } finally {
    rmSync(root, { recursive: true, force: true });
  }
});

test("a tracked .gitattributes that is not a readable regular file is refused", () => {
  const refusal =
    ".gitattributes: is tracked but is not a readable regular file; a .gitattributes must be readable text";
  const capped = "crates/a/src/lib.rs: 1501 lines, over the 1500-line cap; split it";
  const root = repository({
    ".gitattributes": "* text=auto eol=lf\n",
    "crates/a/src/lib.rs": lines(1501),
    "scripts/quality/caps-allow.json": "{}\n",
  });
  try {
    rmSync(path.join(root, ".gitattributes"));
    assert.deepEqual(run(root), [refusal, capped], "deleted");
    if (process.platform !== "win32") {
      symlinkSync("absent", path.join(root, ".gitattributes"));
      assert.deepEqual(run(root), [refusal, capped], "dangling symlink");
    }
  } finally {
    rmSync(root, { recursive: true, force: true });
  }
});

test("the root .gitattributes marks exactly the generated paths and the real tree passes", () => {
  const root = path.resolve(path.dirname(script), "..", "..");
  const read = generatedMarks(readFileSync(path.join(root, ".gitattributes"), "utf8"));
  const marks = read.marks.map((mark) => (mark.endsWith("/**") ? mark.slice(0, -2) : mark));
  assert.deepEqual(read.refused, []);
  assert.deepEqual([...marks].sort(), [...GENERATED.keys()].sort());
  assert.deepEqual(run(root), []);
});

test("the commands make runs for capgen-check name every capgen-generated path", () => {
  const root = path.resolve(path.dirname(script), "..", "..");
  const commands = capgenCheckCommands(root);
  assert.ok(commands !== null, "make prints the capgen-check commands");
  assert.equal(subMake(root, commands), false, "the capgen-check target runs no sub-make");
  assert.equal(subMake(root, "make -i real-check\n"), true, "a printed make command is a sub-make");
  assert.deepEqual([...uncheckedGenerated(commands)], []);
  const line = [...commands.split("\n")].find((text) => text.includes("--check-wit"));
  assert.ok(line, "the wit check is one printed command");
  assert.deepEqual([...uncheckedGenerated(commands.replace(line, ""))], ["crates/sdk/wit/sdk.wit"]);
});

test("a capgen check command names a generated path only as a whole word", () => {
  const tests = new Map([["crates/sdk/ts/src/fixture/", "crates/sdk/capgen/src/ts_tests.rs::ts_fixtures"]]);
  const sibling = "capgen --check-ts crates/sdk/caps crates/sdk/ts/src/fixture_two\n";
  assert.deepEqual([...uncheckedGenerated(sibling, tests)], ["crates/sdk/ts/src/fixture/"]);
  assert.deepEqual([...uncheckedGenerated(sibling.replace("fixture_two", "fixture"), tests)], []);
});

test("a path named only inside a loop counts as checked when the loop stops at the first failure", () => {
  const tests = new Map([["crates/sdk/ts/src/fixture_wire/", "crates/sdk/capgen/src/ts_tests.rs::ts_fixtures"]]);
  const loop =
    "for folder in fixture fixture_wire; do capgen --check-ts crates/sdk/capgen/$folder crates/sdk/ts/src/$folder || exit 1; done\n";
  const missing = ["crates/sdk/ts/src/fixture_wire/"];
  assert.deepEqual([...uncheckedGenerated(loop, tests)], []);
  assert.deepEqual([...uncheckedGenerated(loop.replace(" fixture_wire;", ";"), tests)], missing);
  assert.deepEqual([...uncheckedGenerated(loop.replace(" || exit 1", ""), tests)], missing);
  assert.deepEqual([...uncheckedGenerated(loop.replaceAll("$folder", "${folder}"), tests)], []);
});

test("a command that cannot fail on drift names no checked path", () => {
  const tests = new Map([["crates/sdk/wit/sdk.wit", "crates/sdk/capgen/src/wit_tests.rs::wit_caps"]]);
  const checked = "capgen --check-wit crates/sdk/caps crates/sdk/wit\n";
  const missing = ["crates/sdk/wit/sdk.wit"];
  assert.deepEqual([...uncheckedGenerated(checked, tests)], []);
  for (const variant of [
    `# ${checked}`,
    `\t# ${checked}`,
    checked.replace("capgen --check-wit", "echo"),
    checked.replace("capgen --check-wit", "echo capgen --check-wit"),
    checked.replace("--check-wit", "--write-wit"),
    checked.replace("\n", " || true\n"),
    checked.replace("\n", " || :\n"),
    checked.replace("capgen", "exit 0; capgen"),
    `cmp crates/sdk/wit/sdk.wit other || true\n`,
  ]) {
    assert.deepEqual([...uncheckedGenerated(variant, tests)], missing, variant);
  }
});
