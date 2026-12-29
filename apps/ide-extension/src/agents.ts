import * as vscode from "vscode";
import { panel, plain, type Node, type Shown } from "./panel.js";
import type { Call } from "./session.js";

const POLL_MS = 5_000;
const TEXT_BYTES_MAX = 16 * 1024;
const UNREACHABLE = "CrazyAgent is not reachable.";
const UNCONFIRMED =
  "CrazyAgent could not confirm the agent got this message. Check its terminal before you send it again.";

/** An agent of the project as the host lists it. */
interface Agent {
  id: string;
  name: string;
  harness: string;
  state: string;
  terminal: boolean;
  worktree: string | null;
}

function row(agent: Agent): Node<Agent> {
  const messaged = agent.state === "running" && agent.terminal;
  return {
    id: agent.id,
    label: plain(agent.name) || agent.id,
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
      return { nodes: [], message: `CrazyAgent could not list the agents (${plain(code)}).` };
    }
    const agents = reply.data as Agent[];
    return { nodes: grouped(agents), message: agents.length === 0 ? "No agents yet." : undefined };
  } catch {
    return { nodes: [], message: UNREACHABLE };
  }
}

function refusedText(value: string): string | undefined {
  if (value.trim() === "") return "Type a message.";
  return Buffer.byteLength(value, "utf8") > TEXT_BYTES_MAX ? "The message is too long." : undefined;
}

async function message(call: Call, node: Node<Agent>): Promise<void> {
  const text = await vscode.window.showInputBox({
    title: `Message ${node.label}`,
    prompt: "Typed into the agent's terminal, marked as written in the editor.",
    validateInput: refusedText,
  });
  if (text === undefined || refusedText(text) !== undefined) return;
  try {
    const reply = await call("ide.agent_message", { agent: node.id, text });
    if (reply.kind === "ok") void vscode.window.showInformationMessage(`Sent to ${node.label}.`);
    else void vscode.window.showWarningMessage(`CrazyAgent did not send the message (${plain(reply.code)}).`);
  } catch (error) {
    const unsure = (error as Error).message === "host_unanswered";
    void vscode.window.showWarningMessage(unsure ? UNCONFIRMED : UNREACHABLE);
  }
}

async function reveal(node: Node<Agent>): Promise<void> {
  const path = node.subject?.worktree;
  if (!path) return;
  const folder = vscode.Uri.file(path);
  if (vscode.workspace.getWorkspaceFolder(folder)) {
    await vscode.commands.executeCommand("revealInExplorer", folder);
  } else {
    void vscode.window.showInformationMessage("This worktree is not a folder of this workspace.");
  }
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
      if (call && node?.subject) await message(call, node);
    }),
    vscode.commands.registerCommand("crazyagent.agents.worktree", async (node?: Node<Agent>) => {
      if (node) await reveal(node);
    }),
  ];
}
