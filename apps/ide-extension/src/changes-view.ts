import * as vscode from "vscode";
import { panel, type Node, type Shown } from "./panel.js";
import type { ChangeSet, ChangeSets } from "./sets.js";

const SHOW = { command: "workbench.view.scm", title: "Show in Source Control" };

function row(set: ChangeSet): Node {
  const count = `${set.total} ${set.total === 1 ? "file" : "files"}`;
  const detail = set.problem === null ? count : set.problem === "too_large" ? "too large to show here" : "could not be read";
  return { id: set.id, label: set.name, detail, icon: new vscode.ThemeIcon("git-pull-request-draft"), command: SHOW };
}

function shown(sets: ChangeSets | undefined): Shown {
  if (sets === undefined) return { nodes: [], message: "Open this editor from CrazyAgent to see the agents' changes." };
  const { sets: all, more, trouble, worktrees } = sets.listing();
  const groups: [string, ChangeSet[]][] = [
    ["Open", all.filter((set) => set.open)],
    ["Can restore", all.filter((set) => !set.open)],
  ];
  const nodes = groups
    .filter(([, members]) => members.length > 0)
    .map(([label, members]) => ({ id: `group:${label}`, label, children: members.map(row) }));
  const read = worktrees !== "";
  const none = read && nodes.length === 0 ? "No change sets waiting." : undefined;
  return { nodes, message: trouble ?? (more ? "More are on the Changes page." : none) };
}

/**
 * The Change sets view: the same sets as Source Control, which a press on one opens. Input:
 * the change sets, none in an editor CrazyAgent did not start. Output: what to dispose.
 */
export function changesView(sets: ChangeSets | undefined): vscode.Disposable[] {
  const { refresh, disposables } = panel("crazyagent.changes", async () => shown(sets));
  void refresh();
  return [...disposables, ...(sets ? [sets.onDidChange(() => void refresh())] : [])];
}
