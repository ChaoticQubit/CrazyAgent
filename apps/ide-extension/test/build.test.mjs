import assert from "node:assert/strict";
import { execFileSync } from "node:child_process";
import { mkdtempSync, readdirSync, readFileSync, rmSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import test from "node:test";
import { fileURLToPath } from "node:url";

const root = fileURLToPath(new URL("..", import.meta.url));
const read = (folder, name) => readFileSync(join(folder, name), "utf8");

test("the committed build is what the compiler makes of the source", (t) => {
  const fresh = mkdtempSync(join(tmpdir(), "ca-build-"));
  t.after(() => rmSync(fresh, { recursive: true, force: true }));
  const compiler = join(root, "node_modules/typescript/bin/tsc");
  execFileSync(process.execPath, [compiler, "-p", join(root, "tsconfig.json"), "--outDir", fresh]);
  const committed = join(root, "out");
  assert.deepEqual(readdirSync(committed).sort(), readdirSync(fresh).sort());
  for (const name of readdirSync(fresh)) assert.equal(read(committed, name), read(fresh, name), name);
});
