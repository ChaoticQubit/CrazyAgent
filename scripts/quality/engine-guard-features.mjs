import assert from "node:assert/strict";
import { lstatSync, readFileSync } from "node:fs";
import path from "node:path";

/** The feature whose gated code the guard reads as test code, so only tests turn it on. */
const FEATURE = "test-support";

/** A manifest table header, `[name]` or `[[name]]`, with the table name captured. */
const HEADER = /^\s*\[\[?\s*([^\]]+?)\s*\]\]?\s*$/;

/** A table only tests build: dev-dependencies, plain, per target, or one dependency of them. */
const DEV = /(?:^|\.)dev[-_]dependencies(?:\.|$)/;

/** A key line of the `[features]` table, with the key captured. */
const KEY = /^\s*"?([\w-]+)"?\s*=/;

/**
 * Finds the lines of one manifest that turn the test-support feature on outside a table only
 * tests build: the feature's own definition, and what it turns on, stay allowed.
 * Inputs: the manifest's path and text. Output: one problem line per such line.
 */
export function manifestProblems(file, text) {
  assert.ok(typeof file === "string" && typeof text === "string");
  const problems = [];
  let table = "";
  let key = "";
  text.split("\n").forEach((line, at) => {
    const header = HEADER.exec(line);
    if (header !== null) {
      [table, key] = [header[1], ""];
      return;
    }
    key = table === "features" ? (KEY.exec(line)?.[1] ?? key) : "";
    const own = table === "features" && key === FEATURE;
    if (line.includes(FEATURE) && !line.trimStart().startsWith("#") && !DEV.test(table) && !own) {
      problems.push(
        `${file}:${at + 1}: turns ${FEATURE} on outside [dev-dependencies]; ` +
          `the engine guard reads ${FEATURE} code as test code`,
      );
    }
  });
  return problems;
}

/**
 * Checks every tracked, regular Cargo manifest of a repository.
 * Inputs: the repository root and its tracked paths. Output: the problems of all manifests.
 */
export function manifestsProblems(root, listed) {
  assert.ok(Array.isArray(listed));
  const problems = [];
  for (const file of listed.filter((name) => path.basename(name) === "Cargo.toml")) {
    const full = path.join(root, file);
    let kind;
    try {
      kind = lstatSync(full);
    } catch {
      continue;
    }
    if (kind.isFile()) {
      problems.push(...manifestProblems(file, readFileSync(full, "utf8")));
    }
  }
  return problems;
}
