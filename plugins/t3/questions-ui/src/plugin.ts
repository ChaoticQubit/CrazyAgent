import type { Host } from "../../../../crates/sdk/ts/src/core.ts";
import { reply, stack, text } from "../../../../crates/sdk/ts/src/page_kit.ts";
import type { RenderInput, RenderReply } from "../../../../crates/sdk/ts/src/ui.ts";
import { press } from "./answer.ts";
import { questions } from "./list.ts";

const KINDS = ["questions.QuestionAsked", "questions.QuestionSettled"];

/** Draws the Questions page of the project in the route. Inputs: the bound host and the render
 * input. Output: the reply. */
export async function render(host: Host, input: RenderInput): Promise<RenderReply> {
  if (input.target.kind !== "project") return reply(stack(text("Open a project to see its questions.", "muted")), KINDS);
  return questions(host, input.target.id);
}

/** Answers, dismisses or turns the pages. Inputs: the bound host and the action with its
 * named inputs. Output: none. */
export async function act(host: Host, action: { readonly id: string; readonly inputs?: Readonly<Record<string, string>> }): Promise<void> {
  await press(host, action.id, action.inputs ?? {});
}
