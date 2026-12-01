import "./load-source.mjs";
import assert from "node:assert/strict";
import { mkdirSync, mkdtempSync, readdirSync, readFileSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join, relative, sep } from "node:path";
import test from "node:test";
import { fileURLToPath } from "node:url";
import { build } from "vite";

const appRoot = fileURLToPath(new URL("..", import.meta.url));
const host = await import("../src/plugins/host.ts");

/** The most files a walk of one build folder reads. */
const FILES_MAX = 4096;

/** Lists every file below a folder, at any depth, by its path relative to that folder with
 * `/` between parts, with its text. Folders are walked, never read as files. Input: the
 * folder. Output: the files as [path, text] pairs. */
function files(folder) {
  const found = [];
  const walk = (at) => {
    for (const entry of readdirSync(at, { withFileTypes: true })) {
      const path = join(at, entry.name);
      if (entry.isDirectory()) walk(path);
      else if (entry.isFile()) found.push([relative(folder, path).split(sep).join("/"), path]);
      assert.ok(found.length <= FILES_MAX, "a build folder stays within the walk bound");
    }
  };
  walk(folder);
  return found.map(([name, path]) => [name, readFileSync(path, "latin1")]);
}

/** The built files that carry a probe: by any part of the path, or by what the text names.
 * Input: the files as [path, text] pairs. Output: the leaking paths. */
function leaks(built) {
  return built.filter(([name, text]) => /probe/u.test(name)
    || text.includes("__crazyagentPluginProbes") || text.includes("probe.plugin-worker"))
    .map(([name]) => name);
}

/** Builds the app in a mode into a fresh folder and lists every built file with its text.
 * Input: the mode. Output: the files as [path, text] pairs. */
async function built(mode) {
  const out = mkdtempSync(join(tmpdir(), `plugin-build-${mode}-`));
  try {
    await build({
      root: appRoot, mode, logLevel: "silent", configLoader: "runner",
      build: { outDir: out, emptyOutDir: true },
    });
    return files(out);
  } finally {
    rmSync(out, { recursive: true, force: true });
  }
}

test("release ships the keys help worker and no probe, e2e ships both probes", async () => {
  const release = await built("production");
  assert.ok(release.some(([name]) => name.includes("/")), "the walk reaches nested files");
  assert.deepEqual(leaks(release), []);
  const shipped = release.map(([name]) => name.split("/").pop());
  const keysHelp = shipped.filter((name) => name.startsWith("keys-help.plugin-worker-"));
  assert.equal(keysHelp.length, 1, JSON.stringify(shipped));
  assert.ok(host.isPluginWorker(`tauri://localhost/assets/${keysHelp[0]}`, false), keysHelp[0]);
  const e2e = await built("e2e");
  const workers = e2e.map(([name]) => name.split("/").pop())
    .filter((name) => name.includes(".plugin-worker-"));
  const probes = workers.filter((name) => name.includes("probe"));
  assert.equal(probes.length, 2, JSON.stringify(workers));
  const keysHelpWorker = (name) => name.startsWith("keys-help.plugin-worker-");
  assert.ok(workers.some(keysHelpWorker), JSON.stringify(workers));
  for (const name of workers) {
    assert.ok(host.isPluginWorker(`tauri://localhost/assets/${name}`, false), name);
  }
});

test("a probe file inside a nested folder fails the release check", () => {
  const out = mkdtempSync(join(tmpdir(), "plugin-build-nested-"));
  try {
    mkdirSync(join(out, "assets", "deep"), { recursive: true });
    writeFileSync(join(out, "index.html"), "<!doctype html>");
    writeFileSync(join(out, "assets", "deep", "plain.js"), "window.__crazyagentPluginProbes = {};");
    writeFileSync(join(out, "assets", "deep", "csp-probe.plugin-worker-AbCdEfGh.js"), "");
    const walked = files(out);
    assert.deepEqual(walked.map(([name]) => name).sort(), [
      "assets/deep/csp-probe.plugin-worker-AbCdEfGh.js", "assets/deep/plain.js", "index.html",
    ]);
    assert.deepEqual(leaks(walked).sort(), [
      "assets/deep/csp-probe.plugin-worker-AbCdEfGh.js", "assets/deep/plain.js",
    ]);
  } finally {
    rmSync(out, { recursive: true, force: true });
  }
});
