export const URL_CHARS_MAX = 2048;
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

const isSpace = (value: string | undefined) => value === undefined || /\s/u.test(value);
