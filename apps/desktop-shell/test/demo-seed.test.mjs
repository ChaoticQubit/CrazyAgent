import assert from "node:assert/strict";
import { spawnSync } from "node:child_process";
import { cpSync, mkdtempSync, readFileSync, rmSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { test } from "node:test";
import { fileURLToPath } from "node:url";
import { runInNewContext } from "node:vm";
import { GOAL } from "../../../plugins/t3/guide-ui/src/demo.ts";

const SEED = fileURLToPath(new URL("../../host/src/daemon/dispatch/demo_seed/", import.meta.url));
const read = (name) => readFileSync(join(SEED, name), "utf8");

test("the demo's own test passes in a folder that holds nothing else", () => {
  const folder = mkdtempSync(join(tmpdir(), "demo-seed-"));
  try {
    cpSync(SEED, folder, { recursive: true });
    const env = { PATH: process.env.PATH, HOME: folder };
    const ran = spawnSync(process.execPath, ["--test", "--test-reporter=tap"], { cwd: folder, env, encoding: "utf8" });
    assert.equal(ran.status, 0, ran.stdout);
    assert.match(ran.stdout, /# pass [1-9]/u);
  } finally {
    rmSync(folder, { recursive: true });
  }
});

test("the page fills its table with the plants that need water first", () => {
  const made = (tag) => ({ tag, text: "", below: [], className: "", append(...more) { this.below.push(...more); }, set textContent(value) { this.text = value; } });
  const table = made("tbody");
  const asked = [];
  const document = { createElement: made, querySelector: (name) => (asked.push(name), table) };
  runInNewContext(read("app.js"), { document });
  assert.deepEqual(asked, ["#plants"]);
  assert.match(read("index.html"), /id="plants"/u);
  const words = table.below.map((row) => row.below.map((cell) => cell.text));
  assert.ok(words.length >= 3);
  assert.equal(words[0].at(-1), "Water today");
});

test("what the goal asks for can be done on the page: it names its files, has a header and has no dark colors yet", () => {
  for (const name of ["index.html", "style.css", "app.js", "test/app.test.js"]) {
    assert.ok(GOAL.includes(name), name);
    assert.ok(read(name).length > 0);
  }
  const page = read("index.html");
  assert.match(page, /<header/u);
  assert.match(page, /href="style\.css"/u);
  assert.match(page, /src="app\.js"/u);
  assert.match(GOAL, /windowsill/u);
  assert.match(page, /windowsill/iu);
  assert.doesNotMatch(read("style.css") + page, /dark|https?:/iu);
});
