import type { Host } from "../../../../crates/sdk/ts/src/core.ts";
import type { RenderInput, RenderReply } from "../../../../crates/sdk/ts/src/ui.ts";
import { el, reply } from "../../../../crates/sdk/ts/src/page_kit.ts";
import { overviewAct, overviewPage } from "./overview.ts";

/** Draws one project page, "overview" for the Overview tab. Inputs: the bound host and the
 * render input, whose target names the project. Output: the reply. */
export async function render(host: Host, input: RenderInput): Promise<RenderReply> {
  if (input.target.kind !== "project") return reply(el({ kind: "empty", text: "Pick a project on Home." }));
  return reply(await overviewPage(host, input.target.id));
}

/** Carries out one action of the page last drawn. Inputs: the bound host and the action.
 * Output: none. */
export async function act(host: Host, action: { readonly id: string; readonly inputs: { readonly [key: string]: string } }): Promise<void> {
  await overviewAct(host, action.id, action.inputs ?? {});
}
