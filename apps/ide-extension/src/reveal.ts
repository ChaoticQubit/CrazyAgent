import * as vscode from "vscode";
import type { Asked } from "./asked.js";

/**
 * Opens a file, at a line when one is named, or selects a folder the owner pointed at in
 * CrazyAgent. Input: the ask, whose path the host checked, with `line` counted from 1.
 * Output: whether it is shown, never for one outside the workspace.
 */
export async function reveal({ path, line }: Asked): Promise<boolean> {
  if (typeof path !== "string") return false;
  if (line !== undefined && !(typeof line === "number" && Number.isSafeInteger(line) && line >= 1)) return false;
  const target = vscode.Uri.file(path);
  if (vscode.workspace.getWorkspaceFolder(target) === undefined) return false;
  const { type } = await vscode.workspace.fs.stat(target);
  const { executeCommand } = vscode.commands;
  if (type & vscode.FileType.Directory) await executeCommand("revealInExplorer", target);
  else {
    const at = line === undefined ? {} : { selection: new vscode.Range(line - 1, 0, line - 1, 0) };
    await executeCommand("vscode.open", target, { preview: false, ...at });
  }
  return true;
}
