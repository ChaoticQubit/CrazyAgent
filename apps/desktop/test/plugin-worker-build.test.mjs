import "./load-source.mjs";
import assert from "node:assert/strict";
import { mkdtempSync, readdirSync, readFileSync, rmSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import test from "node:test";
import { fileURLToPath } from "node:url";
import { build } from "vite";

const appRoot = fileURLToPath(new URL("..", import.meta.url));
const host = await import("../src/plugins/host.ts");

/** Builds the app in a mode into a fresh folder and lists every built file with its text.
 * Input: the mode. Output: the files as [name, text] pairs. */
async function built(mode) {
  const out = mkdtempSync(join(tmpdir(), `plugin-build-${mode}-`));
  try {
    await build({
      root: appRoot, mode, logLevel: "silent", configLoader: "runner",
      build: { outDir: out, emptyOutDir: true },
    });
    const files = readdirSync(out, { recursive: true }).map(String);
    return files.map((name) => [name, readFileSync(join(out, name), "latin1")]);
  } finally {
    rmSync(out, { recursive: true, force: true });
  }
}

test("a release build ships no probe plugin worker and an e2e build ships both", async () => {
  const release = await built("production");
  const leaks = release.filter(([name, text]) => /probe/u.test(name)
    || text.includes("__crazyagentPluginProbes") || text.includes("probe.plugin-worker"));
  assert.deepEqual(leaks.map(([name]) => name), []);
  const e2e = await built("e2e");
  const workers = e2e.map(([name]) => name.split("/").pop())
    .filter((name) => name.includes(".plugin-worker-"));
  assert.equal(workers.length, 2, JSON.stringify(workers));
  for (const name of workers) {
    assert.ok(host.isPluginWorker(`tauri://localhost/assets/${name}`, false), name);
  }
});
