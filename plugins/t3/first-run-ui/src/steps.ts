import type { HarnessRow } from "../../../../crates/sdk/ts/src/generated/harness.ts";
import type { Account } from "../../../../crates/sdk/ts/src/generated/model.ts";
import type { Tool } from "../../../../crates/sdk/ts/src/generated/setup.ts";

export type StepId = "tools" | "harnesses" | "accounts";

export type FirstRun = {
  readonly done: Readonly<Record<StepId, boolean | null>>;
  readonly current: StepId | null;
};

/** Where the first run stands. It is over once a harness is installed and no account is known
 * to be missing, or every readable step is done or skipped. Inputs: the harnesses, the first
 * page of accounts and the tools, each null when its read is refused, and the skipped step
 * ids. Output: which steps are done, and the step to show, or null when it is over. */
export function firstRun(
  harnesses: readonly HarnessRow[] | null,
  accounts: readonly Account[] | null,
  tools: readonly Tool[] | null,
  skipped: readonly string[],
): FirstRun {
  const signedIn = accounts === null ? null : accounts.some((account) => account.signed_in);
  const done: Record<StepId, boolean | null> = {
    tools: tools === null ? null : !tools.some((one) => one.installable && one.path === null),
    harnesses: harnesses === null ? null : harnesses.every((one) => one.path !== null),
    accounts: signedIn,
  };
  const over = harnesses === null || (signedIn !== false && harnesses.some((one) => one.path !== null));
  const order: readonly StepId[] = ["tools", "harnesses", "accounts"];
  const current = over ? undefined : order.find((step) => done[step] === false && !skipped.includes(step));
  return { done, current: current ?? null };
}
