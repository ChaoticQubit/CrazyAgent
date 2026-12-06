export type Inline =
  | { kind: "text"; text: string }
  | { kind: "code"; text: string }
  | { kind: "strong"; children: Inline[] }
  | { kind: "em"; children: Inline[] }
  | { kind: "link"; href: string; children: Inline[] };

const INLINE_DEPTH_MAX = 4;
const URL_CHARS_MAX = 2048;
const LINK_PARENS_MAX = 32;
const PUNCTUATION = "!\"#$%&'()*+,-./:;<=>?@[\\]^_`{|}~";
const URL_PIECE = /\[[0-9a-f:.]+\](?::\d+)?|[\p{L}\p{N}](?:(?:[^\s\p{P}\p{S}]|[.:/?#%_~+=&。-])*[\p{L}\p{N}])?/giu;
const URL_AUTHORITY = /^(?:[a-z][a-z\d+.-]*:\/\/)?(\[[^\]]*\]|[^:/?#]*)(:\d+)?/iu;
const SCHEME_AUTHORITY = /[a-z][a-z\d+.-]{0,31}:\/\/[^\s/\\?#@]*/giu;
const HOST_TAIL = /[\p{Pe}\p{Pf},;!'">]/u;
const HOST_LABEL = /^[\p{L}\p{N}\p{M}\p{Cf}-]+$/u;
export const SHOWN_HOSTS_MAX = 64;

/** Whether the URL parser accepts a URL: URL.canParse where the platform has it, else new URL
 * with its error caught, so a refusal costs no thrown error where it can.
 * Inputs: the URL, and whether to use URL.canParse. Output: true when the URL parses. */
export function urlParses(url: string, native = typeof URL.canParse === "function"): boolean {
  if (native) return URL.canParse(url);
  try {
    return new URL(url) instanceof URL;
  } catch {
    return false;
  }
}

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

/** Names the target host when a link's visible text names any host other than the target's,
 * alone or among other words, as in [see docs.example](https://other.example). The NFKC text is
 * cut into URL-shaped pieces, plus each scheme's authority read whole up to a space, /, \, ?, #
 * or @. A piece names a host when its host, less trailing dots and (unless bracketed) closing
 * punctuation where the URL ends, is shown by namesHost; the URL parser reads it to compare (www.
 * and a trailing dot ignored). A host the parser refuses, or over SHOWN_HOSTS_MAX, names the
 * target. Inputs: the text and the target. Output: the target host, or null if none differs. */
export function linkTargetHost(text: string, href: string): string | null {
  const target = urlHost(href);
  if (target === null) return null;
  const bare = (host: string) => host.replace(/^www\./u, "").replace(/\.$/u, "");
  let named = 0;
  const shown = text.normalize("NFKC");
  for (const match of [...shown.matchAll(URL_PIECE), ...shown.matchAll(SCHEME_AUTHORITY)]) {
    const piece = match[0];
    const [whole, written, port] = URL_AUTHORITY.exec(piece) ?? ["", "", undefined];
    const atEnd = !written.startsWith("[") && isSpace(shown[match.index + piece.length]);
    let end = written.length;
    while (end > 0 && (".。".includes(written[end - 1]) || (atEnd && HOST_TAIL.test(written[end - 1])))) end -= 1;
    const host = written.slice(0, end);
    if (!namesHost(host, whole.includes("://"), port !== undefined)) continue;
    named += 1;
    const seen = urlHost(`https://${host}${port ?? ""}`);
    if (named > SHOWN_HOSTS_MAX || seen === null || bare(seen) !== bare(target)) return target;
  }
  return null;
}

/** Whether a host written in link text reads as a host, never when empty: any host given with a
 * scheme (the URL parser then reads it or asks), an IPv6 literal in brackets, an IPv4 address of
 * four numbers, a name given with a port whose last label is not a number (or that holds an empty
 * label), localhost, or a dotted name whose last label has two or more characters and is not a
 * number. Inputs: the host as written and whether a scheme and a port came with it. Output: a boolean. */
function namesHost(host: string, scheme: boolean, port: boolean): boolean {
  if (host === "") return false;
  if (scheme || host.startsWith("[") || /^\d{1,3}(?:\.\d{1,3}){3}$/u.test(host)) return true;
  const labels = host.split(/[.。]/u);
  if (port && labels.length > 1 && labels.includes("")) return true;
  const last = labels[labels.length - 1];
  if (/^\d+$/u.test(last)) return false;
  if (port) return true;
  if (!labels.every((label) => HOST_LABEL.test(label))) return false;
  if (labels.length === 1) return last.toLowerCase() === "localhost";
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

/** Whether a character is CommonMark's Unicode whitespace, which emphasis flanking reads: Zs, tab,
 * line feed, form feed or carriage return, where JS \s also takes VT, U+2028, U+2029 and U+FEFF.
 * Input: one character, or undefined at a text end. Output: true for whitespace or an end. */
const isBlank = (value: string | undefined) => value === undefined || /[\t\n\f\r\p{Zs}]/u.test(value);
const isGap = (value: string | undefined) => value === " " || value === "\t";
const isWord = (value: string | undefined) => value !== undefined && /[\p{L}\p{N}]/u.test(value);

/** Pairs each link's ( after a ] with the ) closing it, as cmark-gfm reads an inline link: spaces
 * or tabs, a pointy destination to its >, or a plain one up to a space, a tab or a ) its own ( leave
 * unpaired, then linkClose. A newline, a plain destination over LINK_PARENS_MAX ( deep, or a pair
 * over URL_CHARS_MAX + 256 apart gives no link. The pass skips nothing, so no link hides another.
 * Input: the text. Output: for each link's ( its closer's index, for any other index -1. */
function closingParens(text: string): Int32Array {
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
const URL_REST = /[^\s<>"`]*/uy;
const URL_TRIM = ".,;:!?'*_)";
const URL_CONTROL = /[\u0000- \u007f-\u009f]/gu;
const URL_HOST = /https?:\/\/[/\\]*[^/\\?#\s<>"`]*/iuy;

/** Reads the bare URL that starts at an index: its characters up to a space, <, >, " or a
 * backtick, less trailing punctuation and unmatched closing parentheses. A run longer than
 * URL_CHARS_MAX comes back whole and untrimmed, so the caller draws it as text, never a prefix.
 * Inputs: the text and the URL's start. Output: the URL, or the over-long token. */
function bareUrl(text: string, start: number): string {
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
function bareStart(text: string, at: number): boolean {
  if (text[at] !== "h" && text[at] !== "H") return false;
  return !isWord(text.slice(Math.max(0, at - 2), at).match(/.$/u)?.[0]) && /^https?:\/\//iu.test(text.slice(at, at + 8));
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

type Emphasis = "em" | "strong";

/** A run of * or _ as process_emphasis reads it: where it starts, its marker and length, how
 * many markers it spent closing (from its left edge), how many are still unpaired after them (an
 * opener spends from their right edge), and whether it can open or close emphasis. */
type Run = { at: number; marker: string; length: number; closed: number; left: number; open: boolean; close: boolean };

const isMark = (value: string | undefined) => value !== undefined && (PUNCTUATION.includes(value) || /\p{P}/u.test(value));

/** Reads the run of * or _ at an index as cmark-gfm does: left-flanking when not followed by
 * Unicode whitespace, and not followed by punctuation unless whitespace or punctuation comes before;
 * right-flanking the mirror; the text's ends count as whitespace. A _ run flanking both sides
 * acts only next to punctuation. Inputs: the text and the run's start. Output: the run. */
function delimiterRun(text: string, at: number): Run {
  const marker = text[at];
  assert(marker === "*" || marker === "_", "a delimiter run starts on * or _");
  let length = 1;
  while (text[at + length] === marker) length += 1;
  const before = text.slice(Math.max(0, at - 2), at).match(/.$/su)?.[0];
  const after = text.slice(at + length, at + length + 2).match(/^./su)?.[0];
  const left = !isBlank(after) && (!isMark(after) || isBlank(before) || isMark(before));
  const right = !isBlank(before) && (!isMark(before) || isBlank(after) || isMark(after));
  const open = marker === "_" ? left && (!right || isMark(before)) : left;
  const close = marker === "_" ? right && (!left || isMark(after)) : right;
  return { at, marker, length, closed: 0, left: length, open, close };
}

/** Pairs the runs as CommonMark's process_emphasis does: each closer takes the nearest opener of
 * its marker the rule of 3 allows, above a floor keyed by marker, length mod 3 and whether the
 * closer can open; a pair spends 2 markers when both runs hold 2, and the runs between drop out.
 * A failed search raises its floor, so the pass is linear. Inputs: the runs in order and the text
 * length. Output: where each pair's opening and closing markers start, with the pair's kind. */
function pairRuns(runs: Run[], length: number): { opens: Map<number, Emphasis>; closes: Map<number, Emphasis> } {
  const opens = new Map<number, Emphasis>();
  const closes = new Map<number, Emphasis>();
  const marked = new Uint8Array(length);
  const below = runs.map((_, at) => at - 1);
  const floors = new Map<string, number>();
  let closer = 0;
  while (closer < runs.length) {
    const shut = runs[closer];
    if (!shut.close) {
      closer += 1;
      continue;
    }
    const key = `${shut.marker}${shut.length % 3}${shut.open}`;
    const floor = floors.get(key) ?? 0;
    let at = below[closer];
    for (; at >= floor; at = below[at]) {
      const opener = runs[at];
      const odd = (shut.open || opener.close) && shut.length % 3 !== 0 && (opener.length + shut.length) % 3 === 0;
      if (opener.open && opener.marker === shut.marker && !odd) break;
    }
    if (at < floor) {
      floors.set(key, closer);
      if (!shut.open && closer + 1 < runs.length) below[closer + 1] = below[closer];
      closer += 1;
      continue;
    }
    const opener = runs[at];
    assert(opener.left > 0 && shut.left > 0, "a pair spends markers both runs still hold");
    const used = opener.left >= 2 && shut.left >= 2 ? 2 : 1;
    const from = opener.at + opener.closed + opener.left - used;
    const to = shut.at + shut.closed;
    for (let step = 0; step < used; step += 1) {
      assert(!marked[from + step] && !marked[to + step], "each marker pairs once");
      marked[from + step] = 1;
      marked[to + step] = 1;
    }
    opens.set(from, used === 2 ? "strong" : "em");
    closes.set(to, used === 2 ? "strong" : "em");
    opener.left -= used;
    shut.left -= used;
    shut.closed += used;
    below[closer] = opener.left === 0 ? below[at] : at;
    if (shut.left === 0) {
      if (closer + 1 < runs.length) below[closer + 1] = below[closer];
      closer += 1;
    }
  }
  return { opens, closes };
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

/** Parses inline Markdown: code, strong, emphasis, links and bare http(s) links. One linear scan
 * skips code spans, autolinks, link destinations and bare URLs; pairs label brackets innermost
 * first, a link voiding the labels around it; takes a bare URL only where no bracket is open, so
 * never in a label; pairs the * and _ runs left outside links as process_emphasis does. Inputs: the
 * text, the depth (any link past INLINE_DEPTH_MAX drawn as its source) and whether it is a label. */
export function parseInline(text: string, depth = 0, label = false): Inline[] {
  const out: Inline[] = [];
  const searched = new Map<string, { from: number; found: number }>();
  const find = (needle: string, from: number) => {
    const known = searched.get(needle);
    if (known && from >= known.from && (known.found < 0 || from <= known.found)) return known.found;
    const found = text.indexOf(needle, from);
    searched.set(needle, { from, found });
    return found;
  };
  let parens: Int32Array | null = null;
  const paren = (bracket: number) => {
    assert(text[bracket + 1] === "(", "a destination opens right after its label");
    return (parens ??= closingParens(text))[bracket + 1];
  };
  const bares = new Map<number, { url: string; href: string | null }>();
  const bare = (at: number) => {
    let read = bares.get(at);
    if (read === undefined) {
      const url = bareUrl(text, at);
      read = { url, href: safeHref(url) };
      bares.set(at, read);
    }
    return read;
  };
  let urlRun = { from: -1, end: -1, keep: -1 };
  let control = { from: Infinity, found: -1 };
  const refused = (at: number) => {
    if (at < urlRun.from || at >= urlRun.end) {
      URL_REST.lastIndex = at;
      const end = at + URL_REST.exec(text)![0].length;
      let keep = end;
      while (keep > at && URL_TRIM.includes(text[keep - 1])) keep -= 1;
      urlRun = { from: at, end, keep };
    }
    if (urlRun.end - at > URL_CHARS_MAX) return false;
    if (text[at + (text[at + 4] === ":" ? 7 : 8)] === "/") return true;
    if (at < control.from || (control.found >= 0 && at > control.found)) {
      URL_CONTROL.lastIndex = at;
      control = { from: at, found: URL_CONTROL.exec(text)?.index ?? -1 };
    }
    if (control.found >= 0 && control.found < urlRun.end) return true;
    URL_HOST.lastIndex = at;
    const host = at + URL_HOST.exec(text)![0].length;
    if (urlRun.keep <= host) return false;
    return !urlParses(text.slice(at, host));
  };
  const autolink = (at: number) => {
    const close = find(">", at + 1);
    const inner = find("<", at + 1);
    if (close <= at || close - at > URL_CHARS_MAX + 1 || (inner > at && inner < close)) return null;
    return safeHref(text.slice(at + 1, close));
  };
  const scan = () => {
    const close = new Map<number, number>();
    const pairs = new Map<number, number>();
    const urls = new Set<number>();
    const delimiters: Run[] = [];
    const runs = tickRuns(text);
    const open: number[] = [];
    let dead = 0;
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
      else if (open.length === 0 && !label && bareStart(text, at)) {
        const { url, href } = refused(at) ? { url: "", href: null } : bare(at);
        if (href !== null || url.length > URL_CHARS_MAX) {
          urls.add(at);
          end = at + url.length - 1;
        }
      } else if (char === "*" || char === "_") {
        const run = delimiterRun(text, at);
        if (run.open || run.close) delimiters.push(run);
        end = at + run.length - 1;
      } else if (char === "[" && depth < INLINE_DEPTH_MAX) open.push(at);
      else if (char === "]" && open.length > 0) {
        const opener = open.pop()!;
        const live = open.length >= dead;
        dead = Math.min(dead, open.length);
        if (live && text[at + 1] === "(" && paren(at) > at) {
          pairs.set(opener, at);
          end = paren(at);
          dead = open.length;
          while (delimiters.length > 0 && delimiters[delimiters.length - 1].at > opener) delimiters.pop();
        }
      }
      at = Math.max(at, end);
    }
    return { close, pairs, urls, ...pairRuns(delimiters, text.length) };
  };
  let spans: ReturnType<typeof scan> | null = null;
  const frames: { kind: Emphasis; out: Inline[]; drawn: boolean }[] = [];
  let into = out;
  let drawn = 0;
  let index = 0;
  while (index < text.length) {
    const char = text[index];
    const next = text[index + 1];
    if (char === "\\" && next !== undefined && PUNCTUATION.includes(next)) {
      pushText(into, next);
      index += 2;
      continue;
    }
    if (char === "`") {
      let run = 1;
      while (text[index + run] === "`") run += 1;
      const close = (spans ??= scan()).close.get(index) ?? -1;
      if (close >= 0) {
        assert(close > index, "a code span closes after its opener");
        into.push({ kind: "code", text: spanText(text.slice(index + run, close)) });
        index = close + run;
        continue;
      }
      pushText(into, "`".repeat(run));
      index += run;
      continue;
    }
    if (char === "*" || char === "_") {
      const read = (spans ??= scan());
      const opening = read.opens.get(index);
      const kind = opening ?? read.closes.get(index);
      if (kind === undefined) {
        pushText(into, char);
        index += 1;
        continue;
      }
      const size = kind === "strong" ? 2 : 1;
      if (opening !== undefined) {
        const frame = { kind, out: into, drawn: depth + drawn < INLINE_DEPTH_MAX };
        frames.push(frame);
        if (frame.drawn) {
          const children: Inline[] = [];
          into.push({ kind, children });
          into = children;
          drawn += 1;
        } else pushText(into, text.slice(index, index + size));
      } else {
        const frame = frames.pop();
        assert(frame !== undefined && frame.kind === kind, "an emphasis closer meets its own opener");
        into = frame.out;
        if (frame.drawn) drawn -= 1;
        else pushText(into, text.slice(index, index + size));
      }
      index += size;
      continue;
    }
    if (char === "[" && depth < INLINE_DEPTH_MAX) {
      const close = (spans ??= scan()).pairs.get(index);
      if (close !== undefined) {
        const end = paren(close);
        assert(close > index && text[close + 1] === "(" && end > close, "a label pair closes before its destination");
        if (depth + drawn >= INLINE_DEPTH_MAX) {
          pushText(into, text.slice(index, end + 1));
          index = end + 1;
          continue;
        }
        const target = text.slice(close + 2, end).trim().split(/\s+/u)[0].replace(/^<(.*)>$/u, "$1")
          .replace(/\\(.)/gu, (escape, next: string) => PUNCTUATION.includes(next) ? next : escape);
        const href = safeHref(target);
        const shown = unlink(parseInline(text.slice(index + 1, close), depth + drawn + 1, true));
        if (href) into.push({ kind: "link", href, children: shown });
        else for (const node of shown) node.kind === "text" ? pushText(into, node.text) : into.push(node);
        index = end + 1;
        continue;
      }
    }
    if (char === "<") {
      const href = autolink(index);
      if (href) {
        if (depth + drawn < INLINE_DEPTH_MAX) into.push({ kind: "link", href, children: [{ kind: "text", text: href }] });
        else pushText(into, text.slice(index, index + href.length + 2));
        index += href.length + 2;
        continue;
      }
    }
    if (bareStart(text, index) && (spans ??= scan()).urls.has(index)) {
      const { url, href } = bare(index);
      assert(href !== null || url.length > URL_CHARS_MAX, "a URL the scan took links or is over-long");
      if (href && depth + drawn < INLINE_DEPTH_MAX) into.push({ kind: "link", href, children: [{ kind: "text", text: url }] });
      else pushText(into, url);
      index += url.length;
      continue;
    }
    pushText(into, char);
    index += 1;
  }
  assert(frames.length === 0, "every emphasis opener meets its closer");
  return out;
}
