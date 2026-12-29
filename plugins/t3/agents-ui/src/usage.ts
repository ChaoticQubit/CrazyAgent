import type { Host } from "../../../../crates/sdk/ts/src/core.ts";
import { money, projectUsage } from "../../../../crates/sdk/ts/src/generated/model.ts";
import type { ModelUsage } from "../../../../crates/sdk/ts/src/generated/model.ts";
import { el, heading, stack, text } from "../../../../crates/sdk/ts/src/page_kit.ts";
import type { Tree } from "../../../../crates/sdk/ts/src/page_kit.ts";

const DAY_MS = 86_400_000;
const DAYS_BEFORE = 6;
const UNITS: readonly (readonly [bigint, string])[] = [[1_000_000_000n, "B"], [1_000_000n, "M"], [1_000n, "K"]];

/** A number of tokens in three figures or so. Input: the count. Output: the words. */
function short(count: bigint): string {
  const [size, unit] = UNITS.find(([least]) => count >= least) ?? [1n, ""];
  const tenths = (count * 10n) / size;
  return `${tenths / 10n}${tenths < 1_000n && tenths % 10n > 0n ? `.${tenths % 10n}` : ""}${unit}`;
}

/** What some use comes to. Inputs: the use and whether prices are on. Output: the tokens, and
 * the cost, which is the least it can be while a model has no price. */
function spent(rows: readonly ModelUsage[], priced: boolean): string {
  const tokens = rows.reduce((total, each) => total + each.input_tokens + each.output_tokens, 0n);
  const cents = rows.reduce((total, each) => total + each.cents, 0n);
  const least = rows.some((each) => each.unpriced_tokens > 0n) ? "at least " : "";
  return `${short(tokens)} tokens${priced && cents > 0n ? `, ${least}$${cents / 100n}.${String(cents % 100n).padStart(2, "0")}` : ""}`;
}

/** What the project's agents used today and in the last 7 days. Inputs: the bound host, the
 * project and now. Output: the card, or nothing when nothing was used or it cannot be read. */
export async function usageCard(host: Host, project: string, now: number): Promise<Tree[]> {
  const midnight = new Date(now).setHours(0, 0, 0, 0);
  const week = await projectUsage(host, project, BigInt(midnight - DAYS_BEFORE * DAY_MS));
  if (!week.ok || week.value.rows.length === 0) return [];
  const today = await projectUsage(host, project, BigInt(midnight));
  const choices = await money(host);
  if (!today.ok || !choices.ok) return [];
  const priced = choices.value.prices !== "off";
  const partial = today.value.more || week.value.more;
  return [stack(
    heading("Usage"),
    el({ kind: "kv", rows: [
      { key: "Today", value: spent(today.value.rows, priced), tone: "normal" },
      { key: "Last 7 days", value: spent(week.value.rows, priced), tone: "normal" },
    ] }),
    ...(partial ? [text("Only part of it could be counted.", "muted")] : []),
  )];
}
