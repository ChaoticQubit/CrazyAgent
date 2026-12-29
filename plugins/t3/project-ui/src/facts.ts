import type { SetupFields } from "../../../../crates/sdk/ts/src/generated/projects.ts";
import { actionable, button, clean, el, heading, row } from "../../../../crates/sdk/ts/src/page_kit.ts";
import type { Tree } from "../../../../crates/sdk/ts/src/page_kit.ts";
import { PLATFORMS } from "./common.ts";

const RESEARCH: { readonly [kind: string]: string } = {
  market_research: "Market research", competitor_research: "Competitor research",
  design_research: "Design research", tech_stack_research: "Tech stack research",
};

/** The facts set at a project's setup, shown beside its overview, with the way to change them.
 * Inputs: the project id and its setup. Output: the card. */
export function factsCard(id: string, fields: SetupFields): Tree {
  const platforms = PLATFORMS.filter((each) => fields.platforms.includes(each.value)).map((each) => each.label);
  const research = fields.research.map((kind) => RESEARCH[kind] ?? clean(kind));
  const fact = (key: string, value: string) => ({ key, value: value || "None", tone: "normal" as const });
  return el(
    { kind: "card" },
    heading("Details"),
    el({
      kind: "kv",
      rows: [
        fact("Tech stack", clean(fields.tech_stack.join(", "))),
        fact("Platforms", platforms.join(", ")),
        fact("Research", research.join(", ")),
      ],
    }),
    ...(actionable(id) ? [row(button("Change", `go:project:settings:${id}`))] : []),
  );
}
