import type { Host } from "../../../../crates/sdk/ts/src/core.ts";
import { accounts, money, projectUsage } from "../../../../crates/sdk/ts/src/generated/model.ts";
import type { Account, ModelUsage } from "../../../../crates/sdk/ts/src/generated/model.ts";
import { clean, el, heading, stack, text } from "../../../../crates/sdk/ts/src/page_kit.ts";
import type { Tree } from "../../../../crates/sdk/ts/src/page_kit.ts";
import { codeOf } from "./common.ts";

const ACCOUNTS_PER_READ = 32;
const ACCOUNT_READS = 4;
const ROWS_MAX = 64;
const DAYS_BEFORE = 6;
const DAY_MS = 86_400_000;
const COMPACT = typeof Intl === "undefined"
  ? null
  : new Intl.NumberFormat("en-US", { notation: "compact", maximumFractionDigits: 1 });
const compact = (value: bigint): string => COMPACT?.format(value) ?? `${value}`;

const tokens = (row: ModelUsage | undefined): bigint => (row === undefined ? 0n : row.input_tokens + row.output_tokens);
const cents = (row: ModelUsage | undefined): bigint => row?.cents ?? 0n;
const dollars = (value: bigint): string => `$${value / 100n}.${String(value % 100n).padStart(2, "0")}`;
const unpriced = (row: ModelUsage | undefined): bigint => row?.unpriced_tokens ?? 0n;
const costText = (row: ModelUsage | undefined): string => (cents(row) === 0n && unpriced(row) > 0n ? "no price" : dollars(cents(row)));
const desc = (a: bigint, b: bigint): number => (a > b ? -1 : a < b ? 1 : 0);
const key = (row: ModelUsage): string => `${row.account} ${row.model}`;

async function accountNames(host: Host): Promise<readonly Account[] | null> {
  const found: Account[] = [];
  let after: bigint | null = null;
  for (let read = 0; read < ACCOUNT_READS; read += 1) {
    const page: Awaited<ReturnType<typeof accounts>> = await accounts(host, after, ACCOUNTS_PER_READ);
    if (!page.ok) return null;
    found.push(...page.value.items);
    after = page.value.items.at(-1)?.id ?? null;
    if (!page.value.more || after === null) break;
  }
  return found;
}

function card(...body: Tree[]): Tree {
  return stack(heading("Usage"), ...body);
}

function failed(code: string): Tree {
  return card(el({ kind: "load_error", text: `Couldn't load usage.${code}` }));
}

function table(today: readonly ModelUsage[], week: readonly ModelUsage[], all: readonly Account[], priced: boolean): Tree {
  const now = new Map(today.map((row) => [key(row), row]));
  const long = new Map(week.map((row) => [key(row), row]));
  const rows = [...new Map([...long, ...now]).keys()]
    .map((id) => ({ day: now.get(id), week: long.get(id), of: (long.get(id) ?? now.get(id)) as ModelUsage }))
    .sort((a, b) => desc(tokens(a.week), tokens(b.week)) || desc(cents(a.week), cents(b.week)))
    .slice(0, ROWS_MAX);
  const span = (row: ModelUsage | undefined): string[] => [compact(tokens(row)), ...(priced ? [costText(row)] : [])];
  const columns = ["Account", "Model", "Tokens today", ...(priced ? ["Cost today"] : []), "Tokens, 7 days", ...(priced ? ["Cost, 7 days"] : [])];
  return el({
    kind: "table",
    columns: columns.map((label) => ({ label })),
    rows: rows.map(({ day, week: seven, of }) => ({
      cells: [
        clean(all.find((account) => account.id === of.account)?.label ?? `Removed account ${of.account}`),
        clean(of.model || "unnamed model"),
        ...span(day),
        ...span(seven),
      ],
    })),
  });
}

/** A project's Usage card: tokens and cost of each account and model today and over the last 7
 * days. Cost is left out while prices are off. Inputs: the host and the project id. Output:
 * the card's tree. */
export async function usageCard(host: Host, project: string): Promise<Tree> {
  const midnight = new Date().setHours(0, 0, 0, 0);
  const today = await projectUsage(host, project, BigInt(midnight));
  const week = await projectUsage(host, project, BigInt(midnight - DAYS_BEFORE * DAY_MS));
  const choices = await money(host);
  const all = await accountNames(host);
  if (!today.ok) return failed(` (${clean(codeOf(today.refusal))})`);
  if (!week.ok) return failed(` (${clean(codeOf(week.refusal))})`);
  if (!choices.ok || all === null) return failed("");
  if (today.value.rows.length === 0 && week.value.rows.length === 0) {
    return card(text("No agent used tokens in the last 7 days.", "muted"));
  }
  const cut = today.value.more || week.value.more;
  const priced = choices.value.prices !== "off";
  const left = priced ? week.value.rows.reduce((total, row) => total + row.unpriced_tokens, 0n) : 0n;
  return card(
    table(today.value.rows, week.value.rows, all, priced),
    ...(left > 0n ? [text(`${compact(left)} tokens have no price, so they are left out of the dollars.`, "muted")] : []),
    ...(cut ? [text("There are more rows than this card shows, so it is partial.", "muted")] : []),
  );
}
