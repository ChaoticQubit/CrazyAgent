import assert from "node:assert/strict";
import { execFileSync } from "node:child_process";
import { mkdirSync, mkdtempSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import path from "node:path";
import { test } from "node:test";

import { block, workflow } from "../release/workflow-text.mjs";
import {
  ALLOW_MAX,
  ALLOWLIST,
  DESKTOP_MANIFEST,
  NOT_CARGO,
  check,
  engineLines,
  listingProblems,
  ratchet,
  shippedNames,
  shippedPackages,
  tree,
} from "./no-engine.mjs";
import * as guard from "./no-engine.mjs";

const SHIPPED = ["crazyagent-desktop-shell", "crazyagent-host", "crazyagent-kernel-sandbox", "crazyagent-tui", "crazyagent-win-sandbox"];

/**
 * One workspace package of planted `cargo metadata` output.
 * Inputs: the name, its manifest path and its bin target names. Output: the package object.
 */
function pkg(name, manifest, bins) {
  const targets = [{ name: name.replaceAll("-", "_"), kind: ["lib"] }];
  return { name, id: `path+file://${path.dirname(manifest)}#${name}@2.4.4`, manifest_path: manifest, targets: [...targets, ...bins.map((bin) => ({ name: bin, kind: ["bin"] }))] };
}

/**
 * Planted `cargo metadata --no-deps` output for a workspace at `/w`, shaped like the real one.
 * Input: the packages. Output: the metadata object, every package a workspace member.
 */
function metadata(packages) {
  return { workspace_root: "/w", packages, workspace_members: packages.map((item) => item.id) };
}

/** The real workspace's packages, planted: the engine, the old desktop and every shipped one. */
function planted() {
  return [
    pkg("crazyagent", "/w/crates/crazyagent/Cargo.toml", ["crazyagent", "crazyagent-runner", "crazyagent-landlock", "crazyagent-boundary-child"]),
    pkg("crazyagent-win-sandbox", "/w/crates/crazyagent-win-sandbox/Cargo.toml", ["crazyagent-win-boundary"]),
    pkg("crazyagent-desktop-shell", `/w/${DESKTOP_MANIFEST}`, ["crazyagent-desktop-shell"]),
    pkg("crazyagent-kernel-common", "/w/crates/kernel/common/Cargo.toml", []),
    pkg("crazyagent-desktop", "/w/apps/desktop/src-tauri/Cargo.toml", ["crazyagent-desktop", "desktop-e2e-bridge"]),
    pkg("crazyagent-host", "/w/apps/host/Cargo.toml", ["crazyagent-host"]),
    pkg("crazyagent-tui", "/w/apps/tui/Cargo.toml", ["crazyagent-tui", "crazyagent-cli"]),
    pkg("crazyagent-kernel-sandbox", "/w/crates/kernel/sandbox/Cargo.toml", ["crazyagent-landlock"]),
  ];
}

/**
 * A successful `cargo tree --prefix none` listing of `name` whose other lines are `deps`.
 * Inputs: the root package and the dependency lines. Output: the tree result.
 */
function listing(name, deps) {
  return { status: 0, stdout: [`${name} v2.4.4 (/w/${name})`, ...deps, ""].join("\n"), stderr: "" };
}

test("the engine line is found by its exact name, a repeat mark included", () => {
  const text = ["crazyagent-desktop v2.4.4 (/w/apps/desktop/src-tauri)", "serde v1.0.228", "crazyagent v2.4.4 (/w/crates/crazyagent) (*)", ""].join("\n");
  assert.deepEqual(engineLines(text), ["crazyagent v2.4.4 (/w/crates/crazyagent) (*)"]);
  assert.deepEqual(engineLines("app v0.1.0 (/t/app)\r\ncrazyagent v0.1.0 (/t/crazyagent)\r\n"), ["crazyagent v0.1.0 (/t/crazyagent)"]);
});

test("a crate whose name only starts with the engine's is not the engine", () => {
  const text = [
    "crazyagent-desktop v2.4.4 (/w/apps/desktop/src-tauri)",
    "crazyagent-kernel-common v2.4.4 (/w/crates/kernel/common)",
    "crazyagent_x v0.1.0",
    "crazyagentx v0.1.0 (*)",
    "crazyagent",
    "crazyagent 2.4.4",
  ].join("\n");
  assert.deepEqual(engineLines(text), []);
});

test("every shipped binary maps to one workspace package and the desktop package is shipped", () => {
  const names = shippedNames();
  for (const name of ["crazyagent-host", "crazyagent-tui", "crazyagent-landlock", "crazyagent-win-boundary", ...NOT_CARGO]) {
    assert(names.includes(name), name);
  }
  assert(Object.isFrozen(NOT_CARGO));
  assert.deepEqual([...NOT_CARGO].sort(), ["crazyagent-rcli", "crazyagent-tmux"]);
  assert.deepEqual(shippedPackages(metadata(planted()), names), { packages: SHIPPED, problems: [] });

  const unbuilt = shippedPackages(metadata(planted()), [...names, "crazyagent-web"]);
  assert.equal(unbuilt.problems.length, 1);
  assert.match(unbuilt.problems[0], /^crazyagent-web: .*no workspace package builds it/);

  const rcli = planted();
  rcli[3] = pkg("crazyagent-kernel-common", "/w/crates/kernel/common/Cargo.toml", ["crazyagent-rcli"]);
  const built = shippedPackages(metadata(rcli), names);
  assert.equal(built.problems.length, 1);
  assert.match(built.problems[0], /^crazyagent-rcli: .*not built by cargo.*crazyagent-kernel-common/);

  const twice = planted();
  twice[3] = pkg("crazyagent-kernel-common", "/w/crates/kernel/common/Cargo.toml", ["crazyagent-tui"]);
  const doubled = shippedPackages(metadata(twice), names);
  assert.equal(doubled.problems.length, 1);
  assert.match(doubled.problems[0], /^crazyagent-tui: built by 2 packages \(crazyagent-kernel-common, crazyagent-tui\)/);

  assert(planted()[0].targets.some((target) => target.name === "crazyagent-landlock"), "the engine builds the helper too, and is not counted");

  const headless = planted().filter((item) => item.name !== "crazyagent-desktop-shell");
  const none = shippedPackages(metadata(headless), names);
  assert.equal(none.problems.length, 1);
  assert.match(none.problems[0], /no workspace package has the desktop manifest/);
});

test("a member under apps is checked before it ships", () => {
  const near = pkg("crazyagent-appsx", "/w/appsx/Cargo.toml", []);
  const loose = pkg("crazyagent-loose", "/w/apps/loose/Cargo.toml", []);
  const workspace = metadata([...planted(), near]);
  workspace.packages.push(loose);
  const names = shippedNames();
  assert.deepEqual(shippedPackages(workspace, names).packages, SHIPPED);
  const checked = guard.checkedPackages(workspace, names);
  assert.deepEqual(checked, { packages: ["crazyagent-desktop", ...SHIPPED].sort(), problems: [] });
  assert.equal(checked.packages.filter((name) => name === "crazyagent-desktop-shell").length, 1);
});

test("a failed, empty or foreign cargo tree listing fails closed", () => {
  assert.deepEqual(listingProblems("app", listing("app", [])), []);
  const failed = listingProblems("app", { status: 101, stdout: "", stderr: "error: package ID specification `app` did not match any packages\n" });
  assert.equal(failed.length, 1);
  assert.match(failed[0], /^app: cargo tree exited 101: error: package ID specification `app` did not match any packages$/);
  const killed = listingProblems("app", { status: null, stdout: "", stderr: "", error: "spawnSync cargo ETIMEDOUT" });
  assert.equal(killed.length, 1);
  assert.match(killed[0], /^app: cargo tree exited null: spawnSync cargo ETIMEDOUT$/);
  const empty = listingProblems("app", { status: 0, stdout: "\n", stderr: "" });
  assert.equal(empty.length, 1);
  assert.match(empty[0], /^app: cargo tree listed nothing/);
  const foreign = listingProblems("app", listing("other", []));
  assert.equal(foreign.length, 1);
  assert.match(foreign[0], /^app: cargo tree listed other v2\.4\.4 \(\/w\/other\) first/);
});

test("the allowlist only shrinks", () => {
  const listed = ["crazyagent-desktop"];
  const checked = [...SHIPPED, "crazyagent-desktop"];
  assert.equal(ALLOW_MAX, 1);
  assert.deepEqual(ratchet(listed, checked, listed), []);

  const grown = ratchet([...listed, "crazyagent-win-sandbox"], checked, listed);
  assert.equal(grown.length, 1);
  assert.match(grown[0], /^crazyagent-win-sandbox: reaches the engine crazyagent and is not in /);

  const stale = ratchet([], checked, listed);
  assert.equal(stale.length, 1);
  assert.match(stale[0], /^crazyagent-desktop: .*no longer reaches the engine; remove its entry; the allowlist only shrinks$/);

  const unshipped = ratchet([], SHIPPED, listed);
  assert.equal(unshipped.length, 1);
  assert.match(unshipped[0], /^crazyagent-desktop: .*not a shipped package; remove its entry; the allowlist only shrinks$/);

  const two = [...listed, "crazyagent-win-sandbox"];
  const over = ratchet(two, checked, two);
  assert.equal(over.length, 2);
  assert.match(over[0], /^crazyagent-win-sandbox: in .* but not one of ALLOW_NAMES /);
  assert.match(over[1], new RegExp(`holds 2 entries, over ALLOW_MAX ${ALLOW_MAX}; the allowlist only shrinks$`));

  for (const bad of [{ crazyagent: true }, "crazyagent", null, [1], [""]]) {
    const problems = ratchet(listed, checked, bad);
    assert.equal(problems.length, 1, JSON.stringify(bad));
    assert.match(problems[0], new RegExp(`^${ALLOWLIST.replaceAll(".", "\\.")} must be a JSON array of package names`));
  }
  const duplicate = ratchet(listed, checked, ["crazyagent-desktop", "crazyagent-desktop"]);
  assert(duplicate.some((line) => /^crazyagent-desktop: listed twice in /.test(line)), duplicate.join("\n"));
});

test("strict mode holds every violator whatever the allowlist says", () => {
  const listings = new Map([
    ["crazyagent-desktop", listing("crazyagent-desktop", ["crazyagent v2.4.4 (/w/crates/crazyagent) (*)"])],
    ["crazyagent-win-sandbox", listing("crazyagent-win-sandbox", ["crazyagent-kernel-common v2.4.4 (/w/crates/kernel/common)"])],
  ]);
  const packages = ["crazyagent-desktop", "crazyagent-win-sandbox"];
  const allow = ["crazyagent-desktop"];
  assert.deepEqual(check(packages, listings, allow, false), { violators: allow, problems: [] });
  const strict = check(packages, listings, allow, true);
  assert.deepEqual(strict.violators, allow);
  assert.equal(strict.problems.length, 1);
  assert.match(strict.problems[0], /^crazyagent-desktop: reaches the engine crazyagent and is not in /);
});

test("a stand-in workspace through the real cargo tree", () => {
  const root = mkdtempSync(path.join(tmpdir(), "no-engine-"));
  try {
    const manifest = (name, table) => `[package]\nname = "${name}"\nversion = "0.1.0"\nedition = "2021"\n${table}`;
    const files = {
      "Cargo.toml": '[workspace]\nmembers = ["crazyagent", "app", "tool", "devonly", "free"]\nresolver = "2"\n',
      "crazyagent/Cargo.toml": manifest("crazyagent", ""),
      "app/Cargo.toml": manifest("app", '\n[dependencies]\ncrazyagent = { path = "../crazyagent" }\n'),
      "tool/Cargo.toml": manifest("tool", '\n[build-dependencies]\ncrazyagent = { path = "../crazyagent" }\n'),
      "tool/build.rs": "fn main() {}\n",
      "devonly/Cargo.toml": manifest("devonly", '\n[dev-dependencies]\ncrazyagent = { path = "../crazyagent" }\n'),
      "free/Cargo.toml": manifest("free", ""),
    };
    for (const name of ["crazyagent", "app", "tool", "devonly", "free"]) {
      files[`${name}/src/lib.rs`] = "";
    }
    for (const [name, text] of Object.entries(files)) {
      mkdirSync(path.dirname(path.join(root, name)), { recursive: true });
      writeFileSync(path.join(root, name), text);
    }
    execFileSync("cargo", ["generate-lockfile", "--offline"], { cwd: root, stdio: "pipe" });
    const packages = ["crazyagent", "app", "tool", "devonly", "free"];
    const listings = new Map(packages.map((name) => [name, tree(root, name)]));
    for (const [name, result] of listings) {
      assert.deepEqual(listingProblems(name, result), [], `${name}: ${result.stderr}`);
    }
    const { violators, problems } = check(packages, listings, [], false);
    assert.deepEqual(violators, ["app", "crazyagent", "tool"]);
    assert.deepEqual(problems.map((line) => line.split(":")[0]), ["app", "crazyagent", "tool"]);
  } finally {
    rmSync(root, { recursive: true, force: true });
  }
});

test("CI runs the check and its script test on Linux after the Rust fetch", async () => {
  const ci = await workflow("ci.yml");
  const linux = block(block(ci, 0, "jobs").join("\n"), 2, "linux");
  const at = (line) => linux.indexOf(`        ${line}`);
  const fetch = at("run: cargo fetch --locked");
  assert(fetch > 0, "linux fetches the locked crates");
  for (const line of ["run: make no-engine-check", "run: make test-no-engine-script"]) {
    assert.equal(linux.filter((item) => item === `        ${line}`).length, 1, line);
    assert(at(line) > fetch, `${line} runs after the fetch, as cargo tree reads offline`);
  }
  assert(at("run: make no-engine-check") < at("run: make lint"), "the check runs before the lint");
});

test("an allowlist entry outside the fixed names fails even at the same size", async () => {
  const { ALLOW_NAMES } = await import("./no-engine.mjs");
  assert.deepEqual(ALLOW_NAMES, ["crazyagent-desktop"]);
  assert.ok(Object.isFrozen(ALLOW_NAMES));
  const swapped = ["crazyagent-win-sandbox"];
  assert.equal(swapped.length, ALLOW_MAX);
  const problems = ratchet(swapped, [...SHIPPED, "crazyagent-desktop"], swapped);
  assert.equal(problems.length, 1);
  assert.match(
    problems[0],
    /^crazyagent-win-sandbox: in scripts\/quality\/no-engine-allow\.json but not one of ALLOW_NAMES \(crazyagent-desktop\); the allowlist only shrinks$/,
  );
});
