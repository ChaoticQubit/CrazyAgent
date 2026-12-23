import type { Host } from "../../../../crates/sdk/ts/src/core.ts";
import type { RenderInput, RenderReply } from "../../../../crates/sdk/ts/src/ui.ts";
import { reply } from "../../../../crates/sdk/ts/src/page_kit.ts";
import { accountsAct, accountsPage } from "./accounts.ts";

/** Draws Settings' Accounts page. Inputs: the bound host and the render input. Output: the
 * reply. */
export async function render(host: Host, _input: RenderInput): Promise<RenderReply> {
  return reply(await accountsPage(host));
}

/** Runs one press. Inputs: the bound host and the action with its input values. Output: none. */
export async function act(
  host: Host,
  action: { readonly id: string; readonly inputs: { readonly [id: string]: string } },
): Promise<void> {
  await accountsAct(host, action.id, action.inputs);
}
