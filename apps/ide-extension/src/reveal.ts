import * as vscode from "vscode";
import type { Asked } from "./asked.js";

/**
 * Opens a file or selects a folder the owner pointed at in CrazyAgent. Input: the ask, whose
 * path the host checked. Output: whether it is shown, never for one outside the workspace.
 */
export async function reveal({ path }: Asked): Promise<boolean> {
  if (typeof path !== "string") return false;
  const target = vscode.Uri.file(path);
  if (vscode.workspace.getWorkspaceFolder(target) === undefined) return false;
  const { type } = await vscode.workspace.fs.stat(target);
  const { executeCommand } = vscode.commands;
  if (type & vscode.FileType.Directory) await executeCommand("revealInExplorer", target);
  else await executeCommand("vscode.open", target, { preview: false });
  return true;
}
