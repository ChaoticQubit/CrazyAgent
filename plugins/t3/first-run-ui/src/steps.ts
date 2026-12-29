import type { Host } from "../../../../crates/sdk/ts/src/core.ts";
import type { HarnessRow } from "../../../../crates/sdk/ts/src/generated/harness.ts";
import { accounts } from "../../../../crates/sdk/ts/src/generated/model.ts";
import type { Account } from "../../../../crates/sdk/ts/src/generated/model.ts";
import type { Tool } from "../../../../crates/sdk/ts/src/generated/setup.ts";

const ACCOUNTS_PAGE = 32;
const ACCOUNT_PAGES = 2;

export type StepId = "profile" | "tools" | "harnesses" | "accounts";

export type FirstRun = {
  readonly done: Readonly<Record<StepId, boolean | null>>;
  readonly current: StepId | null;
};

/** Up to 64 accounts, each read at the host's page size. Input: the bound host. Output: the
 * accounts, or null when a read is refused. */
export async function firstAccounts(host: Host): Promise<readonly Account[] | null> {
  const found: Account[] = [];
  let after: Account["id"] | null = null;
  for (let page = 0; page < ACCOUNT_PAGES; page += 1) {
    const read = await accounts(host, after, ACCOUNTS_PAGE);
    if (!read.ok) return null;
    found.push(...read.value.items);
    const last: Account | undefined = read.value.items.at(-1);
    if (!read.value.more || last === undefined) break;
    after = last.id;
  }
  return found;
}

/** Where the first run stands. The harness step is done once every harness is installed, or
 * one the app installed has landed. It is over once a harness is installed and no account is known
 * to be missing, or every readable step is done or skipped. Inputs: the harnesses, the first
 * page of accounts and the tools, each null when its read is refused, the skipped step ids,
 * whether the picked harness installs are done and whether a profile is saved, null when unread. Output: which steps are done, and the step to show, or null when it is over. */
export function firstRun(
  harnesses: readonly HarnessRow[] | null,
  owned: readonly Account[] | null,
  tools: readonly Tool[] | null,
  skipped: readonly string[],
  picked = false,
  profiled: boolean | null = null,
): FirstRun {
  const signedIn = owned === null ? null : owned.some((account) => account.signed_in);
  const done: Record<StepId, boolean | null> = {
    profile: profiled,
    tools: tools === null ? null : !tools.some((one) => one.installable && one.path === null),
    harnesses: harnesses === null
      ? null
      : harnesses.every((one) => one.path !== null) || picked,
    accounts: signedIn,
  };
  const over = harnesses === null || (signedIn !== false && harnesses.some((one) => one.path !== null));
  const order: readonly StepId[] = ["profile", "tools", "harnesses", "accounts"];
  const current = over ? undefined : order.find((step) => done[step] === false && !skipped.includes(step));
  return { done, current: current ?? null };
}
