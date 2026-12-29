import type { Host } from "../../../../crates/sdk/ts/src/core.ts";
import { money, setMoney } from "../../../../crates/sdk/ts/src/generated/model.ts";
import type { MoneySettings } from "../../../../crates/sdk/ts/src/generated/model.ts";
import { button, el, row, stack, text } from "../../../../crates/sdk/ts/src/page_kit.ts";
import type { Tree } from "../../../../crates/sdk/ts/src/page_kit.ts";

export type Field = "main_number" | "prices" | "project_limits" | "spend_confirm" | "all_limited" | "resets_source";
export type Option = readonly [value: string, label: string];

let refusedSave = "";

/** The stored choices. Input: the host. Output: the choices, or null when the read is refused. */
export async function stored(host: Host): Promise<MoneySettings | null> {
  const read = await money(host);
  return read.ok ? read.value : null;
}

/** One setting: its name, a chip for the stored option and a button for each other one.
 * Inputs: the field, its name, its options, the stored value and the help line. Output: the
 * tree. */
export function choice(field: Field, label: string, options: readonly Option[], value: string, help = ""): Tree {
  const picks = options.map(([option, words]) => option === value
    ? el({ kind: "status_chip", text: words, tone: "accent" })
    : button(words, `money:${field}:${option}`));
  return stack(text(label), row(...picks), ...(help === "" ? [] : [text(help, "muted")]));
}

/** The line a refused save leaves, or nothing. */
export function saveNotice(): Tree[] {
  return refusedSave === "" ? [] : [el({ kind: "notice", text: refusedSave, tone: "danger" })];
}

/** Stores the choice an action names. Inputs: the host and the id, `money:<field>:<value>`. */
export async function save(host: Host, id: string): Promise<void> {
  const [, field = "", value = ""] = id.split(":");
  const saved = await setMoney(host, field, value);
  refusedSave = saved.ok ? "" : "Couldn't save that choice.";
}
