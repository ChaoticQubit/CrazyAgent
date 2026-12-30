import * as vscode from "vscode";
import { shownPath } from "./panel.js";
import type { ChangedFile, ChangeSet, ChangeSets, Listing } from "./sets.js";
import { AFTER, sideAt } from "./sides.js";

const NAMED_MAX = 3;
const TOOLTIP = "IDE settings: changes how the IDE behaves in this project";

/** The files of a set that change how the editor behaves. */
const settingsOf = (set: ChangeSet): ChangedFile[] =>
  set.open ? (set.files ?? []).filter((file) => file.marks.includes("settings")) : [];

function isSettings(uri: vscode.Uri, { sets, worktrees }: Listing): boolean {
  const side = uri.scheme === AFTER ? sideAt(uri) : undefined;
  return sets.some((set) => settingsOf(set).some((file) =>
    side ? side.id === set.id && side.path === file.path : uri.scheme === "file" && uri.path === `${worktrees}/${set.id}/${file.path}`));
}

function warning(set: ChangeSet, files: ChangedFile[]): string {
  const named = files.slice(0, NAMED_MAX).map((file) => shownPath(file.path)).join(", ").replaceAll("](", "] (");
  const more = files.length > NAMED_MAX ? ` and ${files.length - NAMED_MAX} more` : "";
  return `${set.name} changed IDE settings: ${named}${more}. Check them before you accept: they change how the IDE behaves in this project.`;
}

/**
 * Marks every settings file of the editor that an open set changed, with the folders above
 * it, and warns of a set's settings once, and again when one of them is written anew.
 * Input: the change sets. Output: what to dispose.
 */
export function settingsWarning(sets: ChangeSets): vscode.Disposable[] {
  const changed = new vscode.EventEmitter<undefined>();
  const warned = new Map<string, string>();
  const provider: vscode.FileDecorationProvider = {
    onDidChangeFileDecorations: changed.event,
    provideFileDecoration: (uri) => {
      if (!isSettings(uri, sets.listing())) return undefined;
      const mark = new vscode.FileDecoration("!", TOOLTIP, new vscode.ThemeColor("list.warningForeground"));
      mark.propagate = true;
      return mark;
    },
  };
  const follow = (): void => {
    changed.fire(undefined);
    for (const set of sets.listing().sets) {
      const files = settingsOf(set);
      const now = JSON.stringify(files.map((file) => [file.path, file.content]));
      if (files.length === 0 || warned.get(set.id) === now) continue;
      warned.set(set.id, now);
      void vscode.window.showWarningMessage(warning(set, files));
    }
  };
  return [changed, vscode.window.registerFileDecorationProvider(provider), sets.onDidChange(follow)];
}
