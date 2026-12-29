import type { Host } from "../../../../crates/sdk/ts/src/core.ts";
import { checkLimits, setReset } from "../../../../crates/sdk/ts/src/generated/model.ts";
import type { Account, LimitRead, WindowUse } from "../../../../crates/sdk/ts/src/generated/model.ts";
import { actionable, button, clean, el, heading, row, stack, text } from "../../../../crates/sdk/ts/src/page_kit.ts";
import type { Tree } from "../../../../crates/sdk/ts/src/page_kit.ts";

const NEAR_LIMIT_PERCENT = 80;
const FULL_PERCENT = 100;
const WEEKDAY_REACH_MS = 6 * 86_400_000;
const RESET_TEXT = /^(\d{4})-(\d{2})-(\d{2})[ T](\d{2}):(\d{2})$/u;
const WHY: Readonly<Record<string, string>> = {
  usage_sign_in_lapsed: "this account is signed out. Sign in again",
  usage_rate_limited: "the provider got too many requests",
  usage_unreachable: "no network, or the provider did not answer",
  usage_reply_invalid: "the provider's answer could not be read",
};
const WHY_ELSE = "the provider could not give the limits";
const WEEKDAY = new Intl.DateTimeFormat("en-US", { weekday: "short" });

let editing: { readonly account: string; readonly window: string } | null = null;
let notice: { readonly words: string; readonly tone: "success" | "danger" } | null = null;

const pad = (value: number): string => String(value).padStart(2, "0");

/** A time on the clock: alone for today, with the weekday under six days away, else with
 * the date. Inputs: the time and now. Output: the words. */
function atText(atMs: number, now: number): string {
  const at = new Date(atMs);
  const time = `${pad(at.getHours())}:${pad(at.getMinutes())}`;
  if (at.toDateString() === new Date(now).toDateString()) return time;
  if (Math.abs(atMs - now) < WEEKDAY_REACH_MS) return `${WEEKDAY.format(at)} ${time}`;
  return `${at.getFullYear()}-${pad(at.getMonth() + 1)}-${pad(at.getDate())} ${time}`;
}

/** One window: its used share as a bar with the words that say it, or the words alone when no
 * share was read. Inputs: its name, what was read of it, and now. Output: the tree. */
function windowUse(label: string, use: WindowUse | null, now: number): Tree {
  if (use === null) return text(`${label}: not reported`);
  const at = use.resets_at_ms === null ? null : atText(Number(use.resets_at_ms), now);
  if (use.percent === null) return text(`${label}: not reported since the reset at ${at}`);
  const when = at === null ? "when last read, reset time not reported" : `, resets ${at}`;
  return el({
    kind: "meter", label, percent: Math.min(FULL_PERCENT, use.percent),
    text: `${use.percent}% used${at === null ? " " : ""}${when}`,
    tone: use.percent >= FULL_PERCENT ? "danger" : use.percent >= NEAR_LIMIT_PERCENT ? "warning" : "accent",
  });
}

function editor(account: string, window: string): Tree {
  const field = `at-${account}-${window}`;
  return row(
    el({ kind: "field", id: field, label: "Resets at (YYYY-MM-DD HH:MM)", value: "", multiline: false }),
    button("Save", `save:${account}:${window}`, [field], { look: "primary" }),
    button("Use provider's time", `clear:${account}:${window}`),
    button("Cancel", "cancel", [], { look: "quiet" }),
  );
}

function windowRows(account: string, window: string, label: string, use: WindowUse | null, now: number): Tree {
  const near = use !== null && use.percent !== null && use.percent >= NEAR_LIMIT_PERCENT;
  const said = [
    windowUse(label, use, now),
    ...(near ? [el({ kind: "status_chip", text: "Near limit", tone: "warning" })] : []),
  ];
  if (!actionable(account)) return row(...said);
  if (editing?.account === account && editing.window === window) return stack(row(...said), editor(account, window));
  const set = button("Set reset time", `edit:${account}:${window}`, [], { look: "quiet", icon: "clock" });
  return row(...said, set);
}

/** When an account's limits were last read, why the last try failed and when the next one
 * can go out. Inputs: what is held of its reads and now. Output: the lines. */
function readLines(read: LimitRead, now: number): Tree[] {
  const when = (ms: bigint): string => atText(Number(ms), now);
  const lines = [text(read.read_ms === null ? "Not read yet" : `Last read ${when(read.read_ms)}`, "muted")];
  if (read.failed !== null && read.tried_ms !== null) {
    lines.push(text(`Check at ${when(read.tried_ms)} failed: ${WHY[read.failed] ?? WHY_ELSE}.`, "danger"));
  }
  if (read.asked) lines.push(text("Checking now", "muted"));
  else if (Number(read.next_ms) > now) lines.push(text(`Can be checked again from ${when(read.next_ms)}`, "muted"));
  return lines;
}

function accountCard(account: Account, read: LimitRead | undefined, now: number): Tree {
  const id = String(account.id);
  const chips = [
    ...(account.limited ? [el({ kind: "status_chip", text: "At a limit", tone: "warning" })] : []),
    ...(account.signed_in ? [] : [el({ kind: "status_chip", text: "Not signed in", tone: "muted" })]),
  ];
  return el(
    { kind: "card" },
    row(heading(clean(account.label)), ...chips),
    windowRows(id, "five_hour", "5-hour", account.five_hour, now),
    windowRows(id, "weekly", "Weekly", account.weekly, now),
    ...(read === undefined ? [] : readLines(read, now)),
  );
}

/** Each account's card: how much of each usage window is used, when it resets, the owner's
 * reset time and when it was last checked, under a button that checks now. Inputs: the
 * accounts, their reads or null when refused, and now. Output: the section. */
export function limitsSection(all: readonly Account[], reads: readonly LimitRead[] | null, now: number): Tree[] {
  return [
    row(
      heading("Account limits"),
      ...(reads === null || reads.length === 0 ? [] : [button("Check limits now", "check", [], { icon: "refresh-cw" })]),
    ),
    ...(reads === null ? [text("Couldn't load when limits were last checked.", "muted")] : []),
    ...(notice === null ? [] : [el({ kind: "notice", text: notice.words, tone: notice.tone })]),
    ...(all.length === 0 ? [text("No accounts yet.", "muted")] : all.map((account) => accountCard(account, reads?.find((read) => read.account === account.id), now))),
  ];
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

/** One press on a limit card; any other press only drops the last notice. Inputs: the
 * host, the action id and the typed inputs. */
export async function limitsAct(host: Host, id: string, inputs: Readonly<Record<string, unknown>>): Promise<void> {
  const [verb, account = "", window = ""] = id.split(":");
  notice = null;
  if (verb === "edit") editing = { account, window };
  else if (verb === "cancel") editing = null;
  else if (verb === "check") {
    const asked = await checkLimits(host);
    if (!asked.ok) notice = { words: "Couldn't check the limits.", tone: "danger" };
  }
  else if (verb === "clear") await store(host, account, window, null);
  else if (verb === "save") {
    const typed = typedTime(String(inputs[`at-${account}-${window}`] ?? ""), Date.now());
    if ("why" in typed) notice = { words: typed.why, tone: "danger" };
    else await store(host, account, window, BigInt(typed.at));
  }
}
