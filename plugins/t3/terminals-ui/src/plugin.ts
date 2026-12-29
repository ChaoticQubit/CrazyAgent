import type { Host } from "../../../../crates/sdk/ts/src/core.ts";
import type { RenderInput, RenderReply } from "../../../../crates/sdk/ts/src/ui.ts";
import { actionable, button, el, heading, reply, row, stack, text } from "../../../../crates/sdk/ts/src/page_kit.ts";

/** The project's Terminals tab. It calls nothing: the button's action id and the terminal
 * node are the desktop frame's, which opens the node's shell when the tab appears, lists and closes the terminals itself, so no
 * terminal byte reaches this plugin. Inputs: the host and the page's project. */
export async function render(_host: Host, input: RenderInput): Promise<RenderReply> {
  const target = input.target;
  const project = target.kind === "project" && actionable(target.id) ? target.id : null;
  return reply(stack(
    project === null ? heading("Terminals")
      : row(heading("Terminals"), button("New shell", `term:shell:${project}`, [], { icon: "plus" })),
    text("A login shell confined to the project. It keeps running while you look elsewhere.", "muted"),
    el({ kind: "desktop_only", feature: "terminal", title: "Terminal", handle: "shell" }),
  ));
}

/** The page has no act of its own. */
export async function act(_host: Host): Promise<void> {}
