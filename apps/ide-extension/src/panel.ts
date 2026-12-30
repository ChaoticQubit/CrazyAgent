import * as vscode from "vscode";

const CHARS_MAX = 80;
const HIDDEN = /[\p{Cc}\p{Cf}\u{2028}\u{2029}]+/gu;

/** One row of a view; a row with children is a heading. */
export interface Node<T = unknown> {
  id: string;
  label: string;
  detail?: string;
  icon?: vscode.ThemeIcon;
  menu?: string;
  file?: vscode.Uri;
  command?: vscode.Command;
  subject?: T;
  children?: Node<T>[];
}

/** What a view shows: its rows, and a line above them. */
export interface Shown<T = unknown> {
  nodes: Node<T>[];
  message?: string;
}

/**
 * One line of another's text, safe to show: control and direction characters become spaces,
 * a long line is cut and a link or an icon the editor would draw stays text. Input: the text. Output: the line.
 */
export function plain(text: string): string {
  const line = text.replace(HIDDEN, " ").replace(/\s+/g, " ").replaceAll("](", "] (").replaceAll("$(", "$ (").trim();
  return [...line].slice(0, CHARS_MAX).join("");
}

/**
 * A path as it may be shown: every control and direction character is a sign that something
 * is there, and nothing is cut. Input: the path. Output: the text.
 */
export function shownPath(path: string): string {
  return path.replace(HIDDEN, "\u{fffd}");
}

function item(node: Node): vscode.TreeItem {
  const { Expanded, None } = vscode.TreeItemCollapsibleState;
  const made = new vscode.TreeItem(node.label, node.children ? Expanded : None);
  made.id = node.id;
  made.description = node.detail;
  made.iconPath = node.icon;
  made.contextValue = node.menu;
  made.command = node.command;
  if (node.file) {
    made.resourceUri = node.file;
    made.command = { command: "vscode.open", title: "Open", arguments: [node.file] };
  }
  return made;
}

/**
 * A view over rows that are read on demand. A refresh asked for while one runs makes it read
 * once more. Inputs: the view's id and the read, which reports its own failures. Output: the
 * view, the refresh and what to dispose.
 */
export function panel<T>(id: string, read: () => Promise<Shown<T>>) {
  const changed = new vscode.EventEmitter<void>();
  let nodes: Node<T>[] = [];
  const view = vscode.window.createTreeView<Node<T>>(id, {
    treeDataProvider: {
      onDidChangeTreeData: changed.event,
      getChildren: (node) => (node ? (node.children ?? []) : nodes),
      getTreeItem: item,
    },
  });
  let running = false;
  let stale = false;
  const refresh = async (): Promise<void> => {
    stale = true;
    if (running) return;
    running = true;
    try {
      while (stale) {
        stale = false;
        const shown = await read();
        nodes = shown.nodes;
        view.message = shown.message;
        changed.fire();
      }
    } finally {
      running = false;
    }
  };
  return { view, refresh, disposables: [view, changed] };
}
