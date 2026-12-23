import assert from "node:assert/strict";
import { readFile } from "node:fs/promises";
import test from "node:test";

test("the shell and the host of one release are built under one build id, so the shell keeps the host it ships", async () => {
  const text = (await readFile(new URL("../../.github/workflows/release.yml", import.meta.url), "utf8")).replaceAll("\r\n", "\n");
  assert.equal(text.split("CRAZYAGENT_COMMIT").length - 1, 1, "no step sets another id");
  const start = text.indexOf("\n  build:\n");
  const env = text.indexOf("\n    env:\n", start);
  const steps = text.indexOf("\n    steps:\n", start);
  assert(start >= 0 && env > start && steps > env, "the build job sets its environment before its steps");
  assert(text.slice(env, steps).split("\n").includes("      CRAZYAGENT_COMMIT: ${{ github.sha }}"));
});
