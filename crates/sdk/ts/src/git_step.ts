import type { Host, Refusal } from "./core.ts";
import { createRepository, repository } from "./generated/agent_desk.ts";
import type { Repository } from "./generated/agent_desk.ts";
import { button, clean, heading, row, text } from "./page_kit.ts";
import type { Tree } from "./page_kit.ts";

let drawn: { readonly project: string; readonly held: Repository } | null = null;

const listed = (title: string, lines: readonly string[]): Tree[] =>
  lines.length === 0 ? [] : [text(title, "muted"), ...lines.map((line) => text(clean(line)))];

const why = (path: string): string => {
  if (path.startsWith("and ")) return path;
  return path.endsWith("/")
    ? `${path} (a git repository of its own)`
    : `${path} (looks like it holds a secret)`;
};

/** The step a project needs before agents can start in it: what its first commit would hold,
 * what stays out and why, and the button that asks the owner to make it. Nothing once the
 * project has a commit, or when its state can't be read. Inputs: the bound host, the project
 * and the button's action id. Output: the nodes. */
export async function gitStep(host: Host, project: string, action: string): Promise<Tree[]> {
  drawn = null;
  const read = await repository(host, project);
  if (!read.ok || read.value.state === "ready") return [];
  const held = read.value;
  drawn = { project, held };
  const missing = held.state === "no_repository" ? "a git repository" : "a first commit";
  return [
    heading("Before agents can start"),
    text(`Agents work from a git commit, and this project needs ${missing}. Nothing in your folder changes until you confirm.`),
    ...(held.commit.length === 0 ? [text("The first commit will be empty.", "muted")]
      : [text(`A first commit would hold ${held.files === 1 ? "1 file" : `${held.files} files`}.`), ...listed("Goes into the first commit", held.commit)]),
    ...listed("Stays out", held.left_out.map(why)),
    text("Files your .gitignore lists stay out too.", "muted"),
    row(button("Make the first commit", action)),
  ];
}

/** Asks for the commit exactly as the step last drew it, through the owner's confirmation.
 * Inputs: the bound host and the project. Output: the refusal, or none when it was made or
 * nothing was drawn for this project. */
export async function makeCommit(host: Host, project: string): Promise<Refusal | null> {
  if (drawn === null || drawn.project !== project) return null;
  const { commit, left_out, digest } = drawn.held;
  const made = await createRepository(host, project, commit, left_out, digest);
  return made.ok ? null : made.refusal;
}
