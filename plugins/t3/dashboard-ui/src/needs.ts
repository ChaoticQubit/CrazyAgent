import type { Host } from "../../../../crates/sdk/ts/src/core.ts";
import { counts } from "../../../../crates/sdk/ts/src/generated/questions.ts";
import type { PendingCount } from "../../../../crates/sdk/ts/src/generated/questions.ts";
import type { Account } from "../../../../crates/sdk/ts/src/generated/model.ts";
import { actionable, button, clean, heading, list, listRow, row, stack, text } from "../../../../crates/sdk/ts/src/page_kit.ts";
import type { Tree } from "../../../../crates/sdk/ts/src/page_kit.ts";

const NEEDS_SHOWN = 3;
const NEEDS_MAX = 60;
const COUNT_PAGES_MAX = 4;

type Need = { readonly icon: string; readonly text: string; readonly action: string; readonly id: string };

/** The projects with waiting questions, over every page of counts. Input: the bound host.
 * Output: the counts, or null when a read is refused. */
export async function readCounts(host: Host): Promise<readonly PendingCount[] | null> {
  const found: PendingCount[] = [];
  let after: string | null = null;
  for (let page = 0; page < COUNT_PAGES_MAX; page += 1) {
    const read = await counts(host, after);
    if (!read.ok) return null;
    found.push(...read.value.counts.filter((item) => item.pending > 0));
    after = read.value.next;
    if (after === null) break;
  }
  return found;
}

function needs(waiting: readonly PendingCount[], names: ReadonlyMap<string, string>, owned: readonly Account[]): Need[] {
  const all: Need[] = [];
  for (const { project, pending } of waiting) {
    if (!actionable(project)) continue;
    const words = pending === 1 ? "1 question waits for you." : `${pending} questions wait for you.`;
    all.push({ icon: "inbox", text: clean(`${names.get(project) ?? project}: ${words}`), action: "Answer", id: `go:project:questions:${project}` });
  }
  const unsigned = new Map<string, Account[]>();
  for (const account of owned.filter((each) => !each.signed_in)) {
    const same = `${account.provider}\n${account.label}`;
    unsigned.set(same, [...unsigned.get(same) ?? [], account]);
  }
  for (const [first, ...rest] of unsigned.values()) {
    const words = rest.length === 0
      ? `${first!.label} isn't signed in.`
      : `${rest.length + 1} ${first!.provider} accounts named ${first!.label} aren't signed in.`;
    all.push({ icon: "user-round", text: clean(words), action: "Open accounts", id: "go:settings:accounts" });
  }
  return all.slice(0, NEEDS_MAX);
}

/** The Needs you list: a row per project with waiting questions, then per account that is not
 * signed in; three rows until Show all. An action id is used by one row only, so later rows
 * that open the same page carry no button. Inputs: the counts, or null when refused, the
 * project names, the accounts and whether every row shows. Output: the list or nothing. */
export function needsList(waiting: readonly PendingCount[] | null, names: ReadonlyMap<string, string>, owned: readonly Account[], expanded: boolean): Tree[] {
  const all = needs(waiting ?? [], names, owned);
  const failed = waiting === null ? [text("Couldn't load your questions.", "warning"), button("Try again", "retry")] : [];
  if (all.length === 0) return failed.length === 0 ? [] : [stack(...failed)];
  const used = new Set<string>();
  const rows = (expanded ? all : all.slice(0, NEEDS_SHOWN)).map((need) => {
    const first = !used.has(need.id);
    used.add(need.id);
    return listRow(need.icon, first ? row(text(need.text), button(need.action, need.id)) : text(need.text));
  });
  const more = all.length > NEEDS_SHOWN ? [button(expanded ? "Show fewer" : `Show all (${all.length})`, "needs:toggle")] : [];
  return [stack(heading("Needs you"), ...failed, list(...rows), ...more)];
}
