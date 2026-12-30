import type { Host } from "../../../../crates/sdk/ts/src/core.ts";
import { accounts, limitReads, projectUsage, usageTable } from "../../../../crates/sdk/ts/src/generated/model.ts";
import type { Account, ModelUsage, UsageTable } from "../../../../crates/sdk/ts/src/generated/model.ts";
import { button, clean, el, heading, row, stack, text } from "../../../../crates/sdk/ts/src/page_kit.ts";
import type { Tree } from "../../../../crates/sdk/ts/src/page_kit.ts";
import type { ProjectView } from "../../../../crates/sdk/ts/src/generated/projects.ts";
import { pickProject, projectFilter } from "./filter.ts";
import { limitsAct, limitsSection } from "./limits.ts";
import { heldResets, limitedPools } from "./resets.ts";
import { choice, saveNotice, segmented, stored } from "./money.ts";
import type { Option } from "./money.ts";

const ACCOUNTS_PER_READ = 32;
const ACCOUNT_READS = 4;
const BARS_MAX = 64;
const ROWS_MAX = 64;
const VALUE_MAX = 4_294_967_295n;
const DAY_MS = 86_400_000;

const RANGES: readonly Option[] = [["today", "Today"], ["7d", "7 days"], ["30d", "30 days"], ["all", "All"]];
const SPAN: Readonly<Record<string, string>> = { today: "Used today", "7d": "Used in the last 7 days", "30d": "Used in the last 30 days", all: "Used so far" };
const DAYS_BACK: Readonly<Record<string, number>> = { today: 0, "7d": 6, "30d": 29 };
const LIMITS_HIDDEN_NOTE = "Limits belong to accounts, not projects. Pick All projects to see them, or show them here.";
const COMPACT = typeof Intl === "undefined"
  ? null
  : new Intl.NumberFormat("en-US", { notation: "compact", maximumFractionDigits: 1 });

let range = "7d";

function rangeStart(now: number): bigint {
  const back = DAYS_BACK[range];
  if (back === undefined) return 0n;
  const today = new Date(now).setHours(0, 0, 0, 0);
  return BigInt(Math.max(0, today - back * DAY_MS));
}

const dollars = (cents: bigint): string => `$${cents / 100n}.${String(cents % 100n).padStart(2, "0")}`;
const tokens = (count: bigint): string => COMPACT?.format(count) ?? `${count}`;
const desc = (a: bigint, b: bigint): number => (a > b ? -1 : a < b ? 1 : 0);
const sum = (rows: readonly ModelUsage[], of: (row: ModelUsage) => bigint): bigint => rows.reduce((total, row) => total + of(row), 0n);
const counted = (row: ModelUsage): bigint => row.input_tokens + row.output_tokens;
const less = (a: bigint, b: bigint): bigint => (a > b ? a - b : 0n);
const costText = (cents: bigint, unpriced: bigint): string => (cents === 0n && unpriced > 0n ? "no price" : dollars(cents));

/** Every account the pages hold, at most `ACCOUNT_READS` pages. Output: null when refused. */
export async function allAccounts(host: Host): Promise<readonly Account[] | null> {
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
      texts: inDollars ? [costText(row.cents, row.unpriced_tokens)] : [tokens(row.input_tokens), tokens(row.output_tokens)],
    })),
  });
}

function table(usage: UsageTable, all: readonly Account[], priced: boolean): Tree {
  const columns = ["Account", "Model", "Input with cache", "Output tokens", ...(priced ? ["Cost"] : [])];
  return el({
    kind: "table",
    columns: columns.map((label) => ({ label })),
    rows: usage.rows.slice(0, ROWS_MAX).map((row) => ({
      cells: [
        named(all, row.account), clean(row.model || "unnamed model"),
        tokens(row.input_tokens), tokens(row.output_tokens), ...(priced ? [costText(row.cents, row.unpriced_tokens)] : []),
      ],
    })),
  });
}

function usageSection(usage: UsageTable, all: readonly Account[], priced: boolean, dollarsAsked: boolean): Tree[] {
  if (usage.rows.length === 0) {
    return [
      el({ kind: "empty", text: "No usage in this range" }),
      text("Runs show up here a few seconds after an agent works.", "muted"),
    ];
  }
  const all_tokens = sum(usage.rows, counted);
  const unpriced = priced ? sum(usage.rows, (row) => row.unpriced_tokens) : 0n;
  const inDollars = dollarsAsked && (unpriced === 0n || unpriced < all_tokens);
  const cut = usage.more || usage.rows.length > ROWS_MAX;
  return [
    el({ kind: "card" },
      text(SPAN[range] ?? "Used", "muted"),
      heading(inDollars ? dollars(sum(usage.rows, (row) => row.cents)) : `${tokens(all_tokens)} tokens`),
      ...(unpriced > 0n ? [text(`${tokens(unpriced)} tokens have no price, so they are left out of the dollars.`, "muted")] : []),
    ),
    chart(usage.rows, all, inDollars),
    table(usage, all, priced),
    ...(cut ? [text("There are more rows than this page shows, so the total is partial.", "muted")] : []),
  ];
}

/** The total split by project, with what no listed project holds named in its own row, left
 * out when a read is cut. Inputs: the host, the start, the total, the listed projects, whether
 * that list is cut and whether prices show. Output: the trees, none without usage. */
async function byProject(host: Host, since: bigint, total: UsageTable, listed: readonly ProjectView[], cut: boolean, priced: boolean): Promise<Tree[]> {
  if (total.rows.length === 0) return [];
  const reads = await Promise.all(listed.map(async (project) => ({ project, read: await projectUsage(host, project.id, since) })));
  const held: ModelUsage[] = [];
  const lines: { readonly name: string; readonly rows: readonly ModelUsage[] }[] = [];
  let partial = total.more;
  for (const { project, read } of reads) {
    if (!read.ok) return [el({ kind: "load_error", text: "Couldn't load usage by project." })];
    partial ||= read.value.more;
    held.push(...read.value.rows);
    if (read.value.rows.length > 0) lines.push({ name: clean(project.name), rows: read.value.rows });
  }
  lines.sort((a, b) => desc(sum(a.rows, counted), sum(b.rows, counted)));
  const cells = (name: string, count: bigint, cents: bigint, unpriced: bigint): { cells: string[] } =>
    ({ cells: [name, tokens(count), ...(priced ? [costText(cents, unpriced)] : [])] });
  const rows = lines.map((line) => cells(line.name, sum(line.rows, counted), sum(line.rows, (row) => row.cents), sum(line.rows, (row) => row.unpriced_tokens)));
  const rest = (of: (row: ModelUsage) => bigint): bigint => less(sum(total.rows, of), sum(held, of));
  if (!partial && rest(counted) > 0n) {
    rows.push(cells(cut ? "Other and removed projects" : "Removed projects", rest(counted), rest((row) => row.cents), rest((row) => row.unpriced_tokens)));
  }
  const columns = ["Project", "Tokens", ...(priced ? ["Cost"] : [])];
  return [
    el({ kind: "table", columns: columns.map((label) => ({ label })), rows }),
    ...(partial ? [text("There are more rows than this page reads, so the split by project is partial.", "muted")] : []),
  ];
}

/** The app Metrics page: the range, the money choices and the project filter in one row, what each account and model
 * used, and each account's used share of its windows, which a picked project hides until the
 * owner shows them. Every project also splits the total by project. Inputs: the host and the
 * kept project pick. Output: the tree and the pick to keep. */
export async function metricsPage(host: Host, kept: string): Promise<{ readonly tree: Tree; readonly keep?: string }> {
  const settings = await stored(host);
  const { project, listed, cut, tree: filter, keep } = await projectFilter(host, kept);
  const asked = keep === undefined ? {} : { keep };
  const since = rangeStart(Date.now());
  const usage = await (project === null ? usageTable(host, since) : projectUsage(host, project, since));
  const all = await allAccounts(host);
  const reads = await limitReads(host);
  const resets = await heldResets(host, settings?.spend_confirm ?? "off", settings?.resets_source ?? "off");
  const priced = settings !== null && settings.prices !== "off";
  const choices = row(
    segmented("range", "Range", RANGES, range, "range:pick"),
    ...(settings === null ? [] : [choice("prices", "Prices", settings.prices)]),
    ...(settings === null || !priced ? [] : [choice("main_number", "Main number", settings.main_number)]),
    ...filter,
  );
  const head = [heading("Metrics"), choices];
  if (settings === null || !usage.ok || all === null) {
    return { ...asked, tree: stack(...head, el({ kind: "load_error", text: "Couldn't load usage." }), button("Try again", "retry")) };
  }
  const inDollars = priced && settings.main_number === "dollars";
  const accountWide = project === null || settings.project_limits === "shown";
  const notices = accountWide && settings.all_limited === "notice" ? await limitedPools(host, all, resets) : [];
  const split = project === null ? await byProject(host, since, usage.value, listed, cut, priced) : [];
  return { ...asked, tree: stack(
    ...head,
    ...(project === null ? [] : [choice("project_limits", "Account limits here", settings.project_limits)]),
    ...saveNotice(),
    ...(accountWide ? [] : [text("Tokens this project's agents used. Counts come from each run's own record.", "muted")]),
    ...usageSection(usage.value, all, priced, inDollars),
    ...split,
    ...notices,
    ...(accountWide ? limitsSection(all, reads.ok ? reads.value.items : null, resets, Date.now()) : [text(LIMITS_HIDDEN_NOTE, "muted")]),
  ) };
}

/** One press on the Metrics page. Inputs: the host, the action id and the typed inputs. */
export async function metricsAct(host: Host, id: string, inputs: Readonly<Record<string, unknown>>): Promise<void> {
  const [verb] = id.split(":");
  if (verb === "project") pickProject(String(inputs.project ?? ""));
  else if (verb === "range" && RANGES.some(([value]) => value === inputs.range)) range = String(inputs.range);
  await limitsAct(host, id, inputs);
}
