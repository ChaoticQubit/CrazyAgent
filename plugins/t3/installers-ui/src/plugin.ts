import type { Host } from "../../../../crates/sdk/ts/src/core.ts";
import { button, clean, heading, reply, stack, text } from "../../../../crates/sdk/ts/src/page_kit.ts";
import type { RenderInput, RenderReply } from "../../../../crates/sdk/ts/src/ui.ts";
import { harnessAct, harnessSection } from "./harnesses.ts";
import { installTool, toolSection } from "./tools.ts";
import { SAVED, save, updateSection } from "./updates.ts";

const KINDS = [
  "harness.HarnessPathChosen",
  "installer.HarnessQueued",
  "installer.HarnessInstallEnded",
  "setup.SetupQueued",
  "installer.HarnessUpdateEnded",
  "installer.HarnessUpdateSettingsSaved",
];

let note = "";

/** Draws Settings, Harnesses: the harnesses, the tools they need and the update settings.
 * Inputs: the bound host and the render input. Output: the reply. */
export async function render(host: Host, _input: RenderInput): Promise<RenderReply> {
  return reply(stack(
    heading("Harnesses"),
    button("Check again", "check"),
    ...(note === "" ? [] : [text(clean(note), note === SAVED ? "success" : "warning")]),
    await harnessSection(host),
    await toolSection(host),
    await updateSection(host),
  ), KINDS);
}

/** Runs one action; "check" changes nothing and the redraw reads again. Inputs: the bound host
 * and the action. Output: none. */
export async function act(host: Host, action: { readonly id: string; readonly inputs?: { readonly [name: string]: string } }): Promise<void> {
  const inputs = action.inputs ?? {};
  if (action.id === "save") note = await save(host, inputs);
  else if (action.id.startsWith("tool:")) note = await installTool(host, action.id.slice("tool:".length));
  else note = await harnessAct(host, action.id, inputs);
}
