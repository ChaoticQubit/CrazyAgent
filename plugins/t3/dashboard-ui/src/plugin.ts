import type { Host } from "../../../../crates/sdk/ts/src/core.ts";
import { reply, stack } from "../../../../crates/sdk/ts/src/page_kit.ts";
import type { RenderInput, RenderReply } from "../../../../crates/sdk/ts/src/ui.ts";
import { addFolder, folders, foundSection, readNames } from "./found.ts";
import { needsList, readCounts } from "./needs.ts";
import { proposalsSection } from "./proposals.ts";
import { readSetup, setupPanel } from "./setup.ts";
import { firstAccounts } from "../../first-run-ui/src/steps.ts";

const NEEDS_KINDS = ["questions.QuestionAsked", "questions.QuestionSettled", "projects.ProjectsChanged", "model.ModelChanged"];
const FOUND_KINDS = ["projects.ProjectsChanged", "setup.SetupQueued", "setup.SetupSkipped", "window.Focused"];
const SETUP_KINDS = [
  "projects.ProjectsChanged",
  "model.ModelChanged",
  "harness.HarnessPathChosen",
  "installer.HarnessQueued",
  "installer.HarnessInstallEnded",
  "setup.SetupQueued",
  "setup.SetupSkipped",
];
const DONE = "done";

let expanded = false;

async function needsPage(host: Host): Promise<RenderReply> {
  const owned = await firstAccounts(host);
  const waiting = await readCounts(host);
  const names = await readNames(host);
  const needs = needsList(waiting, names ?? new Map(), owned ?? [], expanded);
  return reply(stack(...needs, ...await proposalsSection(host)), NEEDS_KINDS);
}

async function setupPage(host: Host, keep: string | undefined): Promise<RenderReply> {
  if (keep === DONE) return reply(stack(), [], { keep: DONE });
  const setup = await readSetup(host);
  const linked = setup.accounts?.some((account) => !account.signed_in) ?? false;
  const finished = (setup.accounts?.some((account) => account.signed_in) ?? false) && (setup.pools ?? 0) > 0
    && (setup.tools?.every((tool) => !tool.installable || tool.path !== null) ?? false);
  return reply(stack(...setupPanel(setup, linked)), SETUP_KINDS, finished ? { keep: DONE } : {});
}

/** Draws one part of Home: the folders not yet added as projects for the page "found", the
 * set-up steps for "setup", which stay away once finished, else what needs the owner and the
 * proposals waiting. Inputs: the bound host and the render input. Output: the reply. */
export async function render(host: Host, input: RenderInput): Promise<RenderReply> {
  if (input.page === "found") return reply(stack(...await foundSection(host, await readNames(host))), FOUND_KINDS);
  if (input.page === "setup") return setupPage(host, input.keep);
  return needsPage(host);
}

/** Adds a found folder, opens the rest of the list or turns the folder pages; "retry" changes
 * nothing and the redraw reads again. Inputs: the bound host and the action. Output: none. */
export async function act(host: Host, action: { readonly id: string }): Promise<void> {
  folders.note = "";
  if (action.id === "needs:toggle") expanded = !expanded;
  else if (action.id === "found:first") folders.after = null;
  else if (action.id === "found:more") folders.after = folders.next;
  else if (action.id.startsWith("adopt:")) {
    const [turn, at] = action.id.slice("adopt:".length).split(":");
    await addFolder(host, Number(turn), Number(at));
  }
}
