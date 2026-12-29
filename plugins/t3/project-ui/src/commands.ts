import type { Host } from "../../../../crates/sdk/ts/src/core.ts";
import { commands } from "../../../../crates/sdk/ts/src/generated/projects.ts";
import type { CommandProblem } from "../../../../crates/sdk/ts/src/generated/projects.ts";
import { button, clean, el, heading, row, stack, text } from "../../../../crates/sdk/ts/src/page_kit.ts";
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

/** The command lines of a project's Install & use tab, each on its own row, drawn exactly as
 * listed, with why a line is not offered. Inputs: the host, the project id and the tab being
 * shown. Output: the part to draw under the tab's text, none on another tab. */
export async function commandsSection(host: Host, project: string, selected: string): Promise<Tree[]> {
  if (selected !== "install_and_use") return [];
  const read = await commands(host, project);
  if (!read.ok) {
    const words = `Couldn't load the commands. (${clean(codeOf(read.refusal))})`;
    return [el({ kind: "load_error", text: words }), button("Try again", "retry")];
  }
  const { items, version } = read.value;
  if (version === 0n) return [];
  const rows = items.map((item) =>
    row(text(item.text), ...(item.problem === null ? [] : [text(`Not offered: ${REASONS[item.problem]}`, "muted")])),
  );
  return [
    stack(
      heading("Commands"),
      ...(rows.length === 0 ? [text("No commands found. They are read from shell code blocks.", "muted")] : rows),
    ),
  ];
}
