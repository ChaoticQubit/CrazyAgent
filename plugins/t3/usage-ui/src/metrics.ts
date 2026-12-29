import type { Host } from "../../../../crates/sdk/ts/src/core.ts";
import { accounts, projectUsage, setReset, usageTable } from "../../../../crates/sdk/ts/src/generated/model.ts";
import type { Account, ModelUsage, UsageTable } from "../../../../crates/sdk/ts/src/generated/model.ts";
import { actionable, button, clean, el, heading, row, stack, text } from "../../../../crates/sdk/ts/src/page_kit.ts";
import type { Tree } from "../../../../crates/sdk/ts/src/page_kit.ts";
import { pickProject, projectFilter } from "./filter.ts";
import { choice, saveNotice, stored } from "./money.ts";
import type { Option } from "./money.ts";

const ACCOUNTS_PER_READ = 32;
const ACCOUNT_READS = 4;
const BARS_MAX = 64;
const ROWS_MAX = 64;
const VALUE_MAX = 4_294_967_295n;
const DAY_MS = 86_400_000;

const RANGES: readonly Option[] = [["today", "Today"], ["7d", "7 days"], ["30d", "30 days"], ["all", "All"]];
const DAYS_BACK: Readonly<Record<string, number>> = { today: 0, "7d": 6, "30d": 29 };
const MAIN: readonly Option[] = [["dollars", "Dollars"], ["tokens", "Tokens"]];
const PRICES: readonly Option[] = [["bundled", "Bundled"], ["off", "Off"]];
const LIMITS: readonly Option[] = [["hidden", "Hidden"], ["shown", "Shown"]];
const LIMITS_HIDDEN_NOTE = "Limits belong to accounts, not projects. Pick All projects to see them, or show them here.";
const WINDOWS: readonly (readonly [string, string])[] = [["five_hour", "5-hour"], ["weekly", "Weekly"]];
const RESET_TEXT = /^(\d{4})-(\d{2})-(\d{2})[ T](\d{2}):(\d{2})$/u;
const COMPACT = new Intl.NumberFormat("en-US", { notation: "compact", maximumFractionDigits: 1 });

let range = "7d";
let editing: { readonly account: string; readonly window: string } | null = null;
let notice: { readonly words: string; readonly tone: "success" | "danger" } | null = null;

function rangeStart(now: number): bigint {
  const back = DAYS_BACK[range];
  if (back === undefined) return 0n;
  const today = new Date(now).setHours(0, 0, 0, 0);
  return BigInt(Math.max(0, today - back * DAY_MS));
}

const dollars = (cents: bigint): string => `$${cents / 100n}.${String(cents % 100n).padStart(2, "0")}`;
const tokens = (count: bigint): string => COMPACT.format(count);
const desc = (a: bigint, b: bigint): number => (a > b ? -1 : a < b ? 1 : 0);

/** Every account the pages hold, at most `ACCOUNT_READS` pages. Output: null when refused. */
async function allAccounts(host: Host): Promise<readonly Account[] | null> {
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

const named = (all: readonly Account[], id: bigint): string =>
  clean(all.find((account) => account.id === id)?.label ?? `Removed account ${id}`);

function chart(rows: readonly ModelUsage[], all: readonly Account[], inDollars: boolean): Tree {
  const size = (row: ModelUsage): bigint => (inDollars ? row.cents : row.input_tokens + row.output_tokens);
  const top = [...rows].sort((a, b) => desc(size(a), size(b))).slice(0, BARS_MAX);
  const scale = (top[0] === undefined ? 0n : size(top[0])) / VALUE_MAX + 1n;
  const scaled = (value: bigint): number => Number(value / scale);
  return el({
    kind: "chart",
    title: inDollars ? "Spend by account and model" : "Tokens by account and model",
    series: inDollars ? ["Dollars"] : ["Input", "Output"],
    bars: top.map((row) => ({
      label: clean(`${named(all, row.account)}, ${row.model || "unnamed model"}`),
      values: inDollars ? [scaled(row.cents)] : [scaled(row.input_tokens), scaled(row.output_tokens)],
      texts: inDollars ? [dollars(row.cents)] : [tokens(row.input_tokens), tokens(row.output_tokens)],
    })),
  });
}

function table(usage: UsageTable, all: readonly Account[], priced: boolean): Tree {
  const columns = ["Account", "Model", "Input tokens, cache included", "Output tokens", ...(priced ? ["Cost"] : [])];
  return el({
    kind: "table",
    columns: columns.map((label) => ({ label })),
    rows: usage.rows.slice(0, ROWS_MAX).map((row) => ({
      cells: [
        named(all, row.account), clean(row.model || "unnamed model"),
        tokens(row.input_tokens), tokens(row.output_tokens), ...(priced ? [dollars(row.cents)] : []),
      ],
    })),
  });
}

function usageSection(usage: UsageTable, all: readonly Account[], priced: boolean, inDollars: boolean): Tree[] {
  if (usage.rows.length === 0) {
    return [
      el({ kind: "empty", text: "No usage in this range" }),
      text("Runs show up here a few seconds after an agent works.", "muted"),
    ];
  }
  const cents = usage.rows.reduce((sum, row) => sum + row.cents, 0n);
  const all_tokens = usage.rows.reduce((sum, row) => sum + row.input_tokens + row.output_tokens, 0n);
  const cut = usage.more || usage.rows.length > ROWS_MAX;
  return [
    heading(inDollars ? dollars(cents) : `${tokens(all_tokens)} tokens`),
    chart(usage.rows, all, inDollars),
    table(usage, all, priced),
    ...(cut ? [text("There are more rows than this page shows, so the total is partial.", "muted")] : []),
  ];
}

function editor(account: string, window: string): Tree {
  const field = `at-${account}-${window}`;
  return row(
    el({ kind: "field", id: field, label: "Resets at (YYYY-MM-DD HH:MM)", value: "", multiline: false }),
    button("Save", `save:${account}:${window}`, [field]),
    button("Use provider's time", `clear:${account}:${window}`),
    button("Cancel", "cancel"),
  );
}

function accountCard(account: Account): Tree {
  const id = String(account.id);
  const lines = WINDOWS.map(([window, label]) => editing?.account === id && editing.window === window
    ? editor(id, window)
    : row(text(`${label} reset`), button("Set reset time", `edit:${id}:${window}`)));
  const chips = [
    ...(account.limited ? [el({ kind: "status_chip", text: "At a limit", tone: "warning" })] : []),
    ...(account.signed_in ? [] : [el({ kind: "status_chip", text: "Not signed in", tone: "muted" })]),
  ];
  return el({ kind: "card" }, row(heading(clean(account.label)), ...chips), ...(actionable(id) ? lines : []));
}

function limitsSection(all: readonly Account[]): Tree[] {
  return [
    heading("Account limits"),
    ...(notice === null ? [] : [el({ kind: "notice", text: notice.words, tone: notice.tone })]),
    ...(all.length === 0 ? [text("No accounts yet.", "muted")] : all.map(accountCard)),
  ];
}

/** The app Metrics page: the range, project and money switches, what each account and model
 * used in every project or the picked one, and each account's limit state with its reset
 * times, which a picked project hides until the owner shows them. Input: the host. Output: the
 * tree. */
export async function metricsPage(host: Host): Promise<Tree> {
  const settings = await stored(host);
  const { project, tree: filter } = await projectFilter(host);
  const since = rangeStart(Date.now());
  const usage = await (project === null ? usageTable(host, since) : projectUsage(host, project, since));
  const all = await allAccounts(host);
  const picks = RANGES.map(([value, label]) => value === range
    ? el({ kind: "status_chip", text: label, tone: "accent" })
    : button(label, `range:${value}`));
  const head = [heading("Metrics"), text("Every project on this engine in one place.", "muted"), row(...picks), ...filter];
  if (settings === null || !usage.ok || all === null) {
    return stack(...head, el({ kind: "load_error", text: "Couldn't load usage." }), button("Try again", "retry"));
  }
  const priced = settings.prices !== "off";
  const inDollars = priced && settings.main_number === "dollars";
  const accountWide = project === null || settings.project_limits === "shown";
  return stack(
    ...head,
    ...(priced ? [choice("main_number", "Main number", MAIN, settings.main_number)] : []),
    choice("prices", "Prices", PRICES, settings.prices),
    ...(project === null ? [] : [choice("project_limits", "Account limits here", LIMITS, settings.project_limits)]),
    ...saveNotice(),
    ...(accountWide ? [] : [text("Tokens this project's agents used. Counts come from each run's own record.", "muted")]),
    ...usageSection(usage.value, all, priced, inDollars),
    ...(accountWide ? limitsSection(all) : [text(LIMITS_HIDDEN_NOTE, "muted")]),
  );
}

function typedTime(value: string, now: number): { readonly at: number } | { readonly why: string } {
  const parts = RESET_TEXT.exec(value.trim());
  if (parts === null) return { why: "Pick a date and time." };
  const [year, month, day, hour, minute] = parts.slice(1).map(Number) as [number, number, number, number, number];
  const at = new Date(year, month - 1, day, hour, minute);
  if (at.getMonth() !== month - 1 || at.getDate() !== day || hour > 23 || minute > 59) {
    return { why: "Pick a date and time." };
  }
  return at.getTime() > now ? { at: at.getTime() } : { why: "Pick a time in the future." };
}

async function store(host: Host, account: string, window: string, at: bigint | null): Promise<void> {
  const saved = await setReset(host, BigInt(account), window, at);
  if (!saved.ok) {
    notice = { words: "Couldn't save the reset time.", tone: "danger" };
    return;
  }
  editing = null;
  notice = { words: at === null ? "Using the provider's reset time." : "Reset time saved.", tone: "success" };
}

/** One press on the Metrics page. Inputs: the host, the action id and the typed inputs. */
export async function metricsAct(host: Host, id: string, inputs: Readonly<Record<string, unknown>>): Promise<void> {
  const [verb, first = "", window = ""] = id.split(":");
  notice = null;
  if (verb === "project") pickProject(String(inputs.project ?? ""));
  else if (verb === "range") range = first;
  else if (verb === "edit") editing = { account: first, window };
  else if (verb === "cancel") editing = null;
  else if (verb === "clear") await store(host, first, window, null);
  else if (verb === "save") {
    const typed = typedTime(String(inputs[`at-${first}-${window}`] ?? ""), Date.now());
    if ("why" in typed) notice = { words: typed.why, tone: "danger" };
    else await store(host, first, window, BigInt(typed.at));
  }
}
