import type { Host } from "../../../../crates/sdk/ts/src/core.ts";
import { cleanup, saveCleanup } from "../../../../crates/sdk/ts/src/generated/agent_desk.ts";
import type { CleanupMode } from "../../../../crates/sdk/ts/src/generated/agent_desk.ts";
import { el, heading, stack, text } from "../../../../crates/sdk/ts/src/page_kit.ts";
import type { Tree } from "../../../../crates/sdk/ts/src/page_kit.ts";
import { failed, words } from "./words.ts";

const DAYS_MIN = 1;
const DAYS_MAX = 365;
const MODES: readonly CleanupMode[] = ["after_days", "once_landed", "manual"];

const said = { problem: "", note: "" };

const isMode = (value: string): value is CleanupMode => (MODES as readonly string[]).includes(value);

/** The title of one option. Inputs: the mode and the days the first option waits. Output: the
 * title. */
function title(mode: CleanupMode, days: number): string {
  if (mode === "after_days") return `${days} ${days === 1 ? "day" : "days"} after the agent finishes`;
  return mode === "once_landed" ? "Once its work lands" : "Only when I click Remove copy";
}

/** Draws the Settings area that says when finished agents' copies are removed. Input: the
 * bound host. Output: the tree. */
export async function settingsPage(host: Host): Promise<Tree> {
  const read = await cleanup(host);
  const top = [heading("Finished agents"), text("What CrazyAgent removes once an agent finishes.", "muted")];
  if (!read.ok) return stack(...top, failed("the finished agents setting", read.refusal));
  const { mode, days } = read.value;
  return stack(
    ...top,
    ...(said.problem === "" ? [] : [el({ kind: "notice", text: said.problem, tone: "danger" })]),
    ...(said.note === "" ? [] : [el({ kind: "notice", text: said.note, tone: "success" })]),
    text("Only the agent's copy of your project goes: the code checkout and its build files. An agent whose work has not landed stays.", "muted"),
    el({ kind: "card" }, el(
      { kind: "form", id: "cleanup", label: "Save changes", submit: { id: "cleanup", inputs: ["mode", "days"] } },
      el({
        kind: "select", id: "mode", label: "Remove finished agents' copies",
        choices: MODES.map((value) => ({ value, label: title(value, days) })),
        selected: Math.max(0, MODES.indexOf(mode)),
      }),
      el({ kind: "field", id: "days", label: "Days after the agent finishes", value: String(days), multiline: false }),
    )),
  );
}

/** Saves the picked mode and days, refusing days that are not a whole number from 1 to 365.
 * Inputs: the bound host and the form's inputs. Output: none. */
export async function save(host: Host, inputs: { readonly [id: string]: string }): Promise<void> {
  said.note = "";
  const mode = inputs["mode"] ?? "";
  const typed = (inputs["days"] ?? "").trim();
  const days = /^\d{1,3}$/u.test(typed) ? Number(typed) : 0;
  if (!isMode(mode) || days < DAYS_MIN || days > DAYS_MAX) {
    said.problem = words({ kind: "rejected", code: "agents_cleanup_days_invalid" });
    return;
  }
  const saved = await saveCleanup(host, { mode, days });
  said.problem = saved.ok ? "" : words(saved.refusal);
  said.note = saved.ok ? "Finished agents setting saved." : "";
}
