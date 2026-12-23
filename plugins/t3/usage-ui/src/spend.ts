import type { Host } from "../../../../crates/sdk/ts/src/core.ts";
import { button, el, heading, stack, text } from "../../../../crates/sdk/ts/src/page_kit.ts";
import type { Tree } from "../../../../crates/sdk/ts/src/page_kit.ts";
import { choice, saveNotice, stored } from "./money.ts";
import type { Option } from "./money.ts";

const CONFIRM: readonly Option[] = [["confirm_each", "Confirm each"], ["one_click", "One click"], ["off", "Off"]];
const ALL_LIMITED: readonly Option[] = [["notice", "Notice"], ["no_hint", "No hint"], ["auto_spend", "Spend on its own"]];
const SOURCES: readonly Option[] = [
  ["off", "Don't read"], ["through_claude_code", "Through Claude Code"], ["as_claude_code", "As Claude Code"],
];

const CONFIRM_HELP: Readonly<Record<string, string>> = {
  confirm_each: "Each free reset asks you before CrazyAgent uses it.",
  one_click: "A free reset is used as soon as you click.",
  off: "CrazyAgent never uses a free reset. Use them in the provider's own app.",
};
const ALL_LIMITED_HELP: Readonly<Record<string, string>> = {
  notice: "When every account in a pool is at its limit, Pools names the accounts that hold a free reset.",
  no_hint: "Nothing is shown when every account in a pool is at its limit.",
  auto_spend: "When every account in a pool is at its limit, CrazyAgent uses one free reset on its own: at most once an hour per pool, once per limit window per account, and only on a fresh count.",
};
const TERMS = "Anthropic may treat this as against its terms, and the risk falls on your Claude accounts.";
const SOURCE_HELP: Readonly<Record<string, string>> = {
  off: "CrazyAgent never asks for Claude free resets, and Claude accounts say off in Settings. Don't read is the default.",
  through_claude_code: `Until Claude Code can report free resets itself, CrazyAgent asks Anthropic as Claude Code, the same as As Claude Code. ${TERMS}`,
  as_claude_code: `CrazyAgent asks Anthropic for free resets as Claude Code, the way Claude Code itself asks. ${TERMS}`,
};

/** The three free resets settings. Input: the host. Output: the tree. */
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
    choice("spend_confirm", "Spend confirmation", CONFIRM, settings.spend_confirm, CONFIRM_HELP[settings.spend_confirm]),
    choice("all_limited", "When every pool account is limited", ALL_LIMITED, settings.all_limited, limitedHelp),
    choice("resets_source", "Claude free resets", SOURCES, settings.resets_source, SOURCE_HELP[settings.resets_source]),
    ...saveNotice(),
  );
}
