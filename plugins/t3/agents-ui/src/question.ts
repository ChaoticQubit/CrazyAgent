import type { Host } from "../../../../crates/sdk/ts/src/core.ts";
import { list } from "../../../../crates/sdk/ts/src/generated/questions.ts";
import { actionable, button, el, row, text } from "../../../../crates/sdk/ts/src/page_kit.ts";
import type { Tree } from "../../../../crates/sdk/ts/src/page_kit.ts";
import { press } from "../../questions-ui/src/answer.ts";
import { card, enter, fromTerminal, KINDS, remember, view } from "../../questions-ui/src/list.ts";

export const QUESTION_KINDS = KINDS;

const VERBS = new Set(["answer", "dismiss", "suggest", "comment"]);

/** The project's oldest question that can be answered here, as a card, with what became of
 * the last answer and how many more wait. Inputs: the bound host and the project. Output: the
 * trees, none without a question or a readable list. */
export async function waitingQuestion(host: Host, project: string): Promise<Tree[]> {
  enter(project);
  const read = await list(host, project, null);
  const note = view.note === "" ? [] : [el({ kind: "notice", text: view.note, tone: "accent" })];
  if (!read.ok) return note;
  const waiting = read.value.items.filter((item) => item.status === "pending" && !fromTerminal(item));
  const oldest = waiting[0];
  if (oldest === undefined) return note;
  remember([oldest]);
  const more = waiting.length - 1;
  return [
    ...note,
    card(oldest, Date.now()),
    ...(more > 0 && actionable(project)
      ? [row(text(`${more} more ${more === 1 ? "question waits" : "questions wait"}.`, "muted"),
        button("See all", `go:project:questions:${project}`, [], { look: "quiet" }))]
      : []),
  ];
}

/** Runs a press on the question's card; any other press forgets what was said about the last
 * one. Inputs: the bound host and the action. Output: whether it was the card's. */
export async function pressQuestion(
  host: Host, action: { readonly id: string; readonly inputs?: Readonly<Record<string, string>> },
): Promise<boolean> {
  if (!VERBS.has(action.id.split(":")[0]!)) {
    view.note = "";
    return false;
  }
  await press(host, action.id, action.inputs ?? {});
  return true;
}
