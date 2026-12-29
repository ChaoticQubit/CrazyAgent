import type { Host } from "../../../../crates/sdk/ts/src/core.ts";
import { files } from "../../../../crates/sdk/ts/src/generated/project_policy.ts";
import { actionable, button, el, row, text } from "../../../../crates/sdk/ts/src/page_kit.ts";
import type { Tree } from "../../../../crates/sdk/ts/src/page_kit.ts";
import { leftOutWords, words } from "./words.ts";

/** The most files one search lists. */
const SHOWN = 20;

/** Where "Add to message" puts a file: the box under a terminal, or one agent's field. */
export type Message = { readonly terminal: true } | { readonly terminal: false; readonly agent: string; readonly field: string };

const found = {
  asked: false,
  query: "",
  paths: [] as readonly string[],
  cut: false,
  problem: "",
  turn: 0,
};

/** Drops the last search, as another project's page is drawn. */
export function forgetFiles(): void {
  Object.assign(found, { asked: false, query: "", paths: [], cut: false, problem: "", turn: found.turn + 1 });
}

/** Lists the project's files whose path holds the query. Inputs: the bound host, the project
 * and what was typed. */
export async function find(host: Host, project: string, query: string): Promise<void> {
  const read = await files(host, project, query);
  const paths = read.ok ? read.value.paths : [];
  Object.assign(found, {
    asked: true,
    query,
    paths: paths.slice(0, SHOWN),
    cut: read.ok && (read.value.more || paths.length > SHOWN),
    leftOut: read.ok ? read.value.left_out : 0,
    problem: read.ok ? "" : words(read.refusal),
    turn: found.turn + 1,
  });
}

/** The file a press names, none for a press on an earlier list. Inputs: the list's number and
 * the file's place in it, as the action id carries them. */
export const pathOf = (turn: string, at: string): string | undefined =>
  turn === String(found.turn) ? found.paths[Number(at)] : undefined;

/** Whether a path can be tagged: no quote mark, control or unseen character and no white
 * space but the plain space, so it adds no line and cannot end its quotes. */
export const isPath = (path: string): boolean => /^(?:(?! )[^\p{Cc}\p{Cf}\p{Cs}\p{Z}\s"]| ){1,512}$/u.test(path);

/** Text with a file's tag after it. Inputs: what was typed and the path. */
export const tagged = (typed: string, path: string): string =>
  `${typed}${typed === "" || /\s$/u.test(typed) ? "" : " "}${path.includes(" ") ? `@"${path}"` : `@${path}`} `;

/** One found file: its name, then the message button, which the window reads the name from,
 * then the task button. */
function result(path: string, at: number, task: string | null, message: Message | null): Tree {
  const to: Tree[] = [];
  const press = `${found.turn}:${at}`;
  if (message !== null && message.terminal) to.push(button("Add to message", `tag:terminal:${press}`, [], { look: "quiet" }));
  else if (message !== null && actionable(message.agent)) {
    to.push(button("Add to message", `tag:message:${press}:${message.agent}`, [message.field], { look: "quiet" }));
  }
  if (task !== null) to.push(button("Add to task", `tag:task:${press}`, [task], { look: "quiet" }));
  return row(text(path), ...to);
}

/** The line under a list that files are left out of, none when none are. Input: how many. */
const leftOutLine = (count: number): Tree[] => (count === 0 ? [] : [text(leftOutWords(count), "muted")]);

/** What the last search gave: its refusal, that nothing matched, or each file with its
 * buttons and whether more match. */
function results(task: string | null, message: Message | null): Tree[] {
  if (!found.asked) return [];
  if (found.problem !== "") return [el({ kind: "notice", text: found.problem, tone: "warning" })];
  if (found.paths.length === 0) {
    const none = found.cut ? "The search was cut short. Type more of the name." : "No file matches.";
    return [text(none, "muted"), ...leftOutLine(found.leftOut)];
  }
  return [
    ...found.paths.map((path, at) => result(path, at, task, message)),
    ...(found.cut ? [text("More files match. Type more of the name.", "muted")] : []),
    ...leftOutLine(found.leftOut),
  ];
}

/** The file search, folded until it is used: one field with Find, and what was found, each
 * file with the places it can be tagged in. Inputs: the task field's id, or null without a
 * start form, and where a message goes, or null without one. */
export function finder(task: string | null, message: Message | null): Tree[] {
  if (task === null && message === null) return [];
  const form = el(
    { kind: "form", id: "find", label: "Find", submit: { id: "find", inputs: ["find.query"] } },
    el({ kind: "field", id: "find.query", label: "Find a file", value: found.query, multiline: false }),
  );
  return [el({ kind: "fold", title: "Tag a file", open: found.asked }, form, ...results(task, message))];
}
