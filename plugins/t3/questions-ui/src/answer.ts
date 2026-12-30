import type { Host } from "../../../../crates/sdk/ts/src/core.ts";
import { answer, dismiss, dismissMany } from "../../../../crates/sdk/ts/src/generated/questions.ts";
import type { Settlement } from "../../../../crates/sdk/ts/src/generated/questions.ts";
import type { Result } from "../../../../crates/sdk/ts/src/core.ts";
import { utf8Bytes } from "../../../../crates/sdk/ts/src/ui_shape.ts";
import { view } from "./list.ts";
import { EMPTY_LINE, LONE_ANSWER_BYTES_MAX, PICK_COMMENT_BYTES_MAX, STALE_LINE, bulkDismissedLine, codeOf, refusalLine, settledNote } from "./words.ts";

type Inputs = Readonly<Record<string, string>>;

/** The picked positions and the comment an Answer press carries: the one choice of a group, or
 * every switch that is on. Inputs: the question's input key and the values. Output: the picks in
 * option order and the trimmed comment. */
function choice(key: string, inputs: Inputs): { readonly picks: number[]; readonly comment: string | null } {
  const group = `pick-${key}`;
  const chosen = inputs[group] ?? "";
  const on = Object.entries(inputs)
    .filter(([id, value]) => id.startsWith(`${group}-`) && value === "true")
    .map(([id]) => id.slice(group.length + 1));
  const picks = [...(chosen === "" ? [] : [chosen]), ...on]
    .map((option) => Number(option.split("-")[0]))
    .sort((left, right) => left - right);
  const words = (inputs[`note-${key}`] ?? "").trim();
  return { picks, comment: words === "" ? null : words };
}

function settle(result: Result<Settlement>, kind: "answered" | "dismissed", id: string): void {
  if (!result.ok) view.note = refusalLine(codeOf(result.refusal));
  else if (result.value === "stale") view.note = STALE_LINE;
  else view.note = settledNote(kind, view.askers.get(id) ?? "");
}

async function answerOne(host: Host, id: string, version: string, inputs: Inputs): Promise<void> {
  const { picks, comment } = choice(`${id}.${version}`, inputs);
  const bytesMax = picks.length > 0 ? PICK_COMMENT_BYTES_MAX : LONE_ANSWER_BYTES_MAX;
  if (picks.length === 0 && comment === null) view.note = EMPTY_LINE;
  else if (comment !== null && utf8Bytes(comment) > bytesMax) view.note = `Write at most ${bytesMax} bytes.`;
  else {
    settle(await answer(host, BigInt(id), BigInt(version), picks, comment), "answered", id);
    view.after = null;
  }
}

async function dismissAll(host: Host): Promise<void> {
  if (view.waiting.length === 0) return;
  const result = await dismissMany(host, view.waiting);
  view.note = result.ok
    ? bulkDismissedLine(result.value.settled.length, result.value.stale.length, result.value.refused)
    : refusalLine(codeOf(result.refusal));
  view.after = null;
}

/** Runs one press on the questions page. Inputs: the bound host, the action id and the named
 * inputs' values. Output: none; the next render shows the note. */
export async function press(host: Host, id: string, inputs: Inputs): Promise<void> {
  view.note = "";
  const [verb, first, second] = id.split(":");
  if (verb === "newest") view.after = null;
  else if (verb === "older" && first !== undefined) view.after = BigInt(first);
  else if (verb === "suggest" && first !== undefined) view.suggested.add(first);
  else if (verb === "comment" && first !== undefined) {
    if (!view.commenting.delete(first)) view.commenting.add(first);
  }
  else if (verb === "answer" && first !== undefined && second !== undefined) await answerOne(host, first, second, inputs);
  else if (verb === "dismiss" && first !== undefined && second !== undefined) {
    settle(await dismiss(host, BigInt(first), BigInt(second)), "dismissed", first);
    view.after = null;
  } else if (verb === "dismiss-all") await dismissAll(host);
}
