import { URL_CHARS_MAX } from "./url";

const LINK_PARENS_MAX = 32;
export const PUNCTUATION = "!\"#$%&'()*+,-./:;<=>?@[\\]^_`{|}~";
const isGap = (value: string | undefined) => value === " " || value === "\t";
const isWord = (value: string | undefined) => value !== undefined && /[\p{L}\p{N}]/u.test(value);

/** Pairs each link's ( after a ] with the ) closing it, as cmark-gfm reads an inline link: spaces
 * or tabs, a pointy destination to its >, or a plain one up to a space, a tab or a ) its own ( leave
 * unpaired, then linkClose. A newline, a plain destination over LINK_PARENS_MAX ( deep, or a pair
 * over URL_CHARS_MAX + 256 apart gives no link. The pass skips nothing, so no link hides another.
 * Input: the text. Output: for each link's ( its closer's index, for any other index -1. */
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
    if (char === "\n") {
      open.length = 0;
      plain.clear();
    } else if (isGap(char)) gap(index);
    else if (char === "\\" && text[index + 1] !== undefined && PUNCTUATION.includes(text[index + 1])) index += 1;
    else if (char === "]") label = index;
    else if (char === "(") {
      open.push(index);
      if (open.length > LINK_PARENS_MAX + 1) plain.delete(open[open.length - LINK_PARENS_MAX - 2]);
      if (label === index - 1) {
        let start = index + 1;
        while (isGap(text[start])) start += 1;
        if (start > index + 1) {
          gap(index + 1);
          open.push(index);
        }
        if (text[start] === "<") {
          const end = pointyEnd(text, start);
          close(index, text[end] === ">" ? linkClose(text, end + 1) : -1);
        } else if (text[start] === ")") close(index, start);
        else plain.add(index);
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

const TITLE_SHUT: Record<string, string> = { "\"": "\"", "'": "'", "(": ")" };

/** Where a link closes once its destination ends at an index, as cmark-gfm reads the rest: spaces
 * or tabs, a title in "", '' or () only after at least one of them, spaces or tabs, then ). A title
 * ends at its last closer before an unescaped one, a ( in (), a newline or the text end, as
 * cmark-gfm's longest match. Inputs: the text and the index. Output: the )'s index, or -1. */
function linkClose(text: string, at: number): number {
  assert(text[at - 1] === ">" || isGap(text[at]), "a link's rest starts after a pointy > or on a space or tab");
  let index = at;
  while (isGap(text[index])) index += 1;
  const shut = index > at ? TITLE_SHUT[text[index]] : undefined;
  if (shut !== undefined) {
    const opener = index;
    let end = -1;
    for (index += 1; index < text.length && text[index] !== "\n"; index += 1) {
      if (text[index] !== shut && !(text[opener] === "(" && text[index] === "(")) continue;
      if (text[index] === shut) end = index;
      if (text[index - 1] !== "\\" || index - 1 === opener) break;
    }
    if (end < 0) return -1;
    index = end + 1;
    while (isGap(text[index])) index += 1;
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
