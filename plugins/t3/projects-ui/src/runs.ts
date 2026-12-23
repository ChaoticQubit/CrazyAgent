import type { Host } from "../../../../crates/sdk/ts/src/core.ts";
import { recovery, runs, status } from "../../../../crates/sdk/ts/src/generated/workflow.ts";
import { clean, el, heading, row, stack, text } from "../../../../crates/sdk/ts/src/page_kit.ts";
import type { Tree } from "../../../../crates/sdk/ts/src/page_kit.ts";

const RUNS_PAGE = 64;
const TITLES: Readonly<Record<string, string>> = {
  research: "Research",
  planning: "Roadmap planning",
  overview: "Overview",
};

const title = (workflow: string): string => (Object.hasOwn(TITLES, workflow) ? TITLES[workflow]! : clean(workflow));

const line = (name: string, state: string, tone: "accent" | "warning"): Tree =>
  row(text(name), el({ kind: "status_chip", text: state, tone }));

/** The research and planning runs of one project that are still open, over at most 64 runs,
 * then the failed ones with their reason. Nothing is drawn while there are none. Inputs: the
 * bound host and the project id. Output: the section. */
export async function runsSection(host: Host, project: string): Promise<Tree> {
  const listed = await runs(host, null, RUNS_PAGE);
  const failed = await recovery(host, project);
  const stuck = failed.ok ? failed.value.runs : [];
  const lines: Tree[] = [];
  for (const item of listed.ok ? listed.value.runs : []) {
    if (stuck.some((each) => each.run === item.run)) continue;
    const view = await status(host, item.run);
    if (!view.ok || view.value.project !== project) continue;
    const paused = view.value.paused !== null;
    lines.push(line(title(view.value.workflow), paused ? "Paused" : "Running", paused ? "warning" : "accent"));
  }
  for (const each of stuck) {
    lines.push(line(title(each.workflow), "Failed", "warning"), text(clean(each.reason), "muted"));
  }
  if (!listed.ok || !failed.ok) lines.push(text("Couldn't read this project's research and planning.", "warning"));
  return lines.length === 0 ? stack() : stack(heading("Research and planning"), ...lines);
}
