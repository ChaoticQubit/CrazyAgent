import type { Host } from "../../../../crates/sdk/ts/src/core.ts";
import type { RenderInput, RenderReply } from "../../../../crates/sdk/ts/src/ui.ts";
import { el, reply } from "../../../../crates/sdk/ts/src/page_kit.ts";
import { HEAD_KINDS, headAct, headPage } from "./head.ts";
import { overviewAct, overviewPage, pickedTab } from "./overview.ts";
import { underSections } from "./sections.ts";
import { isSettings, settingsAct, settingsPage } from "./settings.ts";

const KINDS = ["agent_desk.AgentsChanged", "projects.ProjectsChanged", "model.ModelChanged"];

let page = "overview";

/** Draws one project page: "head" above the tabs, a section of Settings, else the Overview tab.
 * Inputs: the bound host and the render input, whose target names the project. Output: the
 * reply. */
export async function render(host: Host, input: RenderInput): Promise<RenderReply> {
  if (input.target.kind !== "project") return reply(el({ kind: "empty", text: "Pick a project on Home." }), KINDS);
  page = input.page;
  if (page === "head") return reply(await headPage(host, input.target.id), HEAD_KINDS);
  if (isSettings(page)) {
    return reply(underSections(input, page, await settingsPage(host, page, input.target.id, input.modifier === "Cmd")), KINDS);
  }
  const drawn = await overviewPage(host, input.target.id, input.client === "desktop", input.keep);
  return reply(drawn, KINDS, { keep: pickedTab() });
}

/** Carries out one action of the page last drawn. Inputs: the bound host and the action.
 * Output: none. */
export async function act(host: Host, action: { readonly id: string; readonly inputs: { readonly [key: string]: string } }): Promise<void> {
  if (page === "head") return headAct(host, action.id);
  const carry = isSettings(page) ? settingsAct : overviewAct;
  await carry(host, action.id, action.inputs ?? {});
}
