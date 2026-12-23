import type { Host } from "../../../../crates/sdk/ts/src/core.ts";
import type { RenderInput, RenderReply } from "../../../../crates/sdk/ts/src/ui.ts";
import { el, heading, reply, stack, text } from "../../../../crates/sdk/ts/src/page_kit.ts";
import type { Tree } from "../../../../crates/sdk/ts/src/page_kit.ts";
import { act as contextAct, context } from "./context.ts";
import { edit, editor } from "./editor.ts";

let page = "";

async function drawn(host: Host, input: RenderInput): Promise<Tree> {
  if (input.page === "settings") {
    return stack(
      heading("Process"),
      text("Instructions every master and sub-agent gets, in every project. A project's own instructions come after these.", "muted"),
      await editor(host, null),
    );
  }
  if (input.target.kind !== "project") return el({ kind: "empty", text: "Open a project to see this." });
  if (input.page === "context") return context(host, input.target.id);
  return stack(heading("Instructions"), await editor(host, input.target.id));
}

/** Draws a project's Context tab, its Process tab or Settings > Process. Inputs: the bound
 * host and the render input. Output: the reply. */
export async function render(host: Host, input: RenderInput): Promise<RenderReply> {
  page = input.page;
  return reply(await drawn(host, input));
}

/** Runs one action of the page last drawn. Inputs: the bound host and the action. Output:
 * none. */
export async function act(host: Host, action: { readonly id: string; readonly inputs?: Readonly<Record<string, string>> }): Promise<void> {
  const inputs = action.inputs ?? {};
  if (page === "context") await contextAct(host, action.id, inputs);
  else await edit(host, action.id, inputs);
}
