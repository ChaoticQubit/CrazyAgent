import * as vscode from "vscode";
import { panel, plain, type Node, type Shown } from "./panel.js";
import type { Call } from "./session.js";
import { refusal } from "./words.js";

const POLL_MS = 5_000;
const TEXT_BYTES_MAX = 16 * 1024;
const LINES_MAX = 256;
const UNREACHABLE = "CrazyAgent is not reachable.";
const UNCONFIRMED =
  "CrazyAgent could not confirm the agent got this message. Check its terminal before you send it again.";

const NOT_LISTED =
  "This agent's folder is not in the editor yet. Go to another tab of the project and come back to add it.";

/** An agent of the project as the host lists it. */
interface Agent {
  id: string;
  name: string;
  harness: string;
  state: string;
  worktree: string | null;
}

const shownName = (agent: Agent): string => plain(agent.name) || agent.id;

function row(agent: Agent): Node<Agent> {
  const messaged = agent.state === "running";
  return {
    id: agent.id,
    label: shownName(agent),
    detail: plain(`${agent.harness}, ${agent.state}`),
    icon: new vscode.ThemeIcon(agent.state === "running" ? "sync" : "circle-outline"),
    menu: ["agent", messaged ? "message" : "", agent.worktree ? "worktree" : ""].filter(Boolean).join(" "),
    subject: agent,
  };
}

function grouped(agents: Agent[]): Node<Agent>[] {
  const running = agents.filter((agent) => agent.state === "running");
  const ended = agents.filter((agent) => agent.state !== "running");
  return [["Running", running] as const, ["Ended", ended] as const]
    .filter(([, members]) => members.length > 0)
    .map(([label, members]) => ({ id: `group:${label}`, label, children: members.map(row) }));
}

async function list(call: Call | undefined): Promise<Shown<Agent>> {
  if (!call) return { nodes: [], message: "Open this editor from CrazyAgent to see the project's agents." };
  try {
    const reply = await call("ide.agents", {});
    if (reply.kind !== "ok" || !Array.isArray(reply.data)) {
      const code = reply.kind === "ok" ? "host_reply_unreadable" : reply.code;
      return { nodes: [], message: `The agents could not be listed. ${refusal(code)}` };
    }
    const agents = reply.data as Agent[];
    return { nodes: grouped(agents), message: agents.length === 0 ? "No agents yet." : undefined };
  } catch {
    return { nodes: [], message: UNREACHABLE };
  }
}

/** What a message may hold, each with what is said of a text that breaks it, as the host judges it. */
const LIMITS: readonly (readonly [(text: string) => boolean, string])[] = [
  [(text) => text.trim() !== "", "Type a message."],
  [(text) => Buffer.byteLength(text) <= TEXT_BYTES_MAX, "The message is too long."],
  [(text) => text.replace(/\r?\n$/, "").split("\n").length <= LINES_MAX, "The message has too many lines."],
];

/** The first limit a typed text breaks, shown under the input box. Input: the text. Output: the sentence, none for a text that can be sent. */
const problem = (text: string): string | undefined => LIMITS.find(([holds]) => !holds(text))?.[1];

/** Sends a text to an agent. Output: whether it went, and the line that says so. */
async function delivered(call: Call, agent: Agent, text: string): Promise<[boolean, string]> {
  let answer;
  try {
    answer = await call("ide.agent_message", { agent: agent.id, text });
  } catch (error) {
    return [false, error instanceof Error && error.message === "host_unanswered" ? UNCONFIRMED : UNREACHABLE];
  }
  if (answer.kind === "ok") return [true, `Sent to ${shownName(agent)}.`];
  if (answer.code === "agents_message_unconfirmed") return [false, UNCONFIRMED];
  return [false, `Not sent. ${refusal(answer.code)}`];
}

/** Asks the owner for a message to an agent, sends it and says what became of it. */
async function writeTo(call: Call, agent: Agent): Promise<void> {
  const written = await vscode.window.showInputBox({
    title: `Message to ${shownName(agent)}`,
    prompt: "The agent reads it as a comment from the editor, not as your own words.",
    validateInput: problem,
  });
  if (written === undefined || problem(written)) return;
  const [went, line] = await delivered(call, agent, written);
  const { showInformationMessage, showWarningMessage } = vscode.window;
  await (went ? showInformationMessage(line) : showWarningMessage(line));
}

/** Selects an agent's folder in the Explorer when the workspace has it, else says what adds it. */
async function selectFolder({ worktree }: Agent): Promise<void> {
  if (worktree === null) return;
  const target = vscode.Uri.file(worktree);
  const listed = vscode.workspace.getWorkspaceFolder(target) !== undefined;
  await (listed ? vscode.commands.executeCommand("revealInExplorer", target) : vscode.window.showInformationMessage(NOT_LISTED));
}

/**
 * The Agents view, read again while it shows, with a message to a running agent and its
 * worktree in the Explorer. Input: the way to the host, if there is one. Output: what to
 * dispose.
 */
export function agentsView(call: Call | undefined): vscode.Disposable[] {
  const { view, refresh, disposables } = panel("crazyagent.agents", () => list(call));
  const timer = setInterval(() => {
    if (view.visible) void refresh();
  }, POLL_MS);
  void refresh();
  return [
    ...disposables,
    { dispose: () => clearInterval(timer) },
    view.onDidChangeVisibility(({ visible }) => {
      if (visible) void refresh();
    }),
    vscode.commands.registerCommand("crazyagent.agents.refresh", refresh),
    vscode.commands.registerCommand("crazyagent.agents.message", async (node?: Node<Agent>) => {
      if (call && node?.subject) await writeTo(call, node.subject);
    }),
    vscode.commands.registerCommand("crazyagent.agents.worktree", async (node?: Node<Agent>) => {
      if (node?.subject) await selectFolder(node.subject);
    }),
  ];
}
