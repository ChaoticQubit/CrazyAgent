import type { Host } from "../../../../crates/sdk/ts/src/core.ts";
import { reply, stack } from "../../../../crates/sdk/ts/src/page_kit.ts";
import type { RenderInput, RenderReply } from "../../../../crates/sdk/ts/src/ui.ts";
import { addFolder, folders, foundSection, readNames } from "./found.ts";
import { needsList, readCounts } from "./needs.ts";
import { proposalsSection } from "./proposals.ts";
import { readSetup, setupPanel } from "./setup.ts";

const KINDS = [
  "questions.QuestionAsked",
  "questions.QuestionSettled",
  "projects.ProjectsChanged",
  "model.ModelChanged",
  "harness.HarnessPathChosen",
  "installer.HarnessQueued",
  "installer.HarnessInstallEnded",
  "setup.SetupQueued",
  "setup.SetupSkipped",
];

let expanded = false;

/** Draws the top of Home: what needs the owner, the proposals waiting, the folders not yet added as projects and the
 * setup steps. Inputs: the bound host and the render input. Output: the reply. */
export async function render(host: Host, _input: RenderInput): Promise<RenderReply> {
  const setup = await readSetup(host);
  const waiting = await readCounts(host);
  const names = await readNames(host);
  const needs = needsList(waiting, names ?? new Map(), setup.accounts ?? [], expanded);
  const linked = setup.accounts?.some((account) => !account.signed_in) ?? false;
  return reply(stack(...needs, ...await proposalsSection(host), ...await foundSection(host, names), ...setupPanel(setup, linked)), KINDS);
}

/** Adds a found folder, opens the rest of the list or turns the folder pages; "retry" changes
 * nothing and the redraw reads again. Inputs: the bound host and the action. Output: none. */
export async function act(host: Host, action: { readonly id: string }): Promise<void> {
  folders.note = "";
  if (action.id === "needs:toggle") expanded = !expanded;
  else if (action.id === "found:first") folders.after = null;
  else if (action.id === "found:more") folders.after = folders.next;
  else if (action.id.startsWith("adopt:")) await addFolder(host, Number(action.id.slice("adopt:".length)));
}
