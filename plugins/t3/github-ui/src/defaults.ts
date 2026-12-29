import type { Host, Refusal } from "../../../../crates/sdk/ts/src/core.ts";
import { defaults, saveDefaults } from "../../../../crates/sdk/ts/src/generated/github.ts";
import type { RuleChoice } from "../../../../crates/sdk/ts/src/generated/github.ts";
import { button, el, heading, row, text } from "../../../../crates/sdk/ts/src/page_kit.ts";
import type { Tree } from "../../../../crates/sdk/ts/src/page_kit.ts";
import { codeOf, notice, ruleLabel, sentence } from "./common.ts";

/** The one rule the standard setup leaves off. */
const NOT_STANDARD = "signed_commits";

let note = "";

/** The card of the branch rules a new repository starts with, each saved on its click. Input:
 * the bound host. Output: the card, or nothing when there is no rule to show. */
export async function defaultsCard(host: Host): Promise<readonly Tree[]> {
  const read = await defaults(host);
  if (read.ok && read.value.length === 0) return [];
  const kids: readonly Tree[] = read.ok
    ? [
      text("A project you publish starts with these branch rules.", "muted"),
      ...read.value.map(({ rule, on }) => el({
        kind: "switch", id: `default.${rule}`, label: ruleLabel(rule), on,
        change: { id: `rules-default:${rule}`, inputs: [`default.${rule}`] },
      })),
      row(button("Use the standard setup", "rules-standard")),
    ]
    : [notice("Couldn't load the rules for new repositories.")];
  return [el({ kind: "card", action: null }, heading("New repositories"), ...(note === "" ? [] : [notice(sentence(note))]), ...kids)];
}

async function standard(host: Host): Promise<readonly RuleChoice[] | Refusal> {
  const read = await defaults(host);
  return read.ok ? read.value.map(({ rule }) => ({ rule, on: rule !== NOT_STANDARD })) : read.refusal;
}

/** Saves a default switch or the standard setup. Inputs: the bound host, the action id and the
 * form's inputs. Output: none. */
export async function defaultsAct(host: Host, id: string, inputs: Readonly<Record<string, string>>): Promise<void> {
  note = "";
  const [verb, rule = ""] = id.split(":");
  const rules = verb === "rules-standard" ? await standard(host) : [{ rule, on: inputs[`default.${rule}`] === "true" }];
  if (!Array.isArray(rules)) {
    note = codeOf(rules as Refusal);
    return;
  }
  const done = await saveDefaults(host, rules as readonly RuleChoice[]);
  if (!done.ok) note = codeOf(done.refusal);
}
