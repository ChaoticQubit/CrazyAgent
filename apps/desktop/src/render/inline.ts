export type Inline =
  | { kind: "text"; text: string }
  | { kind: "code"; text: string }
  | { kind: "strong"; children: Inline[] }
  | { kind: "em"; children: Inline[] }
  | { kind: "link"; href: string; children: Inline[] };

const INLINE_DEPTH_MAX = 4;
const URL_CHARS_MAX = 2048;
const PUNCTUATION = "!\"#$%&'()*+,-./:;<=>?@[\\]^_`{|}~";
const URL_PIECE = /\[[0-9a-f:.]+\](?::\d+)?|[\p{L}\p{N}](?:(?:[^\s\p{P}\p{S}]|[.:/?#%_~+=&。-])*[\p{L}\p{N}])?/giu;
const URL_AUTHORITY = /^(?:[a-z][a-z\d+.-]*:\/\/)?(\[[^\]]*\]|[^:/?#]*)(:\d+)?/iu;
const SCHEME_AUTHORITY = /[a-z][a-z\d+.-]{0,31}:\/\/[^\s/\\?#@]*/giu;
const HOST_TAIL = /[\p{Pe}\p{Pf},;!'">]/u;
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
const isWord = (value: string | undefined) => value !== undefined && /[\p{L}\p{N}]/u.test(value);

/** Pairs every parenthesis in one pass: a stack of open ones, each backslash-escaped punctuation
 * character passed over, a newline dropping every open one, and a pair farther apart than
 * URL_CHARS_MAX + 256 characters left unpaired.
 * Input: the text. Output: for each opening parenthesis its closer's index, for any other -1. */
function closingParens(text: string): Int32Array {
  const closes = new Int32Array(text.length).fill(-1);
  const open: number[] = [];
  for (let index = 0; index < text.length; index += 1) {
    const char = text[index];
    if (char === "\n") open.length = 0;
    else if (char === "\\" && text[index + 1] !== undefined && PUNCTUATION.includes(text[index + 1])) index += 1;
    else if (char === "(") open.push(index);
    else if (char === ")" && open.length > 0) {
      const at = open.pop()!;
      assert(at < index && closes[at] === -1, "each opening parenthesis pairs once, before its closer");
      if (index - at <= URL_CHARS_MAX + 256) closes[at] = index;
    }
  }
  return closes;
}

const URL_RUN = new RegExp(`[^\\s<>"\`]{0,${URL_CHARS_MAX + 1}}`, "uy");
const URL_REST = /[^\s<>"`]*/uy;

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
  return (text[at] === "h" || text[at] === "H") && !isWord(text[at - 1]) && /^https?:\/\//iu.test(text.slice(at, at + 8));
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

/** Parses inline Markdown: code, strong, emphasis, links and bare http(s) links. One linear scan
 * binds code spans, autolinks, link destinations and bare URLs, so no marker inside one closes
 * anything outside it; pairs label brackets innermost first, a link voiding the labels around it;
 * and takes a bare URL only where no bracket is open. Close searches are remembered, so the whole
 * parse is linear. Inputs: the text and the nesting depth. Output: inline nodes; the rest is text. */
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
  const autolink = (at: number) => {
    const close = find(">", at + 1);
    return close > at && close - at <= URL_CHARS_MAX + 1 ? safeHref(text.slice(at + 1, close)) : null;
  };
  const scan = () => {
    const close = new Map<number, number>();
    const pairs = new Map<number, number>();
    const urls = new Set<number>();
    const bound = new Uint8Array(text.length);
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
      else if (open.length === 0 && bareStart(text, at)) {
        const { url, href } = bare(at);
        if (href !== null || url.length > URL_CHARS_MAX) {
          urls.add(at);
          end = at + url.length - 1;
        }
      } else if (char === "[" && depth < INLINE_DEPTH_MAX) open.push(at);
      else if (char === "]" && open.length > 0) {
        const opener = open.pop()!;
        const live = open.length >= dead;
        dead = Math.min(dead, open.length);
        if (live && text[at + 1] === "(" && paren(at) > at) {
          pairs.set(opener, at);
          end = paren(at);
          dead = open.length;
        }
      }
      bound.fill(1, at, end + 1);
      at = Math.max(at, end);
    }
    return { close, pairs, urls, bound };
  };
  let spans: ReturnType<typeof scan> | null = null;
  const closable = (at: number) => !(spans ??= scan()).bound[at];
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
      const close = closer(char + char, index + 2, (at) => !isSpace(text[at - 1]) && !(char === "_" && isWord(text[at + 2])) && closable(at), (at) => at + 1);
      if (close > index + 2 && !(char === "_" && isWord(text[index - 1]))) {
        out.push({ kind: "strong", children: parseInline(text.slice(index + 2, close), depth + 1) });
        index = close + 2;
        continue;
      }
    }
    if (depth < INLINE_DEPTH_MAX && (char === "*" || char === "_") && next !== char && !isSpace(next) && !(char === "_" && isWord(text[index - 1]))) {
      const close = closer(char, index + 1, (at) => !isSpace(text[at - 1]) && text[at + 1] !== char && !(char === "_" && isWord(text[at + 1])) && closable(at),
        (at) => text[at + 1] === char ? at + 2 : at + 1);
      if (close > index + 1) {
        out.push({ kind: "em", children: parseInline(text.slice(index + 1, close), depth + 1) });
        index = close + 1;
        continue;
      }
    }
    if (char === "[" && depth < INLINE_DEPTH_MAX) {
      const close = (spans ??= scan()).pairs.get(index);
      if (close !== undefined) {
        const end = paren(close);
        assert(close > index && text[close + 1] === "(" && end > close, "a label pair closes before its destination");
        const target = text.slice(close + 2, end).trim().split(/\s+/u)[0].replace(/^<(.*)>$/u, "$1")
          .replace(/\\(.)/gu, (escape, next: string) => PUNCTUATION.includes(next) ? next : escape);
        const href = safeHref(target);
        const label = unlink(parseInline(text.slice(index + 1, close), depth + 1));
        if (href) out.push({ kind: "link", href, children: label });
        else for (const node of label) node.kind === "text" ? pushText(out, node.text) : out.push(node);
        index = end + 1;
        continue;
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
    if (bareStart(text, index) && (spans ??= scan()).urls.has(index)) {
      const { url, href } = bare(index);
      if (href) {
        out.push({ kind: "link", href, children: [{ kind: "text", text: url }] });
        index += url.length;
        continue;
      }
      if (url.length > URL_CHARS_MAX) {
        pushText(out, url);
        index += url.length;
        continue;
      }
    }
    pushText(out, char);
    index += 1;
  }
  return out;
}
