import type { Question, Refused } from "../../../../crates/sdk/ts/src/generated/questions.ts";
import type { Refusal } from "../../../../crates/sdk/ts/src/core.ts";
import { clean } from "../../../../crates/sdk/ts/src/page_kit.ts";
import type { Tone } from "../../../../crates/sdk/ts/src/ui.ts";

export const PICK_COMMENT_BYTES_MAX = 2048;
export const LONE_ANSWER_BYTES_MAX = 4096;
/** Why Answer is off, by what the question takes. */
export const WAITS = Object.freeze({
  single: "Pick one, or add a comment.",
  multi: "Pick at least one, or add a comment.",
  text: "Write your answer first.",
});
export const STALE_LINE = "This question changed. Review it again.";
export const EMPTY_LINE = `Pick an option or add a comment. A comment can be up to ${PICK_COMMENT_BYTES_MAX} bytes with a pick, ${LONE_ANSWER_BYTES_MAX} on its own.`;

const HIDDEN = /[^\P{Cc}\n]|\p{Cf}/gu;
const LONE = /\p{Cs}/gu;
const TITLE_CHARS_MAX = 60;

/** Question, context and answer text made safe to draw, whole and with its line breaks.
 * Input: the value. Output: the value with other controls and direction marks as spaces. */
export function prose(value: string): string {
  return value.replace(HIDDEN, " ");
}

/** Who asked, in plain words. Input: the asker's name from the engine. Output: the label. */
export function askerLabel(asker: string): string {
  const [kind, ...rest] = asker.split(":");
  const tail = rest.join(":");
  if (kind === "master") return "Master";
  if (kind === "agent" && tail !== "") return clean(`Agent ${tail}`);
  if (kind === "terminal" && tail !== "") return clean(`Asked in the terminal of agent ${tail}`);
  if (kind === "engine") {
    if (tail === "mapping") return "Project mapping";
    if (tail === "planning") return "Roadmap planning";
    if (tail.startsWith("research:")) return clean(`Research: ${tail.slice("research:".length).replaceAll("_", " ")}`);
    if (tail.startsWith("landing:")) return "Landing changes";
    if (tail.startsWith("github-rule:")) return clean(`GitHub rule proposal ${tail.slice("github-rule:".length)}`);
  }
  return clean(asker);
}

/** A question's title: for an agent's, the first line of the task the host recorded for it,
 * cleaned and cut short, else who asked. Input: the question. Output: the title. */
export function askerTitle(question: Question): string {
  const [line = ""] = question.asker.startsWith("agent:") ? question.asker_task.trimStart().split("\n", 1) : [];
  const points = [...clean(line.replace(LONE, " ")).trim()];
  if (points.length === 0) return askerLabel(question.asker);
  return points.length > TITLE_CHARS_MAX ? `${points.slice(0, TITLE_CHARS_MAX - 1).join("").trimEnd()}…` : points.join("");
}

/** The status word and tone of a question's chip. Input: the question. Output: the chip. */
export function statusChip(question: Question): { readonly word: string; readonly tone: Tone } {
  if (question.status !== "pending") {
    if (question.closed_by === "asker") return { word: "Withdrawn by the agent", tone: "muted" };
    if (question.closed_by === "replaced") return { word: "Asked again as a choice", tone: "muted" };
    if (question.closed_by === "run_ended") return { word: "Its run ended", tone: "muted" };
  }
  if (question.status === "pending") return { word: "Waiting for you", tone: "warning" };
  if (question.status === "answered") return { word: "Answered", tone: "success" };
  if (question.status === "answered_in_terminal") return { word: "Answered in the terminal", tone: "success" };
  return { word: "Dismissed", tone: "muted" };
}

/** How long ago something happened. Inputs: the time and now, in milliseconds. Output: the
 * words. */
export function ago(at: number, now: number): string {
  const elapsed = now - at;
  const whole = (unit: number): number => Math.floor(elapsed / unit);
  const days = whole(86_400_000);
  if (days > 1) return `${days} days ago`;
  if (days === 1) return "Yesterday";
  if (whole(3_600_000) > 0) return `${whole(3_600_000)} h ago`;
  return whole(60_000) > 0 ? `${whole(60_000)} min ago` : "Just now";
}

/** What the owner is told after settling a question, by who asked. Inputs: what the owner did
 * and the asker. Output: the line. */
export function settledNote(kind: "answered" | "dismissed", asker: string): string {
  const source = asker.split(":", 1)[0];
  const asked = {
    answered: "Answered. The agent that asked gets your answer once.",
    dismissed: "Dismissed. The agent that asked is told once.",
  };
  if (source === "engine") {
    return {
      answered: "Answered. The project's master gets your answer once, if its conversation has room.",
      dismissed: "Dismissed. The project's master is told once, if its conversation has room.",
    }[kind];
  }
  if (source === "terminal") {
    return { ...asked, dismissed: "Dismissed. Nothing is sent to the agent's terminal." }[kind];
  }
  return asked[kind];
}

const REFUSALS: Readonly<Record<string, string>> = {
  questions_stale: STALE_LINE,
  questions_not_found: "This question is no longer there. The list shows what is left.",
  questions_answer_invalid: EMPTY_LINE,
  questions_option_invalid: "That option isn't on this question. Review it again.",
  questions_text_invalid: "The answer has hidden characters CrazyAgent can't keep. Remove them, then answer again.",
  questions_project_missing: "This project is no longer in CrazyAgent.",
  questions_unavailable: "Questions aren't ready in this engine yet.",
  questions_outcome_unknown: "CrazyAgent couldn't confirm what happened. Check the list before you try again.",
  questions_in_terminal: "This question was asked in an agent's terminal. Answer it there.",
  questions_delivery_full: "The master's conversation is full right now. Try again after it reads its messages.",
  questions_bulk_invalid: "Dismiss between 1 and 50 waiting questions at once.",
  confirm_refused: "Nothing was sent.",
};

/** The words for a refused call. Input: the refusal code. Output: the line. */
export function refusalLine(code: string): string {
  return Object.hasOwn(REFUSALS, code) ? REFUSALS[code]! : clean(`The engine couldn't take this request (${code}).`);
}

/** A refusal's code, or its kind when it has none. Input: the refusal. Output: the code. */
export function codeOf(refusal: Refusal): string {
  return "code" in refusal ? refusal.code : refusal.kind;
}

/** What the owner reads after "Dismiss all". Inputs: the settled and stale counts and the
 * refused questions. Output: the line. */
export function bulkDismissedLine(settled: number, stale: number, refused: readonly Refused[]): string {
  const parts = [`Dismissed ${settled} ${settled === 1 ? "question" : "questions"}.`];
  if (stale > 0) parts.push(`${stale} changed since you read them. Review them again.`);
  if (refused.length > 0) parts.push(`${refused.length} could not be dismissed: ${refusalLine(refused[0]!.code)}`);
  return parts.join(" ");
}
