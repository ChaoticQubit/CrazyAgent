import type { Refusal, Result } from "../../../../crates/sdk/ts/src/core.ts";
import { accounts } from "../../../../crates/sdk/ts/src/generated/model.ts";
import type { Account } from "../../../../crates/sdk/ts/src/generated/model.ts";
import { button, clean, el, stack, text } from "../../../../crates/sdk/ts/src/page_kit.ts";
import type { Tree } from "../../../../crates/sdk/ts/src/page_kit.ts";
import { UNWRITTEN } from "../../../../crates/sdk/ts/src/picks.ts";
import type { Choice, Tone } from "../../../../crates/sdk/ts/src/ui.ts";

const PAGE_SIZE = 32;
const PAGES_MAX = 2;

const WORDS: { readonly [code: string]: string } = {
  account_name_invalid: "Use an account name of up to 60 characters on one line.",
  account_url_invalid: "Enter a full URL that starts with https://, or http://127.0.0.1 for this computer.",
  account_url_required: "Enter a full URL that starts with https://, or http://127.0.0.1 for this computer.",
  account_url_port_refused: "Use the server's https port, such as 443. Ports 80, 988 and 32526 on another machine are refused, since cloud metadata services answer there.",
  account_local_url_required: "Enter a URL on this computer, such as http://127.0.0.1:11434.",
  account_model_required: "Choose a model.",
  account_model_invalid: "Use a model name without spaces.",
  account_models_unavailable: "Couldn't list models at this URL. Type the model name instead.",
  account_check_unsupported: "This account can't be checked.",
  account_key_missing: "This account has no saved key.",
  account_not_found: "This account is gone.",
  account_busy: "This account is already being saved.",
  account_key_unsaved: "Couldn't save the key in the keychain, so no account was added.",
  account_key_kept: "The keychain didn't remove its key, so the account is kept.",
  account_plan_invalid: "That rank or reserve isn't valid.",
  pool_members_invalid: "A pool can hold up to 15 accounts. Remove one to add another.",
  pool_not_found: "This pool is gone.",
  agents_sign_ins_full: "Too many sign-ins are open. Finish or cancel one first.",
  agents_sign_in_failed: "Sign-in didn't finish.",
  agents_sign_in_keychain: "Couldn't prepare the keychain this account signs in to.",
  agents_sign_in_code_invalid: "Paste the code exactly as Claude shows it.",
  agents_sign_in_not_waiting: "This sign-in isn't waiting for a code.",
  agents_sign_out_unconfirmed: "Signed out here, but the program didn't confirm it.",
  agents_no_account: "This account is gone.",
  exec_program_missing: "Its program isn't installed. Install it in Settings, Harnesses.",
  exec_program_replaceable:
    "Someone else who uses this computer could replace its program, so CrazyAgent didn't start it. Install it again in its usual folder, or let only you and administrators change that folder, then try again.",
  exec_program_second_name:
    "Its program has a second name on this disk, and a change made under that name would change it too, so CrazyAgent didn't start it. If you installed it with pnpm, install it again with npm. Otherwise install it again with its own installer. Then try again.",
  capability_needs_owner: "Not confirmed, so nothing changed.",
  owner_declined: "Not confirmed, so nothing changed.",
};

/** Words for a refused call. Input: the refusal. Output: the sentence. */
export function why(refusal: Refusal): string {
  const code = "code" in refusal ? refusal.code : refusal.kind;
  return Object.hasOwn(WORDS, code) ? WORDS[code] as string : `It didn't work (${clean(code)}).`;
}

/** Why a picked choice was not saved, with no code. Input: the refusal. Output: the words. */
export function pickRefused(refusal: Refusal): string {
  const code = "code" in refusal ? refusal.code : refusal.kind;
  return Object.hasOwn(WORDS, code) ? `Your pick wasn't saved. ${WORDS[code] as string}` : UNWRITTEN;
}

/** Up to 64 accounts in seq order. Inputs: the host and the seq to start after. Output: the
 * accounts and whether more follow, or the first refusal. */
export async function allAccounts(
  host: Parameters<typeof accounts>[0],
  after: bigint | null,
): Promise<Result<{ readonly items: readonly Account[]; readonly more: boolean }>> {
  const items: Account[] = [];
  let from = after;
  for (let page = 0; page < PAGES_MAX; page += 1) {
    const read = await accounts(host, from, PAGE_SIZE);
    if (!read.ok) return read;
    items.push(...read.value.items);
    const last = read.value.items.at(-1);
    if (!read.value.more || last === undefined) return { ok: true, value: { items, more: false } };
    from = last.id;
  }
  return { ok: true, value: { items, more: true } };
}

export const andList = (names: readonly string[]): string =>
  names.length <= 1 ? names.join("") : `${names.slice(0, -1).join(", ")} and ${names.at(-1)}`;

export const note = (value: string, tone: Tone = "muted"): readonly Tree[] =>
  value === "" ? [] : [el({ kind: "notice", text: clean(value), tone })];

export const failed = (message: string): Tree =>
  stack(el({ kind: "load_error", text: message }), button("Try again", "retry"));

export const field = (id: string, label: string, value: string): Tree =>
  el({ kind: "field", id, label, value: value.replace(/[\p{Cc}\p{Cf}]/gu, " "), multiline: false });

export const hint = (value: string): Tree => text(value, "muted");

export function picker(
  kind: "select" | "segmented",
  id: string,
  label: string,
  offered: readonly Choice[],
  value: string,
  change?: string,
): Tree {
  const choices = offered.map((choice) => ({ value: choice.value, label: choice.label }));
  const selected = Math.max(0, choices.findIndex((choice) => choice.value === value));
  return el({ kind, id, label, choices, selected, ...(change === undefined ? {} : { change: { id: change, inputs: [id] } }) });
}

export const form = (id: string, label: string, action: string, inputs: readonly string[], ...kids: readonly Tree[]): Tree =>
  el({ kind: "form", id, label, submit: { id: action, inputs } }, ...kids);
