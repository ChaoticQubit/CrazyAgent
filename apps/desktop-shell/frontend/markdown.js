import { parseInline } from "./inline.js";
import { invariant } from "./view-inputs.js";

export { linkTargetHost, parseInline, pluginHref, safeHref, SHOWN_HOSTS_MAX } from "./inline.js";

export const MARKDOWN_CHARS_MAX = 1024 * 1024;
const TABLE_COLUMNS_MAX = 32;
/** Cells, header included, all tables of one document may hold. A plain cell draws 2 view
 * nodes and a one column row adds 1, so a full budget costs 24576 of the 45902 nodes a page
 * draw leaves after its holds in view-rich.js, and still draws. */
export const TABLE_CELLS_MAX = 8192;

const FENCE = /^ {0,3}(`{3,}|~{3,})[ \t]*([^`\s]*)/u;
const HEADING_OPEN = /^ {0,3}(#{1,6})(?=[ \t]|$)/u;
const RULE = /^ {0,3}([-*_])(?:[ \t]*\1){2,}[ \t]*$/u;
const QUOTE = /^ {0,3}>[ \t]?(.*)$/u;
const ITEM_OPEN = /^ {0,6}([-*+]|\d{1,9}[.)])[ \t]/u;

function blank(character                    )          {
  return character === " " || character === "\t";
}

/** Reads an ATX heading line in one pass, without a backtracking regex over its text.
 * Input: one line. Output: the level and the text between the opening hashes and an
 * optional closing hash run, or null when the line is not a heading. */
function headingLine(line        )                                         {
  const open = HEADING_OPEN.exec(line);
  if (!open) return null;
  let start = open[0].length;
  while (blank(line[start])) start += 1;
  let end = line.length;
  while (end > start && blank(line[end - 1])) end -= 1;
  let hashes = end;
  while (hashes > start && line[hashes - 1] === "#") hashes -= 1;
  if (hashes < end && hashes > start && blank(line[hashes - 1])) {
    end = hashes;
    while (end > start && blank(line[end - 1])) end -= 1;
  }
  return { level: open[1].length, text: line.slice(start, end) };
}

/** Reads a list item line in one pass. Input: one line. Output: the marker and the item
 * text after the marker's spacing, or null when the line is not a list item. */
function itemLine(line        )                                          {
  const open = ITEM_OPEN.exec(line);
  if (!open) return null;
  let start = open[0].length;
  while (blank(line[start])) start += 1;
  return { marker: open[1], text: line.slice(start) };
}

function cells(line        )           {
  let row = line.trim();
  if (row.startsWith("|")) row = row.slice(1);
  if (row.endsWith("|") && !row.endsWith("\\|")) row = row.slice(0, -1);
  const out           = [];
  let current = "";
  for (let index = 0; index < row.length; index += 1) {
    if (row[index] === "\\" && row[index + 1] === "|") {
      current += "\\|";
      index += 1;
    } else if (row[index] === "|") {
      out.push(current.trim());
      current = "";
    } else current += row[index];
  }
  out.push(current.trim());
  return out;
}

function separator(line                    )          {
  if (line === undefined || !line.includes("-") || !line.includes("|") && !/^\s*:?-+:?\s*$/u.test(line)) return false;
  const parts = cells(line);
  return parts.length <= TABLE_COLUMNS_MAX && parts.every((part) => /^:?-+:?$/u.test(part));
}

function startsBlock(line        , next                    )          {
  return FENCE.test(line) || headingLine(line) !== null || RULE.test(line) || QUOTE.test(line) || itemLine(line) !== null || (line.includes("|") && separator(next));
}

/** Parses the Markdown subset research reports use into blocks.
 * Input: untrusted Markdown, truncated to MARKDOWN_CHARS_MAX characters. Output: blocks. */
export function parseMarkdown(source        )          {
  const lines = source.slice(0, MARKDOWN_CHARS_MAX).replace(/\r\n?/gu, "\n").split("\n");
  const blocks          = [];
  let cellsLeft = TABLE_CELLS_MAX;
  let index = 0;
  while (index < lines.length) {
    const line = lines[index];
    if (!line.trim()) {
      index += 1;
      continue;
    }
    const fence = FENCE.exec(line);
    if (fence) {
      const marker = fence[1];
      const body           = [];
      index += 1;
      while (index < lines.length && !new RegExp(`^ {0,3}${marker[0] === "`" ? "`" : "~"}{${marker.length},}[ \\t]*$`, "u").test(lines[index])) {
        body.push(lines[index]);
        index += 1;
      }
      index += 1;
      blocks.push({ kind: "code", lang: fence[2], text: body.join("\n") });
      continue;
    }
    const heading = headingLine(line);
    if (heading) {
      const hashes = heading.level;
      blocks.push({ kind: "heading", level: hashes, text: line.trimStart().slice(hashes).trim(), children: parseInline(heading.text) });
      index += 1;
      continue;
    }
    if (RULE.test(line)) {
      blocks.push({ kind: "rule" });
      index += 1;
      continue;
    }
    const header = line.includes("|") && separator(lines[index + 1]) ? cells(line).slice(0, TABLE_COLUMNS_MAX) : null;
    if (header !== null && header.length <= cellsLeft) {
      const rows               = [];
      cellsLeft -= header.length;
      index += 2;
      while (index < lines.length && lines[index].trim() && lines[index].includes("|") && header.length <= cellsLeft) {
        const row = cells(lines[index]).slice(0, header.length);
        while (row.length < header.length) row.push("");
        rows.push(row.map((cell) => parseInline(cell)));
        cellsLeft -= header.length;
        index += 1;
      }
      invariant(cellsLeft >= 0 && cellsLeft <= TABLE_CELLS_MAX, "a document's tables stay within the cell budget");
      blocks.push({ kind: "table", header: header.map((cell) => parseInline(cell)), rows });
      continue;
    }
    if (QUOTE.test(line)) {
      const body           = [];
      while (index < lines.length && QUOTE.test(lines[index])) {
        body.push(QUOTE.exec(lines[index]) [1]);
        index += 1;
      }
      blocks.push({ kind: "quote", children: parseInline(body.join("\n")) });
      continue;
    }
    const item = itemLine(line);
    if (item) {
      const ordered = /\d/u.test(item.marker);
      const items           = [];
      while (index < lines.length) {
        const current = itemLine(lines[index]);
        if (current && /\d/u.test(current.marker) === ordered) {
          items.push(current.text);
          index += 1;
        } else if (!current && /^\s{2,}\S/u.test(lines[index]) && items.length) {
          items[items.length - 1] += "\n" + lines[index].trim();
          index += 1;
        } else break;
      }
      blocks.push({ kind: "list", ordered, items: items.map((text) => parseInline(text)) });
      continue;
    }
    const body = [line];
    index += 1;
    while (index < lines.length && lines[index].trim() && !startsBlock(lines[index], lines[index + 1])) {
      body.push(lines[index]);
      index += 1;
    }
    blocks.push({ kind: "paragraph", children: parseInline(body.join("\n")) });
  }
  return blocks;
}

function inlineText(nodes          )         {
  return nodes.map((node) => node.kind === "text" || node.kind === "code" ? node.text : inlineText(node.children)).join("");
}

function inlineLinks(nodes          , out                                  ) {
  for (const node of nodes) {
    if (node.kind === "link") out.push({ href: node.href, text: inlineText(node.children) });
    else if (node.kind === "strong" || node.kind === "em") inlineLinks(node.children, out);
  }
}

/** Collects every link in a parsed report once, in reading order, for the Sources list.
 * Input: parsed blocks. Output: unique links with the text of their first use. */
export function markdownLinks(blocks         )                                   {
  const all                                   = [];
  for (const block of blocks) {
    if (block.kind === "heading" || block.kind === "paragraph" || block.kind === "quote") inlineLinks(block.children, all);
    else if (block.kind === "list") block.items.forEach((item) => inlineLinks(item, all));
    else if (block.kind === "table") [block.header, ...block.rows].forEach((row) => row.forEach((cell) => inlineLinks(cell, all)));
  }
  const seen = new Set        ();
  return all.filter((link) => !seen.has(link.href) && Boolean(seen.add(link.href)));
}

/** Lists heading texts in order, as the engine matches them when saving one section.
 * Input: parsed blocks. Output: heading texts. */
export function headings(blocks         )           {
  return blocks.flatMap((block) => block.kind === "heading" && block.text ? [block.text] : []);
}
