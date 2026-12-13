import { URL_CHARS_MAX } from "./url";

const LINK_PARENS_MAX = 32;
export const PUNCTUATION = "!\"#$%&'()*+,-./:;<=>?@[\\]^_`{|}~";
const isSpace = (value: string | undefined) => value === " " || value === "\t" || value === "\v" || value === "\f" || value === "\r";
const isEnd = (value: string | undefined) => value === " " || value === "\t" || value === "\r" || value === "\n";
const isWord = (value: string | undefined) => value !== undefined && /[\p{L}\p{N}]/u.test(value);

/** Pairs each link's ( after a ] with the ) closing it, as cmark-gfm reads an inline link: a gap,
 * a pointy destination to its >, or a plain one up to a space, a tab, a line ending or a ) its own (
 * leave unpaired, then linkClose. A second line ending in a gap, a plain destination over
 * LINK_PARENS_MAX ( deep, or a pair over URL_CHARS_MAX + 256 apart gives no link. The pass skips
 * nothing, so no link hides another. Input: the text. Output: for each link's ( its closer's index,
 * for any other index -1. */
export function closingParens(text: string): Int32Array {
  const closes = new Int32Array(text.length).fill(-1);
  const open: number[] = [];
  const plain = new Set<number>();
  const close = (at: number, end: number) => {
    assert(end < 0 || (end > at && closes[at] === -1), "a link's ( pairs once, before its )");
    if (end >= 0 && end - at <= URL_CHARS_MAX + 256) closes[at] = end;
  };
  const gap = (at: number) => {
    if (plain.size > 0) {
      const end = linkClose(text, at);
      for (const opener of plain) close(opener, end);
      plain.clear();
    }
    open.length = 0;
  };
  let label = -1;
  for (let index = 0; index < text.length; index += 1) {
    const char = text[index];
    if (isEnd(char)) gap(index);
    else if (char === "\\" && text[index + 1] !== undefined && PUNCTUATION.includes(text[index + 1])) index += 1;
    else if (char === "]") label = index;
    else if (char === "(") {
      open.push(index);
      if (open.length > LINK_PARENS_MAX + 1) plain.delete(open[open.length - LINK_PARENS_MAX - 2]);
      if (label === index - 1) {
        const start = skipGap(text, index + 1);
        let cut = index + 1;
        while (cut < start && !isEnd(text[cut])) cut += 1;
        if (cut < start) {
          gap(cut);
          open.push(index);
        }
        if (text[start] === "<") {
          const end = pointyEnd(text, start);
          close(index, text[end] === ">" ? linkClose(text, end + 1) : -1);
        } else if (text[start] === ")") close(index, start);
        else if (text[start] !== "\n") plain.add(index);
        index = start - 1;
      }
    } else if (char === ")" && open.length > 0) {
      const at = open.pop()!;
      if (plain.delete(at)) close(at, index);
    }
  }
  return closes;
}

/** Where a pointy link destination opening at a < ends, as CommonMark reads <...>: its >, with
 * backslash-escaped punctuation passed over, or the < itself when a newline, another < or the
 * text end comes first. A scan stops at the next <, so scans never overlap and the pass stays linear.
 * Inputs: the text and the <'s index. Output: the index of the > or of the <. */
function pointyEnd(text: string, at: number): number {
  assert(text[at] === "<", "a pointy destination opens on <");
  for (let index = at + 1; index < text.length; index += 1) {
    const char = text[index];
    if (char === ">") return index;
    if (char === "\n" || char === "<") return at;
    if (char === "\\" && text[index + 1] !== undefined && PUNCTUATION.includes(text[index + 1])) index += 1;
  }
  return at;
}

/** Skips a gap between a link's parts as cmark-gfm's spacechars does, VT, FF and CR included,
 * but with at most one line ending, since two end the paragraph cmark-gfm would read.
 * Inputs: the text and the gap's start. Output: the index of the first character past the gap. */
function skipGap(text: string, at: number): number {
  let index = at;
  while (isSpace(text[index])) index += 1;
  if (text[index] !== "\n") return index;
  index += 1;
  while (isSpace(text[index])) index += 1;
  return index;
}

/** The destination of the link whose ( and ) sit at two indexes, read as closingParens reads it:
 * past a gap, a pointy one's inside, or a plain one up to a space, a tab, a line ending or the ).
 * Inputs: the text, the ('s index and the )'s. Output: the destination, escapes still in it. */
export function linkTarget(text: string, at: number, end: number): string {
  assert(text[at] === "(" && text[end] === ")" && end > at, "a link's destination sits between its ( and )");
  const start = skipGap(text, at + 1);
  if (text[start] !== "<") return text.slice(start, end).split(/[ \t\r\n]/u)[0];
  const shut = pointyEnd(text, start);
  assert(text[shut] === ">" && shut < end, "a paired pointy destination ends at its > before the )");
  return text.slice(start + 1, shut);
}

const TITLE_SHUT: Record<string, string> = { "\"": "\"", "'": "'", "(": ")" };

/** Where a link closes once its destination ends at an index, as cmark-gfm reads the rest: a gap,
 * a title in "", '' or () only after a gap, a gap, then ). A title ends at its last closer before an
 * unescaped one, a ( in (), an empty line or the text end, as cmark-gfm's longest match.
 * Inputs: the text and the index. Output: the )'s index, or -1. */
function linkClose(text: string, at: number): number {
  assert(text[at - 1] === ">" || isEnd(text[at]), "a link's rest starts after a pointy > or on a destination end");
  let index = skipGap(text, at);
  const shut = index > at ? TITLE_SHUT[text[index]] : undefined;
  if (shut !== undefined) {
    const opener = index;
    let end = -1;
    let blank = false;
    for (index += 1; index < text.length && !(blank && text[index] === "\n"); index += 1) {
      const char = text[index];
      blank = char === "\n" || (blank && (char === " " || char === "\t"));
      if (char !== shut && !(text[opener] === "(" && char === "(")) continue;
      if (char === shut) end = index;
      if (text[index - 1] !== "\\" || index - 1 === opener) break;
    }
    if (end < 0) return -1;
    index = skipGap(text, end + 1);
  }
  return text[index] === ")" ? index : -1;
}

const URL_RUN = new RegExp(`[^\\s<>"\`]{0,${URL_CHARS_MAX + 1}}`, "uy");
export const URL_REST = /[^\s<>"`]*/uy;

/** Reads the bare URL that starts at an index: its characters up to a space, <, >, " or a
 * backtick, less trailing punctuation and unmatched closing parentheses. A run longer than
 * URL_CHARS_MAX comes back whole and untrimmed, so the caller draws it as text, never a prefix.
 * Inputs: the text and the URL's start. Output: the URL, or the over-long token. */
export function bareUrl(text: string, start: number): string {
  URL_RUN.lastIndex = start;
  let url = URL_RUN.exec(text)![0];
  if (url.length > URL_CHARS_MAX) {
    URL_REST.lastIndex = start + url.length;
    return url + URL_REST.exec(text)![0];
  }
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

/** Whether a bare http(s) URL starts at an index: an h or H after no letter or digit, then
 * http:// or https:// in any case. Inputs: the text and the index. Output: a boolean. */
export function bareStart(text: string, at: number): boolean {
  if (text[at] !== "h" && text[at] !== "H") return false;
  return !isWord(text.slice(Math.max(0, at - 2), at).match(/.$/u)?.[0]) && /^https?:\/\//iu.test(text.slice(at, at + 8));
}

export function assert(condition: boolean, message: string): asserts condition {
  if (!condition) throw new Error(message);
}
