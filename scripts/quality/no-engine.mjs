import assert from "node:assert/strict";
import { execFileSync } from "node:child_process";
import { readFileSync } from "node:fs";
import path from "node:path";
import { fileURLToPath } from "node:url";

import { BUILT_AS, bundled, TARGETS } from "../release/assets.mjs";

/** The allowlist of shipped packages that still reach the engine, relative to the repository root. */
export const ALLOWLIST = "scripts/quality/no-engine-allow.json";

/** The most entries the allowlist may hold; it only shrinks, so this only comes down. */
export const ALLOW_MAX = 1;

/** The only package names the allowlist may hold, so a same-size swap for another package fails. */
export const ALLOW_NAMES = Object.freeze(["crazyagent-desktop"]);

/** The 2.4.4 engine package no shipped package may depend on. */
export const ENGINE = "crazyagent";

/** The desktop app's manifest, relative to the workspace root: its package ships too. */
export const DESKTOP_MANIFEST = "apps/desktop-shell/Cargo.toml";

/** Shipped executables no cargo package builds: the bun-built rcli host and the bundled tmux. */
export const NOT_CARGO = Object.freeze(["crazyagent-rcli", "crazyagent-tmux"]);

/** The largest `cargo metadata` or `cargo tree` output read, far above the workspace's size. */
const OUTPUT_BYTES_MAX = 64 * 1024 * 1024;

/** The longest one `cargo` call may run before it counts as failed. */
const CARGO_TIMEOUT_MS = 120_000;

/** The stderr lines a failed `cargo tree` problem quotes. */
const STDERR_TAIL_LINES = 3;

/**
 * Names every executable a release ships beside the desktop app, over every release target.
 * Output: the names, sorted and unique.
 */
export function shippedNames() {
  const names = new Set(Object.keys(TARGETS).flatMap((target) => bundled(target).map((name) => BUILT_AS[name] ?? name)));
  assert(names.size > 0);
  return [...names].sort();
}

/**
 * Maps the shipped executables to the workspace packages that build them, plus the desktop
 * package. Inputs: `cargo metadata --no-deps` output and the executable names. Output: the
 * package names, sorted, the engine dropped from a name another package also builds since no
 * release builds the engine, and one problem per name that maps to no package, or to several, or
 * that NOT_CARGO says no cargo package builds yet one does, and per missing desktop package.
 */
export function shippedPackages(metadata, names) {
  const members = new Set(metadata.workspace_members);
  const workspace = metadata.packages.filter((item) => members.has(item.id));
  const problems = [];
  const packages = new Set();
  for (const name of names) {
    const all = workspace
      .filter((item) => item.targets.some((target) => target.name === name && target.kind.includes("bin")))
      .map((item) => item.name)
      .sort();
    const builders = all.length > 1 ? all.filter((builder) => builder !== ENGINE) : all;
    if (NOT_CARGO.includes(name)) {
      if (builders.length > 0) {
        problems.push(`${name}: in NOT_CARGO as not built by cargo, yet ${builders.join(", ")} builds it`);
      }
    } else if (builders.length === 0) {
      problems.push(`${name}: shipped, but no workspace package builds it`);
    } else if (builders.length > 1) {
      problems.push(`${name}: built by ${builders.length} packages (${builders.join(", ")}); a shipped executable needs one`);
    } else {
      packages.add(builders[0]);
    }
  }
  const manifest = path.join(metadata.workspace_root, DESKTOP_MANIFEST);
  const desktop = workspace.filter((item) => item.manifest_path === manifest);
  if (desktop.length === 1) {
    packages.add(desktop[0].name);
  } else {
    const why = desktop.length === 0 ? "no workspace package has the desktop manifest" : `${desktop.length} workspace packages have the desktop manifest; one must`;
    problems.push(`${manifest}: ${why}`);
  }
  return { packages: [...packages].sort(), problems };
}

/**
 * Selects the shipped packages and all workspace members under apps/.
 * Inputs: Cargo metadata and the shipped executable names.
 * Output: sorted package names and the existing shipping diagnostics.
 */
export function checkedPackages(metadata, names) {
  const shipped = shippedPackages(metadata, names);
  const members = new Set(metadata.workspace_members);
  const packages = new Set(shipped.packages);
  for (const item of metadata.packages) {
    const manifest = path.relative(metadata.workspace_root, item.manifest_path);
    if (members.has(item.id) && manifest.startsWith(`apps${path.sep}`)) {
      packages.add(item.name);
    }
  }
  return { packages: [...packages].sort(), problems: shipped.problems };
}

/**
 * Splits a listing into lines, without a carriage return a Windows cargo leaves.
 * Input: the text. Output: the non-blank lines, in order.
 */
function linesOf(text) {
  return text.split(/\r?\n/).filter((line) => line.trim() !== "");
}

/**
 * Finds the engine in a `cargo tree --prefix none` listing: a line whose first token is
 * exactly the engine's name and whose second is a version, a repeat mark `(*)` or not.
 * Input: the listing. Output: the engine lines, in order.
 */
export function engineLines(listing) {
  return linesOf(listing).filter((line) => {
    const [name, version] = line.trim().split(/\s+/);
    return name === ENGINE && typeof version === "string" && version.startsWith("v");
  });
}

/**
 * Runs `cargo tree` for one package of the workspace at `root`: normal and build edges on
 * every target, offline from the lockfile. Inputs: the root and the package name. Output: the
 * exit status (null when killed or not started), stdout, stderr and any spawn error text.
 */
export function tree(root, name) {
  const args = ["tree", "-p", name, "-e", "normal,build", "--target", "all", "--prefix", "none", "--locked", "--offline"];
  const options = { cwd: root, encoding: "utf8", maxBuffer: OUTPUT_BYTES_MAX, timeout: CARGO_TIMEOUT_MS, stdio: "pipe" };
  try {
    return { status: 0, stdout: execFileSync("cargo", args, options), stderr: "" };
  } catch (failure) {
    return {
      status: typeof failure.status === "number" ? failure.status : null,
      stdout: String(failure.stdout ?? ""),
      stderr: String(failure.stderr ?? ""),
      error: failure.message,
    };
  }
}

/**
 * Checks that a `cargo tree` result is a listing of the package asked for, failing closed.
 * Inputs: the package name and the tree result. Output: a problem for a non-zero or missing
 * exit status, quoting the stderr tail, for an empty listing and for a foreign first line.
 */
export function listingProblems(name, result) {
  if (result.status !== 0) {
    const tail = linesOf(result.stderr ?? "").slice(-STDERR_TAIL_LINES);
    const why = tail.length > 0 ? tail.join(" | ") : (result.error ?? "no stderr");
    return [`${name}: cargo tree exited ${result.status}: ${why}`];
  }
  const lines = linesOf(result.stdout ?? "");
  if (lines.length === 0) {
    return [`${name}: cargo tree listed nothing`];
  }
  if (lines[0].trim().split(/\s+/)[0] !== name) {
    return [`${name}: cargo tree listed ${lines[0].trim()} first, not the package asked for`];
  }
  return [];
}

/**
 * Holds the violators to the allowlist, which only shrinks. Inputs: the shipped packages that
 * reach the engine, every shipped package and the allowlist as parsed. Output: a problem for a
 * malformed allowlist alone, else for each violator not listed, each unshipped entry, each entry
 * outside ALLOW_NAMES, each stale entry and an allowlist over ALLOW_MAX entries.
 */
export function ratchet(violators, shipped, allow) {
  if (!Array.isArray(allow) || !allow.every((entry) => typeof entry === "string" && entry !== "")) {
    return [`${ALLOWLIST} must be a JSON array of package names`];
  }
  const twice = allow.filter((entry, index) => allow.indexOf(entry) !== index);
  if (twice.length > 0) {
    return [...new Set(twice)].map((entry) => `${entry}: listed twice in ${ALLOWLIST}`);
  }
  const problems = [];
  for (const name of violators) {
    if (!allow.includes(name)) {
      problems.push(`${name}: reaches the engine ${ENGINE} and is not in ${ALLOWLIST}; cut the dependency`);
    }
  }
  for (const entry of allow) {
    if (!shipped.includes(entry)) {
      problems.push(`${entry}: in ${ALLOWLIST} but not a shipped package; remove its entry; the allowlist only shrinks`);
    } else if (!ALLOW_NAMES.includes(entry)) {
      problems.push(`${entry}: in ${ALLOWLIST} but not one of ALLOW_NAMES (${ALLOW_NAMES.join(", ")}); the allowlist only shrinks`);
    } else if (!violators.includes(entry)) {
      problems.push(`${entry}: in ${ALLOWLIST} but no longer reaches the engine; remove its entry; the allowlist only shrinks`);
    }
  }
  if (allow.length > ALLOW_MAX) {
    problems.push(`${ALLOWLIST} holds ${allow.length} entries, over ALLOW_MAX ${ALLOW_MAX}; the allowlist only shrinks`);
  }
  return problems;
}

/**
 * Checks every shipped package's listing for the engine against the allowlist. Inputs: the
 * shipped packages, a map of package to tree result, the allowlist as parsed and whether strict
 * mode reads it as empty. Output: the violators, sorted, and the problems.
 */
export function check(shipped, listings, allow, strict) {
  assert(shipped.length > 0);
  const problems = [];
  const violators = [];
  for (const name of shipped) {
    const result = listings.get(name);
    assert(result !== undefined, `${name} has a listing`);
    const failed = listingProblems(name, result);
    problems.push(...failed);
    if (failed.length === 0 && engineLines(result.stdout).length > 0) {
      violators.push(name);
    }
  }
  violators.sort();
  problems.push(...ratchet(violators, shipped, strict ? [] : allow));
  return { violators, problems };
}

/**
 * Checks the workspace at `root`: derives the checked packages, lists each one's dependencies
 * and holds the violators to the allowlist. Inputs: the root and strict mode. Output: the
 * checked packages, the violators, the allowlist read and the problems.
 */
export function run(root, strict) {
  const metadata = JSON.parse(
    execFileSync("cargo", ["metadata", "--format-version", "1", "--no-deps", "--locked", "--offline"], {
      cwd: root,
      encoding: "utf8",
      maxBuffer: OUTPUT_BYTES_MAX,
      timeout: CARGO_TIMEOUT_MS,
    }),
  );
  const { packages: checked, problems } = checkedPackages(metadata, shippedNames());
  let allow = null;
  try {
    allow = JSON.parse(readFileSync(path.join(root, ALLOWLIST), "utf8"));
  } catch (failure) {
    problems.push(`${ALLOWLIST}: unreadable: ${failure.message}`);
  }
  if (problems.length > 0) {
    return { checked, violators: [], allow, problems };
  }
  const desktop = metadata.packages.find((item) => item.manifest_path === path.join(metadata.workspace_root, DESKTOP_MANIFEST));
  assert(checked.length > 0 && checked.includes(desktop.name));
  const listings = new Map(checked.map((name) => [name, tree(root, name)]));
  return { checked, allow, ...check(checked, listings, allow, strict) };
}

/**
 * The command: checks the repository holding this script; `--strict` reads the allowlist as
 * empty, the acceptance check that no checked package reaches the engine. Prints the checked
 * packages and violators, each problem to stderr, and exits 1 on any problem, 2 on bad usage.
 */
function main() {
  const args = process.argv.slice(2);
  if (args.length > 1 || (args.length === 1 && args[0] !== "--strict")) {
    process.stderr.write("usage: node scripts/quality/no-engine.mjs [--strict]\n");
    process.exit(2);
  }
  const strict = args.length === 1;
  const here = path.dirname(fileURLToPath(import.meta.url));
  const root = path.resolve(here, "..", "..");
  const { checked, violators, allow, problems } = run(root, strict);
  process.stdout.write(`checked ${checked.length} package(s): ${checked.join(", ")}${strict ? " (strict: allowlist read as empty)" : ""}\n`);
  for (const name of violators) {
    const listed = !strict && Array.isArray(allow) && allow.includes(name);
    process.stdout.write(`${name} reaches the engine ${ENGINE}: ${listed ? "allowlisted" : "not allowlisted"}\n`);
  }
  if (problems.length > 0) {
    for (const line of problems) {
      process.stderr.write(`${line}\n`);
    }
    process.stderr.write(`${problems.length} no-engine problem(s) (${ALLOWLIST})\n`);
    process.exit(1);
  }
  process.stdout.write(`no checked package reaches the engine ${ENGINE} outside the allowlist\n`);
}

if (process.argv[1] && path.resolve(process.argv[1]) === fileURLToPath(import.meta.url)) {
  main();
}
