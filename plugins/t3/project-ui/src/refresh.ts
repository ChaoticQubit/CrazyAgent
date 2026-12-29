import type { Host } from "../../../../crates/sdk/ts/src/core.ts";
import { overview, saveRefresh } from "../../../../crates/sdk/ts/src/generated/projects.ts";
import type { ApplyWhen, RefreshWhen } from "../../../../crates/sdk/ts/src/generated/projects.ts";
import { el, heading, stack, text } from "../../../../crates/sdk/ts/src/page_kit.ts";
import type { Tree } from "../../../../crates/sdk/ts/src/page_kit.ts";
import { ELSEWHERE, UNWRITTEN, picks } from "../../../../crates/sdk/ts/src/picks.ts";
import { titled, unread } from "./common.ts";

const WRITTEN: readonly { readonly value: RefreshWhen; readonly label: string }[] = [
  { value: "after_landing", label: "After each landed change set and Refresh" },
  { value: "refresh_only", label: "Refresh only" },
  { value: "off", label: "Off" },
];
const APPLIED: readonly { readonly value: ApplyWhen; readonly label: string }[] = [
  { value: "always_ask", label: "Always ask me" },
  { value: "when_unedited", label: "Apply when I have not edited the tab" },
];

let unsaved = "";
let saved = false;
const made = picks();

/** The Overview section: when the Overview tabs are written and what a refresh does with one.
 * Inputs: the host and the project id. Output: the section's tree. */
export async function refreshSection(host: Host, project: string): Promise<Tree> {
  const read = await overview(host, project);
  if (!read.ok) return stack(heading("Overview"), ...unread("the Overview settings", read.refusal));
  const settings = read.value.refresh;
  made.drawn("written", settings.overview);
  made.drawn("applied", settings.apply);
  return stack(
    titled("Overview", saved),
    text("The Overview tabs describe this project: Quick info, Features, Competitors and Install & use.", "muted"),
    el({
      kind: "segmented", id: "written", label: "Overview tabs", choices: WRITTEN,
      selected: WRITTEN.findIndex((each) => each.value === settings.overview),
      change: { id: `overview:written:${settings.overview}`, inputs: ["written"] },
    }),
    el({
      kind: "segmented", id: "applied", label: "Refreshed tabs", choices: APPLIED,
      selected: APPLIED.findIndex((each) => each.value === settings.apply),
      change: { id: `overview:applied:${settings.apply}`, inputs: ["applied"] },
    }),
    ...(unsaved === "" ? [] : [el({ kind: "notice", text: unsaved, tone: "warning" })]),
  );
}

/** Stores one picked choice, keeping the others as stored. Inputs: the host, the project id,
 * which choice, the value the pick was made on and the values. Output: why it was not saved, or
 * "". */
async function pick(
  host: Host,
  project: string,
  which: string | undefined,
  seen: string | undefined,
  inputs: { readonly [key: string]: string },
): Promise<string> {
  const offered = which === "written" ? WRITTEN : APPLIED;
  const field = which === "written" ? "overview" : "apply";
  const value = offered.find((each) => each.value === inputs[which ?? ""])?.value;
  if (which === undefined || value === undefined) return "";
  const read = await overview(host, project);
  if (!read.ok) return UNWRITTEN;
  const stored = read.value.refresh[field];
  if (value === stored) return "";
  if (made.older(which, seen, stored)) return ELSEWHERE;
  const done = await saveRefresh(host, project, { ...read.value.refresh, [field]: value });
  if (!done.ok) return UNWRITTEN;
  made.wrote(which, value);
  saved = true;
  return "";
}

/** Carries out one pick of the section. Inputs: the host, the project id, the action id and
 * the named inputs. Output: none. */
export async function refreshAct(host: Host, project: string, id: string, inputs: { readonly [key: string]: string }): Promise<void> {
  unsaved = "";
  saved = false;
  const [name, which, seen] = id.split(":");
  if (name === "overview") unsaved = await pick(host, project, which, seen, inputs);
}
