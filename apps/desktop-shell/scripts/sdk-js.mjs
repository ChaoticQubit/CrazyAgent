import { mkdirSync, readFileSync, writeFileSync } from "node:fs";
import { stripTypeScriptTypes } from "node:module";
import { fileURLToPath } from "node:url";

const SOURCE = new URL("../../../crates/sdk/ts/src/", import.meta.url);
const OUT = new URL("../frontend/sdk/", import.meta.url);
const FILES = ["ui", "plain", "ui_shape"];
const SPECIFIERS = 5;
const SPECIFIER = /(from\s+"\.\/[a-z_]+)(?:\.ts)?"/gu;
const RENDER = new URL("../../desktop/src/render/", import.meta.url);
const RICH_FILES = ["extent.ts", "url.ts", "inline.ts", "markdown.tsx"];
const RICH_SPECIFIERS = 6;
const PARSER_SPANS = [
  ["export type Block =", "/** One link in a plugin's Markdown."],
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

const SHORT_DOCS = new Map([
  ["/** Pairs each link's ( after a ] with the ) closing it", `/** Pairs each link's ( after a ] with the ) closing it, as cmark-gfm reads an inline link.
 * A pair over URL_CHARS_MAX + 256 apart, a plain destination over LINK_PARENS_MAX ( deep or a
 * second line ending in a gap gives no link. Input: the text. Output: for each link's ( its
 * closer's index, for any other index -1. */`],
  ["/** Names the target host when a link's NFKC text", `/** Names the target host when a link's NFKC text names another: each scheme authority as the URL
 * parser reads it, user names before an @, the host after the last @, then URL-shaped pieces.
 * Text that cannot be read, or over SHOWN_HOSTS_MAX hosts, asks. Inputs: the text and the target.
 * Output: the target host when the text names another, else null. */`],
]);

/**
 * Keeps every docstring within five lines: a longer one is replaced by its entry in SHORT_DOCS.
 * Input: the JS text. Output: the text. Throws when a long docstring has no entry.
 */
function shortenDocs(text) {
  return text.replace(/\/\*\*[\s\S]*?\*\//gu, (doc) => {
    if (doc.split("\n").length <= 5) return doc;
    for (const [head, short] of SHORT_DOCS) if (doc.startsWith(head)) return short;
    throw new Error(`a docstring over five lines: ${doc.slice(0, 60)}`);
  });
}

/**
 * The pure parser part of the 2.4.4 Markdown renderer: the block type, its bounds and
 * `parseMarkdown`, `markdownLinks` and `headings`, with the React drawing left out.
 * Input: the renderer source. Output: the parser source. Throws when a cut marker is missing.
 */
function parserSpans(source) {
  const spans = PARSER_SPANS.map(([from, to]) => {
    const start = source.indexOf(from);
    const end = source.indexOf(to, start);
    if (start < 0 || end < 0) throw new Error(`markdown.tsx lacks the cut ${from}`);
    return source.slice(start, end);
  });
  const reexport = source.match(/^export \{[^}]*\} from "\.\/inline";$/mu);
  if (reexport === null) throw new Error("markdown.tsx lacks its inline re-export");
  return [
    'import { parseInline } from "./inline";',
    'import type { Inline } from "./inline";',
    reexport[0],
    "",
    spans[0],
    spans[1],
  ].join("\n");
}

/**
 * The shell-owned rich parsers: `extent.js`, `url.js`, `inline.js` and `markdown.js` from the
 * 2.4.4 renderer's pure sources. Run once with `node scripts/sdk-js.mjs rich`; the output is
 * then the shell's own. Output: a map from file name to text. Throws when the rewritten import
 * count is not the expected one or a TypeScript import is left.
 */
export function generateRich() {
  const written = new Map();
  let total = 0;
  for (const file of RICH_FILES) {
    const raw = readFileSync(new URL(file, RENDER), "utf8");
    const source = file === "markdown.tsx" ? parserSpans(raw) : raw;
    const converted = convert(source);
    const text = shortenDocs(converted.text).replace(/\n{3,}/gu, "\n\n");
    const { count } = converted;
    if (/\.tsx?"/u.test(text) || /from\s+"\.\/[a-z_]+"/u.test(text)) {
      throw new Error(`${file} leaves a TypeScript import`);
    }
    total += count;
    written.set(file.replace(/\.tsx?$/u, ".js"), text);
  }
  if (total !== RICH_SPECIFIERS) throw new Error(`rewrote ${total} imports, expected ${RICH_SPECIFIERS}`);
  return written;
}

/**
 * The generated checker files: `ui.js`, `plain.js` and `ui_shape.js` from the SDK's
 * `ui.ts`, `plain.ts` and `ui_shape.ts`. Output: a map from file name to text. Throws when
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
  if (process.argv[2] === "rich") {
    for (const [name, text] of generateRich()) writeFileSync(new URL(`../frontend/${name}`, import.meta.url), text);
  } else {
    mkdirSync(OUT, { recursive: true });
    for (const [name, text] of generate()) writeFileSync(new URL(name, OUT), text);
  }
}
