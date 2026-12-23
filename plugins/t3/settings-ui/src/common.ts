import type { Refusal } from "../../../../crates/sdk/ts/src/core.ts";
import { button, clean, el, heading, stack, text } from "../../../../crates/sdk/ts/src/page_kit.ts";
import type { Tree } from "../../../../crates/sdk/ts/src/page_kit.ts";

/** What the last act left to say on a page: a saved line, or a problem. */
export type Note = { readonly tone: "success" | "danger"; readonly text: string } | null;

/** The code a refusal carries, else its kind. Input: the refusal. Output: the code. */
export function codeOf(refusal: Refusal): string {
  return "code" in refusal ? refusal.code : refusal.kind;
}

/** A problem line for a refused write. Inputs: what was not done, the refusal and the codes
 * that have their own sentence. Output: the note. */
export function failed(what: string, refusal: Refusal, sentences: Readonly<Record<string, string>> = {}): Note {
  const code = codeOf(refusal);
  return { tone: "danger", text: Object.hasOwn(sentences, code) ? sentences[code]! : clean(`${what} (${code})`) };
}

/** The title block of a Settings page. Inputs: the title and the line under it. */
export const top = (title: string, line: string): Tree => stack(heading(title), text(line, "muted"));

/** The note as a notice, or nothing. */
export const noted = (note: Note): Tree[] => (note === null ? [] : [el({ kind: "notice", text: note.text, tone: note.tone })]);

/** A page whose read was refused, with the retry. Input: the sentence. */
export const unread = (sentence: string): Tree =>
  stack(el({ kind: "load_error", text: sentence }), button("Try again", "retry"));
