import type { Host } from "../../../../crates/sdk/ts/src/core.ts";
import { list as projects, overview, roadmap } from "../../../../crates/sdk/ts/src/generated/projects.ts";
import { actionable, button, clean, heading, list, listRow, row, stack, text } from "../../../../crates/sdk/ts/src/page_kit.ts";
import type { Tree } from "../../../../crates/sdk/ts/src/page_kit.ts";

const PAGE = 32;
const PAGES = 2;

async function waiting(host: Host, project: string): Promise<string[] | null> {
  const tabs = await overview(host, project);
  const plan = await roadmap(host, project);
  if (!tabs.ok || !plan.ok) return null;
  return [
    ...(tabs.value.tabs.some((tab) => tab.proposal !== null) ? ["overview"] : []),
    ...(plan.value.proposal !== null ? ["roadmap"] : []),
  ];
}

/** The projects with a proposed overview or roadmap waiting, each with the way to its
 * Overview, over the first 64 projects; a project that can't be read says so once. Nothing is
 * drawn while none waits. Input: the bound host. Output: the section's nodes. */
export async function proposalsSection(host: Host): Promise<Tree[]> {
  const lines: Tree[] = [];
  const notes: Tree[] = [];
  let after: string | null = null;
  let unread = false;
  let more = false;
  for (let page = 0; page < PAGES; page += 1) {
    const listed = await projects(host, after, PAGE);
    if (!listed.ok) return [text("Couldn't check for waiting proposals.", "muted")];
    for (const project of listed.value.items) {
      const found = await waiting(host, project.id);
      if (found === null) unread = true;
      else if (found.length > 0 && actionable(project.id)) {
        lines.push(listRow("file-text", row(
          text(clean(`${project.name}: a proposed ${found.join(" and ")} ${found.length > 1 ? "wait" : "waits"} for you.`)),
          button("Review", `go:project:overview:${project.id}`),
        )));
      }
    }
    const last = listed.value.items.at(-1);
    more = listed.value.more && last !== undefined;
    if (!more) break;
    after = last!.id;
  }
  if (unread) notes.push(text("Couldn't check some projects for waiting proposals.", "muted"));
  if (lines.length + notes.length === 0) return [];
  if (more) notes.push(text("Only the first 64 projects are checked here.", "muted"));
  return [stack(heading("Proposals"), ...(lines.length === 0 ? [] : [list(...lines)]), ...notes)];
}
