import type { Host } from "../../../../crates/sdk/ts/src/core.ts";
import { list } from "../../../../crates/sdk/ts/src/generated/projects.ts";
import type { ProjectView } from "../../../../crates/sdk/ts/src/generated/projects.ts";
import { actionable, clean, el, text } from "../../../../crates/sdk/ts/src/page_kit.ts";
import type { Tree } from "../../../../crates/sdk/ts/src/page_kit.ts";

const PAGE = 32;
const PAGES = 2;
const LISTED_MAX = 63;
const EVERY = ":all";

let picked: string | null = null;

/** Holds the project the owner just picked. Input: its id, or any other value for every
 * project. */
export function pickProject(id: string): void {
  picked = id;
}

async function projects(host: Host): Promise<{ readonly items: readonly ProjectView[]; readonly more: boolean } | null> {
  const found: ProjectView[] = [];
  let after: string | null = null;
  let more = false;
  for (let page = 0; page < PAGES; page += 1) {
    const listed: Awaited<ReturnType<typeof list>> = await list(host, after, PAGE);
    if (!listed.ok) return null;
    found.push(...listed.value.items.filter((item) => actionable(item.id)));
    after = listed.value.items.at(-1)?.id ?? null;
    more = listed.value.more;
    if (!more || after === null) break;
  }
  return { items: found.slice(0, LISTED_MAX), more: more || found.length > LISTED_MAX };
}

/** The Metrics project filter, which acts on a change. A pick made on this page wins over the
 * kept one, and a project that left the list means every project. Inputs: the host and the
 * kept pick. Output: the picked project or null, the listed projects and whether the list is
 * cut, the filter's trees, none when the list is refused, and the pick to keep, empty to
 * forget it and absent when the list is refused. */
export async function projectFilter(host: Host, kept: string): Promise<{
  readonly project: string | null;
  readonly listed: readonly ProjectView[];
  readonly cut: boolean;
  readonly tree: Tree[];
  readonly keep?: string;
}> {
  const found = await projects(host);
  if (found === null) return { project: null, listed: [], cut: false, tree: [] };
  const wanted = picked ?? kept;
  const at = found.items.findIndex((item) => item.id === wanted);
  const project = at < 0 ? null : wanted;
  const choices = [{ value: EVERY, label: "All projects" }, ...found.items.map((item) => ({ value: item.id, label: clean(item.name) }))];
  return {
    project,
    listed: found.items,
    cut: found.more,
    keep: project ?? "",
    tree: [
      el({ kind: "select", id: "project", label: "Project", choices, selected: at + 1, change: { id: "project:pick", inputs: ["project"] } }),
      ...(found.more ? [text(`Only the first ${LISTED_MAX} projects are listed.`, "muted")] : []),
    ],
  };
}
