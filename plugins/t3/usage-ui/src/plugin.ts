import type { Host } from "../../../../crates/sdk/ts/src/core.ts";
import type { RenderInput, RenderReply } from "../../../../crates/sdk/ts/src/ui.ts";
import { reply } from "../../../../crates/sdk/ts/src/page_kit.ts";
import { metricsAct, metricsPage } from "./metrics.ts";
import { save } from "./money.ts";
import { spendPage } from "./spend.ts";

const KINDS = ["model.ModelChanged"];

/** Draws the free resets settings for the page "spend", else the Metrics page. Inputs: the
 * bound host and the render input. Output: the reply. */
export async function render(host: Host, input: RenderInput): Promise<RenderReply> {
  return reply(input.page === "spend" ? await spendPage(host) : await metricsPage(host), KINDS);
}

/** Saves a money choice, or does what the Metrics page asked; "retry" changes nothing and the
 * redraw reads again. Inputs: the bound host and the action. Output: none. */
export async function act(host: Host, action: { readonly id: string; readonly inputs: Readonly<Record<string, unknown>> }): Promise<void> {
  if (action.id.startsWith("money:")) await save(host, action.id);
  else await metricsAct(host, action.id, action.inputs);
}
