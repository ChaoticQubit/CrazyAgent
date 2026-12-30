import type { Host } from "../../../../crates/sdk/ts/src/core.ts";
import type { MoneySettings } from "../../../../crates/sdk/ts/src/generated/model.ts";
import { button, clean, el, heading, list, listRow, stack, text } from "../../../../crates/sdk/ts/src/page_kit.ts";
import type { Tree } from "../../../../crates/sdk/ts/src/page_kit.ts";
import { choice, saveNotice, stored } from "./money.ts";
import type { Field } from "./money.ts";
import { allAccounts } from "./metrics.ts";
import { heldResets, limitedPools, resetLines, resetNotice } from "./resets.ts";

const CONFIRM_HELP: Readonly<Record<string, string>> = {
  confirm_each: "Each free reset asks you before CrazyAgent uses it.",
  one_click: "A free reset is used as soon as you click.",
  off: "CrazyAgent never uses a free reset. Use them in the provider's own app.",
};
const ALL_LIMITED_HELP: Readonly<Record<string, string>> = {
  notice: "When every account in a pool is at its limit, Pools names the accounts that hold a free reset.",
  no_hint: "Nothing is shown when every account in a pool is at its limit.",
  auto_spend: "When every account in a pool is at its limit, CrazyAgent uses one free reset on its own: at most once an hour per pool, once per limit window per account, and only on a fresh count. A reset you use yourself counts too.",
};
const TERMS = "Anthropic may treat this as against its terms, and the risk falls on your Claude accounts.";
const SOURCE_HELP: Readonly<Record<string, string>> = {
  off: "CrazyAgent never asks for Claude free resets, and Claude accounts say off in Settings. Don't read is the default.",
  through_claude_code: `Until Claude Code can report free resets itself, CrazyAgent asks Anthropic as Claude Code, the same as As Claude Code. ${TERMS}`,
  as_claude_code: `CrazyAgent asks Anthropic for free resets as Claude Code, the way Claude Code itself asks. ${TERMS}`,
};

const line = (field: Field, label: string, value: string, help = ""): Tree =>
  listRow(null, choice(field, label, value), ...(help === "" ? [] : [text(help, "muted")]));

/** The free resets of each account that is asked for them. Input: the host and the stored
 * settings. Output: the lines. */
async function held(host: Host, settings: MoneySettings): Promise<Tree[]> {
  const all = await allAccounts(host);
  const resets = await heldResets(host, settings.spend_confirm, settings.resets_source);
  if (all === null || resets.held === null) return [text("Couldn't load free resets.", "muted")];
  const now = Date.now();
  const rows = all.flatMap((account) => {
    const lines = resetLines(account, resets, now);
    return lines.length === 0 ? [] : [listRow(null, text(clean(account.label)), ...lines)];
  });
  const notices = settings.all_limited === "notice" ? await limitedPools(host, all, resets) : [];
  return rows.length === 0 ? [...notices] : [...notices, ...resetNotice(), list(...rows)];
}

/** Each account's free resets and the three settings for them. Input: the host. Output: the
 * tree. */
export async function spendPage(host: Host): Promise<Tree> {
  const settings = await stored(host);
  if (settings === null) {
    return stack(el({ kind: "load_error", text: "Couldn't load your free resets settings." }), button("Try again", "retry"));
  }
  const spendingOff = settings.spend_confirm === "off" && settings.all_limited === "auto_spend";
  const limitedHelp = spendingOff
    ? "Spending is off, so CrazyAgent never uses a free reset on its own."
    : ALL_LIMITED_HELP[settings.all_limited];
  return stack(
    heading("Free resets"),
    text("Some accounts hold free resets that start their limits over. These choose how CrazyAgent uses them.", "muted"),
    ...(await held(host, settings)),
    list(
      line("spend_confirm", "Spend confirmation", settings.spend_confirm, CONFIRM_HELP[settings.spend_confirm]),
      line("all_limited", "When every pool account is limited", settings.all_limited, limitedHelp),
      line("resets_source", "Claude free resets", settings.resets_source, SOURCE_HELP[settings.resets_source]),
    ),
    ...saveNotice(),
  );
}
