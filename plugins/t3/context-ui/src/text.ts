import type { Refusal } from "../../../../crates/sdk/ts/src/core.ts";

/** The most bytes one field, one page text and one saved chunk hold. */
export const PART_BYTES_MAX = 8_192;

/** The most bytes of one instruction text, as the context plugin bounds it. */
export const TEXT_BYTES_MAX = 65_536;

/** Whether a page refuses a code point: a control other than the line feed, or a mark that
 * reorders text. */
function refused(point: number): boolean {
  return (point < 0x20 && point !== 0x0a) || (point >= 0x7f && point <= 0x9f) || point === 0x061c
    || point === 0x200e || point === 0x200f || (point >= 0x202a && point <= 0x202e)
    || (point >= 0x2066 && point <= 0x2069);
}

/** A saved text as a page may draw it, its lines kept: CRLF becomes a line feed, a tab four
 * spaces and every other control or direction mark a space. Input: the text. Output: it. */
export function shown(value: string): string {
  let out = "";
  for (const char of value.replace(/\r\n/gu, "\n").replace(/\t/gu, "    ")) {
    out += refused(char.codePointAt(0) ?? 0) ? " " : char;
  }
  return out;
}

function width(point: number): number {
  if (point < 0x80) return 1;
  if (point < 0x800) return 2;
  return point < 0x10000 ? 3 : 4;
}

/** The UTF-8 bytes of a text. Input: the text. Output: the count. */
export function bytes(value: string): number {
  let count = 0;
  for (const char of value) count += width(char.codePointAt(0) ?? 0);
  return count;
}

/** A count of bytes in words. Input: the count. Output: the words. */
export function size(count: number): string {
  return count < 1_024 ? `${count} bytes` : `${Math.round(count / 1_024)} KB`;
}

/** A text in parts of at most `PART_BYTES_MAX` bytes that join back to it, cut after a line
 * feed where one fits and never inside a character. Input: the text. Output: the parts, none
 * for an empty text. */
export function parts(value: string): string[] {
  const found: string[] = [];
  let open = "";
  let size = 0;
  for (const line of value.split(/(?<=\n)/u)) {
    const length = bytes(line);
    if (size + length > PART_BYTES_MAX && open !== "") {
      found.push(open);
      open = "";
      size = 0;
    }
    if (length <= PART_BYTES_MAX) {
      open += line;
      size += length;
      continue;
    }
    for (const char of line) {
      const step = bytes(char);
      if (size + step > PART_BYTES_MAX) {
        found.push(open);
        open = "";
        size = 0;
      }
      open += char;
      size += step;
    }
  }
  if (open !== "") found.push(open);
  return found;
}

const WORDS: Readonly<Record<string, string>> = {
  process_text_too_large: "This is too long. Instructions can be up to 64 KB.",
  process_text_invalid: "This text holds a character that cannot be saved.",
  context_item_id: "Use a name of at most 57 bytes with no slash.",
  context_item_missing: "It is no longer there.",
  context_items_full: "This project has as many context items as it can hold.",
  project_unknown: "This project is not in your projects folder.",
  project_folder_missing: "This project's folder is gone.",
  process_import_outside: "It links to a file outside the project.",
  process_import_unsafe: "It is not a plain file of yours.",
  process_import_unreadable: "It could not be read.",
};

/** What a page says for a refused call. Inputs: what was tried and the refusal. Output: the
 * words. */
export function failure(tried: string, refusal: Refusal): string {
  const code = "code" in refusal ? refusal.code : refusal.kind;
  return `${tried} ${words(code)}`;
}

/** What a page says for a code. Input: the code. Output: the words. */
export function words(code: string): string {
  return WORDS[code] ?? `The app answered ${code}.`;
}
