import type { Host } from "../../../../crates/sdk/ts/src/core.ts";
import { pools, ranking, removePool, savePool, schedule } from "../../../../crates/sdk/ts/src/generated/model.ts";
import type { Account, Pool, PoolRanking, ScheduleView } from "../../../../crates/sdk/ts/src/generated/model.ts";
import { actionable, button, clean, el, heading, row, stack, text } from "../../../../crates/sdk/ts/src/page_kit.ts";
import type { Tree } from "../../../../crates/sdk/ts/src/page_kit.ts";
import { appChoices, heldLine, made, planOf, planPanel, saveChoice, savePlan, STRATEGIES, strategyLabel } from "./choice.ts";
import { allAccounts, andList, failed, field, form, hint, note, picker, pickRefused, why } from "./common.ts";
import { retrySection, saveRetry } from "./retry.ts";
import { ELSEWHERE } from "../../../../crates/sdk/ts/src/picks.ts";

const MEMBERS_MAX = 15;
const FIRST_POOL = "first-pool";
const MADE = "CrazyAgent made this pool when you had one account, and you can rename it, change its accounts or delete it.";
const FULL = "A pool can hold up to 15 accounts. Remove one to add another.";

let selected: string | null = null;
let creating = false;
let confirming: string | null = null;
let scheduling: bigint | null = null;
let message = "";
let problem = "";

const names = (accounts: readonly Account[]): ReadonlyMap<bigint, string> =>
  new Map(accounts.map((account) => [account.id, clean(account.label)]));

const used = (count: number): string =>
  count === 0 ? "Not used" : count === 1 ? "Used by 1 project" : `Used by ${count} projects`;

const size = (count: number): string =>
  count === 0 ? "No accounts" : `${count} ${count === 1 ? "account" : "accounts"}`;

function newPool(accounts: readonly Account[]): Tree {
  if (accounts.length === 0) {
    return stack(
      text("Add an account first, then put it in a pool."),
      row(button("Add account", "go:settings:accounts"), button("Cancel", "new-cancel")),
    );
  }
  return stack(
    heading("New pool"),
    hint("This pool is created with its first account."),
    form("form-new", "Create pool", "new-save", ["new-name", "new-first"],
      field("new-name", "Pool name", "New pool"),
      picker("select", "new-first", "First account",
        accounts.map((account) => ({ value: String(account.id), label: clean(account.label) })), "")),
    button("Cancel", "new-cancel"),
  );
}

/** What the order is and where it comes from. Inputs: the schedule and the pool. Output: the
 * line. */
function orderLine(view: ScheduleView, pool: Pool): string {
  const word = pool.strategy ?? view.strategy;
  const choice = STRATEGIES.find((item) => item.value === word);
  if (choice === undefined) return "";
  const from = pool.strategy === null ? "the default for every pool" : "this pool";
  const own = view.projects.filter((project) => pool.projects.includes(project.project)).length;
  const line = `Order comes from ${choice.label}, ${from}: ${choice.hint}`;
  if (own === 0) return line;
  return `${line} ${own === 1 ? "1 project using this pool sets its own order." : `${own} projects using this pool set their own order.`}`;
}

function place(account: bigint, ranked: PoolRanking | undefined, view: ScheduleView | null): string {
  if (ranked === undefined) return "";
  const at = ranked.ready.indexOf(account);
  if (at >= 0) return `Position ${at + 1}`;
  const held = ranked.held.find((each) => each.account === account);
  return held === undefined ? "" : heldLine(held, view === null ? 0 : planOf(view, account).reserve_percent);
}

function member(
  pool: Pool,
  account: bigint,
  at: number,
  name: string,
  ranked: PoolRanking | undefined,
  view: ScheduleView | null,
): Tree {
  const moves: Tree[] = [];
  if (at > 0) moves.push(button(`Move up ${name}`, `up:${account}`));
  if (at < pool.members.length - 1) moves.push(button(`Move down ${name}`, `down:${account}`));
  return stack(
    text(name),
    hint(place(account, ranked, view)),
    row(
      ...moves,
      ...(view === null ? [] : [button(`Schedule for ${name}`, `plan:${account}`)]),
      button(`Remove ${name}`, `drop:${account}`),
    ),
  );
}

function additions(pool: Pool, accounts: readonly Account[]): readonly Tree[] {
  if (pool.members.length >= MEMBERS_MAX) return [hint(FULL)];
  const open = accounts.filter((account) => !pool.members.includes(account.id));
  if (open.length === 0) return [];
  return [
    heading("Add account"),
    el({
      kind: "table",
      columns: [{ label: "Account" }, { label: "Provider" }],
      rows: open.map((account) => ({
        cells: [clean(account.label), clean(account.provider)],
        action: { id: `join:${account.id}` },
      })),
    }),
  ];
}

function confirmDelete(pool: Pool): Tree {
  const count = pool.projects.length;
  const name = clean(pool.name);
  const projects = `${count} ${count === 1 ? "project" : "projects"}`;
  return el(
    { kind: "dialog", title: `Delete ${name}?`, close: "delete-no" },
    stack(
      text(count === 0 ? "Its accounts stay in your list. Only the pool goes away."
        : `Used by ${projects}. ${count === 1 ? "It" : "They"} will have no pool until you pick one. Its accounts stay in your list.`),
      row(button(count === 0 ? "Delete pool" : "Unassign and delete", "delete-yes"), button("Cancel", "delete-no")),
    ),
  );
}

function detail(
  pool: Pool,
  accounts: readonly Account[],
  view: ScheduleView | null,
  ranked: PoolRanking | undefined,
): Tree {
  const known = names(accounts);
  const name = (account: bigint): string => known.get(account) ?? `Account ${account}`;
  const strategy = `strategy-${pool.id}`;
  const rename = `name-${pool.id}`;
  const stored = pool.strategy ?? "default";
  made.drawn(`order:${pool.id}`, stored);
  const none = ranked !== undefined && pool.members.length > 0 && ranked.ready.length === 0;
  const order: Tree[] = view === null ? [] : [
    picker("segmented", strategy, "Account order", [
      { value: "default", label: `Default (${strategyLabel(view.strategy)})` },
      ...STRATEGIES,
    ], stored, `order:${pool.id}:${stored}`),
    hint(orderLine(view, pool)),
  ];
  const scheduled = view !== null && scheduling !== null && pool.members.includes(scheduling)
    ? [planPanel(view, scheduling, name(scheduling))] : [];
  return stack(
    heading(clean(pool.name)),
    hint(`${used(pool.projects.length)}. ${size(pool.members.length)}. Shown on each project's pool picker.`),
    ...(pool.id === FIRST_POOL ? [hint(MADE)] : []),
    ...(confirming === pool.id ? [confirmDelete(pool)] : []),
    form("form-rename", "Rename pool", "rename-save", [rename], field(rename, "Pool name", pool.name)),
    ...order,
    ...(pool.members.length === 0 ? [text("No accounts yet. Use Add account to put one in this pool.")] : []),
    ...(none ? [text("No account can take work now.")] : []),
    ...pool.members.map((account, at) => member(pool, account, at, name(account), ranked, view)),
    ...scheduled,
    ...additions(pool, accounts),
    row(button("Delete pool", `delete:${pool.id}`)),
  );
}

export async function poolsPage(host: Host): Promise<Tree> {
  const read = await pools(host);
  if (!read.ok) return failed("Couldn't load pools.");
  const list = read.value.pools.filter((pool) => actionable(pool.id));
  const accounts = await allAccounts(host, null);
  const scheduled = await schedule(host);
  const view = scheduled.ok ? scheduled.value : null;
  const ranked = await ranking(host);
  const current = list.find((pool) => pool.id === selected) ?? list[0];
  const items = accounts.ok ? accounts.value.items : [];
  const body: Tree[] = [];
  if (!accounts.ok) body.push(el({ kind: "load_error", text: "Couldn't load accounts." }));
  if (creating) body.push(newPool(items));
  if (list.length === 0) {
    if (!creating) {
      body.push(
        el({ kind: "empty", text: "No pools yet" }),
        hint("A pool groups up to 15 accounts for your projects to use."),
        button("New pool", "new"),
      );
    }
  } else {
    body.push(
      row(heading("Your pools"), button("New pool", "new")),
      ...list.map((pool) => el(
        { kind: "card", action: { id: `pool:${pool.id}` } },
        text(`${clean(pool.name)}${pool.id === current?.id ? " (open)" : ""}`),
        hint(`${size(pool.members.length)}. ${used(pool.projects.length)}.`),
      )),
    );
  }
  if (current !== undefined) {
    const order = ranked.ok ? ranked.value.pools.find((each) => each.pool === current.id) : undefined;
    if (!ranked.ok) body.push(hint("Couldn't load the account order."));
    body.push(detail(current, items, view, order));
  }
  const retry = await retrySection(host);
  const whole = accounts.ok && scheduled.ok && ranked.ok && retry.component.kind !== "load_error";
  return stack(
    heading("Pools"),
    hint("A pool is a group of accounts for a project. When one account runs out, agents move to the next one in the pool."),
    ...note(problem, "danger"),
    ...note(message, "success"),
    ...(view === null ? [hint("Couldn't load account choice.")] : [appChoices(view)]),
    ...body,
    retry,
    ...(whole ? [] : [button("Try again", "retry")]),
  );
}

type Inputs = { readonly [id: string]: string };

function said(outcome: { readonly ok: boolean; readonly words: string }): void {
  if (outcome.ok) message = outcome.words;
  else problem = outcome.words;
}

async function held(host: Host): Promise<readonly Pool[] | null> {
  const read = await pools(host);
  if (read.ok) return read.value.pools;
  problem = why(read.refusal);
  return null;
}

async function store(host: Host, pool: Pool, done: string): Promise<boolean> {
  const saved = await savePool(host, pool);
  said(saved.ok ? { ok: true, words: done } : { ok: false, words: why(saved.refusal) });
  return saved.ok;
}

async function create(host: Host, inputs: Inputs): Promise<void> {
  const list = await held(host);
  if (list === null) return;
  const name = (inputs["new-name"] ?? "").trim();
  const first = inputs["new-first"] ?? "";
  if (name === "" || !/^\d+$/u.test(first)) {
    problem = "Name the pool and pick its first account.";
    return;
  }
  let index = 1;
  while (list.some((pool) => pool.id === `pool-${index}`)) index += 1;
  const id = `pool-${index}`;
  const made = await store(host, {
    id, name, members: [BigInt(first)], projects: [], strategy: null, fallback_allowed: false,
  }, `${name} created.`);
  if (made) {
    creating = false;
    selected = id;
  }
}

function moved(members: readonly bigint[], account: bigint, by: number): readonly bigint[] {
  const from = members.indexOf(account);
  const to = from + by;
  if (from < 0 || to < 0 || to >= members.length) return members;
  const next = [...members];
  next.splice(from, 1);
  next.splice(to, 0, account);
  return next;
}

/** The pool after one press: one facet changed, every other field as it is stored. Inputs: the
 * stored pool, the action and the values. Output: the pool and what to say, or null. */
function changed(pool: Pool, id: string, inputs: Inputs): { readonly pool: Pool; readonly done: string } | null {
  const [verb, word] = id.split(":");
  if (id === "rename-save") {
    const name = (inputs[`name-${pool.id}`] ?? "").trim();
    if (name === "") {
      problem = "Name the pool.";
      return null;
    }
    return { pool: { ...pool, name }, done: "Pool name saved." };
  }
  if (word === undefined || !/^\d+$/u.test(word)) return null;
  const account = BigInt(word);
  if (verb === "up" || verb === "down") {
    return { pool: { ...pool, members: moved(pool.members, account, verb === "up" ? -1 : 1) }, done: "Order saved." };
  }
  if (verb === "drop") {
    return { pool: { ...pool, members: pool.members.filter((each) => each !== account) }, done: "Removed. It stays in your list." };
  }
  if (verb !== "join" || pool.members.includes(account)) return null;
  return { pool: { ...pool, members: [...pool.members, account] }, done: "Added." };
}

async function destroy(host: Host, id: string): Promise<void> {
  const list = await held(host);
  const pool = list?.find((each) => each.id === id);
  if (pool === undefined) return;
  const removed = await removePool(host, id);
  said(removed.ok ? { ok: true, words: `${clean(pool.name)} deleted.` } : { ok: false, words: why(removed.refusal) });
  if (removed.ok) selected = null;
}

/** Stores the account order picked for one pool. Inputs: the host, the pool id, the order the
 * pick was made on and the values. Output: none. */
async function pickOrder(host: Host, id: string, seen: string | undefined, inputs: Inputs): Promise<void> {
  const value = inputs[`strategy-${id}`];
  if (value !== "default" && !STRATEGIES.some((choice) => choice.value === value)) return;
  const read = await pools(host);
  if (!read.ok) {
    problem = pickRefused(read.refusal);
    return;
  }
  const pool = read.value.pools.find((each) => each.id === id);
  if (pool === undefined) {
    problem = pickRefused({ kind: "rejected", code: "pool_not_found" });
    return;
  }
  const stored = pool.strategy ?? "default";
  if (value === stored) return;
  if (made.older(`order:${id}`, seen, stored)) {
    problem = ELSEWHERE;
    return;
  }
  const saved = await savePool(host, { ...pool, strategy: value === "default" ? null : value });
  if (!saved.ok) {
    problem = pickRefused(saved.refusal);
    return;
  }
  made.wrote(`order:${id}`, value);
  message = "Account order saved.";
}

async function onPool(host: Host, id: string, inputs: Inputs): Promise<void> {
  const list = await held(host);
  if (list === null) return;
  const pool = list.find((each) => each.id === selected) ?? list[0];
  if (pool === undefined) return;
  selected = pool.id;
  const next = changed(pool, id, inputs);
  if (next !== null) await store(host, next.pool, next.done);
}

export async function poolsAct(host: Host, id: string, inputs: Inputs): Promise<void> {
  message = "";
  problem = "";
  const asked = confirming;
  confirming = null;
  if (id === "new") creating = true;
  else if (id === "new-cancel") creating = false;
  else if (id === "new-save") await create(host, inputs);
  else if (id.startsWith("pool:")) {
    selected = id.slice("pool:".length);
    scheduling = null;
  } else if (id.startsWith("delete:")) {
    confirming = id.slice("delete:".length);
    selected = confirming;
  } else if (id === "delete-yes") {
    if (asked !== null) await destroy(host, asked);
  }
  else if (id.startsWith("plan:")) {
    const account = BigInt(id.slice("plan:".length));
    scheduling = scheduling === account ? null : account;
  } else if (id === "plan-save") {
    if (scheduling !== null) said(await savePlan(host, scheduling, inputs));
  } else if (id.startsWith("order:")) {
    const [, pool = "", seen] = id.split(":");
    await pickOrder(host, pool, seen, inputs);
  } else if (/^(app-strategy|live-master|pin):/u.test(id)) {
    const outcome = await saveChoice(host, id, inputs);
    if (outcome !== null) said(outcome);
  }
  else if (id === "retry-save") said(await saveRetry(host, inputs["provider-retry"] ?? ""));
  else if (id !== "retry" && id !== "delete-no") await onPool(host, id, inputs);
}
