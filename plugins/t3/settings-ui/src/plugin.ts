import type { Host } from "../../../../crates/sdk/ts/src/core.ts";
import { reply } from "../../../../crates/sdk/ts/src/page_kit.ts";
import type { RenderInput, RenderReply } from "../../../../crates/sdk/ts/src/ui.ts";
import { draw as drawQuitting, forget as forgetQuitting, save as saveQuitting } from "./quitting.ts";

/** Draws the Settings page the placement names. Inputs: the bound host and the render input.
 * Output: the reply. */
export async function render(host: Host, _input: RenderInput): Promise<RenderReply> {
  return reply(await drawQuitting(host));
}

/** Runs a page's write; "retry" changes nothing and the redraw reads again. Inputs: the bound
 * host and the action. Output: none. */
export async function act(host: Host, action: { readonly id: string; readonly inputs: Readonly<Record<string, string>> }): Promise<void> {
  if (action.id === "quit:save") await saveQuitting(host, action.inputs);
  else if (action.id === "retry") forgetQuitting();
}
