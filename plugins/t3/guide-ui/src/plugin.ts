import type { Host } from "../../../../crates/sdk/ts/src/core.ts";
import { list } from "../../../../crates/sdk/ts/src/generated/projects.ts";
import { guide } from "../../../../crates/sdk/ts/src/generated/settings.ts";
import { hideGuide } from "../../../../crates/sdk/ts/src/generated/app_settings.ts";
import { clean, reply, stack, text } from "../../../../crates/sdk/ts/src/page_kit.ts";
import type { RenderInput, RenderReply } from "../../../../crates/sdk/ts/src/ui.ts";
import { card, progress } from "./steps.ts";

const KINDS = ["projects.ProjectsChanged"];

let note = "";

/** Learn CrazyAgent on Home: the steps done and open, until the owner hides the guide or has
 * done them all. Inputs: the bound host and the render input. Output: the reply, empty when
 * there is nothing to show or the guide can't be read. */
export async function render(host: Host, _input: RenderInput): Promise<RenderReply> {
  const read = await guide(host);
  if (!read.ok || read.value.hidden) return reply(stack(), KINDS);
  const { done, total } = progress(read.value);
  if (done === total) return reply(stack(), KINDS);
  const listed = await list(host, null, 1);
  const project = listed.ok ? listed.value.items[0]?.id ?? null : null;
  const drawn = card(read.value, project);
  return reply(note === "" ? drawn : stack(text(clean(note), "warning"), drawn), KINDS);
}

/** Hides the guide. Inputs: the bound host and the action. Output: none. */
export async function act(host: Host, action: { readonly id: string }): Promise<void> {
  note = "";
  if (action.id !== "guide:hide") return;
  const saved = await hideGuide(host, true);
  if (!saved.ok) note = "Couldn't hide the guide. Try again.";
}
