export const URL_CHARS_MAX = 2048;
const URL_PIECE = /\[[0-9a-f:.]+\](?::\d+)?|[\p{L}\p{N}](?:(?:[^\s\p{P}\p{S}]|[.:/?#%_~+=&。-])*[\p{L}\p{N}])?/giu;
const URL_AUTHORITY = /^(?:[a-z][a-z\d+.-]*:\/\/)?(\[[^\]]*\]|[^:/?#]*)(:\d+)?/iu;
const SCHEME_AUTHORITY = /(?:[a-z\d+-]{0,31}?((?:https?|wss?|ftp):[/\\]*)|[a-z\d+-]{0,31}?(file:[/\\]{2})|(?![a-z\d+.-]{0,31}(?:https?|wss?|ftp|file):)[a-z][a-z\d+.-]{0,31}:\/\/)([^\s/\\?#]*)/giu;
const URL_TAIL = /[^\s<>"`]*/uy;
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

/** Names the target host when a link's NFKC text names another: each scheme authority as the URL
 * parser reads it (http, https, ws, wss, ftp past any / or \ run; file past two; a dotted host glued
 * before the scheme counts too), user names before an @, the host after the last @, then URL-shaped
 * pieces outside schemes and outside a special URL's rest when its host is the target's. A special URL
 * whose host has no letter or digit or whose authority, less closing punctuation that ends the text,
 * is refused, or over SHOWN_HOSTS_MAX hosts, asks. */
export function linkTargetHost(text: string, href: string): string | null {
  const target = urlHost(href);
  if (target === null) return null;
  const bare = (host: string) => {
    const plain = host.startsWith("www.") ? host.slice(4) : host;
    let end = plain.length;
    while (end > 0 && plain[end - 1] === ".") end -= 1;
    return plain.slice(0, end);
  };
  let named = 0;
  const shown = text.normalize("NFKC");
  const differs = (piece: string, after: number, scheme: boolean) => {
    const [whole, written, port] = URL_AUTHORITY.exec(piece) ?? ["", "", undefined];
    const atEnd = !written.startsWith("[") && isSpace(shown[after]);
    let end = written.length;
    while (end > 0 && (".。".includes(written[end - 1]) || (atEnd && HOST_TAIL.test(written[end - 1])))) end -= 1;
    const host = written.slice(0, end);
    if (!namesHost(host, scheme || whole.includes("://"), port !== undefined)) return false;
    named += 1;
    const seen = urlHost(`https://${host}${port ?? ""}`);
    return named > SHOWN_HOSTS_MAX || seen === null || bare(seen) !== bare(target);
  };
  const spans: number[] = [];
  let tail = 0;
  let last = 0;
  for (const match of shown.matchAll(SCHEME_AUTHORITY)) {
    const authority = match[3];
    const scheme = match[1] ?? match[2];
    let end = match.index + match[0].length;
    let after = end - authority.length;
    let start = match.index;
    if (scheme !== undefined) {
      const name = after - scheme.length;
      while (start > last && /[\p{L}\p{N}.-]/u.test(shown[start - 1])) start -= 1;
      let from = start;
      let to = name;
      if (!namesHost(shown.slice(start, name), false, false)) {
        while (from < to && ".-".includes(shown[from])) from += 1;
        while (to > from && ".-".includes(shown[to - 1])) to -= 1;
      }
      const host = shown.slice(from, to);
      if (host.includes(".") && differs(host, name, false)) return target;
    }
    for (const part of authority.split("@")) {
      after += part.length;
      if (differs(part, after, true)) return target;
      after += 1;
    }
    let read = authority.length;
    if (isSpace(shown[match.index + match[0].length])) {
      while (read > 0 && HOST_TAIL.test(authority[read - 1])) read -= 1;
    }
    const written = authority.slice(0, read);
    const parsed = scheme === undefined ? null : urlHost(`https://${written}/`);
    if (match[1] !== undefined && parsed === null && written.replaceAll("@", "") !== "") return target;
    if (parsed !== null && !/[\p{L}\p{N}]/u.test(parsed)) return target;
    if (match[1] !== undefined && parsed !== null && bare(parsed) === bare(target)) {
      if (end > tail) {
        URL_TAIL.lastIndex = end;
        tail = end + URL_TAIL.exec(shown)![0].length;
      }
      end = tail;
    }
    spans.push(start, match.index + match[0].indexOf(":"), end);
    last = match.index + match[0].length;
  }
  let span = 0;
  for (const match of shown.matchAll(URL_PIECE)) {
    while (span < spans.length && spans[span + 2] <= match.index) span += 3;
    if (span < spans.length && spans[span] <= match.index && match.index + match[0].length > spans[span + 1]) continue;
    if (differs(match[0], match.index + match[0].length, false)) return target;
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

const isSpace = (value: string | undefined) => value === undefined || /\s/u.test(value);
