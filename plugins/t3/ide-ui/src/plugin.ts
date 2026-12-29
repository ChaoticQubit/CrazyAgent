import type { Host } from "../../../../crates/sdk/ts/src/core.ts";
import type { RenderInput, RenderReply } from "../../../../crates/sdk/ts/src/ui.ts";
import { actionable, el, heading, reply, stack } from "../../../../crates/sdk/ts/src/page_kit.ts";

/** The project's IDE tab. It calls nothing: the desktop frame finds the editor box, opens the
 * project's editor over it and draws its progress and failures, so no address or token reaches
 * this plugin. Inputs: the host and the page's project. */
export async function render(_host: Host, input: RenderInput): Promise<RenderReply> {
  const target = input.target;
  const project = target.kind === "project" && actionable(target.id) ? target.id : null;
  return reply(stack(
    heading("IDE"),
    el({ kind: "desktop_only", feature: "editor", title: "Editor", ...(project === null ? {} : { handle: project }) }),
  ));
}

/** The page has no act of its own. */
export async function act(_host: Host): Promise<void> {}
