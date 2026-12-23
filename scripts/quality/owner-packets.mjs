import assert from "node:assert/strict";
import { execFileSync } from "node:child_process";
import { readFileSync } from "node:fs";
import path from "node:path";
import { fileURLToPath } from "node:url";

/** The one file that may lay out a 37-byte owner packet, as `owner_packet` and its buffer. */
export const HELPER = "crates/kernel/bus_gateway/src/owner_client/packet.rs";

/**
 * The tracked Rust files the check reads: the engine crate's sources and integration tests,
 * the host's, the bus gateway's and the desktop shell's sources.
 */
export const SCOPE =
  /^(crates\/crazyagent\/(src|tests)|apps\/host\/src|crates\/kernel\/bus_gateway\/src|apps\/desktop-shell\/src|crates\/host_client\/src)\/.+\.rs$/;

/**
 * The host's owner auth module and the bus gateway's owner client, where an owner token is
 * compared only in constant time.
 */
export const COMPARE_SCOPE =
  /^(apps\/host\/src\/owner_auth|crates\/kernel\/bus_gateway\/src\/owner_client)(\.rs|\/.+\.rs)$/;

/**
 * A zeroed 37-byte array, the shape of a hand-built owner packet: `0`, `0u8` or `0_u8`, by
 * the literal length or by the helper's `OWNER_PACKET_BYTES`, with or without a path.
 */
export const PACKET = /\[\s*0(?:_?u8)?\s*;\s*(?:37|(?:\w+::)*OWNER_PACKET_BYTES)\s*\]/g;

/**
 * A plain 32-byte owner token held by name: a `token`, `observed`, `actual` or `spent`
 * field, parameter or local typed or filled as `[u8; 32]`, by the literal length or by a
 * `TOKEN_BYTES` constant, in place of `secret_frame::OwnerToken`, which wipes on drop.
 */
export const TOKEN =
  /\b(?:token|observed|actual|spent)\b\s*(?::\s*(?:Option<\s*)?\[\s*u8\s*;\s*(?:32|(?:\w+::)*TOKEN_BYTES)\s*\]|[:=]\s*\[\s*0(?:_?u8)?\s*;\s*(?:32|(?:\w+::)*TOKEN_BYTES)\s*\])/g;

/**
 * An owner token, observed, actual or spent value on either side of `==` or `!=`, a compare
 * that can stop at the first differing byte, in place of subtle's `ct_eq`.
 */
export const COMPARE =
  /\b(?:token|observed|actual|spent)\b(?:\[[^\]\n]*\]|\))*\s*[!=]=|[!=]=\s*[*&]*(?:\w+\.)*(?:token|observed|actual|spent)\b/g;

/** The largest `git ls-files` listing read, far above the repository's size. */
const LISTING_BYTES_MAX = 64 * 1024 * 1024;

/**
 * Finds the hand-built owner packets in one file's text: each 37-byte array literal.
 * Input: the text. Output: the 1-based line numbers of the literals, in order.
 */
export function packetLines(text) {
  return matchLines(text, PACKET);
}

/**
 * Finds the plain owner tokens in one file's text: each named 32-byte token array.
 * Input: the text. Output: the 1-based line numbers of the arrays, in order.
 */
export function tokenLines(text) {
  return matchLines(text, TOKEN);
}

/**
 * The 1-based line of every match of a global pattern in a text.
 * Inputs: the text and the pattern. Output: the line numbers, in order.
 */
function matchLines(text, pattern) {
  assert(pattern.global);
  const lines = [];
  for (const match of text.matchAll(pattern)) {
    lines.push(text.slice(0, match.index).split("\n").length);
  }
  return lines;
}

/**
 * Checks the files' texts: a packet literal or a plain token anywhere but the helper file,
 * and a plain token compare in the owner auth module or the owner client, is a problem.
 * Input: a map of repository path to text. Output: one problem line per finding.
 */
export function check(files) {
  const problems = [];
  for (const [file, text] of files) {
    if (!SCOPE.test(file)) {
      continue;
    }
    if (file !== HELPER) {
      for (const line of packetLines(text)) {
        problems.push(`${file}:${line}: build the owner packet with bus_gateway::owner_client::packet::owner_packet`);
      }
      for (const line of tokenLines(text)) {
        problems.push(`${file}:${line}: hold the owner token in bus_gateway::owner_client::packet::OwnerToken`);
      }
    }
    if (COMPARE_SCOPE.test(file)) {
      for (const line of matchLines(text, COMPARE)) {
        problems.push(`${file}:${line}: compare the owner token with subtle's ct_eq`);
      }
    }
  }
  return problems;
}

/**
 * Reads every tracked file in scope under `root` and checks them.
 * Input: the repository root. Output: the problem lines.
 */
export function run(root) {
  const listed = execFileSync("git", ["ls-files", "-z"], {
    cwd: root,
    encoding: "utf8",
    maxBuffer: LISTING_BYTES_MAX,
  })
    .split("\0")
    .filter((file) => SCOPE.test(file));
  const files = new Map(listed.map((file) => [file, readFileSync(path.join(root, file), "utf8")]));
  return check(files);
}

/** Prints the problems and exits 1 when there are any, for `make owner-packets-check`. */
function main() {
  const here = path.dirname(fileURLToPath(import.meta.url));
  const root = path.resolve(process.argv[2] ?? path.join(here, "..", ".."));
  const problems = run(root);
  if (problems.length > 0) {
    console.error(problems.join("\n"));
    console.error(`${problems.length} hand-built owner packet(s) or plain token(s); use ${HELPER}`);
    process.exit(1);
  }
  console.log("every owner packet is built by the helper and every owner token wipes");
}

if (process.argv[1] && path.resolve(process.argv[1]) === fileURLToPath(import.meta.url)) {
  main();
}
