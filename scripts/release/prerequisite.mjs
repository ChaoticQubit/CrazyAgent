import assert from "node:assert/strict";
import { existsSync } from "node:fs";
import { fileURLToPath } from "node:url";

/** Where `npm ci` in apps/desktop-shell puts the Tauri CLI. */
export const TAURI = fileURLToPath(new URL("../../apps/desktop-shell/node_modules/@tauri-apps/cli/tauri.js", import.meta.url));

/**
 * Tells whether a test has what it needs from outside the repository.
 * Inputs: the test context, whether it is there, one line naming what is missing and how to get it,
 * and the environment. Output: true to run. Without it the test is skipped with that line, or fails
 * with it on GitHub Actions, and the caller returns.
 */
export function available(t, present, missing, env = process.env) {
  if (present) return true;
  assert(env.GITHUB_ACTIONS !== "true", missing);
  t.skip(missing);
  return false;
}

/**
 * Tells whether a test that makes signing keys can run.
 * Input: the test context. Output: as `available`, for the Tauri CLI.
 */
export function hasTauri(t) {
  return available(t, existsSync(TAURI), "not run: the Tauri CLI is missing, run npm ci in apps/desktop-shell");
}
