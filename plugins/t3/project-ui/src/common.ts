import type { Host, Refusal } from "../../../../crates/sdk/ts/src/core.ts";
import { list } from "../../../../crates/sdk/ts/src/generated/projects.ts";
import type { ProjectPlatform } from "../../../../crates/sdk/ts/src/generated/projects.ts";
import { button, clean, el } from "../../../../crates/sdk/ts/src/page_kit.ts";
import type { Tree } from "../../../../crates/sdk/ts/src/page_kit.ts";

const NAME_PAGE = 32;
const NAME_PAGES = 16;
const HIDDEN = /(?![\n\t])[\p{Cc}\p{Cf}]/gu;

export const PLATFORMS: readonly { readonly value: ProjectPlatform; readonly label: string }[] = [
  { value: "website", label: "Website" },
  { value: "mobile_app", label: "Mobile app" },
  { value: "desktop_app", label: "Desktop app" },
  { value: "cli", label: "CLI" },
  { value: "api_backend", label: "API or backend" },
  { value: "other", label: "Other" },
];

/** A project's name, looked for in at most sixteen pages of the project list. Inputs: the host
 * and the project id. Output: the name, or null when the list does not hold it. */
export async function projectName(host: Host, project: string): Promise<string | null> {
  let after: string | null = null;
  for (let page = 0; page < NAME_PAGES; page += 1) {
    const listed = await list(host, after, NAME_PAGE);
    if (!listed.ok) return null;
    const found = listed.value.items.find((item) => item.id === project);
    if (found !== undefined) return found.name;
    const last = listed.value.items.at(-1);
    if (!listed.value.more || last === undefined) return null;
    after = last.id;
  }
  return null;
}

/** Longer text made safe to draw: controls and direction marks become spaces, line ends and
 * tabs stay. Input: the text. Output: the text, at its full length. */
export function prose(value: string): string {
  return value.replace(/\r\n?/gu, "\n").replace(HIDDEN, " ");
}

/** The code a refusal carries, or its kind when it has none. Input: the refusal. Output: the
 * word. */
export function codeOf(refusal: Refusal): string {
  return refusal.kind === "rejected" || refusal.kind === "failed" ? refusal.code : refusal.kind;
}

/** What stands for a part whose read was refused, with another try. Inputs: what was read and
 * the refusal. Output: the trees. */
export function unread(what: string, refusal: Refusal): Tree[] {
  return [el({ kind: "load_error", text: `Couldn't load ${what}. (${clean(codeOf(refusal))})` }), button("Try again", "retry")];
}

/** UTF-8 bytes of a text, without a TextEncoder, which a plugin host need not have. Input:
 * the text, a lone surrogate read as U+FFFD. Output: the bytes. */
export function utf8(value: string): Uint8Array {
  const encoded = encodeURIComponent(value.replace(/\p{Surrogate}/gu, String.fromCharCode(0xfffd)));
  const bytes: number[] = [];
  for (let at = 0; at < encoded.length; at += 1) {
    if (encoded[at] === "%") {
      bytes.push(Number.parseInt(encoded.slice(at + 1, at + 3), 16));
      at += 2;
    } else {
      bytes.push(encoded.charCodeAt(at));
    }
  }
  return Uint8Array.from(bytes);
}

/** The text of UTF-8 bytes, without a TextDecoder. Input: bytes the projects plugin holds,
 * which it keeps valid. Output: the text. */
export function fromUtf8(bytes: Uint8Array): string {
  return decodeURIComponent(Array.from(bytes, (byte) => `%${byte.toString(16).padStart(2, "0")}`).join(""));
}
