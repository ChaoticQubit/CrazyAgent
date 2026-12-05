import { useMemo, useState } from "react";
import type { ReactElement, ReactNode } from "react";
import { ConfirmDialog } from "../ui/overlay";
import { displayText } from "../screens/conversation";

export type Inline =
  | { kind: "text"; text: string }
  | { kind: "code"; text: string }
  | { kind: "strong"; children: Inline[] }
  | { kind: "em"; children: Inline[] }
  | { kind: "link"; href: string; children: Inline[] };

export type Block =
  | { kind: "heading"; level: number; text: string; children: Inline[] }
  | { kind: "paragraph"; children: Inline[] }
  | { kind: "list"; ordered: boolean; items: Inline[][] }
  | { kind: "code"; lang: string; text: string }
  | { kind: "table"; header: Inline[][]; rows: Inline[][][] }
  | { kind: "quote"; children: Inline[] }
  | { kind: "rule" };

export const MARKDOWN_CHARS_MAX = 1024 * 1024;
const INLINE_DEPTH_MAX = 4;
const TABLE_COLUMNS_MAX = 32;
const URL_CHARS_MAX = 2048;
const PUNCTUATION = "!\"#$%&'()*+,-./:;<=>?@[\\]^_`{|}~";
const URL_PIECE = /\[[0-9a-f:.]+\](?::\d+)?|[\p{L}\p{N}](?:(?:[^\s\p{P}\p{S}]|[.:/?#%_~+=&。-])*[\p{L}\p{N}])?/giu;
const URL_AUTHORITY = /^(?:[a-z][a-z\d+.-]*:\/\/)?(\[[^\]]*\]|[^:/?#]*)(:\d+)?/iu;
const HOST_LABEL = /^[\p{L}\p{N}\p{M}\p{Cf}-]+$/u;
export const SHOWN_HOSTS_MAX = 64;

/** Accepts only absolute http and https links without spaces or control characters.
 * Input: a link target from untrusted Markdown. Output: the same target, or null. */
export function safeHref(url: string): string | null {
  if (!url || url.length > URL_CHARS_MAX || /[\u0000- \u007f-\u009f]/u.test(url)) return null;
  if (!/^https?:\/\/[^/]/iu.test(url)) return null;
  try {
    const parsed = new URL(url);
    return parsed.protocol === "http:" || parsed.protocol === "https:" ? url : null;
  } catch {
    return null;
  }
}

/** The most bytes a plugin link may hold, the host's own bound (`LINK_BYTES_MAX`). */
const PLUGIN_LINK_BYTES_MAX = 2_048;

/** Accepts a link from a plugin's Markdown only when it is https with a host and no user name
 * or password, within PLUGIN_LINK_BYTES_MAX bytes and without spaces or control characters.
 * Input: the link target. Output: the same target, or null. */
export function pluginHref(url: string): string | null {
  if (!url || new TextEncoder().encode(url).length > PLUGIN_LINK_BYTES_MAX) return null;
  if (/[\u0000- \u007f-\u009f]/u.test(url) || !/^https:\/\/[^/]/iu.test(url)) return null;
  try {
    const parsed = new URL(url);
    const bare = parsed.protocol === "https:" && parsed.hostname !== "";
    return bare && parsed.username === "" && parsed.password === "" ? url : null;
  } catch {
    return null;
  }
}

/** One link in a plugin's Markdown. When pluginHref accepts it, an element with the link role
 * and no href hands its target to `open` on a click or Enter, so a cmd-click, middle-click or
 * drag has nothing to follow; its title shows the target. Else its text, with the host it would
 * open when the text names another one, and nothing to click. Inputs: the target, the visible
 * text, the opener, and optionally the drawn children and a React key. Output: the element. */
export function pluginLink(href: string, text: string, open: (href: string) => void,
  children?: ReactNode, key?: number): ReactElement {
  const shown = children ?? displayText(text);
  const allowed = pluginHref(href);
  if (allowed === null) {
    const host = linkTargetHost(text, href);
    return <span key={key} className="markdown-link-text">{shown}
      {host && <span className="pj-small pj-muted"> ({displayText(host)})</span>}</span>;
  }
  return <span key={key} role="link" tabIndex={0} title={allowed} className="markdown-plugin-link"
    onClick={(event) => { event.preventDefault(); open(allowed); }}
    onKeyDown={(event) => { if (event.key === "Enter") { event.preventDefault(); open(allowed); } }}>{shown}</span>;
}

/** Names the target host when a link's visible text names any host other than the target's,
 * alone or among other words, as in [see docs.example](https://other.example). The NFKC text
 * is cut into URL-shaped pieces; a piece names a host when its host, as written, is shown by
 * namesHost, and the URL parser then reads that host for the comparison (leading www. and a
 * trailing dot ignored). A named host the parser refuses, or more than SHOWN_HOSTS_MAX of them,
 * names the target too. Inputs: the visible text and the target. Output: the target host, or
 * null when no other host is named or the target is not a URL. */
export function linkTargetHost(text: string, href: string): string | null {
  const target = urlHost(href);
  if (target === null) return null;
  const bare = (host: string) => host.replace(/^www\./u, "").replace(/\.$/u, "");
  let named = 0;
  for (const [piece] of text.normalize("NFKC").matchAll(URL_PIECE)) {
    const [whole, host, port] = URL_AUTHORITY.exec(piece) ?? ["", "", undefined];
    if (!namesHost(host, whole.includes("://") || port !== undefined)) continue;
    named += 1;
    const seen = urlHost(`https://${host}${port ?? ""}`);
    if (named > SHOWN_HOSTS_MAX || seen === null || bare(seen) !== bare(target)) return target;
  }
  return null;
}

/** Whether a host written in link text reads as a host: an IPv6 literal in brackets, an IPv4
 * address of four numbers, localhost, a name given with a scheme or port, or a dotted name
 * whose last label has two or more characters and is not a number.
 * Inputs: the host as written and whether a scheme or port came with it. Output: true or false. */
function namesHost(host: string, explicit: boolean): boolean {
  if (host.startsWith("[") || /^\d{1,3}(?:\.\d{1,3}){3}$/u.test(host)) return true;
  const labels = host.split(/[.。]/u);
  const last = labels[labels.length - 1];
  if (!labels.every((label) => HOST_LABEL.test(label)) || /^\d+$/u.test(last)) return false;
  if (labels.length === 1) return explicit || last.toLowerCase() === "localhost";
  return [...last].length >= 2;
}

function urlHost(url: string): string | null {
  try {
    return new URL(url).hostname;
  } catch {
    return null;
  }
}

function pushText(out: Inline[], text: string) {
  if (!text) return;
  const last = out[out.length - 1];
  if (last?.kind === "text") last.text += text;
  else out.push({ kind: "text", text });
}

const isSpace = (value: string | undefined) => value === undefined || /\s/u.test(value);
const isWord = (value: string | undefined) => value !== undefined && /[\p{L}\p{N}]/u.test(value);

function closingParen(text: string, open: number): number {
  let depth = 0;
  for (let index = open; index < text.length && index - open <= URL_CHARS_MAX + 256; index += 1) {
    const char = text[index];
    if (char === "\n") return -1;
    if (char === "(") depth += 1;
    else if (char === ")") {
      depth -= 1;
      if (depth === 0) return index;
    }
  }
  return -1;
}

const URL_RUN = new RegExp(`[^\\s<>"\`]{0,${URL_CHARS_MAX}}`, "uy");

function bareUrl(text: string, start: number): string {
  URL_RUN.lastIndex = start;
  let url = URL_RUN.exec(text)![0];
  let surplus: number | null = null;
  for (;;) {
    const last = url[url.length - 1];
    if (last && ".,;:!?'*_".includes(last)) url = url.slice(0, -1);
    else if (last === ")" && (surplus ??= (url.match(/\)/gu)?.length ?? 0) - (url.match(/\(/gu)?.length ?? 0)) > 0) {
      url = url.slice(0, -1);
      surplus -= 1;
    } else return url;
  }
}

function assert(condition: boolean, message: string): asserts condition {
  if (!condition) throw new Error(message);
}

/** Lists every maximal backtick run by its length: the starts in order and a cursor that only
 * moves forward, so the next run of one length is found in linear time in all.
 * Input: the text. Output: each length's run starts and a cursor at 0. */
function tickRuns(text: string): Map<number, { starts: number[]; next: number }> {
  const runs = new Map<number, { starts: number[]; next: number }>();
  for (const match of text.matchAll(/`+/gu)) {
    assert(match.index + match[0].length <= text.length, "a backtick run lies inside the text");
    const same = runs.get(match[0].length) ?? { starts: [], next: 0 };
    same.starts.push(match.index);
    runs.set(match[0].length, same);
  }
  return runs;
}

/** The text a code span shows: line endings as spaces, then one space dropped from each end
 * when both ends are spaces and the text is not only spaces, as CommonMark has it.
 * Input: the text between the opener and the closer. Output: the shown text. */
function spanText(code: string): string {
  const text = code.replace(/\n/gu, " ");
  return text.startsWith(" ") && text.endsWith(" ") && /[^ ]/u.test(text) ? text.slice(1, -1) : text;
}

/** Keeps the text of links inside a link label, since a link can't hold another link.
 * Inputs: the label nodes and the list to fill. Output: the nodes without links. */
function unlink(nodes: Inline[], out: Inline[] = []): Inline[] {
  for (const node of nodes) {
    if (node.kind === "link") unlink(node.children, out);
    else if (node.kind === "text") pushText(out, node.text);
    else if (node.kind === "strong" || node.kind === "em") out.push({ kind: node.kind, children: unlink(node.children) });
    else out.push(node);
  }
  return out;
}

/** Parses inline Markdown: code, strong, emphasis, links and bare http(s) links. Every close
 * search is remembered, so a line of openers that never close stays linear in its length. Code
 * spans and autolinks bind first, so no marker or bracket inside one closes anything outside it.
 * Inputs: the text and the nesting depth. Output: inline nodes; anything else stays text. */
export function parseInline(text: string, depth = 0): Inline[] {
  const out: Inline[] = [];
  const searched = new Map<string, { from: number; found: number }>();
  const find = (needle: string, from: number) => {
    const known = searched.get(needle);
    if (known && from >= known.from && (known.found < 0 || from <= known.found)) return known.found;
    const found = text.indexOf(needle, from);
    searched.set(needle, { from, found });
    return found;
  };
  const chains = new Map<string, Map<number, number>>();
  const closer = (needle: string, from: number, valid: (at: number) => boolean, step: (at: number) => number) => {
    const memo = chains.get(needle) ?? new Map<number, number>();
    chains.set(needle, memo);
    const seen: number[] = [];
    let found = -1;
    for (let at = find(needle, from); at >= 0; at = find(needle, step(at))) {
      const known = memo.get(at);
      if (known !== undefined) {
        found = known;
        break;
      }
      seen.push(at);
      if (valid(at)) {
        found = at;
        break;
      }
    }
    for (const at of seen) memo.set(at, found);
    return found;
  };
  const parens = new Map<number, number>();
  const paren = (bracket: number) => {
    const end = parens.get(bracket) ?? closingParen(text, bracket + 1);
    parens.set(bracket, end);
    return end;
  };
  const autolink = (at: number) => {
    const close = find(">", at + 1);
    return close > at && close - at <= URL_CHARS_MAX + 1 ? safeHref(text.slice(at + 1, close)) : null;
  };
  const scan = () => {
    const close = new Map<number, number>();
    const bound = new Uint8Array(text.length);
    const runs = tickRuns(text);
    let bracket = false;
    for (let at = 0; at < text.length; at += 1) {
      const char = text[at];
      let end = at - 1;
      if (char === "\\" && text[at + 1] !== undefined && PUNCTUATION.includes(text[at + 1])) end = at + 1;
      else if (char === "`") {
        let run = 1;
        while (text[at + run] === "`") run += 1;
        const same = runs.get(run) ?? { starts: [], next: 0 };
        while (same.next < same.starts.length && same.starts[same.next] < at + run) same.next += 1;
        if (same.next < same.starts.length) close.set(at, same.starts[same.next]);
        end = (close.get(at) ?? at) + run - 1;
      } else if (char === "<" && autolink(at)) end = find(">", at + 1);
      else if (char === "[") bracket ||= depth < INLINE_DEPTH_MAX;
      else if (char === "]" && bracket) {
        bracket = false;
        if (text[at + 1] === "(" && paren(at) > at) at = paren(at);
      }
      bound.fill(1, at, end + 1);
      at = Math.max(at, end);
    }
    return { close, bound };
  };
  let spans: ReturnType<typeof scan> | null = null;
  let index = 0;
  while (index < text.length) {
    const char = text[index];
    const next = text[index + 1];
    if (char === "\\" && next !== undefined && PUNCTUATION.includes(next)) {
      pushText(out, next);
      index += 2;
      continue;
    }
    if (char === "`") {
      let run = 1;
      while (text[index + run] === "`") run += 1;
      const close = (spans ??= scan()).close.get(index) ?? -1;
      if (close >= 0) {
        assert(close > index, "a code span closes after its opener");
        out.push({ kind: "code", text: spanText(text.slice(index + run, close)) });
        index = close + run;
        continue;
      }
      pushText(out, "`".repeat(run));
      index += run;
      continue;
    }
    if (depth < INLINE_DEPTH_MAX && (char === "*" || char === "_") && next === char && !isSpace(text[index + 2])) {
      const close = closer(char + char, index + 2, (at) => !isSpace(text[at - 1]) && !(char === "_" && isWord(text[at + 2])) && !(spans ??= scan()).bound[at], (at) => at + 1);
      if (close > index + 2 && !(char === "_" && isWord(text[index - 1]))) {
        out.push({ kind: "strong", children: parseInline(text.slice(index + 2, close), depth + 1) });
        index = close + 2;
        continue;
      }
    }
    if (depth < INLINE_DEPTH_MAX && (char === "*" || char === "_") && next !== char && !isSpace(next) && !(char === "_" && isWord(text[index - 1]))) {
      const close = closer(char, index + 1, (at) => !isSpace(text[at - 1]) && text[at + 1] !== char && !(char === "_" && isWord(text[at + 1])) && !(spans ??= scan()).bound[at],
        (at) => text[at + 1] === char ? at + 2 : at + 1);
      if (close > index + 1) {
        out.push({ kind: "em", children: parseInline(text.slice(index + 1, close), depth + 1) });
        index = close + 1;
        continue;
      }
    }
    if (char === "[" && depth < INLINE_DEPTH_MAX) {
      const close = closer("]", index + 1, (at) => !(spans ??= scan()).bound[at], (at) => at + 1);
      if (close > index && text[close + 1] === "(") {
        const end = paren(close);
        if (end > close) {
          const target = text.slice(close + 2, end).trim().split(/\s+/u)[0].replace(/^<(.*)>$/u, "$1");
          const href = safeHref(target);
          const label = unlink(parseInline(text.slice(index + 1, close), depth + 1));
          if (href) out.push({ kind: "link", href, children: label });
          else for (const node of label) node.kind === "text" ? pushText(out, node.text) : out.push(node);
          index = end + 1;
          continue;
        }
      }
    }
    if (char === "<") {
      const href = autolink(index);
      if (href) {
        out.push({ kind: "link", href, children: [{ kind: "text", text: href }] });
        index += href.length + 2;
        continue;
      }
    }
    if ((char === "h" || char === "H") && !isWord(text[index - 1]) && /^https?:\/\//iu.test(text.slice(index, index + 8))) {
      const url = bareUrl(text, index);
      const href = safeHref(url);
      if (href) {
        out.push({ kind: "link", href, children: [{ kind: "text", text: url }] });
        index += url.length;
        continue;
      }
    }
    pushText(out, char);
    index += 1;
  }
  return out;
}

const FENCE = /^ {0,3}(`{3,}|~{3,})[ \t]*([^`\s]*)/u;
const HEADING_OPEN = /^ {0,3}(#{1,6})(?=[ \t]|$)/u;
const RULE = /^ {0,3}([-*_])(?:[ \t]*\1){2,}[ \t]*$/u;
const QUOTE = /^ {0,3}>[ \t]?(.*)$/u;
const ITEM_OPEN = /^ {0,6}([-*+]|\d{1,9}[.)])[ \t]/u;

function blank(character: string | undefined): boolean {
  return character === " " || character === "\t";
}

/** Reads an ATX heading line in one pass, without a backtracking regex over its text.
 * Input: one line. Output: the level and the text between the opening hashes and an
 * optional closing hash run, or null when the line is not a heading. */
function headingLine(line: string): { level: number; text: string } | null {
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
function itemLine(line: string): { marker: string; text: string } | null {
  const open = ITEM_OPEN.exec(line);
  if (!open) return null;
  let start = open[0].length;
  while (blank(line[start])) start += 1;
  return { marker: open[1], text: line.slice(start) };
}

function cells(line: string): string[] {
  let row = line.trim();
  if (row.startsWith("|")) row = row.slice(1);
  if (row.endsWith("|") && !row.endsWith("\\|")) row = row.slice(0, -1);
  const out: string[] = [];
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

function separator(line: string | undefined): boolean {
  if (line === undefined || !line.includes("-") || !line.includes("|") && !/^\s*:?-+:?\s*$/u.test(line)) return false;
  const parts = cells(line);
  return parts.length <= TABLE_COLUMNS_MAX && parts.every((part) => /^:?-+:?$/u.test(part));
}

function startsBlock(line: string, next: string | undefined): boolean {
  return FENCE.test(line) || headingLine(line) !== null || RULE.test(line) || QUOTE.test(line) || itemLine(line) !== null || (line.includes("|") && separator(next));
}

/** Parses the Markdown subset research reports use into blocks.
 * Input: untrusted Markdown, truncated to MARKDOWN_CHARS_MAX characters. Output: blocks. */
export function parseMarkdown(source: string): Block[] {
  const lines = source.slice(0, MARKDOWN_CHARS_MAX).replace(/\r\n?/gu, "\n").split("\n");
  const blocks: Block[] = [];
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
      const body: string[] = [];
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
    if (line.includes("|") && separator(lines[index + 1])) {
      const header = cells(line).slice(0, TABLE_COLUMNS_MAX);
      const rows: Inline[][][] = [];
      index += 2;
      while (index < lines.length && lines[index].trim() && lines[index].includes("|")) {
        const row = cells(lines[index]).slice(0, header.length);
        while (row.length < header.length) row.push("");
        rows.push(row.map((cell) => parseInline(cell)));
        index += 1;
      }
      blocks.push({ kind: "table", header: header.map((cell) => parseInline(cell)), rows });
      continue;
    }
    if (QUOTE.test(line)) {
      const body: string[] = [];
      while (index < lines.length && QUOTE.test(lines[index])) {
        body.push(QUOTE.exec(lines[index])![1]);
        index += 1;
      }
      blocks.push({ kind: "quote", children: parseInline(body.join("\n")) });
      continue;
    }
    const item = itemLine(line);
    if (item) {
      const ordered = /\d/u.test(item.marker);
      const items: string[] = [];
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

function inlineText(nodes: Inline[]): string {
  return nodes.map((node) => node.kind === "text" || node.kind === "code" ? node.text : inlineText(node.children)).join("");
}

function inlineLinks(nodes: Inline[], out: { href: string; text: string }[]) {
  for (const node of nodes) {
    if (node.kind === "link") out.push({ href: node.href, text: inlineText(node.children) });
    else if (node.kind === "strong" || node.kind === "em") inlineLinks(node.children, out);
  }
}

/** Collects every link in a parsed report once, in reading order, for the Sources list.
 * Input: parsed blocks. Output: unique links with the text of their first use. */
export function markdownLinks(blocks: Block[]): { href: string; text: string }[] {
  const all: { href: string; text: string }[] = [];
  for (const block of blocks) {
    if (block.kind === "heading" || block.kind === "paragraph" || block.kind === "quote") inlineLinks(block.children, all);
    else if (block.kind === "list") block.items.forEach((item) => inlineLinks(item, all));
    else if (block.kind === "table") [block.header, ...block.rows].forEach((row) => row.forEach((cell) => inlineLinks(cell, all)));
  }
  const seen = new Set<string>();
  return all.filter((link) => !seen.has(link.href) && Boolean(seen.add(link.href)));
}

/** Lists heading texts in order, as the engine matches them when saving one section.
 * Input: parsed blocks. Output: heading texts. */
export function headings(blocks: Block[]): string[] {
  return blocks.flatMap((block) => block.kind === "heading" && block.text ? [block.text] : []);
}

/** Draws one link: its target, visible text, drawn children and React key in; element out. */
type DrawLink = (href: string, text: string, children: ReactNode[], key: number) => ReactNode;

function renderInline(nodes: Inline[], link: DrawLink): ReactNode[] {
  return nodes.map((node, key) => {
    switch (node.kind) {
      case "text": return displayText(node.text);
      case "code": return <code key={key}>{displayText(node.text)}</code>;
      case "strong": return <strong key={key}>{renderInline(node.children, link)}</strong>;
      case "em": return <em key={key}>{renderInline(node.children, link)}</em>;
      case "link": return link(node.href, inlineText(node.children), renderInline(node.children, link), key);
    }
  });
}

/** The fenced-block languages whose lines are shell commands. */
const SHELL_LANGUAGES = ["sh", "bash", "zsh", "shell", "console"];

/** The most lines of one shell block that get an action each; a longer block shows whole. */
export const CODE_ACTION_LINES_MAX = 200;

/** One fenced block: whole, or line by line with an action after each line when the block is
 * a shell block within the line bound and the view was given an action.
 * Inputs: the language, the text and the optional per-line action. Output: the block. */
function CodeBlock({ lang, text, action }: { lang: string; text: string; action?: (line: string, language: string) => ReactNode }) {
  const language = lang.toLowerCase();
  const lines = action && SHELL_LANGUAGES.includes(language) ? text.split("\n").filter((line) => line.trim() !== "") : [];
  if (!action || lines.length === 0 || lines.length > CODE_ACTION_LINES_MAX) return <pre><code>{displayText(text)}</code></pre>;
  return <div className="markdown-commands">{lines.map((line, index) => <div className="markdown-command" key={index}>
    <pre><code>{displayText(line)}</code></pre>{action(line, language)}
  </div>)}</div>;
}

/** Renders untrusted Markdown as React elements; raw HTML stays visible text. Every link shows
 * its target on hover, and one whose URL text names another host asks before it opens, in the
 * report and in its optional Sources list alike. A plugin's Markdown links only through
 * pluginLink, so only an https link opens.
 * Inputs: the source, a link handler, an optional per-heading action, an optional action shown
 * after each line of a shell block, whether to list the report's links as Sources, and
 * whether the source came from a plugin. Output: the rendered report. */
export function MarkdownView({ source, onOpenLink, headingAction, codeAction, sources = false, plugin = false }: {
  source: string;
  onOpenLink: (href: string) => void;
  headingAction?: (heading: string) => ReactNode;
  codeAction?: (line: string, language: string) => ReactNode;
  sources?: boolean;
  plugin?: boolean;
}) {
  const blocks = useMemo(() => parseMarkdown(source), [source]);
  const listed = useMemo(() => sources ? markdownLinks(blocks) : [], [sources, blocks]);
  const [asking, setAsking] = useState<{ href: string; text: string; host: string } | null>(null);
  const ask = (href: string, text: string) => {
    const host = linkTargetHost(text, href);
    if (host) setAsking({ href, text, host });
    else onOpenLink(href);
  };
  const follow: DrawLink = plugin
    ? (href, text, children, key) => pluginLink(href, text, (allowed) => ask(allowed, text), children, key)
    : (href, text, children, key) => <a key={key} href={href} title={href} target="_blank" rel="noopener noreferrer"
      onClick={(event) => { event.preventDefault(); ask(href, text); }}>{children}</a>;
  return <>{asking && <ConfirmDialog open title={`Open ${asking.host}?`} confirmLabel="Open"
    onConfirm={() => { setAsking(null); onOpenLink(asking.href); }} onCancel={() => setAsking(null)}>
    The link text shows {displayText(asking.text.trim())}, but it opens {displayText(asking.href)}.
  </ConfirmDialog>}<div className="markdown">{blocks.map((block, key) => {
    switch (block.kind) {
      case "heading": {
        const Tag = `h${Math.min(6, block.level + 1)}` as "h2";
        return <div className="markdown-heading" key={key}><Tag>{renderInline(block.children, follow)}</Tag>{headingAction?.(block.text)}</div>;
      }
      case "paragraph": return <p key={key}>{renderInline(block.children, follow)}</p>;
      case "quote": return <blockquote key={key}>{renderInline(block.children, follow)}</blockquote>;
      case "rule": return <hr key={key} />;
      case "code": return <CodeBlock key={key} lang={block.lang} text={block.text} action={codeAction} />;
      case "list": {
        const items = block.items.map((item, index) => <li key={index}>{renderInline(item, follow)}</li>);
        return block.ordered ? <ol key={key}>{items}</ol> : <ul key={key}>{items}</ul>;
      }
      case "table": return <div className="markdown-table" key={key}><table>
        <thead><tr>{block.header.map((cell, index) => <th key={index}>{renderInline(cell, follow)}</th>)}</tr></thead>
        <tbody>{block.rows.map((row, index) => <tr key={index}>{row.map((cell, column) => <td key={column}>{renderInline(cell, follow)}</td>)}</tr>)}</tbody>
      </table></div>;
    }
  })}</div>{!plugin && listed.length > 0 && <section className="pj-sources" aria-labelledby="pj-sources"><h3 id="pj-sources">Sources</h3>
    <ol>{listed.map((link) => <li key={link.href}><a href={link.href} target="_blank" rel="noopener noreferrer" onClick={(event) => { event.preventDefault(); ask(link.href, link.text); }}>{displayText(link.text)}</a>
      {link.text !== link.href && <span className="pj-small pj-muted pj-mono"> {displayText(link.href)}</span>}</li>)}</ol></section>}</>;
}
