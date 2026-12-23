import type { Host } from "../../../../crates/sdk/ts/src/core.ts";
import { accounts, pools } from "../../../../crates/sdk/ts/src/generated/model.ts";
import type { Account } from "../../../../crates/sdk/ts/src/generated/model.ts";
import { button, clean, el, heading, row, stack, text } from "../../../../crates/sdk/ts/src/page_kit.ts";
import type { Tree } from "../../../../crates/sdk/ts/src/page_kit.ts";

const ACCOUNTS_PAGE = 32;
const ACCOUNT_PAGES = 2;

export type Setup = { readonly accounts: readonly Account[] | null; readonly pools: number | null };

/** Up to 64 accounts, each read at the host's page size. Input: the bound host. Output: the
 * accounts, or null when a read is refused. */
async function firstAccounts(host: Host): Promise<readonly Account[] | null> {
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

/** What setup needs to know: the first accounts and how many pools there are, each
 * null when its read is refused. Input: the bound host. Output: the reads. */
export async function readSetup(host: Host): Promise<Setup> {
  const owned = await firstAccounts(host);
  const grouped = await pools(host);
  return { accounts: owned, pools: grouped.ok ? grouped.value.pools.length : null };
}

function accountBody(owned: readonly Account[]): string {
  const usable = owned.filter((account) => account.signed_in);
  if (usable.length === 1) return clean(`${usable[0]!.label} is ready for agents.`);
  if (usable.length > 1) return `${usable.length} accounts are ready for agents.`;
  if (owned.length > 0) return "No account is ready for agents yet. Sign one in or check its key or URL.";
  return "Sign in with ChatGPT or Claude, or add an API key or local model.";
}

function step(title: string, done: boolean, body: string, action: string, id: string | null): Tree {
  return el(
    { kind: "card", action: null },
    row(heading(title), el({ kind: "status_chip", text: done ? "Done" : "To do", tone: done ? "success" : "muted" })),
    text(body, "muted"),
    ...(id === null ? [] : [button(action, id)]),
  );
}

/** The Get set up panel, shown until an account is ready and a pool exists, and hidden while
 * either read is refused. The account step has no button when a row above already opens
 * Accounts. Inputs: the reads and whether one does. Output: the panel or nothing. */
export function setupPanel(setup: Setup, linked: boolean): Tree[] {
  if (setup.accounts === null || setup.pools === null) return [];
  const accountsDone = setup.accounts.some((account) => account.signed_in);
  const poolsDone = setup.pools > 0;
  if (accountsDone && poolsDone) return [];
  return [stack(
    heading("Get set up"),
    text(`${Number(accountsDone) + Number(poolsDone)} of 2 done`, "muted"),
    step("Add an account", accountsDone, accountBody(setup.accounts), setup.accounts.length === 0 ? "Add account" : "Open accounts", linked ? null : "go:settings:accounts"),
    step("Create a pool", poolsDone, "Group up to 15 accounts for your projects to use.", "Create pool", "go:settings:pools"),
  )];
}
