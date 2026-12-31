import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import { test } from "node:test";

import { REFUSED, RUN_REFUSED } from "../frontend/terminal-words.js";

const read = (path) => readFileSync(new URL(`../../../${path}`, import.meta.url), "utf8");

const sandbox = [
  read("crates/kernel/sandbox/src/hidden_paths.rs").split("#[cfg(test)]\nmod tests")[0],
  read("crates/kernel/sandbox/src/profile/readable.rs"),
].join("");
const CODES = [...new Set(Array.from(sandbox.matchAll(/"(hidden_paths?_[a-z_]+)"/gu), (found) => found[1]))].sort();
const hostList = read("apps/host/src/project_policy/shared.rs");

const keys = (path) => new Set(Array.from(read(path).matchAll(/^ {2}([a-z_]+):/gmu), (found) => found[1]));

test("every refusal of a hidden folder at a start has a sentence wherever a start is shown", () => {
  assert.ok(CODES.length >= 10, CODES.join(" "));
  const surfaces = [
    ["the terminal", new Set(Object.keys(REFUSED))],
    ["a typed command", new Set(Object.keys(RUN_REFUSED))],
    ["the agents page", keys("plugins/t3/agents-ui/src/words.ts")],
    ["the editor extension", keys("apps/ide-extension/src/words.ts")],
  ];
  for (const [surface, said] of surfaces) {
    assert.deepEqual(CODES.filter((code) => !said.has(code)), [], surface);
  }
  assert.deepEqual(CODES.filter((code) => code !== "hidden_path_profile_refused" && !hostList.includes(`"${code}"`)), [], "the host");
  for (const [surface, said] of [surfaces[0], surfaces[2]]) assert.ok(said.has("agents_sandbox_refused"), surface);
});
