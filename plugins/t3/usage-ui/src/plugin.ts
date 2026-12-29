import type { Host } from "../../../../crates/sdk/ts/src/core.ts";
import type { RenderInput, RenderReply } from "../../../../crates/sdk/ts/src/ui.ts";
import { reply } from "../../../../crates/sdk/ts/src/page_kit.ts";
import { metricsAct, metricsPage } from "./metrics.ts";
import { save } from "./money.ts";
import { resetsAct } from "./resets.ts";
import { spendPage } from "./spend.ts";

const KINDS = ["model.ModelChanged"];

/** Draws the free resets settings for the page "spend", else the Metrics page. Inputs: the
 * bound host and the render input. Output: the reply. */
export async function render(host: Host, input: RenderInput): Promise<RenderReply> {
  if (input.page === "spend") return reply(await spendPage(host), KINDS);
  const { tree, keep } = await metricsPage(host, input.keep ?? "");
  return reply(tree, KINDS, keep === undefined ? {} : { keep });
}

/** Saves a money choice, or does what the Metrics page asked; "retry" changes nothing and the
 * redraw reads again. Inputs: the bound host and the action. Output: none. */
export async function act(host: Host, action: { readonly id: string; readonly inputs: Readonly<Record<string, unknown>> }): Promise<void> {
  const [verb, field = ""] = action.id.split(":");
  if (verb === "money") await save(host, field, String(action.inputs[field] ?? ""));
  else if (verb === "reset") await resetsAct(host, action.id);
  else await metricsAct(host, action.id, action.inputs);
}
