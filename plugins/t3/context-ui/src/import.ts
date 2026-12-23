import type { Host } from "../../../../crates/sdk/ts/src/core.ts";
import { instructionFile } from "../../../../crates/sdk/ts/src/generated/project_policy.ts";
import { offer } from "./editor.ts";
import { failure, words } from "./text.ts";

/** The instruction files of a project an import reads, as the host names them. */
const FILES = ["CLAUDE.md", ".claude/CLAUDE.md", "AGENTS.md", "CLAUDE.local.md"];

/** Reads the project's own instruction files and offers their text, each under its name, for
 * the end of the editor. Files that could not be read are named with the reason; nothing is
 * moved or saved. Inputs: the host, the project and the fields the action sent. Output:
 * none. */
export async function importFiles(host: Host, project: string, inputs: Readonly<Record<string, string>>): Promise<void> {
  const found: string[] = [];
  const left: string[] = [];
  for (const name of FILES) {
    const read = await instructionFile(host, project, name);
    if (!read.ok) return offer(inputs, null, failure("Couldn't read your project's files.", read.refusal));
    if (!read.value.found) continue;
    const refused = read.value.refused;
    const body = read.value.chunks.join("").trim();
    if (refused !== null) left.push(`${name}: ${words(refused)}`);
    else if (body !== "") found.push(`### Imported from ${name}\n\n${body}`);
  }
  if (found.length === 0) {
    return offer(inputs, null, left.length === 0 ? "No instruction files found in this project." : left.join(" "));
  }
  offer(inputs, {
    title: "Instructions from your project's files",
    about: "They go after the editor's text. The files stay where they are and nothing is saved until you click Save.",
    text: found.join("\n\n"),
    append: true,
  }, left.join(" "));
}
