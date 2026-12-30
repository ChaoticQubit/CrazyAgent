import type { Host, Refusal } from "../../../../crates/sdk/ts/src/core.ts";
import { setup } from "../../../../crates/sdk/ts/src/generated/projects.ts";
import { cancel, dismiss, recovery, retry, runs, start, status } from "../../../../crates/sdk/ts/src/generated/workflow.ts";
import { gitStep, makeCommit } from "../../../../crates/sdk/ts/src/git_step.ts";
import { actionable, button, clean, el, heading, list, listRow, row, stack, text } from "../../../../crates/sdk/ts/src/page_kit.ts";
import type { Tree } from "../../../../crates/sdk/ts/src/page_kit.ts";
import { codeOf, utf8 } from "../../project-ui/src/common.ts";
import { blocker, fix, lostNow, sentence } from "./reasons.ts";

const RUNS_PAGE = 64;
const TITLES: Readonly<Record<string, string>> = {
  research: "Research",
  planning: "Roadmap planning",
  overview: "Overview",
};
const SENTENCES: Readonly<Record<string, string>> = {
  workflow_runs_full: "Too many runs are open. Cancel or dismiss one, then try again.",
  workflow_run_unknown: "That run has already ended.",
  workflow_recovery_not_retryable: "That run can't be tried again. Dismiss it instead.",
};
const RESEARCH_FIELD = 0;
const LIST_VALUE = 3;
const ACT = /^run:(git|research|planning|cancel|retry|dismiss):(.+)$/u;

let problem: { readonly project: string; readonly text: string } | null = null;
let shown = "";

/** A workflow's start input: a count of state fields set, then each as its index, its kind
 * and its value, lengths little endian, as the workflow plugin decodes it. Input: the research
 * kinds, or null for a run that sets nothing. Output: the bytes. */
export function startInput(kinds: readonly string[] | null): Uint8Array {
  const out: number[] = [];
  const length = (value: number) => out.push(value & 255, (value >> 8) & 255, (value >> 16) & 255, (value >> 24) & 255);
  length(kinds === null ? 0 : 1);
  if (kinds !== null) {
    out.push(RESEARCH_FIELD, LIST_VALUE);
    length(kinds.length);
    for (const kind of kinds) {
      const bytes = utf8(kind);
      length(bytes.length);
      out.push(...bytes);
    }
  }
  return Uint8Array.from(out);
}

export const title = (workflow: string): string => (Object.hasOwn(TITLES, workflow) ? TITLES[workflow]! : clean(workflow));

const line = (name: string, state: string, tone: "accent" | "warning", why: Tree[], ...buttons: Tree[]): Tree =>
  listRow(null, row(text(name), el({ kind: "status_chip", text: state, tone })), ...why, row(...buttons));

/** The research and planning of one project: the runs still open, over at most 64 runs, each
 * with Cancel, the failed ones with their reason in words and the button that fixes it, Retry
 * where it can be and Dismiss, and the buttons that start the kinds with no run open, saying
 * that picked research is not running. While no agent could start, what is missing stands in
 * place of Start and Retry. A project with no commit gets that step first. With nothing but
 * starts to offer the section is a closed fold. Inputs: the bound host and the project id.
 * Output: the section. */
export async function runsSection(host: Host, project: string): Promise<Tree> {
  shown = project;
  const listed = await runs(host, null, RUNS_PAGE);
  const failed = await recovery(host, project);
  const picked = await setup(host, project);
  const stuck = failed.ok ? failed.value.runs : [];
  const lines: Tree[] = [];
  const rows: Tree[] = [];
  const git = actionable(project) ? await gitStep(host, project, `run:git:${project}`) : [];
  const open = new Set(stuck.map((each) => each.workflow));
  for (const item of listed.ok ? listed.value.runs : []) {
    if (stuck.some((each) => each.run === item.run)) continue;
    const view = await status(host, item.run);
    if (!view.ok || view.value.project !== project) continue;
    const paused = view.value.paused !== null;
    open.add(view.value.workflow);
    rows.push(line(title(view.value.workflow), paused ? "Paused" : "Running", paused ? "warning" : "accent", [],
      button("Cancel", `run:cancel:${item.run}`)));
  }
  const known = listed.ok && failed.ok;
  const offered = known && actionable(project);
  const research = offered && !open.has("research") && picked.ok && picked.value.research.length > 0;
  const planning = offered && !open.has("planning");
  const asked = actionable(project) && (research || planning || stuck.length > 0);
  const block = asked ? await blocker(host, project) : null;
  const fixes = new Set<string>();
  for (const each of stuck) {
    const opens = block === null ? await fix(host, project, each.reason) : null;
    const shownAlready = fixes.has(JSON.stringify(opens));
    fixes.add(JSON.stringify(opens));
    rows.push(line(title(each.workflow), "Failed", "warning", [text(sentence(each.reason), "muted")],
      ...(each.retry && block === null ? [button("Retry", `run:retry:${each.run}`)] : []),
      button("Dismiss", `run:dismiss:${each.run}`),
      ...(opens === null || shownAlready ? [] : [opens])));
  }
  if (rows.length > 0) lines.push(list(...rows));
  if (!known) lines.push(text("Couldn't read this project's research and planning.", "warning"));
  const starts: Tree[] = [];
  if (research) {
    lines.push(text("Research is not running.", "muted"));
    starts.push(button("Start research", `run:research:${project}`));
  }
  if (planning) starts.push(button("Plan roadmap now", `run:planning:${project}`));
  const warned = asked && block === null ? lostNow() : [];
  lines.push(...warned);
  if (block !== null) lines.push(block);
  else if (starts.length > 0) lines.push(row(...starts));
  const note = problem !== null && problem.project === project
    ? [el({ kind: "notice", text: problem.text, tone: "warning" })]
    : [];
  if (lines.length === 0 && note.length === 0) return stack(...git);
  const idle = known && rows.length === 0 && note.length === 0 && block === null && warned.length === 0;
  if (idle) return stack(...git, el({ kind: "fold", title: "Research and planning: nothing is running", open: false }, ...lines));
  return stack(...git, heading("Research and planning"), ...note, ...lines);
}

function said(what: string, refusal: Refusal): string {
  const code = codeOf(refusal);
  return Object.hasOwn(SENTENCES, code) ? SENTENCES[code]! : clean(`${what} (${code})`);
}

async function started(host: Host, project: string, workflow: "research" | "planning") {
  if (workflow === "planning") return start(host, project, workflow, startInput(null));
  const picked = await setup(host, project);
  return picked.ok ? start(host, project, workflow, startInput(picked.value.research)) : picked;
}

/** Makes the first commit, or starts, cancels, retries or dismisses a run, the frame asking the owner first. A refusal
 * other than the owner declining is kept for the section to say. Inputs: the bound host and
 * the action id. Output: none. */
export async function runAct(host: Host, id: string): Promise<void> {
  const [, verb, rest] = ACT.exec(id) ?? [];
  if (verb === undefined || rest === undefined) return;
  if (verb === "git") {
    const refusal = await makeCommit(host, rest);
    problem = refusal === null || codeOf(refusal) === "owner_declined" ? null
      : { project: rest, text: said("Couldn't make the first commit.", refusal) };
    return;
  }
  const starting = verb === "research" || verb === "planning" ? rest : verb === "retry" ? shown : null;
  if (starting !== null && await blocker(host, starting) !== null) {
    problem = null;
    return;
  }
  let done;
  let what = "Couldn't start it.";
  if (verb === "research" || verb === "planning") {
    done = await started(host, rest, verb);
  } else if (/^[0-9]{1,19}$/u.test(rest)) {
    const run = BigInt(rest);
    what = verb === "cancel" ? "Couldn't cancel it." : verb === "retry" ? "Couldn't try it again." : "Couldn't dismiss it.";
    done = await (verb === "cancel" ? cancel : verb === "retry" ? retry : dismiss)(host, run);
  } else {
    return;
  }
  problem = done.ok || codeOf(done.refusal) === "owner_declined"
    ? null
    : { project: verb === "research" || verb === "planning" ? rest : shown, text: said(what, done.refusal) };
}
