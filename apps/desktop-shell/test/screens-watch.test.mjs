import assert from "node:assert/strict";
import { readdirSync, readFileSync } from "node:fs";
import test from "node:test";

import { T3 } from "./frame-support.mjs";

const CAPS = new URL("../../../crates/sdk/caps/", import.meta.url);

/** The kind words a screen's replies name. Input: its source. Output: the words. */
function watched(source) {
  const list = /const KINDS = \[([^\]]*)\]/.exec(source);
  return list === null ? [] : [...list[1].matchAll(/"([^"]+)"/g)].map((found) => found[1]);
}

test("every kind a screen names is one it may watch and its stem emits", () => {
  let seen = 0;
  for (const name of readdirSync(T3)) {
    const source = readFileSync(new URL(`${name}/src/plugin.ts`, T3), "utf8");
    const manifest = readFileSync(new URL(`${name}/plugin.toml`, T3), "utf8");
    for (const word of watched(source)) {
      const [stem, kind] = word.split(".");
      assert.ok(manifest.includes(`"${stem}.events"`), `${name} holds ${stem}.events for ${word}`);
      const cap = readFileSync(new URL(`${stem}.cap`, CAPS), "utf8");
      assert.match(cap, new RegExp(`emits: ${kind} \\{`), `${stem} emits ${kind}`);
      seen += 1;
    }
  }
  assert.ok(seen > 0);
});
