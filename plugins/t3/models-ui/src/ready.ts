import type { Host } from "../../../../crates/sdk/ts/src/core.ts";
import { list } from "../../../../crates/sdk/ts/src/generated/harness.ts";
import type { Account, AccountProfile, Pool } from "../../../../crates/sdk/ts/src/generated/model.ts";
import { button, clean, heading, row, stack, text } from "../../../../crates/sdk/ts/src/page_kit.ts";
import type { Tree } from "../../../../crates/sdk/ts/src/page_kit.ts";
import { harnessOf, subscriptionProvider } from "./sign_in.ts";

const blocker = (words: string, ...fix: readonly Tree[]): Tree =>
  fix.length === 0 ? text(words, "warning") : row(text(words, "warning"), ...fix);

/** The harness of a subscription account when it is not installed; nothing when it is, or
 * when the harnesses cannot be read. */
async function harnessBlocker(host: Host, provider: string): Promise<readonly Tree[]> {
  const listed = await list(host);
  if (!listed.ok) return [];
  const needed = listed.value.find((one) => one.id === harnessOf(provider));
  if (needed === undefined || needed.path !== null) return [];
  return [blocker(clean(`${needed.name} isn't installed.`), button("View harnesses", "go:settings:harnesses"))];
}

/** What still stops an account from running an agent, each with the page or press that fixes
 * it: an account that runs on no sign-in of its own, a missing harness, a signed-out account
 * and no project using a pool that holds it. Inputs: the bound host, the account, its set-up
 * or null when unread, the pools or null when unread and the press that opens its sign-in.
 * Output: the section, empty when the set-up is unread. */
export async function readyPart(
  host: Host,
  account: Account,
  set: AccountProfile | null,
  pools: readonly Pool[] | null,
  signIn: Tree | null,
): Promise<readonly Tree[]> {
  if (set === null) return [];
  const own = set.method === "subscription" && subscriptionProvider(account.provider);
  const blockers: Tree[] = [];
  if (!own) {
    blockers.push(blocker("Agents run only on a ChatGPT or Claude sign-in for now."));
  } else {
    blockers.push(...await harnessBlocker(host, account.provider));
    if (!account.signed_in) blockers.push(blocker("It isn't signed in.", ...(signIn === null ? [] : [signIn])));
  }
  if (pools !== null && !pools.some((pool) => pool.members.includes(account.id) && pool.projects.length > 0)) {
    blockers.push(blocker("No project uses a pool with this account.", button("Open pools", "go:settings:pools")));
  }
  return [stack(
    heading("Get ready for agents"),
    ...(blockers.length === 0 ? [text("Ready for agents.", "success")] : blockers),
  )];
}
