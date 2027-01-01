import type { Host } from "../../../../crates/sdk/ts/src/core.ts";
import { shell } from "../../../../crates/sdk/ts/src/generated/project_policy.ts";
import type { RenderInput, RenderReply } from "../../../../crates/sdk/ts/src/ui.ts";
import { actionable, button, el, heading, reply, row, stack, text } from "../../../../crates/sdk/ts/src/page_kit.ts";
import type { Tree } from "../../../../crates/sdk/ts/src/page_kit.ts";

const NOT_ON_THIS_SYSTEM = "Project terminals run only on macOS in this version. To work here, start an agent: it opens in a terminal of its own.";

const NO_TERMINALS = "Terminals are not available on this system yet.";

/** The tab where this system runs no project shell but serves agents: why, and the way to them.
 * Input: the project. Output: the page's parts. */
function unserved(project: string | null): Tree {
  return stack(
    project === null ? heading("Terminals") : row(heading("Terminals"), button("Open Agents", `go:project:agents:${project}`)),
    text(NOT_ON_THIS_SYSTEM, "muted"),
  );
}

/** The project's Terminals tab. It asks the host only whether project shells run on this system:
 * the button's action id and the terminal node are the desktop frame's, which opens the node's
 * shell when the tab appears, lists and closes the terminals itself, so no terminal byte reaches
 * this plugin. Inputs: the host and the page's project. */
export async function render(host: Host, input: RenderInput): Promise<RenderReply> {
  const target = input.target;
  const project = target.kind === "project" && actionable(target.id) ? target.id : null;
  const read = project === null ? null : await shell(host, project);
  if (read !== null && read.ok && read.value === "terminal_shell_unserved") return reply(unserved(project));
  if (read !== null && read.ok && read.value === "terminal_unserved") {
    return reply(stack(heading("Terminals"), text(NO_TERMINALS, "muted")));
  }
  return reply(stack(
    project === null ? heading("Terminals")
      : row(heading("Terminals"), button("New shell", `term:shell:${project}`, [], { icon: "plus" })),
    text("A login shell confined to the project. It keeps running while you look elsewhere.", "muted"),
    el({ kind: "desktop_only", feature: "terminal", title: "Terminal", handle: "shell" }),
  ));
}

/** The page has no act of its own. */
export async function act(_host: Host): Promise<void> {}
