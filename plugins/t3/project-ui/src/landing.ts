import type { Host } from "../../../../crates/sdk/ts/src/core.ts";
import { landing, saveLanding } from "../../../../crates/sdk/ts/src/generated/agent_desk.ts";
import type { LandingMode } from "../../../../crates/sdk/ts/src/generated/agent_desk.ts";
import { button, clean, el, heading, row, stack, text } from "../../../../crates/sdk/ts/src/page_kit.ts";
import type { Tree } from "../../../../crates/sdk/ts/src/page_kit.ts";
import { words } from "../../agents-ui/src/words.ts";

const MODES: readonly { readonly value: LandingMode; readonly label: string }[] = [
  { value: "squash", label: "Squash" },
  { value: "merge", label: "Merge commit" },
];

let note = "";

/** Drops the last refusal. Input: none. Output: none. */
export function forgetLanding(): void {
  note = "";
}

/** Where accepted work lands: the branch and the kind of commit, as saved. Inputs: the host
 * and the project id. Output: the section's tree. */
export async function landingSection(host: Host, project: string): Promise<Tree> {
  const read = await landing(host, project);
  if (!read.ok) {
    return stack(
      heading("Accepted work"),
      el({ kind: "load_error", text: `Couldn't load where accepted work lands. ${words(read.refusal)}` }),
      button("Try again", "retry"),
    );
  }
  const branch = read.value.branch ?? "";
  return stack(
    heading("Accepted work"),
    ...(note === "" ? [] : [el({ kind: "notice", text: note, tone: "warning" })]),
    el({ kind: "field", id: "land-on", label: "Land on", value: clean(branch), multiline: false }),
    text("Empty lands on the branch each agent started from. A named branch can be one that is checked out nowhere: then your project folder's files stay as they are. New agents start from its tip.", "muted"),
    el({
      kind: "segmented", id: "landing-mode", label: "Landing",
      choices: MODES.map(({ value, label }) => ({ value, label })),
      selected: Math.max(0, MODES.findIndex((each) => each.value === read.value.mode)),
    }),
    text("Squash lands each accepted change set as one commit. Merge commit keeps every agent commit in your history.", "muted"),
    row(button("Save", "save-landing", ["land-on", "landing-mode"])),
  );
}

/** Saves the branch and the kind of commit for the "save-landing" action. Inputs: the host,
 * the project id, the action id and the named inputs. Output: none. */
export async function landingAct(host: Host, project: string, id: string, inputs: { readonly [key: string]: string }): Promise<void> {
  if (id !== "save-landing") return;
  const mode = MODES.find((each) => each.value === inputs["landing-mode"])?.value;
  if (mode === undefined) return;
  const branch = (inputs["land-on"] ?? "").trim();
  const saved = await saveLanding(host, project, { branch: branch === "" ? null : branch, mode });
  note = saved.ok ? "" : words(saved.refusal);
}
