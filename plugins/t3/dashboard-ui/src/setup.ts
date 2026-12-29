import type { Host } from "../../../../crates/sdk/ts/src/core.ts";
import { list as harnesses } from "../../../../crates/sdk/ts/src/generated/harness.ts";
import type { HarnessRow } from "../../../../crates/sdk/ts/src/generated/harness.ts";
import { accounts, pools } from "../../../../crates/sdk/ts/src/generated/model.ts";
import type { Account } from "../../../../crates/sdk/ts/src/generated/model.ts";
import { home } from "../../../../crates/sdk/ts/src/generated/projects.ts";
import { skipped, status } from "../../../../crates/sdk/ts/src/generated/setup.ts";
import type { Tool } from "../../../../crates/sdk/ts/src/generated/setup.ts";
import { button, clean, el, heading, list, listRow, row, stack, text } from "../../../../crates/sdk/ts/src/page_kit.ts";
import type { Tree } from "../../../../crates/sdk/ts/src/page_kit.ts";
import { firstAccounts, firstRun } from "../../first-run-ui/src/steps.ts";

export type Setup = {
  readonly accounts: readonly Account[] | null;
  readonly pools: number | null;
  readonly harnesses: readonly HarnessRow[] | null;
  readonly tools: readonly Tool[] | null;
  readonly skipped: readonly string[];
  readonly folderUnset: boolean;
};

/** What setup needs to know: the first accounts, how many pools there are, the harnesses, the
 * tools and the skipped first-run steps, each read null or empty when refused. Input: the bound
 * host. Output: the reads. */
export async function readSetup(host: Host): Promise<Setup> {
  const owned = await firstAccounts(host);
  const grouped = await pools(host);
  const listed = await harnesses(host);
  const tools = await status(host);
  const left = await skipped(host);
  const folder = await home(host);
  return {
    accounts: owned,
    pools: grouped.ok ? grouped.value.pools.length : null,
    harnesses: listed.ok ? listed.value : null,
    tools: tools.ok ? tools.value : null,
    skipped: left.ok ? left.value : [],
    folderUnset: folder.ok && !folder.value.set,
  };
}

function accountBody(owned: readonly Account[]): string {
  const usable = owned.filter((account) => account.signed_in);
  if (usable.length === 1) return clean(`${usable[0]!.label} is ready for agents.`);
  if (usable.length > 1) return `${usable.length} accounts are ready for agents.`;
  if (owned.length > 0) return "No account is ready for agents yet. Sign one in or check its key or URL.";
  return "Sign in with ChatGPT or Claude, or add an API key or local model.";
}

function step(title: string, done: boolean, body: string, action: string, id: string | null): Tree {
  return listRow(
    done ? "circle-check" : "circle-dashed",
    row(heading(title), el({ kind: "status_chip", text: done ? "Done" : "To do", tone: done ? "success" : "muted" })),
    text(body, "muted"),
    ...(id === null ? [] : [button(action, id)]),
  );
}

function harnessBody(listed: readonly HarnessRow[]): string {
  const ready = listed.filter((one) => one.path !== null).length;
  return `${ready} of ${listed.length} harnesses ready on this computer.`;
}

function toolBody(tools: readonly Tool[]): string {
  const missing = tools.filter((one) => one.installable && one.path === null).map((one) => one.id);
  return missing.length === 0 ? "The tools agents need are installed." : clean(`Missing: ${missing.join(", ")}.`);
}

/** The Get set up panel, shown until an account is ready, a pool exists and no tool the app
 * installs is missing, and hidden while the account or pool read is refused. Harnesses never
 * keep it up, and a refused harness or tool read hides only that step. The account step has no
 * button when a row above already opens Accounts. One step opens Settings, Harnesses: tools
 * while one is missing, else harnesses. Inputs: the reads and whether a row above does.
 * The first-run steps replace it while
 * they show. Output: the panel or nothing. */
export function setupPanel(setup: Setup, linked: boolean): Tree[] {
  if (setup.folderUnset || setup.accounts === null || setup.pools === null) return [];
  if (firstRun(setup.harnesses, setup.accounts, setup.tools, setup.skipped).current !== null) return [];
  const accountsDone = setup.accounts.some((account) => account.signed_in);
  const poolsDone = setup.pools > 0;
  const toolsDone = setup.tools === null ? null : !setup.tools.some((one) => one.installable && one.path === null);
  const harnessesDone = setup.harnesses !== null && setup.harnesses.length > 0 && setup.harnesses.every((one) => one.path !== null);
  if (accountsDone && poolsDone && toolsDone !== false) return [];
  const steps: { done: boolean; line: Tree }[] = [
    { done: accountsDone, line: step("Add an account", accountsDone, accountBody(setup.accounts), setup.accounts.length === 0 ? "Add account" : "Open accounts", linked ? null : "go:settings:accounts") },
    { done: poolsDone, line: step("Create a pool", poolsDone, "Group up to 15 accounts for your projects to use.", "Create pool", "go:settings:pools") },
    ...(setup.harnesses === null ? [] : [{ done: harnessesDone, line: step("Check your harnesses", harnessesDone, harnessBody(setup.harnesses), "View harnesses", toolsDone === false ? null : "go:settings:harnesses") }]),
    ...(setup.tools === null ? [] : [{ done: toolsDone === true, line: step("Install tools", toolsDone === true, toolBody(setup.tools), "Set up tools", toolsDone === false ? "go:settings:harnesses" : null) }]),
  ];
  return [stack(
    heading("Get set up"),
    text(`${steps.filter((one) => one.done).length} of ${steps.length} done`, "muted"),
    list(...steps.map((one) => one.line)),
  )];
}
