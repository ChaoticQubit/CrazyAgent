import { parseInline } from "./inline.js";

export { linkTargetHost, parseInline, pluginHref, safeHref, SHOWN_HOSTS_MAX } from "./inline.js";

export const MARKDOWN_CHARS_MAX = 1024 * 1024;
const TABLE_COLUMNS_MAX = 32;
/** Cells, header included, all tables of one document may hold. A plain cell draws 2 view
 * nodes and a one column row adds 1, so a full budget costs 24576 of the 45902 nodes a page
 * draw leaves after its holds in view-rich.js, and still draws. */
export const TABLE_CELLS_MAX = 8192;

const FENCE = /^ {0,3}(`{3,}|~{3,})[ \t]*([^`\s]*)/u;
const HEADING = /^ {0,3}(#{1,6})(?=[ \t]|$)/u;
const RULE = /^ {0,3}([-*_])(?:[ \t]*\1){2,}[ \t]*$/u;
const QUOTE = /^ {0,3}>[ \t]?(.*)$/u;
const ITEM = /^ {0,6}([-*+]|\d{1,9}[.)])[ \t]+/u;
const INDENTED = /^\s{2,}\S/u;
const DIVIDER = /^:?-+:?$/u;

/** The text without the run of the given characters it ends in, found from the end so that
 * a long run costs one pass. */
function without(text, ending) {
  let to = text.length;
  while (to > 0 && ending.includes(text[to - 1])) to -= 1;
  return text.slice(0, to);
}

/** The first index at or after from whose line the test refuses, or the line count. */
function runEnd(lines, from, accepts) {
  let end = from;
  while (end < lines.length && accepts(lines[end], end)) end += 1;
  return end;
}

function cells(line) {
  const row = line.trim().replace(/^\|/u, "");
  const open = row.endsWith("|") && !row.endsWith("\\|") ? row.slice(0, -1) : row;
  return open.split(/(?<!\\)\|/u).map((cell) => cell.trim());
}

function opensTable(lines, at) {
  const under = lines[at + 1];
  if (!lines[at].includes("|") || !under?.includes("-")) return false;
  const columns = cells(under);
  return columns.length <= TABLE_COLUMNS_MAX && columns.every((column) => DIVIDER.test(column));
}

function startsBlock(lines, at) {
  const line = lines[at];
  return FENCE.test(line) || HEADING.test(line) || RULE.test(line) || QUOTE.test(line) || ITEM.test(line) || opensTable(lines, at);
}

function fenced(lines, at) {
  const open = FENCE.exec(lines[at]);
  if (!open) return null;
  const [, run, lang] = open;
  const close = new RegExp(`^ {0,3}${run[0]}{${run.length},}[ \\t]*$`, "u");
  const end = runEnd(lines, at + 1, (line) => !close.test(line));
  return [{ kind: "code", lang, text: lines.slice(at + 1, end).join("\n") }, end + 1];
}

/** A `#` heading. Its text keeps a closing hash run; its children leave out one that
 * follows a space or a tab. */
function titled(lines, at) {
  const line = lines[at];
  const open = HEADING.exec(line);
  if (!open) return null;
  const level = open[1].length;
  let title = without(line.slice(open[0].length).replace(/^[ \t]+/u, ""), " \t");
  const unclosed = without(title, "#");
  if (unclosed !== title && (unclosed.endsWith(" ") || unclosed.endsWith("\t"))) title = without(unclosed, " \t");
  const text = line.trimStart().slice(level).trim();
  return [{ kind: "heading", level, text, children: parseInline(title) }, at + 1];
}

function ruled(lines, at) {
  return RULE.test(lines[at]) ? [{ kind: "rule" }, at + 1] : null;
}

/** A table whose header fits the cells the document has left; its rows end where the next
 * one would not. */
function tabled(lines, at, budget) {
  if (!opensTable(lines, at)) return null;
  const header = cells(lines[at]).slice(0, TABLE_COLUMNS_MAX);
  const width = header.length;
  if (width > budget.cells) return null;
  const past = at + 1 + Math.floor(budget.cells / width);
  const end = runEnd(lines, at + 2, (line, index) => index < past && line.includes("|") && line.trim() !== "");
  budget.cells -= width * (end - at - 1);
  if (budget.cells < 0 || budget.cells > TABLE_CELLS_MAX) throw new Error("view invariant: a document's tables stay within the cell budget");
  const rows = lines.slice(at + 2, end).map((line) => {
    const found = cells(line);
    return header.map((_, column) => parseInline(found[column] ?? ""));
  });
  return [{ kind: "table", header: header.map((cell) => parseInline(cell)), rows }, end];
}

function quoted(lines, at) {
  const end = runEnd(lines, at, (line) => QUOTE.test(line));
  if (end === at) return null;
  const inner = lines.slice(at, end).map((line) => line.replace(QUOTE, "$1"));
  return [{ kind: "quote", children: parseInline(inner.join("\n")) }, end];
}

/** A run of items whose markers are all numbers or all bullets, with the indented lines
 * under each. */
function listed(lines, at) {
  const first = ITEM.exec(lines[at]);
  if (!first) return null;
  const ordered = /\d/u.test(first[1]);
  const items = [];
  const end = runEnd(lines, at, (line) => {
    const item = ITEM.exec(line);
    if (item && /\d/u.test(item[1]) === ordered) items.push([line.slice(item[0].length)]);
    else if (!item && INDENTED.test(line)) items[items.length - 1].push(line.trim());
    else return false;
    return true;
  });
  return [{ kind: "list", ordered, items: items.map((parts) => parseInline(parts.join("\n"))) }, end];
}

function prose(lines, at) {
  const end = runEnd(lines, at + 1, (line, index) => line.trim() !== "" && !startsBlock(lines, index));
  return [{ kind: "paragraph", children: parseInline(lines.slice(at, end).join("\n")) }, end];
}

const READERS = [fenced, titled, ruled, tabled, quoted, listed, prose];

/** Parses the Markdown subset research reports use into blocks.
 * Input: untrusted Markdown, truncated to MARKDOWN_CHARS_MAX characters. Output: blocks. */
export function parseMarkdown(source) {
  const lines = source.slice(0, MARKDOWN_CHARS_MAX).replace(/\r\n?/gu, "\n").split("\n");
  const budget = { cells: TABLE_CELLS_MAX };
  const blocks = [];
  let at = 0;
  while (at < lines.length) {
    if (!lines[at].trim()) {
      at += 1;
      continue;
    }
    let read = null;
    for (let reader = 0; !read; reader += 1) read = READERS[reader](lines, at, budget);
    blocks.push(read[0]);
    at = read[1];
  }
  return blocks;
}

function inlineText(nodes) {
  return nodes.map((node) => (node.children ? inlineText(node.children) : node.text)).join("");
}

function linksIn(nodes) {
  return nodes.flatMap((node) => {
    if (node.kind === "link") return [{ href: node.href, text: inlineText(node.children) }];
    return node.kind === "strong" || node.kind === "em" ? linksIn(node.children) : [];
  });
}

function inlineRuns(block) {
  if (block.kind === "list") return block.items;
  if (block.kind === "table") return [block.header, ...block.rows].flat();
  return block.children ? [block.children] : [];
}

/** Collects every link in a parsed report once, in reading order, for the Sources list.
 * Input: parsed blocks. Output: unique links with the text of their first use. */
export function markdownLinks(blocks) {
  const first = new Map();
  for (const link of blocks.flatMap(inlineRuns).flatMap(linksIn)) {
    if (!first.has(link.href)) first.set(link.href, link);
  }
  return [...first.values()];
}

/** Lists heading texts in order, as the engine matches them when saving one section.
 * Input: parsed blocks. Output: heading texts. */
export function headings(blocks) {
  return blocks.flatMap((block) => block.kind === "heading" && block.text ? [block.text] : []);
}
