import type { Host } from "../../../../crates/sdk/ts/src/core.ts";
import { saveSettings, settings } from "../../../../crates/sdk/ts/src/generated/installer.ts";
import type { UpdateSettings } from "../../../../crates/sdk/ts/src/generated/installer.ts";
import { el, heading, list, listRow, stack, text } from "../../../../crates/sdk/ts/src/page_kit.ts";
import type { Tree } from "../../../../crates/sdk/ts/src/page_kit.ts";

const UNSAVED = "Couldn't save the setting because CrazyAgent couldn't write its settings.";

type Field = keyof UpdateSettings;

const FIELDS: readonly { id: Field; label: string; choices: readonly (readonly [string, string])[] }[] = [
  { id: "mode", label: "Harness updates", choices: [["check_and_update", "Check and update"], ["check_only", "Check only"], ["off", "Off"]] },
  { id: "when", label: "Check for harness updates", choices: [["on_button", "Only when I choose Check for updates"], ["on_open", "Each time this page opens"]] },
  { id: "online", label: "Newer versions of self-updating installs", choices: [["on", "Look them up on the vendor's site"], ["off", "Don't look them up"]] },
  { id: "install", label: "Install from the app", choices: [["on", "Offer Install for harnesses that are not installed"], ["off", "Don't offer Install"]] },
];

let problem = "";

/** The four update settings, each saved as it is picked, and why the last pick was refused.
 * Input: the bound host. Output: the section. */
export async function updateSection(host: Host): Promise<Tree> {
  const read = await settings(host);
  if (!read.ok) return stack(heading("Updates"), text("Couldn't read the update settings.", "danger"));
  return stack(
    heading("Updates"),
    list(...FIELDS.map(({ id, label, choices }) => listRow(null, el({
      kind: "segmented", id, label,
      choices: choices.map(([value, words]) => ({ value, label: words })),
      selected: Math.max(0, choices.findIndex(([value]) => value === read.value[id])),
      change: { id: `save:${id}`, inputs: FIELDS.map((field) => field.id) },
    })))),
    ...(problem === "" ? [] : [text(problem, "warning")]),
  );
}

/** Saves the four update settings, refusing a value no choice offers. Inputs: the bound host
 * and the inputs. Output: none. */
export async function save(host: Host, inputs: { readonly [name: string]: string }): Promise<void> {
  if (!FIELDS.every(({ id, choices }) => choices.some(([value]) => value === inputs[id]))) {
    problem = UNSAVED;
    return;
  }
  const next = { mode: inputs.mode, when: inputs.when, online: inputs.online, install: inputs.install } as UpdateSettings;
  const done = await saveSettings(host, next);
  problem = done.ok ? "" : UNSAVED;
}
