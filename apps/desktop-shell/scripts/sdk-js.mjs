import { mkdirSync, readFileSync, writeFileSync } from "node:fs";
import { stripTypeScriptTypes } from "node:module";
import { fileURLToPath } from "node:url";

const SOURCE = new URL("../../../crates/sdk/ts/src/", import.meta.url);
const OUT = new URL("../frontend/sdk/", import.meta.url);
const FILES = ["ui", "plain", "ui_shape", "utf8"];
const SPECIFIERS = 6;
const SPECIFIER = /(from\s+"\.\/[a-z0-9_]+)(?:\.ts)?"/gu;
/** One link in a plugin's Markdown."],
  ["const FENCE =", "/** Draws one link:"],
];

/**
 * Types removed from one SDK source with the node built-in, its `./x.ts` imports named
 * `./x.js`, trailing blanks dropped and one final line feed, so the bytes do not depend on how
 * the node version pads a removed type. Input: the source text. Output: the JS text and the
 * count of rewritten imports.
 */
function convert(source) {
  let count = 0;
  const stripped = stripTypeScriptTypes(source, { mode: "strip" });
  const text = stripped.replace(SPECIFIER, (_, head) => {
    count += 1;
    return `${head}.js"`;
  });
  const lines = text.split("\n").map((line) => line.trimEnd());
  return { text: `${lines.join("\n").replace(/^\n+/u, "").replace(/\n+$/u, "")}\n`, count };
}

/**
 * The generated checker files: `ui.js`, `plain.js`, `ui_shape.js` and `utf8.js` from
 * the SDK's sources of those names. Output: a map from file name to text. Throws when
 * the rewritten import count is not the expected one or a `.ts` import is left.
 */
export function generate() {
  const written = new Map();
  let total = 0;
  for (const name of FILES) {
    const { text, count } = convert(readFileSync(new URL(`${name}.ts`, SOURCE), "utf8"));
    if (/\.ts"/u.test(text)) throw new Error(`${name}.ts leaves a .ts import`);
    total += count;
    written.set(`${name}.js`, text);
  }
  if (total !== SPECIFIERS) throw new Error(`rewrote ${total} imports, expected ${SPECIFIERS}`);
  return written;
}

if (process.argv[1] === fileURLToPath(import.meta.url)) {
  mkdirSync(OUT, { recursive: true });
  for (const [name, text] of generate()) writeFileSync(new URL(name, OUT), text);
}
