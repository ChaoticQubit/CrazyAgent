import type { Host } from "../../../../crates/sdk/ts/src/core.ts";
import { landing, saveLanding } from "../../../../crates/sdk/ts/src/generated/agent_desk.ts";
import type { LandingMode } from "../../../../crates/sdk/ts/src/generated/agent_desk.ts";
import { button, clean, el, heading, row, stack, text } from "../../../../crates/sdk/ts/src/page_kit.ts";
import type { Tree } from "../../../../crates/sdk/ts/src/page_kit.ts";
import { words } from "../../agents-ui/src/words.ts";
import { codeOf, declined, option, titled } from "./common.ts";

const MODES: readonly { readonly value: LandingMode; readonly label: string; readonly means: string }[] = [
  { value: "squash", label: "Squash", means: "Each accepted change set lands as one commit." },
  { value: "merge", label: "Merge commit", means: "Every agent commit stays in your history." },
];

let note = "";
let saved = false;

/** Where accepted work lands: the branch and the kind of commit, as saved. Inputs: the host
 * and the project id. Output: the section's tree. */
export async function landingSection(host: Host, project: string): Promise<Tree> {
  const read = await landing(host, project);
  if (!read.ok) {
    return stack(
      heading("Accepted work"),
      el({ kind: "load_error", text: `Couldn't load where accepted work lands. ${words(read.refusal)}` }),
      button("Try again", "retry:landing"),
    );
  }
  return stack(
    titled("Accepted work", saved),
    ...(note === "" ? [] : [el({ kind: "notice", text: note, tone: "warning" })]),
    ...MODES.map((each) => option(each.label, each.means, each.value === read.value.mode, `landing:${each.value}`)),
    el({ kind: "field", id: "land-on", label: "Land on", value: clean(read.value.branch ?? ""), multiline: false }),
    text("Empty lands on the branch each agent started from. New agents start from a named branch's tip.", "muted"),
    row(button("Save branch", "save-landing", ["land-on"])),
  );
}

/** Saves the picked kind of commit, or the typed branch for "save-landing", keeping the other
 * as stored, once the owner confirms it. Inputs: the host, the project id, the action id and the named inputs. Output: none. */
export async function landingAct(host: Host, project: string, id: string, inputs: { readonly [key: string]: string }): Promise<void> {
  note = "";
  saved = false;
  const mode = MODES.find((each) => id === `landing:${each.value}`)?.value;
  if (mode === undefined && id !== "save-landing") return;
  const held = await landing(host, project);
  if (!held.ok) {
    note = words(held.refusal);
    return;
  }
  if (mode === held.value.mode) return;
  const typed = (inputs["land-on"] ?? "").trim();
  const branch = mode === undefined ? (typed === "" ? null : typed) : held.value.branch;
  const done = await saveLanding(host, project, { branch, mode: mode ?? held.value.mode });
  saved = done.ok;
  note = done.ok || declined(codeOf(done.refusal)) ? "" : words(done.refusal);
}
