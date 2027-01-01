import type { Guide } from "../../../../crates/sdk/ts/src/generated/settings.ts";
import { actionable, button, el, heading, list, listRow, row, stack, text } from "../../../../crates/sdk/ts/src/page_kit.ts";
import type { Tree } from "../../../../crates/sdk/ts/src/page_kit.ts";

type Step = {
  readonly icon: string;
  readonly title: string;
  readonly body: string;
  readonly tab: string | null;
  readonly action: string;
};

type Ticked = Step & { readonly tick: "project" | "agent" | "question" | "accepted" };

const TICKED: readonly Ticked[] = [
  {
    tick: "project", icon: "folder-plus", title: "Create a project", tab: null, action: "",
    body: "A project is a folder the agents work in. Start a new one, add a folder or clone from GitHub.",
  },
  {
    tick: "agent", icon: "bot", title: "Start an agent", tab: "agents", action: "Open agents",
    body: "An agent works in its own copy of the project. A file there that is a hard link, as pnpm makes them, changes everywhere it is linked. The project's Agents page shows who works on what.",
  },
  {
    tick: "question", icon: "inbox", title: "Answer a question", tab: "questions", action: "Open questions",
    body: "Agents ask when they need your call. Your answer goes back to the agent that asked.",
  },
  {
    tick: "accepted", icon: "git-branch", title: "Accept a change set", tab: "changes", action: "Open changes",
    body: "Finished work waits as a change set you review. Accept it to land the work on the project's branch.",
  },
];

const MORE: readonly Step[] = [
  {
    icon: "square-terminal", title: "Open a terminal", tab: "terminals", action: "Open terminals",
    body: "Each agent runs in a terminal you can open and watch live. Type in it when an agent waits for you.",
  },
  {
    icon: "folder-open", title: "Add context", tab: "context", action: "Open context",
    body: "Context is what you give a project's agents to read, such as notes, files and links.",
  },
  {
    icon: "trending-up", title: "Read your metrics", tab: "metrics", action: "Open metrics",
    body: "Metrics shows what your agents did with their time and accounts. Use it to see what works.",
  },
];

function line(step: Step, project: string | null, done: boolean): Tree {
  const open = !done && step.tab !== null && project !== null && actionable(project);
  return listRow(
    done ? "circle-check" : step.icon,
    row(heading(step.title), ...(done ? [el({ kind: "status_chip", text: "Done", tone: "success" })] : [])),
    text(step.body, "muted"),
    ...(open ? [button(step.action, step.tab === "metrics" ? "go:metrics" : `go:project:${step.tab}:${project}`)] : []),
  );
}

/** How many of the ticked steps the owner has done. Input: the guide's record. Output: the
 * count and the number of ticked steps. */
export function progress(guide: Guide): { readonly done: number; readonly total: number } {
  return { done: TICKED.filter((step) => guide[step.tick]).length, total: TICKED.length };
}

/** The Learn CrazyAgent card. Inputs: the guide's record and the project its links open, or
 * null when there is none. Output: the card. */
export function card(guide: Guide, project: string | null): Tree {
  const { done, total } = progress(guide);
  return stack(
    heading("Learn CrazyAgent"),
    text(`${done} of ${total} done`, "muted"),
    list(...TICKED.map((step) => line(step, project, guide[step.tick]))),
    heading("More to look at"),
    list(...MORE.map((step) => line(step, project, false))),
    row(button("Hide guide", "guide:hide")),
  );
}
