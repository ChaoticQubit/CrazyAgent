import { utf8Bytes } from "../../../../crates/sdk/ts/src/ui_shape.ts";
import { button, el, row, text } from "../../../../crates/sdk/ts/src/page_kit.ts";
import type { Tree } from "../../../../crates/sdk/ts/src/page_kit.ts";

/** The most bytes of a commit message the host takes. */
const MESSAGE_BYTES_MAX = 4_096;
/** The most bytes of the first task line a proposed message quotes. */
const SUBJECT_BYTES_MAX = 72;
/** The most bytes of text a field takes. */
const FIELD_BYTES_MAX = 8_192;
type Ranges = readonly (readonly [number, number])[];
/** The characters the owner cannot see: the set the host refuses. */
const HIDDEN: Ranges = [
  [0x0, 0x8], [0xb, 0x1f], [0x7f, 0x9f], [0xad, 0xad], [0x34f, 0x34f], [0x61c, 0x61c], [0x115f, 0x1160],
  [0x17b4, 0x17b5], [0x180b, 0x180f], [0x200b, 0x200f], [0x2028, 0x202e], [0x2060, 0x206f], [0x3164, 0x3164],
  [0xfe00, 0xfe0f], [0xfeff, 0xfeff], [0xffa0, 0xffa0], [0xfff0, 0xfffb], [0x1bca0, 0x1bca3], [0x1d173, 0x1d17a],
  [0xe0000, 0xe0fff],
];
/** The characters one emoji selector or joiner may stand beside. */
const EMOJI: Ranges = [
  [0xa9, 0xa9], [0xae, 0xae], [0x203c, 0x203c], [0x2049, 0x2049], [0x2122, 0x2122], [0x2139, 0x2139],
  [0x2194, 0x21aa], [0x231a, 0x23ff], [0x24c2, 0x24c2], [0x25aa, 0x27bf], [0x2934, 0x2935], [0x2b05, 0x2b55],
  [0x3030, 0x3030], [0x303d, 0x303d], [0x3297, 0x3297], [0x3299, 0x3299], [0x1f000, 0x1faff],
];
const SELECTORS: Ranges = [[0xfe00, 0xfe0f]];
const SELECTOR_TEXT = 0xfe0e;
const SELECTOR_EMOJI = 0xfe0f;
const JOINER = 0x200d;

const code = (point: string | undefined): number => point?.codePointAt(0) ?? -1;

const within = (point: string | undefined, ranges: Ranges): boolean =>
  ranges.some(([from, to]) => code(point) >= from && code(point) <= to);

export const INVALID = "Write a commit message of up to 4096 bytes that has no hidden characters and does not start with a dash.";
export const MOVED = "The agent's files changed since you read them, so nothing was accepted. Read the new changes, then accept.";

/** The Accept dialog of one change set: whether it is open, what its field opened with, what
 * the owner last typed there and why it was not accepted. `altered` says the proposed
 * message was changed so it can be read. */
export type Draft = {
  id: string; open: boolean; turn: number; seed: string; typed: string; altered: boolean; problem: string; why: string;
};

export const none = (turn = 0): Draft => ({ id: "", open: false, turn, seed: "", typed: "", altered: false, problem: "", why: "" });

export const fieldId = (draft: Draft): string => `message.turn${draft.turn}`;

/** Whether the character at `at` is one the owner cannot see. One emoji selector or joiner
 * inside an emoji is not. */
function hiddenAt(points: readonly string[], at: number): boolean {
  if (!within(points[at], HIDDEN)) return false;
  const point = code(points[at]);
  const before = points[at - 1];
  const after = points[at + 1];
  if (point === SELECTOR_TEXT || point === SELECTOR_EMOJI) return !(within(before, EMOJI) && !within(after, SELECTORS));
  if (point !== JOINER) return true;
  const base = code(before) === SELECTOR_EMOJI ? points[at - 2] : before;
  return !(within(base, EMOJI) && within(after, EMOJI));
}

/** The text with each tab as `tab` and each hidden character as `mark` of it. */
function drawable(value: string, tab: string, mark: (point: string) => string): string {
  const points = [...value];
  return points.map((point, at) => point === "\t" ? tab : hiddenAt(points, at) ? mark(point) : point).join("");
}

/** Whether the host commits this message as typed. */
export function mayCommit(message: string): boolean {
  const points = [...message];
  return message.trim() !== "" && utf8Bytes(message) <= MESSAGE_BYTES_MAX && !message.startsWith("-")
    && !points.some((_, at) => hiddenAt(points, at));
}

function proposed(task: string): { text: string; altered: boolean } {
  const [first = ""] = task.trim().split(/\r?\n/u);
  let kept = "";
  for (const point of first) {
    if (utf8Bytes(kept + point) > SUBJECT_BYTES_MAX) break;
    kept += point;
  }
  const shown = drawable(kept, " ", () => "�");
  return { text: `agent: ${shown}`, altered: shown !== kept };
}

/** What the owner typed, as a field can hold it: a hidden character is shown as its escape,
 * and the text is cut to what a field takes. */
function held(typed: string): string {
  let kept = "";
  let size = 0;
  for (const point of drawable(typed, "    ", (mark) => `[U+${code(mark).toString(16).toUpperCase()}]`)) {
    size += utf8Bytes(point);
    if (size > FIELD_BYTES_MAX) break;
    kept += point;
  }
  return kept;
}

/** Opens the dialog on a set, with what was last typed for it, else the proposed message.
 * Inputs: the dialog so far, the set and its task. Output: the dialog. */
export function opened(draft: Draft, id: string, task: string): Draft {
  const typed = draft.id === id ? draft.typed : "";
  const first = typed === "" ? proposed(task) : { text: held(typed), altered: false };
  return { id, open: true, turn: draft.turn + 1, seed: first.text, typed, altered: first.altered, problem: "", why: "" };
}

/** The dialog that edits the commit message. Its field keeps one value while it is open, so
 * what is typed there outlasts every redraw. Inputs: the dialog and whether newer changes
 * are waiting. Output: the tree. */
export function dialog(draft: Draft, newer: boolean): Tree {
  const field = fieldId(draft);
  const problem = newer ? draft.why || MOVED : draft.problem;
  return el(
    { kind: "dialog", title: "Accept these changes?", close: `keep:${draft.id}` },
    ...(problem === "" ? [] : [el({ kind: "notice", text: problem, tone: "danger" })]),
    ...(draft.altered
      ? [text("The proposed message held characters you can't see. They are shown as �: check it before you accept.", "warning")]
      : []),
    el(
      { kind: "form", id: "accept", label: "Accept", submit: { id: `send:${draft.id}`, inputs: [field] } },
      el({ kind: "field", id: field, label: "Commit message", value: draft.seed, multiline: true, focus: true }),
    ),
    row(
      button("Keep reviewing", `keep:${draft.id}`, [field]),
      ...(newer ? [button("Show new changes", `review:${draft.id}`, [field])] : []),
    ),
  );
}
