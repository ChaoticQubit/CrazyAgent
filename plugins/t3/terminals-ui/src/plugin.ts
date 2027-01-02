import type { Host } from "../../../../crates/sdk/ts/src/core.ts";
import { shell } from "../../../../crates/sdk/ts/src/generated/project_policy.ts";
import type { RenderInput, RenderReply } from "../../../../crates/sdk/ts/src/ui.ts";
import { actionable, button, el, heading, reply, row, stack, text } from "../../../../crates/sdk/ts/src/page_kit.ts";

const NO_TERMINALS = "Project terminals are not available on this system yet.";

const BESIDE_HIDDEN = "This project hides a folder, so a terminal can't make, rename or delete anything right beside that folder or directly in the folders above it. It can still change the files that were there when it opened, but not with a program that saves by replacing the file. To change files that came later, open a new shell.";

const GIT_READS = "Git can't stage, commit or switch branches in a terminal here.";

const GIT_WRITES = "Do that in the IDE tab, under Source Control, or in a terminal outside CrazyAgent.";

const GIT_WRITES_OUTSIDE = "Do that in a terminal outside CrazyAgent.";

/** The project's Terminals tab. It asks the host only whether project shells run on this system,
 * whether a hidden folder shuts the folders around it, whether git only reads there and whether the
 * editor runs here:
 * the button's action id and the terminal node are the desktop frame's, which opens the node's
 * shell when the tab appears, lists and closes the terminals itself, so no terminal byte reaches
 * this plugin. Inputs: the host and the page's project. */
export async function render(host: Host, input: RenderInput): Promise<RenderReply> {
  const target = input.target;
  const project = target.kind === "project" && actionable(target.id) ? target.id : null;
  const read = project === null ? null : await shell(host, project);
  const told = read !== null && read.ok ? read.value : null;
  if (told !== null && told.unserved !== null) {
    return reply(stack(heading("Terminals"), text(NO_TERMINALS, "muted")));
  }
  return reply(stack(
    project === null ? heading("Terminals")
      : row(heading("Terminals"), button("New shell", `term:shell:${project}`, [], { icon: "plus" })),
    text("A login shell confined to the project. It keeps running while you look elsewhere.", "muted"),
    ...(told?.git_reads_only ? [text(`${GIT_READS} ${told.editor_runs ? GIT_WRITES : GIT_WRITES_OUTSIDE}`, "muted")] : []),
    ...(told?.hidden_shuts_folder ? [text(BESIDE_HIDDEN, "muted")] : []),
    el({ kind: "desktop_only", feature: "terminal", title: "Terminal", handle: "shell" }),
  ));
}

/** The page has no act of its own. */
export async function act(_host: Host): Promise<void> {}
