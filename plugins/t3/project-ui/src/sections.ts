import { actionable, button, row, stack, text } from "../../../../crates/sdk/ts/src/page_kit.ts";
import type { Tree } from "../../../../crates/sdk/ts/src/page_kit.ts";
import type { RenderInput } from "../../../../crates/sdk/ts/src/ui.ts";

/** Every section of a project's Settings in list order, by the tab it is placed on. */
const SECTIONS: readonly (readonly [string, string])[] = [
  ["settings", "General"], ["settings-overview", "Overview"], ["settings-pool", "Pool"], ["settings-mcp", "MCP servers"], ["settings-skills", "Skills and hooks"],
  ["settings-memory", "Memory"],
  ["settings-access", "Agent access"], ["settings-sandbox", "Sandbox"], ["settings-github", "GitHub"], ["settings-remove", "Remove project"],
];

/** A section under the ways to the others, in two rows so that a terminal of 80 columns shows
 * them all. Only the terminal app gets them, since the window has its list beside the page.
 * Inputs: the render input, the section's tab and its tree. Output: the page's tree. */
export function underSections(input: Pick<RenderInput, "client" | "target">, tab: string, drawn: Tree): Tree {
  const { client, target } = input;
  if (client !== "tui" || target.kind !== "project" || !actionable(target.id)) return drawn;
  const ways = SECTIONS.map(([each, label]) => each === tab ? text(label, "accent") : button(label, `go:project:${each}:${target.id}`));
  return stack(stack(row(...ways.slice(0, 5)), row(...ways.slice(5))), drawn);
}
