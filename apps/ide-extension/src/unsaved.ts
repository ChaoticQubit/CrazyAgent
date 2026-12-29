import * as vscode from "vscode";
import type { Call } from "./session.js";

const AGAIN_MS = 5_000;

function anyUnsaved(): boolean {
  const { tabGroups } = vscode.window;
  return (
    tabGroups.all.some(({ tabs }) => tabs.some((tab) => tab.isDirty)) ||
    vscode.workspace.textDocuments.some((document) => document.isDirty)
  );
}

/**
 * Keeps the host told whether this editor holds unsaved files, so that CrazyAgent can ask
 * before it closes it. Each change is sent at once, and what holds is sent again every five
 * seconds, since the host stops believing a report that is not repeated.
 * Input: the way to the host, if there is one. Output: what to dispose.
 */
export function reportUnsaved(call: Call | undefined): vscode.Disposable[] {
  if (!call) return [];
  let taken: boolean | undefined;
  let sending = false;
  const report = async (): Promise<void> => {
    if (sending) return;
    sending = true;
    try {
      for (let now = anyUnsaved(); now !== taken; now = anyUnsaved()) {
        const reply = await call("ide.unsaved", { unsaved: now });
        if (reply.kind !== "ok") break;
        taken = now;
      }
    } catch {
      taken = undefined;
    } finally {
      sending = false;
    }
  };
  const again = setInterval(() => {
    taken = undefined;
    void report();
  }, AGAIN_MS);
  void report();
  const { tabGroups } = vscode.window;
  const { onDidChangeTextDocument, onDidSaveTextDocument, onDidCloseTextDocument } = vscode.workspace;
  return [
    { dispose: () => clearInterval(again) },
    tabGroups.onDidChangeTabs(report),
    tabGroups.onDidChangeTabGroups(report),
    onDidChangeTextDocument(report),
    onDidSaveTextDocument(report),
    onDidCloseTextDocument(report),
  ];
}
