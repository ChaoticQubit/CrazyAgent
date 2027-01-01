import type { Host } from "../../../../crates/sdk/ts/src/core.ts";
import { pools, resets, spendReset, spendResetNow } from "../../../../crates/sdk/ts/src/generated/model.ts";
import type { Account, AccountResets } from "../../../../crates/sdk/ts/src/generated/model.ts";
import { actionable, button, clean, el, row, text } from "../../../../crates/sdk/ts/src/page_kit.ts";
import type { Tree } from "../../../../crates/sdk/ts/src/page_kit.ts";
import { atText } from "./time.ts";

/** Every account's free resets with the two settings that say what may be done with them. */
export type Resets = { readonly held: readonly AccountResets[] | null; readonly confirm: string; readonly source: string };

const LIKELY_USED = "This account holds fewer resets than before, so the last try likely used one. It is not sent again.";
const ENDED: Readonly<Record<string, string>> = {
  reset: "A free reset was used.",
  nothing_to_reset: "The provider found nothing to reset.",
  no_credit: "The provider said this account holds no free reset.",
  already_redeemed: "The provider said this request had already used a reset.",
  curl_missing: "This computer has no curl, so no reset was used; install curl and try again.",
  usage_spend_refused: "The provider refused, so no reset was used.",
  usage_sign_in_lapsed: "Signed out, so no reset was used. Sign in again.",
  usage_rate_limited: "Too many requests, so no reset was used. Try again later.",
  usage_spend_off: "Using free resets was turned off, so none was used.",
  usage_spend_unconfirmed: "The setting changed, so no reset was used.",
  usage_spend_not_signed_in: "Couldn't read the sign-in, so no reset was used.",
  usage_spend_not_sent: "The app stopped before the request left, so no reset was used.",
  usage_no_reset: "No free reset was left, so nothing was sent.",
  usage_reset_unknown: "How many free resets the account held was not known, so nothing was sent.",
  usage_reset_likely_used: "The provider's answer was lost. The account held fewer resets after it, so one was likely used.",
  usage_reading_old: "The limits were not read lately enough, so nothing was sent.",
  usage_spend_signed_out: "The account signed out before the request left, so no reset was used.",
  usage_spend_signed_out_unknown: "The account signed out before the provider answered, so it is not known whether a reset was used.",
  usage_reset_just_used: "This pool already had a try open or made within the hour, so no second reset was used.",
  usage_pool_open: "The pool was no longer at its limit, so no reset was used.",
};
const REFUSED: Readonly<Record<string, string>> = {
  usage_spend_off: "Using free resets is off.",
  usage_spend_unconfirmed: "The setting changed, so no reset was used.",
  usage_reset_unknown: "How many free resets this account holds is not known yet.",
  usage_no_reset: "This account holds no free reset.",
  usage_reset_likely_used: LIKELY_USED,
};
const USED = ["reset", "already_redeemed"];
const MAYBE_USED = ["usage_reset_likely_used", "usage_spend_signed_out_unknown"];
const SECOND = "One was used within the last hour, so this would be a second.";
const MAYBE_SECOND = "One may have been used within the last hour, so this could be a second.";
const HOUR_MS = 3_600_000;
const DECLINED = ["owner_declined", "confirm_refused", "capability_needs_owner"];

let notice = "";

/** The free resets as the host holds them. Inputs: the host, the Spend confirmation and
 * where Claude free resets are read from. */
export async function heldResets(host: Host, confirm: string, source: string): Promise<Resets> {
  const read = await resets(host);
  return { held: read.ok ? read.value.items : null, confirm, source };
}

/** The line a refused press leaves, or nothing. */
export function resetNotice(): Tree[] {
  return notice === "" ? [] : [el({ kind: "notice", text: notice, tone: "danger" })];
}

function countLine(held: AccountResets, now: number): string {
  if (held.count === null) return "Free resets: not reported";
  if (held.count === 0) return "No free resets held";
  const some = `${held.count} free reset${held.count === 1 ? "" : "s"} held`;
  if (held.expires_ms === null) return `${some}, expiry not reported`;
  return `${some}, the next expires ${atText(Number(held.expires_ms), now)}`;
}

function attemptLines(held: AccountResets, now: number): Tree[] {
  if (held.state === "queued" || held.state === "sent") return [text("Using a free reset now.")];
  if (held.state === "unknown") {
    return [
      text("It is not known whether the last try used a reset.", "danger"),
      ...(held.blocked === "usage_reset_likely_used" ? [text(LIKELY_USED, "muted")] : []),
    ];
  }
  if (held.state !== "settled") return [];
  const when = held.settled_ms === null ? "" : ` (${atText(Number(held.settled_ms), now)})`;
  const reading = held.blocked === "usage_reset_unknown" && held.count !== null;
  const own = held.origin === "auto" ? "On its own: " : "";
  return [
    text(`${own}${ENDED[held.outcome ?? ""] ?? "It is not known how the last try ended."}${when}`, "muted"),
    ...(reading ? [text("The new count is read before another can be used.", "muted")] : []),
  ];
}

function second(held: AccountResets, now: number): Tree[] {
  const lately = held.settled_ms !== null && now - Number(held.settled_ms) < HOUR_MS;
  if (held.state !== "settled" || !lately) return [];
  const outcome = held.outcome ?? "";
  if (USED.includes(outcome)) return [text(SECOND, "muted")];
  return MAYBE_USED.includes(outcome) ? [text(MAYBE_SECOND, "muted")] : [];
}

function use(account: string, held: AccountResets, confirm: string, now: number): Tree[] {
  if (confirm === "off") return held.count === 0 ? [] : [text("Using free resets is off.", "muted")];
  const out = held.state === "queued" || held.state === "sent";
  if (!held.ready || out || !actionable(account)) return [];
  const label = held.state === "unknown" ? "Try the same request again" : "Use a free reset";
  const how = confirm === "one_click" ? "now" : "ask";
  return [...second(held, now), row(button(label, `reset:${how}:${account}`, [], { icon: "zap" }))];
}

const atLimit = (account: Account): boolean =>
  [account.five_hour, account.weekly].some((use) => (use?.percent ?? 0) >= 100);

/** The line for each pool whose every account is at its limit, naming who holds a free
 * reset. Inputs: the host, the accounts and the resets. Output: the lines. */
export async function limitedPools(host: Host, accounts: readonly Account[], all: Resets): Promise<Tree[]> {
  if (!accounts.some(atLimit) || all.held === null) return [];
  const read = await pools(host);
  if (!read.ok) return [];
  return read.value.pools.flatMap((pool) => {
    const members = pool.members.map((id) => accounts.find((account) => account.id === id));
    if (members.length === 0 || !members.every((member) => member !== undefined && atLimit(member))) return [];
    const holders = members.flatMap((member) =>
      (all.held?.find((one) => one.account === member?.id)?.count ?? 0) > 0 ? [clean(member?.label ?? "")] : []);
    const who = holders.length === 0 ? "None is known to hold a free reset." : `A free reset is held by ${holders.join(", ")}.`;
    return [el({ kind: "notice", text: `Every account in ${clean(pool.name)} is at its limit. ${who}`, tone: "danger" })];
  });
}

/** What one account shows of its free resets: how many it holds, how the last try stands and
 * the button the Spend confirmation allows. A Claude account has no button. Inputs: the
 * account, the resets and now. Output: the lines, none for an account never asked. */
export function resetLines(account: Account, all: Resets, now: number): Tree[] {
  if (all.held === null) return [text("Couldn't load free resets.", "muted")];
  const held = all.held.find((one) => one.account === account.id);
  if (held === undefined) return [];
  if (account.provider !== "chatgpt") {
    const unread = all.source === "off";
    const count = unread ? "Free resets: not read. Settings, Pools turns reading on." : countLine(held, now);
    return [text(count, "muted"), text("CrazyAgent can't use a Claude free reset. Use it in Claude's own app.", "muted")];
  }
  return [text(countLine(held, now)), ...attemptLines(held, now), ...use(String(account.id), held, all.confirm, now)];
}

/** One press on a reset button. A sheet the owner declines says nothing. Inputs: the host and
 * the action id, `reset:ask:N` or `reset:now:N`. */
export async function resetsAct(host: Host, id: string): Promise<void> {
  const [, how, account = ""] = id.split(":");
  notice = "";
  if (!/^\d+$/u.test(account) || (how !== "ask" && how !== "now")) return;
  const used = await (how === "now" ? spendResetNow : spendReset)(host, BigInt(account));
  if (used.ok) return;
  const code = "code" in used.refusal ? used.refusal.code : "";
  if (!DECLINED.includes(code)) notice = REFUSED[code] ?? "Couldn't use a free reset.";
}
