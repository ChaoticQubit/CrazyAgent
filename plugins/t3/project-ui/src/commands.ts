import type { Host } from "../../../../crates/sdk/ts/src/core.ts";
import { shell } from "../../../../crates/sdk/ts/src/generated/project_policy.ts";
import { commands } from "../../../../crates/sdk/ts/src/generated/projects.ts";
import type { CommandProblem } from "../../../../crates/sdk/ts/src/generated/projects.ts";
import { actionable, button, clean, el, heading, list, listRow, row, stack, text } from "../../../../crates/sdk/ts/src/page_kit.ts";
import type { Tree } from "../../../../crates/sdk/ts/src/page_kit.ts";
import { codeOf } from "./common.ts";

const REASONS: { readonly [problem in CommandProblem]: string } = {
  part_of_longer_command: "it may be part of a longer command above it.",
  too_long: "it is longer than 512 bytes.",
  line_break: "it holds a line break.",
  hidden_character: "it holds a hidden or direction character.",
  look_alike_character: "it holds a character that is not plain English text and can look like another.",
  chaining: "it chains, pipes or runs in the background.",
  redirect: "it redirects to or from a file.",
  variable: "the shell would replace part of it with something else.",
  substitution: "it runs another command inside it.",
  backslash: "it holds a backslash.",
  wildcard: "it holds wildcards or braces the shell expands.",
  comment: "a # can hide part of it.",
  history: "it can repeat an earlier command.",
  open_quote: "a quote is not closed.",
  leading_dash: "it starts with a dash.",
  assignment: "it starts by setting a variable.",
  keyword: "it is shell syntax, not one command.",
  not_a_program: "it does not start with a program's name.",
};

/** The problems of a line whose text here is not the text the overview holds. */
const CHANGED: ReadonlySet<CommandProblem | null> = new Set<CommandProblem | null>([
  "part_of_longer_command", "too_long", "line_break", "hidden_character", "look_alike_character",
]);

const UNSEEN = /(?!\t)[\p{Cc}\p{Cf}\p{Zl}\p{Zp}]/u;
const OFF = "Running commands is turned off for this project.";
const ELSEWHERE = "To run a command, use the desktop app.";
const NOT_ON_THIS_SYSTEM = "Run is not offered: project shells run only on macOS in this version.";
const NO_SHELL = "Run is not offered: a project shell cannot open on this computer.";

/** Whether the rows get a Run button, and what is said once above them when they do not.
 * Inputs: the host, the project id and whether the page is drawn by the desktop app. */
async function offer(host: Host, project: string, desktop: boolean): Promise<{ readonly run: boolean; readonly why: Tree[] }> {
  const no = (...why: Tree[]) => ({ run: false, why });
  if (!desktop) return no(text(ELSEWHERE, "muted"));
  if (!actionable(project)) return no();
  const read = await shell(host, project);
  if (!read.ok) {
    return no(el({ kind: "load_error", text: "Couldn't tell whether commands can run here." }), button("Try again", "retry"));
  }
  if (read.value === null) return { run: true, why: [] };
  return no(text(read.value === "terminal_shell_unserved" ? NOT_ON_THIS_SYSTEM : NO_SHELL, "muted"));
}

/** The Install & use tab's command lines, each on its own row with Copy, then why it is not
 * offered or a Run and a Run in editor button that name the list's version and the line's place, never its text. Inputs: the
 * host, the project id, the tab shown and whether the desktop app draws it. Output: the part
 * drawn under the tab's text, none on another tab. */
export async function commandsSection(host: Host, project: string, selected: string, desktop: boolean): Promise<Tree[]> {
  if (selected !== "install_and_use") return [];
  const read = await commands(host, project);
  if (!read.ok) {
    const words = `Couldn't load the commands. (${clean(codeOf(read.refusal))})`;
    return [el({ kind: "load_error", text: words }), button("Try again", "retry")];
  }
  const { items, mode, version } = read.value;
  if (version === 0n) return [];
  const offered = items.some((item) => item.problem === null);
  const { run, why } = !offered ? { run: false, why: [] }
    : mode === "off" ? { run: false, why: [text(OFF, "muted")] }
    : await offer(host, project, desktop);
  const rows = items.map((item, at) => {
    const shown = UNSEEN.test(item.text) ? clean(item.text) : item.text;
    return listRow("terminal", row(
      text(shown),
      ...(desktop && shown === item.text && !CHANGED.has(item.problem) ? [button("Copy", `copy-line:${at}`)] : []),
      ...(item.problem !== null ? [text(`Not offered: ${REASONS[item.problem]}`, "muted")]
        : run ? [
          button("Run", `term:run:${project}:${version}:${at}`),
          button("Run in editor", `editor:run:${project}:${version}:${at}`, [], { look: "quiet" }),
        ] : []),
    ));
  });
  return [
    stack(
      heading("Commands"),
      ...why,
      ...(rows.length === 0 ? [text("No commands found. They are read from shell code blocks.", "muted")] : [list(...rows)]),
    ),
  ];
}
