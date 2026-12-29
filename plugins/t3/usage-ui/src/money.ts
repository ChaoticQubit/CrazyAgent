import type { Host } from "../../../../crates/sdk/ts/src/core.ts";
import { money, setMoney } from "../../../../crates/sdk/ts/src/generated/model.ts";
import type { MoneySettings } from "../../../../crates/sdk/ts/src/generated/model.ts";
import { el, stack, text } from "../../../../crates/sdk/ts/src/page_kit.ts";
import type { Tree } from "../../../../crates/sdk/ts/src/page_kit.ts";

export type Field = "main_number" | "prices" | "project_limits" | "spend_confirm" | "all_limited" | "resets_source";
export type Option = readonly [value: string, label: string];

const OPTIONS: Readonly<Record<Field, readonly Option[]>> = {
  main_number: [["dollars", "Dollars"], ["tokens", "Tokens"]],
  prices: [["bundled", "Bundled"], ["off", "Off"]],
  project_limits: [["hidden", "Hidden"], ["shown", "Shown"]],
  spend_confirm: [["confirm_each", "Confirm each"], ["one_click", "One click"], ["off", "Off"]],
  all_limited: [["notice", "Notice"], ["no_hint", "No hint"], ["auto_spend", "Spend on its own"]],
  resets_source: [["off", "Don't read"], ["through_claude_code", "Through Claude Code"], ["as_claude_code", "As Claude Code"]],
};

let refusedSave = "";

/** The stored choices. Input: the host. Output: the choices, or null when the read is refused. */
export async function stored(host: Host): Promise<MoneySettings | null> {
  const read = await money(host);
  return read.ok ? read.value : null;
}

/** Choices in one control that acts when one is picked. Inputs: the input id, the name, the
 * options, the value in force and the action id. Output: the control. */
export function segmented(id: string, label: string, options: readonly Option[], value: string, action: string): Tree {
  const choices = options.map(([option, words]) => ({ value: option, label: words }));
  const selected = Math.max(0, options.findIndex(([option]) => option === value));
  return el({ kind: "segmented", id, label, choices, selected, change: { id: action, inputs: [id] } });
}

/** One stored setting as a control, over its help line if it has one. Inputs: the field, its
 * name, the stored value and the help line. Output: the tree. */
export function choice(field: Field, label: string, value: string, help = ""): Tree {
  const control = segmented(field, label, OPTIONS[field], value, `money:${field}`);
  return help === "" ? control : stack(control, text(help, "muted"));
}

/** The line a refused save leaves, or nothing. */
export function saveNotice(): Tree[] {
  return refusedSave === "" ? [] : [el({ kind: "notice", text: refusedSave, tone: "danger" })];
}

/** Stores a picked choice; a value the field does not offer is left alone. Inputs: the host,
 * the field and the picked value. */
export async function save(host: Host, field: string, value: string): Promise<void> {
  if (!Object.hasOwn(OPTIONS, field) || !OPTIONS[field as Field].some(([option]) => option === value)) return;
  const saved = await setMoney(host, field, value);
  refusedSave = saved.ok ? "" : "Couldn't save that choice.";
}
