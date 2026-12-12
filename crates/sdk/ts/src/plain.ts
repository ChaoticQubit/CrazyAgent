import type { DiffKind, DiffLine } from "./ui.ts";
import { invariant, utf8Bytes } from "./ui_shape.ts";

/** The most bytes one text value of a node may hold, as UTF-8. */
export const TEXT_BYTES_MAX = 8_192;

/** A direction control, which could reorder what the owner reads. */
export const BIDI_CONTROL = /[؜‎‏‪-‮⁦-⁩]/u;
/** A control a terminal could act on: C0 other than a line feed, DEL and C1. */
export const REFUSED_CONTROL = /[\u0000-\u0009\u000b-\u001f\u007f-\u009f]/u;

/** The columns between two tab stops in plainText. */
const TAB_COLUMNS = 4;

/** Whether a code point is a control or invisible character a reviewer cannot see, as the
 * Rust `hidden_char`: controls other than newline and tab, soft hyphen, zero-width, bidi,
 * separators, selectors, tags and other default-ignorable code points. Input: the code
 * point. Output: the answer. */
function hiddenChar(point: number): boolean {
  if (point <= 0x1f) return point !== 0x0a && point !== 0x09;
  return (point >= 0x7f && point <= 0x9f) || point === 0x00ad || point === 0x034f
    || point === 0x061c || point === 0x115f || point === 0x1160 || point === 0x17b4
    || point === 0x17b5 || (point >= 0x180b && point <= 0x180f)
    || (point >= 0x200b && point <= 0x200f) || (point >= 0x2028 && point <= 0x202e)
    || (point >= 0x2060 && point <= 0x206f) || point === 0x3164
    || (point >= 0xfe00 && point <= 0xfe0f) || point === 0xfeff || point === 0xffa0
    || (point >= 0xfff0 && point <= 0xfffb) || (point >= 0x1bca0 && point <= 0x1bca3)
    || (point >= 0x1d173 && point <= 0x1d17a) || (point >= 0xe0000 && point <= 0xe0fff);
}

/** Whether a code point can carry an emoji selector or join an emoji, as the Rust
 * `emoji_base`. Input: the code point. Output: the answer. */
function emojiBase(point: number | undefined): boolean {
  if (point === undefined) return false;
  return point === 0x00a9 || point === 0x00ae || point === 0x203c || point === 0x2049
    || point === 0x2122 || point === 0x2139 || (point >= 0x2194 && point <= 0x21aa)
    || (point >= 0x231a && point <= 0x23ff) || point === 0x24c2
    || (point >= 0x25aa && point <= 0x27bf) || point === 0x2934 || point === 0x2935
    || (point >= 0x2b05 && point <= 0x2b55) || point === 0x3030 || point === 0x303d
    || point === 0x3297 || point === 0x3299 || (point >= 0x1f000 && point <= 0x1faff);
}

/** Whether a selector or joiner at an index belongs to an emoji, as the Rust `emoji_part`.
 * Inputs: the code points and the index. Output: the answer. */
function emojiPart(points: readonly number[], at: number): boolean {
  const before = points[at - 1];
  const after = points[at + 1];
  const point = points[at];
  if (point === 0xfe0e || point === 0xfe0f) {
    return emojiBase(before) && !(after !== undefined && after >= 0xfe00 && after <= 0xfe0f);
  }
  if (point === 0x200d) {
    const base = before === 0xfe0f ? points[at - 2] : before;
    return emojiBase(base) && emojiBase(after);
  }
  return false;
}

/** The one escape every plugin text goes through before a client draws it, the same as the
 * Rust `plain_text`: each control other than a newline or tab, each direction control and each
 * lone surrogate becomes U+FFFD; every other hidden character is shown as `\uXXXX` or
 * `\u{XXXXX}`; then each tab becomes spaces to the next 4-column stop, counted in code points
 * since the last newline. Input: raw text. Output: text passing the text rule, bound aside. */
export function plainText(raw: string): string {
  const points = Array.from(raw, (character) => {
    if (character !== "\t" && (REFUSED_CONTROL.test(character) || BIDI_CONTROL.test(character))) {
      return 0xfffd;
    }
    const point = character.codePointAt(0) ?? 0xfffd;
    return point >= 0xd800 && point <= 0xdfff ? 0xfffd : point;
  });
  let visible = "";
  points.forEach((point, at) => {
    if (!hiddenChar(point) || emojiPart(points, at)) visible += String.fromCodePoint(point);
    else if (point > 0xffff) visible += `\\u{${point.toString(16)}}`;
    else visible += `\\u${point.toString(16).padStart(4, "0")}`;
  });
  let out = "";
  let column = 0;
  for (const character of visible) {
    if (character === "\n") {
      out += "\n";
      column = 0;
    } else if (character === "\t") {
      const spaces = TAB_COLUMNS - (column % TAB_COLUMNS);
      out += " ".repeat(spaces);
      column += spaces;
    } else {
      out += character;
      column += 1;
    }
  }
  invariant(!REFUSED_CONTROL.test(out) && !BIDI_CONTROL.test(out), "plain text passes the text rule");
  invariant(utf8Bytes(out) >= 0, "plain text holds no lone surrogate");
  return out;
}

/** Decodes UTF-8 bytes with each maximal invalid subpart as one U+FFFD and a leading byte
 * order mark kept, the same as the Rust `String::from_utf8_lossy`; plugin hosts need not have
 * a TextDecoder. Input: the bytes. Output: the text. */
function lossyUtf8(bytes: Uint8Array): string {
  const out: string[] = [];
  let at = 0;
  while (at < bytes.length) {
    const first = bytes[at];
    if (first < 0x80) {
      out.push(String.fromCharCode(first));
      at += 1;
      continue;
    }
    let need = 0;
    let point = 0;
    let lower = 0x80;
    let upper = 0xbf;
    if (first >= 0xc2 && first <= 0xdf) {
      need = 1;
      point = first & 0x1f;
    } else if (first >= 0xe0 && first <= 0xef) {
      need = 2;
      point = first & 0x0f;
      if (first === 0xe0) lower = 0xa0;
      if (first === 0xed) upper = 0x9f;
    } else if (first >= 0xf0 && first <= 0xf4) {
      need = 3;
      point = first & 0x07;
      if (first === 0xf0) lower = 0x90;
      if (first === 0xf4) upper = 0x8f;
    }
    let next = at + 1;
    let taken = 0;
    while (taken < need && next < bytes.length && bytes[next] >= lower && bytes[next] <= upper) {
      point = (point << 6) | (bytes[next] & 0x3f);
      lower = 0x80;
      upper = 0xbf;
      next += 1;
      taken += 1;
    }
    out.push(need > 0 && taken === need ? String.fromCodePoint(point) : "\ufffd");
    invariant(next > at, "each step consumes a byte");
    at = next;
  }
  return out.join("");
}

/** Builds one diff line from a patch line's raw bytes, as the Rust `diff_line`: invalid UTF-8
 * and each line feed become U+FFFD, then the text goes through plainText. Over TEXT_BYTES_MAX,
 * the line shows the longest run of whole input characters that fits, so no escape is split: a
 * binary search, then the 2 counts past it. Inputs: the kind, the bytes after the line's mark
 * and whether they were already cut. Output: the line, clipped when either cut happened. */
export function diffLine(kind: DiffKind, raw: Uint8Array, clipped: boolean): DiffLine {
  const decoded = lossyUtf8(raw);
  const characters = Array.from(decoded, (character) => (character === "\n" ? "\ufffd" : character));
  const shown = (count: number) => plainText(characters.slice(0, count).join(""));
  let low = characters.length;
  if (utf8Bytes(shown(low)) > TEXT_BYTES_MAX) {
    let high = low;
    low = 0;
    while (low + 1 < high) {
      const middle = low + Math.floor((high - low) / 2);
      if (utf8Bytes(shown(middle)) <= TEXT_BYTES_MAX) low = middle;
      else high = middle;
    }
    const past = [high + 2, high + 1].find((count) => count <= characters.length && utf8Bytes(shown(count)) <= TEXT_BYTES_MAX);
    if (past !== undefined) low = past;
  }
  const text = shown(low);
  invariant(utf8Bytes(text) <= TEXT_BYTES_MAX, "a diff line fits the text bound");
  invariant(!text.includes("\n") && !REFUSED_CONTROL.test(text) && !BIDI_CONTROL.test(text), "a diff line passes the diff rule");
  return { kind, text, clipped: clipped || low < characters.length };
}
