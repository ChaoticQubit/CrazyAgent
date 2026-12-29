import type { Host } from "../../../../crates/sdk/ts/src/core.ts";
import { list } from "../../../../crates/sdk/ts/src/generated/projects.ts";
import { guide } from "../../../../crates/sdk/ts/src/generated/settings.ts";
import { hideGuide } from "../../../../crates/sdk/ts/src/generated/app_settings.ts";
import { clean, reply, stack, text } from "../../../../crates/sdk/ts/src/page_kit.ts";
import type { RenderInput, RenderReply } from "../../../../crates/sdk/ts/src/ui.ts";
import { demoAct, guidePage, offer } from "./demo.ts";
import { card, progress } from "./steps.ts";

const KINDS = ["projects.ProjectsChanged"];
const OFFER_KINDS = ["projects.ProjectsChanged", "model.ModelChanged", "agent_desk.AgentsChanged"];
const DEMO_KINDS = ["agent_desk.AgentsChanged", "questions.QuestionSettled"];

let note = "";
let desktop = true;

/** Draws the guide's three places: Learn CrazyAgent on Home, until the owner hides it or has
 * done every step; the demo's card on Home; and the demo guide on the demo project's Agents
 * page. Inputs: the bound host and the render input. Output: the reply, empty when there is
 * nothing to show. */
export async function render(host: Host, input: RenderInput): Promise<RenderReply> {
  desktop = input.client === "desktop";
  if (input.page === "offer") return reply(await offer(host), OFFER_KINDS);
  if (input.page === "demo") {
    return reply(input.target?.kind === "project" ? await guidePage(host, input.target.id) : stack(), DEMO_KINDS);
  }
  const read = await guide(host);
  if (!read.ok || read.value.hidden) return reply(stack(), KINDS);
  const { done, total } = progress(read.value);
  if (done === total) return reply(stack(), KINDS);
  const listed = await list(host, null, 1);
  const project = listed.ok ? listed.value.items[0]?.id ?? null : null;
  const drawn = card(read.value, project);
  return reply(note === "" ? drawn : stack(text(clean(note), "warning"), drawn), KINDS);
}

/** Hides the guide, or opens, closes and runs the demo's form. Inputs: the bound host and
 * the action. Output: none. */
export async function act(host: Host, action: { readonly id: string; readonly inputs?: { readonly [name: string]: string } }): Promise<void> {
  note = "";
  if (action.id.startsWith("demo:")) await demoAct(host, action.id, action.inputs ?? {}, desktop);
  if (action.id !== "guide:hide") return;
  const saved = await hideGuide(host, true);
  if (!saved.ok) note = "Couldn't hide the guide. Try again.";
}
