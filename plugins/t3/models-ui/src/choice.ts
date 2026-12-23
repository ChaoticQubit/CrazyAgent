import type { Host } from "../../../../crates/sdk/ts/src/core.ts";
import { setLiveMaster, setPlan, setStrategy } from "../../../../crates/sdk/ts/src/generated/model.ts";
import type { AccountPlan, Held, ScheduleView } from "../../../../crates/sdk/ts/src/generated/model.ts";
import { el, heading, stack } from "../../../../crates/sdk/ts/src/page_kit.ts";
import type { Tree } from "../../../../crates/sdk/ts/src/page_kit.ts";
import { field, form, hint, picker, why } from "./common.ts";

const WEEKDAYS = ["Sun", "Mon", "Tue", "Wed", "Thu", "Fri", "Sat"];

export const STRATEGIES = [
  { value: "use_it_or_lose_it", label: "Use it or lose it", hint: "The account whose weekly limit resets soonest goes first, then your rank." },
  { value: "manual_rank", label: "Manual rank", hint: "Accounts go in the order you rank them." },
  { value: "balanced", label: "Balanced", hint: "The account with the least weekly use goes first." },
];

const LIVE_MASTER = [
  { value: "keep", label: "Keep start account", hint: "A live master stays on the account it started on until it restarts." },
  { value: "move_when_idle", label: "Move when idle", hint: "An idle live master moves to its pool's top account once that account is clearly first (under Balanced: at least 5 points less weekly use), at most once every 15 minutes. The conversation carries over, as a summary unless both accounts are subscriptions." },
];

const PINS = [
  { value: "none", label: "None" },
  { value: "use_last", label: "Use last" },
  { value: "never_use", label: "Never use" },
];

export const strategyLabel = (word: string): string =>
  STRATEGIES.find((item) => item.value === word)?.label ?? word;

export const planOf = (view: ScheduleView, account: bigint): AccountPlan =>
  view.accounts.find((plan) => plan.account === account) ?? { account, rank: null, reserve_percent: 0, pin: null };

/** One account's plan in words. Input: the plan. Output: the line. */
function planLine(plan: AccountPlan): string {
  if (plan.pin === "never_use") return "Never used";
  const parts = [
    plan.rank === null ? "No rank" : `Rank ${plan.rank}`,
    plan.reserve_percent === 0 ? "used to 100%" : `keeps ${plan.reserve_percent}% of its week`,
  ];
  if (plan.pin === "use_last") parts.push("used last");
  return parts.join(", ");
}

const atText = (ms: bigint): string => {
  const at = new Date(Number(ms));
  const two = (value: number): string => String(value).padStart(2, "0");
  return `${WEEKDAYS[at.getDay()]} ${two(at.getHours())}:${two(at.getMinutes())}`;
};

/** Why an account is out of its pool's order now. Inputs: the hold and its reserve. Output: the
 * words. */
export function heldLine(held: Held, reserve: number): string {
  const until = held.resets_at_ms === null ? null : atText(held.resets_at_ms);
  if (held.reason === "never_use") return "Never use. You pinned it.";
  if (held.reason === "five_hour_cap") return until === null ? "5-hour cap reached" : `5-hour cap until ${until}`;
  if (reserve > 0) return `Reserve reached (${reserve}%)`;
  return until === null ? "Weekly limit used up" : `Weekly limit used up until ${until}`;
}

export function appChoices(view: ScheduleView): Tree {
  const strategy = STRATEGIES.find((item) => item.value === view.strategy);
  const master = LIVE_MASTER.find((item) => item.value === view.live_master);
  return stack(
    heading("How every pool picks an account"),
    form("form-app", "Save for every pool", "app-strategy", ["app-strategy"],
      picker("segmented", "app-strategy", "How every pool picks an account", STRATEGIES, view.strategy)),
    hint(strategy?.hint ?? ""),
    heading("Live master account"),
    form("form-master", "Save for live masters", "live-master", ["live-master"],
      picker("segmented", "live-master", "Live master account", LIVE_MASTER, view.live_master)),
    hint(master?.hint ?? ""),
  );
}

export function planPanel(view: ScheduleView, account: bigint, name: string): Tree {
  const plan = planOf(view, account);
  const rank = `rank-${account}`;
  const reserve = `reserve-${account}`;
  const pin = `pin-${account}`;
  return el(
    { kind: "card", action: null },
    heading(`Schedule for ${name}`),
    hint(`${planLine(plan)}. Applies in every pool this account is in.`),
    form("form-plan", "Save schedule", "plan-save", [rank, reserve, pin],
      field(rank, "Rank", plan.rank === null ? "" : String(plan.rank)),
      field(reserve, "Reserve %", String(plan.reserve_percent)),
      picker("segmented", pin, `Pin for ${name}`, PINS, plan.pin ?? "none")),
  );
}

type Inputs = { readonly [id: string]: string };

/** Checks and stores one account's typed plan. Inputs: the host, the account and the values.
 * Output: what to say: a problem, or the saved words. */
export async function savePlan(host: Host, account: bigint, inputs: Inputs): Promise<{ readonly ok: boolean; readonly words: string }> {
  const rankText = (inputs[`rank-${account}`] ?? "").trim();
  const reserveText = (inputs[`reserve-${account}`] ?? "").trim().replace(/%$/u, "").trim();
  const pin = inputs[`pin-${account}`] ?? "none";
  if (rankText !== "" && !(/^\d{1,3}$/u.test(rankText) && Number(rankText) >= 1)) {
    return { ok: false, words: "Use a rank from 1 to 999, or leave it empty." };
  }
  if (reserveText !== "" && !/^\d{1,2}$/u.test(reserveText)) {
    return { ok: false, words: "Use a reserve from 0 to 99 percent." };
  }
  const saved = await setPlan(host, {
    account,
    rank: rankText === "" ? null : Number(rankText),
    reserve_percent: Number(reserveText),
    pin: pin === "none" ? null : pin,
  });
  return saved.ok ? { ok: true, words: "Schedule saved." } : { ok: false, words: why(saved.refusal) };
}

export async function saveChoice(host: Host, id: string, inputs: Inputs): Promise<{ readonly ok: boolean; readonly words: string }> {
  const saved = id === "app-strategy"
    ? await setStrategy(host, null, inputs["app-strategy"] ?? "")
    : await setLiveMaster(host, inputs["live-master"] ?? "");
  if (!saved.ok) return { ok: false, words: why(saved.refusal) };
  return { ok: true, words: id === "app-strategy" ? "Every pool now defaults to it." : "Live master account saved." };
}

