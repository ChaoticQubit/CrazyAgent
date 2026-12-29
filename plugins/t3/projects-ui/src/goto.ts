import type { Host } from "../../../../crates/sdk/ts/src/core.ts";
import { counts, list } from "../../../../crates/sdk/ts/src/generated/agent_desk.ts";
import { files } from "../../../../crates/sdk/ts/src/generated/project_policy.ts";
import { actionable, clean, el, list as rowList, stack, text } from "../../../../crates/sdk/ts/src/page_kit.ts";
import type { Tree } from "../../../../crates/sdk/ts/src/page_kit.ts";
import { leftOutWords } from "../../agents-ui/src/words.ts";

/** The fewest typed characters that search files, and the most files and name characters. */
const QUERY_MIN = 2;
const FILES_SHOWN = 8;
const NAME_MAX = 80;

const searched = { project: "", query: "" };

/** Keeps what was typed in Go to, for the next draw. Input: the text. */
export function search(query: string): void {
  searched.query = query;
}

const line = (id: string, label: string): Tree =>
  el({ kind: "list_row", action: { id, inputs: [] } }, text(label));

const firstLine = (task: string): string => [...(task.trim().split("\n")[0] ?? "")].slice(0, NAME_MAX).join("") || "Agent with no task";

async function agents(host: Host): Promise<Tree[]> {
  const read = await counts(host);
  if (!read.ok) return [];
  const rows: Tree[] = [];
  const busy = [...read.value.items, ...read.value.places].filter(({ running }) => running > 0);
  for (const project of new Set(busy.map((count) => count.project))) {
    if (!actionable(project)) continue;
    const listed = await list(host, project, 0);
    if (!listed.ok) continue;
    for (const agent of listed.value.items) {
      if (agent.state !== "running" || !actionable(agent.id)) continue;
      rows.push(line(`open:agent:${project}:${agent.id}`, clean(firstLine(agent.task))));
    }
  }
  return rows;
}

async function found(host: Host, project: string): Promise<{ readonly rows: Tree[]; readonly cut: boolean; readonly leftOut: number }> {
  const read = searched.query.length < QUERY_MIN ? null : await files(host, project, searched.query);
  if (read === null || !read.ok) return { rows: [], cut: false, leftOut: 0 };
  const rows = read.value.paths.slice(0, FILES_SHOWN).map((path, at) => line(`open:file:${at}`, path));
  return { rows, cut: read.value.more || read.value.paths.length > FILES_SHOWN, leftOut: read.value.left_out };
}

/** The rows Go to reads and never shows: the running agents and, inside a project, the files
 * that match what was typed, under the typed words they answer. Inputs: the bound host and
 * the open project, or null. Output: the tree. */
export async function gotoPage(host: Host, project: string | null): Promise<Tree> {
  if ((project ?? "") !== searched.project) {
    searched.project = project ?? "";
    searched.query = "";
  }
  const form = el(
    { kind: "form", id: "find", label: "Find", submit: { id: "find", inputs: ["find.query"] } },
    el({ kind: "field", id: "find.query", label: "Search", value: searched.query, multiline: false }),
  );
  const running = await agents(host);
  const matching = project === null ? { rows: [], cut: false, leftOut: 0 } : await found(host, project);
  const rows = [...running, ...matching.rows];
  return stack(
    form,
    ...(rows.length === 0 ? [] : [rowList(...rows)]),
    ...(matching.cut ? [text("More files match. Type more of the name.", "muted")] : []),
    ...(matching.leftOut === 0 ? [] : [text(leftOutWords(matching.leftOut), "muted")]),
  );
}
