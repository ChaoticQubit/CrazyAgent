import type { Host } from "../../../../crates/sdk/ts/src/core.ts";
import type { RenderInput, RenderReply } from "../../../../crates/sdk/ts/src/ui.ts";
import { reply } from "../../../../crates/sdk/ts/src/page_kit.ts";
import { TICK } from "../../../../crates/sdk/ts/src/tick.ts";
import { accountsAct, accountsPage } from "./accounts.ts";
import { poolsAct, poolsPage } from "./pools.ts";
import { forgetWait, waitsOnSignIn } from "./sign_in.ts";

const KINDS = ["model.ModelChanged"];

let page = "accounts";

/** Draws Settings' Pools page for the page "pools", else Accounts. Inputs: the bound host and
 * the render input. Output: the reply. */
export async function render(host: Host, input: RenderInput): Promise<RenderReply> {
  page = input.page;
  forgetWait();
  const tree = page === "pools" ? await poolsPage(host) : await accountsPage(host);
  return reply(tree, waitsOnSignIn() ? [...KINDS, TICK] : KINDS);
}

/** Runs one press. Inputs: the bound host and the action with its input values. Output: none. */
export async function act(
  host: Host,
  action: { readonly id: string; readonly inputs: { readonly [id: string]: string } },
): Promise<void> {
  await (page === "pools" ? poolsAct : accountsAct)(host, action.id, action.inputs);
}
