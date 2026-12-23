import assert from "node:assert/strict";
import { mkdirSync, mkdtempSync, readFileSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import test from "node:test";
import { PLUGINS_DIR, bundle, pluginBundle, pluginNames } from "../scripts/plugins.mjs";

/** Writes files into a new folder and returns it. Input: a map from path to text. */
function folder(files) {
  const root = mkdtempSync(join(tmpdir(), "plugins-build-"));
  for (const [path, text] of Object.entries(files)) {
    mkdirSync(join(root, path, ".."), { recursive: true });
    writeFileSync(join(root, path), text);
  }
  return root;
}

test("every checked-in UI bundle is what its source builds to", () => {
  const names = pluginNames();
  assert.ok(names.includes("keys-help"), names.join());
  for (const name of names) {
    assert.equal(pluginBundle(name), readFileSync(join(PLUGINS_DIR, name, "dist/plugin.js"), "utf8"),
      `run node apps/desktop-shell/scripts/plugins.mjs ${name} and commit`);
  }
});

test("a bundle has no import, keeps same-named helpers apart and runs", async () => {
  const root = folder({
    "a.ts": 'const list = 1;\nexport function one(): number { return list; }\n',
    "b.ts": 'const list = 2;\nexport const two: number = list;\n',
    "entry.ts": 'import type { X } from "./types.ts";\nimport {\n  one,\n} from "./a.ts";\nimport { two as other } from "./b.ts";\nexport function render(): number[] { return [one(), other]; }\n',
  });
  try {
    const text = bundle(join(root, "entry.ts"));
    assert.doesNotMatch(text, /^import/mu);
    const module = await import(`data:text/javascript,${encodeURIComponent(text)}`);
    assert.deepEqual(module.render(), [1, 2]);
    assert.equal(text.includes(root), false);
  } finally {
    rmSync(root, { recursive: true, force: true });
  }
});

test("a bundle refuses a package import, a missing export, a cycle and an exported let", () => {
  const root = folder({
    "pack.ts": 'import { x } from "react";\nexport const a = x;\n',
    "a.ts": "export const a = 1;\n",
    "miss.ts": 'import { b } from "./a.ts";\nexport const c = b;\n',
    "one.ts": 'import { two } from "./two.ts";\nexport const one = two;\n',
    "two.ts": 'import { one } from "./one.ts";\nexport const two = one;\n',
    "moving.ts": "export let at = 0;\n",
  });
  try {
    assert.throws(() => bundle(join(root, "pack.ts")), /only relative files bundle/u);
    assert.throws(() => bundle(join(root, "miss.ts")), /does not export/u);
    assert.throws(() => bundle(join(root, "one.ts")), /cycle/u);
    assert.throws(() => bundle(join(root, "moving.ts")), /exports a let/u);
  } finally {
    rmSync(root, { recursive: true, force: true });
  }
});
