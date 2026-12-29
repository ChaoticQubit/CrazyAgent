import * as vscode from "vscode";
import { panel, plain, type Node, type Shown } from "./panel.js";

function projectFolder(): vscode.Uri | undefined {
  const folders = vscode.workspace.workspaceFolders ?? [];
  const found = folders.find((folder) => folder.name === "Project") ?? folders[0];
  return found?.uri.scheme === "file" ? found.uri : undefined;
}

async function kind(path: vscode.Uri): Promise<vscode.FileType | undefined> {
  try {
    return (await vscode.workspace.fs.stat(path)).type;
  } catch {
    return undefined;
  }
}

async function files(folder: vscode.Uri): Promise<Node[]> {
  if ((await kind(folder)) !== vscode.FileType.Directory) return [];
  const entries = await vscode.workspace.fs.readDirectory(folder);
  return entries
    .filter(([name, type]) => type === vscode.FileType.File && !name.startsWith("."))
    .map(([name]) => name)
    .sort((one, other) => one.localeCompare(other))
    .map((name) => {
      const file = vscode.Uri.joinPath(folder, name);
      return { id: file.fsPath, label: plain(name), icon: vscode.ThemeIcon.File, file };
    });
}

async function list(): Promise<Shown> {
  const project = projectFolder();
  if (!project) return { nodes: [], message: "Open the project's workspace to see its brief and documents." };
  const own = (await kind(vscode.Uri.joinPath(project, ".crazyagent"))) === vscode.FileType.Directory;
  const base = vscode.Uri.joinPath(project, ...(own ? [".crazyagent", "context"] : ["context"]));
  const nodes: Node[] = [];
  if ((await kind(base)) === vscode.FileType.Directory) {
    const brief = vscode.Uri.joinPath(base, "brief.md");
    if ((await kind(brief)) === vscode.FileType.File) {
      nodes.push({ id: brief.fsPath, label: "Brief", detail: "brief.md", icon: vscode.ThemeIcon.File, file: brief });
    }
    for (const [label, name] of [["Documents", "documents"], ["Research", "research"]]) {
      const children = await files(vscode.Uri.joinPath(base, name));
      if (children.length > 0) nodes.push({ id: `group:${name}`, label, children });
    }
  }
  return { nodes, message: nodes.length === 0 ? "No brief or documents yet." : undefined };
}

/**
 * The Brief and documents view: links to the project's context files, read again when one
 * is made or removed. Output: what to dispose.
 */
export function contextView(): vscode.Disposable[] {
  const { view, refresh, disposables } = panel("crazyagent.context", list);
  const project = projectFolder();
  const watched: vscode.Disposable[] = [];
  if (project) {
    const pattern = new vscode.RelativePattern(project, "{context,.crazyagent/context}/**");
    const watcher = vscode.workspace.createFileSystemWatcher(pattern);
    watched.push(watcher, watcher.onDidCreate(() => void refresh()), watcher.onDidDelete(() => void refresh()));
  }
  void refresh();
  return [
    ...disposables,
    ...watched,
    view.onDidChangeVisibility(({ visible }) => {
      if (visible) void refresh();
    }),
    vscode.workspace.onDidChangeWorkspaceFolders(() => void refresh()),
    vscode.commands.registerCommand("crazyagent.context.refresh", refresh),
  ];
}
