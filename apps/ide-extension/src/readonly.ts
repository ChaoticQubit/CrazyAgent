import * as vscode from "vscode";
import { plain } from "./panel.js";
import type { Call } from "./session.js";
import { refusal } from "./words.js";

const WORKTREE = /\/\.crazyagent\/worktrees\/([^/]+)$/;
const BUTTON = "Edit anyway";
const DETAIL = "Your edit becomes part of the agent's changes. The agent is not told.";
const UNREACHABLE = "The file stays read-only. CrazyAgent is not reachable.";

/** The agent and the path in its worktree that a file is, none for any other file. */
function placed(uri: vscode.Uri | undefined): { agent: string; path: string } | undefined {
  const folder = uri && vscode.workspace.getWorkspaceFolder(uri)?.uri.path;
  const agent = folder === undefined ? undefined : WORKTREE.exec(folder)?.[1];
  if (uri === undefined || folder === undefined || agent === undefined) return undefined;
  return { agent, path: uri.path.slice(folder.length + 1) };
}

/** What the owner is asked, or the line that says why the file cannot be changed. */
async function question(call: Call, file: object): Promise<{ ask: string } | { refused: string }> {
  try {
    const reply = await call("ide.edit", file);
    if (reply.kind !== "ok") return { refused: `The file stays read-only. ${refusal(reply.code)}` };
    const { name, running } = reply.data as { name: string; running: boolean };
    const whose = running ? `${plain(name)} is running in this worktree.` : `This worktree belongs to ${plain(name)}.`;
    return { ask: `${whose} Edit anyway?` };
  } catch {
    return { refused: UNREACHABLE };
  }
}

async function editAnyway(call: Call): Promise<void> {
  const { showErrorMessage, showInformationMessage, showWarningMessage } = vscode.window;
  const active = (): vscode.Uri | undefined => vscode.window.activeTextEditor?.document.uri;
  const uri = active();
  const file = placed(uri);
  if (file === undefined) {
    await showInformationMessage("This file is not in an agent's worktree.");
    return;
  }
  const asked = await question(call, file);
  if ("refused" in asked) {
    await showErrorMessage(asked.refused);
    return;
  }
  const chosen = await showWarningMessage(asked.ask, { modal: true, detail: DETAIL }, BUTTON);
  if (chosen !== BUTTON || active()?.toString() !== uri?.toString()) return;
  await vscode.commands.executeCommand("workbench.action.files.setActiveEditorWriteableInSession");
}

/**
 * Adds "Edit anyway" for a file of an agent's worktree, which opens read-only: the host says
 * whose it is, the owner confirms, and the file can be changed until the editor closes.
 * Input: the way to the host, if there is one. Output: what to dispose.
 */
export function editAnywayCommand(call: Call | undefined): vscode.Disposable[] {
  if (!call) return [];
  return [vscode.commands.registerCommand("crazyagent.editAnyway", () => editAnyway(call))];
}
