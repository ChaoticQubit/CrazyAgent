import type { Host } from "../../../../crates/sdk/ts/src/core.ts";
import { list } from "../../../../crates/sdk/ts/src/generated/projects.ts";
import type { ProjectView } from "../../../../crates/sdk/ts/src/generated/projects.ts";
import { actionable, button, clean, el, row, text } from "../../../../crates/sdk/ts/src/page_kit.ts";
import type { Tree } from "../../../../crates/sdk/ts/src/page_kit.ts";

const PAGE = 32;
const PAGES = 2;
const LISTED_MAX = 63;
const EVERY = ":all";

let picked = EVERY;

/** Keeps the project the owner picked. Input: its id, or any other value for every project. */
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

/** The Metrics project filter. A picked project that left the list, or a refused list, means
 * every project. Input: the host. Output: the picked project or null, and the filter's trees,
 * none when the list is refused. */
export async function projectFilter(host: Host): Promise<{ readonly project: string | null; readonly tree: Tree[] }> {
  const listed = await projects(host);
  if (listed === null) return { project: null, tree: [] };
  const at = listed.items.findIndex((item) => item.id === picked);
  const choices = [{ value: EVERY, label: "All projects" }, ...listed.items.map((item) => ({ value: item.id, label: clean(item.name) }))];
  return {
    project: at < 0 ? null : picked,
    tree: [
      row(el({ kind: "select", id: "project", label: "Project", choices, selected: at + 1 }), button("Show", "project:show", ["project"])),
      ...(listed.more ? [text(`Only the first ${LISTED_MAX} projects are listed.`, "muted")] : []),
    ],
  };
}
